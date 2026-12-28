//! Bureau à distance par IronRDP. Le texte part en Unicode, les touches spéciales et les raccourcis en codes PC.
use crate::{
    End, Error, Field, Inputs, Screen, Services, ask,
    bureau::{Act, Button, Desktop, Follow, Meter, Picture, Pointer},
    image::{Graphics, Resizer, Shared, is_plain},
    relais, ssh,
    tls::Trust,
};
use coeur::{
    Session,
    session::{Audio, Colors, Profile},
};
use ironrdp_cfg::AudioMode;
use ironrdp_client::{
    config::{ClipboardType, ConfigBuilder, Destination, DriveRedirection, TransportKind},
    output_channel::{OutputEventReceiver, output_channel},
    rdp::{AutoReconnectDecision, RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent},
};
use ironrdp_connector::{ConnectorError, ConnectorErrorKind};
use ironrdp_core::encode_vec;
use ironrdp_input::{
    Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations, synchronize_event,
};
use ironrdp_pdu::{
    gcc::ConnectionType,
    nego::{ConnectionRequest, NegoRequestData, RequestFlags, SecurityProtocol},
    rdp::{capability_sets::MajorPlatformType, client_info::PerformanceFlags},
    x224::X224,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

pub struct Options {
    pub ssh: ssh::Options,
    pub certificates: PathBuf,
    /// Taille de l'onglet en pixels, et zoom de l'écran en pour cent.
    pub size: (u16, u16, u32),
    /// Disposition du clavier, en identifiant Windows.
    pub keyboard: u32,
    pub clipboard: Option<ClipboardLink>,
}

pub struct Rdp {
    shared: Arc<Shared>,
    sender: RdpInputSender,
    /// Saisie dans l'ordre, et le nombre de caractères de texte qu'elle porte.
    typed: std::sync::mpsc::Sender<(RdpInputEvent, usize)>,
    keys: Mutex<Database>,
    follow: Follow,
}

impl Rdp {
    fn apply(&self, operations: impl IntoIterator<Item = Operation>) {
        self.queue(operations, 0);
    }
    fn queue(&self, operations: impl IntoIterator<Item = Operation>, letters: usize) {
        let events = self.keys.lock().unwrap().apply(operations);
        if !events.is_empty() {
            let _ = self.typed.send((RdpInputEvent::FastPath(events), letters));
        }
    }
}

/// La file clavier de Windows n'a que 100 places, deux par caractère : un long texte d'un seul bloc s'y écrase.
const BURST: usize = 20;
const REST: Duration = Duration::from_millis(15);

/// Envoie la saisie sans jamais en perdre ni en changer l'ordre, et laisse respirer les longs textes.
fn type_out(todo: &std::sync::mpsc::Receiver<(RdpInputEvent, usize)>, shared: &Shared) {
    let mut run = 0;
    let mut last = Instant::now();
    while let Ok((event, letters)) = todo.recv() {
        if last.elapsed() > REST {
            run = 0;
        }
        run += letters;
        if run > BURST {
            std::thread::sleep(REST);
            run = letters;
        }
        shared.push(event);
        last = Instant::now();
    }
}

impl Desktop for Rdp {
    fn picture(&self) -> &Mutex<Picture> {
        &self.shared.picture
    }
    fn meter(&self) -> Option<Meter> {
        let mut m = *self.shared.meter.lock().unwrap();
        m.bytes = self.shared.received.load(Relaxed);
        Some(m)
    }
    fn follows(&self) -> Follow {
        self.follow
    }
    fn wants_copies(&self) -> bool {
        false
    }
    fn act(&self, act: Act) {
        if matches!(
            act,
            Act::Text(_) | Act::Key(_, true) | Act::Button(_, true) | Act::Wheel { .. }
        ) {
            let mut touched = self.shared.touched.lock().unwrap();
            touched.get_or_insert_with(Instant::now);
        }
        match act {
            Act::Text(text) => {
                for c in text.chars() {
                    self.queue(
                        [
                            Operation::UnicodeKeyPressed(c),
                            Operation::UnicodeKeyReleased(c),
                        ],
                        1,
                    );
                }
            }
            Act::Key(key, down) => {
                let code = Scancode::from_u16(key.code);
                self.apply([if down {
                    Operation::KeyPressed(code)
                } else {
                    Operation::KeyReleased(code)
                }]);
            }
            Act::Move(x, y) => self.apply([Operation::MouseMove(MousePosition { x, y })]),
            Act::Button(b, down) => {
                let b = match b {
                    Button::Left => MouseButton::Left,
                    Button::Middle => MouseButton::Middle,
                    Button::Right => MouseButton::Right,
                };
                self.apply([if down {
                    Operation::MouseButtonPressed(b)
                } else {
                    Operation::MouseButtonReleased(b)
                }]);
            }
            Act::Wheel { vertical, units } => {
                self.apply([Operation::WheelRotations(WheelRotations {
                    is_vertical: vertical,
                    rotation_units: units.clamp(-255, 255),
                })]);
            }
            Act::Size(width, height, scale_factor) => {
                if let Some(size) = self.shared.resize((width, height, scale_factor)) {
                    let _ = self.sender.try_send(by_reconnection(size));
                }
            }
            Act::Copied(_) => {}
        }
    }
}

/// Taille acceptée par le protocole : largeur paire, de 200 à 8192.
pub fn fit((w, h, scale): (u16, u16, u32)) -> (u16, u16, u32) {
    (
        w.clamp(200, 8192) & !1,
        h.clamp(200, 8192),
        scale.clamp(100, 500),
    )
}

/// Ce qu'un profil change dans la connexion.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tuning {
    /// Liaison annoncée : c'est elle qui fait choisir au serveur la finesse de ses couleurs.
    link: ConnectionType,
    /// `None` : finesse de l'écran, sauf si le serveur ignore le zoom.
    retina: Option<bool>,
    h264: bool,
    wallpaper: bool,
    smooth_fonts: bool,
    effects: bool,
}

/// Au-delà, le serveur n'est pas sur le même réseau : 25 ms d'aller-retour.
const FAR: Duration = Duration::from_millis(25);

fn tuning(s: &Session, trip: Option<Duration>) -> Tuning {
    use ConnectionType::{BroadbandLow, Lan, Wan};
    let base = Tuning {
        link: if trip.is_some_and(|t| t > FAR) {
            Wan
        } else {
            Lan
        },
        retina: None,
        h264: true,
        wallpaper: s.wallpaper,
        smooth_fonts: s.smooth_fonts,
        effects: true,
    };
    match s.profile {
        Profile::Auto => base,
        Profile::Fluid => Tuning {
            link: BroadbandLow,
            retina: Some(false),
            wallpaper: false,
            effects: false,
            ..base
        },
        Profile::Balanced => Tuning { link: Wan, ..base },
        Profile::Quality => Tuning { link: Lan, ..base },
        Profile::Retina => Tuning {
            link: Lan,
            retina: Some(true),
            ..base
        },
        Profile::Slow => Tuning {
            link: ConnectionType::Modem,
            retina: Some(false),
            wallpaper: false,
            smooth_fonts: false,
            effects: false,
            ..base
        },
        Profile::Custom => Tuning {
            link: match s.colors {
                Colors::Full => Lan,
                Colors::Light => Wan,
                Colors::Least => BroadbandLow,
            },
            retina: Some(s.retina),
            h264: s.h264,
            effects: s.effects,
            ..base
        },
    }
}

fn sizes(
    s: &Session,
    tab: (u16, u16, u32),
    retina: Option<bool>,
    xrdp: bool,
) -> ((u16, u16, u32), Follow) {
    let fixed = s.resolution.split_once('x');
    if let Some((Ok(w), Ok(h))) = fixed.map(|(w, h)| (w.parse(), h.parse())) {
        return (fit((w, h, 100)), Follow::No);
    }
    let zoom = u32::try_from(s.zoom).unwrap_or_default();
    // xrdp ignore le zoom : la finesse Retina y donne un texte minuscule et quatre fois plus de pixels à envoyer.
    if zoom == 0 && !retina.unwrap_or(!xrdp) {
        let n = |v: u16| u16::try_from(u32::from(v) * 100 / tab.2.max(100)).unwrap_or(v);
        return (fit((n(tab.0), n(tab.1), 100)), Follow::Points);
    }
    let scale = if zoom == 0 { tab.2 } else { zoom };
    (fit((tab.0, tab.1, scale)), Follow::Pixels(zoom))
}

fn performance(t: Tuning) -> PerformanceFlags {
    let mut f = PerformanceFlags::empty();
    f.set(PerformanceFlags::DISABLE_WALLPAPER, !t.wallpaper);
    f.set(PerformanceFlags::ENABLE_FONT_SMOOTHING, t.smooth_fonts);
    f.set(PerformanceFlags::ENABLE_DESKTOP_COMPOSITION, t.effects);
    f.set(
        PerformanceFlags::DISABLE_MENUANIMATIONS | PerformanceFlags::DISABLE_CURSOR_SHADOW,
        !t.effects,
    );
    f
}

/// Raison lisible, et vrai si les identifiants ont été refusés.
fn explain(e: &ConnectorError, host: &str) -> (String, bool) {
    let raw = format!("{e:?}");
    let has = |all: &[&str]| all.iter().any(|t| raw.contains(t));
    if matches!(e.kind(), ConnectorErrorKind::AccessDenied)
        || has(&[
            "LOGON_FAILURE",
            "LogonDenied",
            "WRONG_PASSWORD",
            "0xc000006d",
        ])
    {
        return ("Identifiants refusés.".into(), true);
    }
    let why = if has(&["ACCOUNT_LOCKED"]) {
        "Ce compte est verrouillé après trop d'essais.".into()
    } else if has(&["PASSWORD_EXPIRED", "PASSWORD_MUST_CHANGE"]) {
        "Le mot de passe a expiré : changez-le sur le serveur.".into()
    } else if has(&["ACCOUNT_DISABLED", "ACCOUNT_RESTRICTION"]) {
        "Ce compte n'a pas le droit de se connecter ainsi.".into()
    } else if let ConnectorErrorKind::Negotiation(_) = e.kind() {
        format!(
            "{host} refuse ce niveau de sécurité. Essayez de changer « Authentification réseau (NLA) » dans la session.\n{e}"
        )
    } else if has(&[
        "ConnectionRefused",
        "TimedOut",
        "HostUnreachable",
        "NetworkUnreachable",
    ]) {
        format!("{host} ne répond pas : bureau à distance désactivé, pare-feu, ou machine éteinte.")
    } else {
        format!("Connexion à {host} impossible : {}", e.report())
    };
    (why, false)
}

fn client(
    o: &Options,
    trust: &Arc<Trust>,
    relay: Option<u16>,
    (user, password): &(String, String),
    shared: &Arc<Shared>,
) -> Result<(RdpClient, OutputEventReceiver, Follow), Error> {
    let s = &o.ssh.session;
    let port = s.port.map_or(Ok(3389), u16::try_from)?;
    let xrdp = shared.xrdp;
    let mut tuning = tuning(s, shared.meter.lock().unwrap().trip);
    if xrdp && shared.h264 {
        // Annoncé lointain, xrdp bride son H.264 jusqu'à rendre le texte illisible ; annoncé proche, il reste net et léger.
        tuning.link = ConnectionType::Lan;
    }
    let ((width, height, scale), follow) = sizes(s, o.size, tuning.retina, xrdp);
    let (graphics, resizer) = (shared.clone(), shared.clone());
    let checker = trust.clone();
    let (domain, name) = user.split_once('\\').unwrap_or(("", user));
    let mut config = ConfigBuilder::new()
        .with_destination(Destination::from_parts(&s.host, port))
        .with_username(name)
        .with_password(password)
        .with_autologon(true)
        .with_client_build(20)
        .with_client_dir("C:\\Passerelle")
        .with_client_name("Passerelle")
        .with_platform(MajorPlatformType::MACINTOSH)
        .with_keyboard_layout(o.keyboard)
        .with_desktop_width(width)
        .with_desktop_height(height)
        .with_desktop_scale_factor(scale)
        .with_credssp(s.nla)
        .with_administrative_session(s.admin)
        .with_alternate_shell(&s.program)
        .with_performance_flags(performance(tuning))
        .with_connection_type(tuning.link)
        .with_graphics_pipeline(true)
        .with_dvc(move |_| Some(Graphics::new(graphics.clone())))
        .with_dvc(move |_| Some(Resizer(resizer.clone())))
        .with_local_time_zone(true)
        .with_pointer_software_rendering(false)
        .with_tcp_connect_attempt_timeout(Duration::from_secs(15))
        .with_connection_timeout(Duration::from_secs(40))
        .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
        .with_certificate_validation_callback(Arc::new(move |der, _, _| checker.check(der)))
        .with_audio_mode(match s.audio {
            Audio::Local => AudioMode::RedirectToClient,
            Audio::Remote => AudioMode::PlayOnServer,
            Audio::None => AudioMode::Disabled,
        })
        .with_ports(false)
        .with_printers(false)
        .with_rdpdr(!s.drive_folder.is_empty())
        .with_clipboard(if s.clipboard && o.clipboard.is_some() {
            ClipboardType::Enable
        } else {
            ClipboardType::Disable
        });
    if xrdp {
        // xrdp 0.10 plante en changeant de taille avec RemoteFX, et étiquette mal ses messages compressés.
        config = config
            .with_codecs(vec!["remotefx:off".into()])
            .with_compression(false);
    }
    if !domain.is_empty() {
        config = config.with_domain(domain);
    }
    if !s.drive_folder.is_empty() {
        config = config.with_drive_redirection(DriveRedirection::all());
    }
    if let Some(port) = relay {
        config = config.with_initial_tcp_destination(Destination::from_parts("127.0.0.1", port));
    }
    if !s.gateway.is_empty() {
        let user = if s.gateway_user.is_empty() {
            user
        } else {
            &s.gateway_user
        };
        let endpoint = if s.gateway.contains(':') {
            s.gateway.clone()
        } else {
            format!("{}:443", s.gateway)
        };
        config = config
            .with_transport(TransportKind::Gateway {
                endpoint,
                prefer_direct: false,
            })
            .with_gateway_username(user)
            .with_gateway_password(password);
    }
    let (output, events) = output_channel(64);
    let mut client = RdpClient::new(config.build()?, output).with_desktop_updates();
    if s.reconnect {
        client = client.with_auto_reconnect(5);
    }
    if let Some(link) = o.clipboard.as_ref().filter(|_| s.clipboard) {
        client = link.attach(client);
    }
    if !s.drive_folder.is_empty() {
        #[cfg(unix)]
        let factory = crate::partage::Factory(s.drive_folder.clone());
        #[cfg(windows)]
        let factory = crate::partage::Factory::new(&s.drive_folder)?;
        client = client.with_rdpdr_backend_factory(Box::new(factory));
    }
    Ok((client, events, follow))
}

/// Pour un serveur sans canal de taille : IronRDP rouvre alors la session.
fn by_reconnection((width, height, scale_factor): (u16, u16, u32)) -> RdpInputEvent {
    RdpInputEvent::Resize {
        width,
        height,
        scale_factor,
        physical_size: None,
    }
}

/// Une connexion, de son ouverture à sa fin. `Err(Some(_))` : identifiants refusés, à redemander.
async fn attempt(
    o: &Options,
    trust: &Arc<Trust>,
    relay: Option<u16>,
    who: &(String, String),
    shared: Arc<Shared>,
    screen: &Arc<dyn Screen>,
    input: &mut Inputs,
) -> Result<Result<End, String>, Error> {
    let (client, mut events, follow) = client(o, trust, relay, who, &shared)?;
    let sender = client.input_sender();
    let _ = shared.sender.set(sender.clone());
    // Son propre fil : le décodage ne doit pas gêner les autres connexions.
    std::thread::spawn(move || {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(client.run()),
            Err(e) => eprintln!("RDP : {e}"),
        }
    });
    let (typed, todo) = std::sync::mpsc::channel();
    let typist = shared.clone();
    std::thread::spawn(move || type_out(&todo, &typist));
    let rdp = Arc::new(Rdp {
        typed,
        shared: shared.clone(),
        sender: sender.clone(),
        keys: Mutex::new(Database::new()),
        follow,
    });
    let mut patience: Option<tokio::time::Instant> = None;
    loop {
        let late = patience.unwrap_or_else(tokio::time::Instant::now);
        let event = tokio::select! {
            event = events.recv() => event,
            () = tokio::time::sleep_until(late), if patience.is_some() => {
                patience = None;
                shared.sizing.lock().unwrap().late = true;
                if let Some(size) = shared.advance() {
                    let _ = sender.try_send(by_reconnection(size));
                }
                continue;
            }
            message = input.recv() => {
                if message.is_none() {
                    sender.request_close();
                    return Ok(Ok(End::Exited));
                }
                continue;
            }
        };
        let Some(event) = event else {
            return Ok(Ok(End::Lost("Connexion perdue.".into())));
        };
        let mut p = shared.picture.lock().unwrap();
        let live = shared.live.load(Relaxed);
        match event {
            RdpOutputEvent::Connected => {
                drop(p);
                patience = Some(tokio::time::Instant::now() + Duration::from_secs(8));
                // Verr. Num seul actif, comme au démarrage de Windows : aucune touche n'est simulée.
                let _ = sender.try_send(RdpInputEvent::FastPath(
                    [synchronize_event(false, true, false, false)]
                        .into_iter()
                        .collect(),
                ));
                screen.connected(Services {
                    desktop: Some(rdp.clone()),
                    ..Default::default()
                });
                continue;
            }
            // Le canal graphique tient l'image à jour lui-même.
            RdpOutputEvent::DesktopSize(_)
            | RdpOutputEvent::Image { .. }
            | RdpOutputEvent::DesktopUpdate(_)
                if live =>
            {
                continue;
            }
            RdpOutputEvent::DesktopSize(d) => {
                p.resize(d.width.into(), d.height.into());
                shared.resized();
            }
            RdpOutputEvent::Image {
                buffer,
                width,
                height,
            } => {
                let (w, h) = (width.get().into(), height.get().into());
                p.resize(w, h);
                p.blit(0, 0, w, &buffer);
            }
            RdpOutputEvent::DesktopUpdate(u) => {
                let mut m = shared.meter.lock().unwrap();
                (m.frames, m.codec) = (m.frames + 1, "Bitmap");
                drop(m);
                let (buffer, width, height, zone) = u.into_parts();
                p.resize(width.get().into(), height.get().into());
                let w = usize::from(zone.right - zone.left) + 1;
                p.blit(zone.left.into(), zone.top.into(), w, &buffer);
            }
            RdpOutputEvent::PointerDefault => p.pointer = Pointer::Arrow,
            RdpOutputEvent::PointerHidden => p.pointer = Pointer::Hidden,
            RdpOutputEvent::PointerBitmap(d) => {
                let mut rgba = d.bitmap_data.clone();
                for c in rgba.as_chunks_mut::<4>().0 {
                    let alpha = u16::from(c[3]);
                    for v in &mut c[..3] {
                        *v = (u16::from(*v) * alpha / 255) as u8;
                    }
                }
                p.pointer = Pointer::Image {
                    size: [d.width.into(), d.height.into()],
                    hot: [d.hotspot_x.into(), d.hotspot_y.into()],
                    rgba,
                };
            }
            RdpOutputEvent::AutoReconnecting {
                attempt,
                maximum_attempts,
                response,
                ..
            } => {
                shared.closed();
                p.message = format!("Reconnexion… ({attempt} sur {maximum_attempts})");
                let _ = response.send(AutoReconnectDecision::Continue);
            }
            RdpOutputEvent::AutoReconnected => p.message.clear(),
            RdpOutputEvent::ConnectionFailure(e) => {
                let (why, refused) = explain(&e, &o.ssh.session.host);
                return Ok(if refused {
                    Err(why)
                } else {
                    Ok(End::Lost(why))
                });
            }
            RdpOutputEvent::Terminated(r) => {
                if let Some(why) = shared.failure.lock().unwrap().take() {
                    return Ok(Ok(End::Lost(why)));
                }
                return Ok(Ok(match r {
                    Ok(_) => End::Lost("Session fermée par le serveur.".into()),
                    Err(e) => End::Lost(format!("Session interrompue : {}", e.report())),
                }));
            }
            _ => continue,
        }
        drop(p);
        screen.refresh();
    }
}

/// Premier message d'IronRDP ([MS-RDPBCGR] 2.2.1.1), refait à l'identique pour l'envoyer d'avance.
fn request(user: &str, nla: bool) -> Result<Vec<u8>, Error> {
    let name = user.split_once('\\').map_or(user, |(_, name)| name);
    let hybrid = SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX;
    let request = ConnectionRequest {
        nego_data: Some(NegoRequestData::cookie(name.into())),
        flags: RequestFlags::empty(),
        protocol: SecurityProtocol::SSL
            | if nla {
                hybrid
            } else {
                SecurityProtocol::empty()
            },
        correlation_info: None,
    };
    encode_vec(&X224(request)).map_err(|e| e.to_string().into())
}

/// xrdp ne choisit pas NLA et n'annonce pas le canal graphique (drapeau 2), qu'il offre pourtant ; Windows l'annonce.
fn is_xrdp(answer: &[u8]) -> bool {
    answer.len() == 19 && answer[11] == 2 && answer[12] & 2 == 0 && answer[15] & 2 == 0
}

pub async fn run(mut o: Options, screen: Arc<dyn Screen>, mut input: Inputs) {
    let end = async {
        let s = o.ssh.session.clone();
        let saved = o.ssh.password.take();
        // Une passerelle RDP est jointe directement.
        let route = if s.gateway.is_empty() {
            Some(Arc::new(relais::Route::new(&mut o.ssh, &screen).await?))
        } else {
            None
        };
        let mut password = match saved {
            Some(read) => tokio::task::spawn_blocking(read).await??,
            None => None,
        };
        let place = format!("{}:{}", s.host, s.port.unwrap_or(3389));
        let trust = Trust::new(place, o.certificates.clone())?;
        let (mut user, mut why) = (s.user.clone(), String::new());
        loop {
            // Comme pour SSH, le mot de passe enregistré ne sert qu'une fois : périmé, il verrouillerait le compte.
            let who = match password.take() {
                Some(p) if !user.is_empty() => (user.clone(), p),
                _ => {
                    let mut fields = vec![Field {
                        label: "Mot de passe".into(),
                        secret: true,
                    }];
                    if s.user.is_empty() {
                        fields.insert(
                            0,
                            Field {
                                label: "Utilisateur".into(),
                                secret: false,
                            },
                        );
                    }
                    let detail = format!("{why}Bureau à distance de {} {}", s.host, s.user);
                    let mut a = ask(&*screen, "Mot de passe", detail, "Se connecter", fields)
                        .await
                        .ok_or("Connexion annulée.")?;
                    let p = a.pop().unwrap_or_default();
                    if let Some(u) = a.pop() {
                        user = u;
                    }
                    (user.clone(), p)
                }
            };
            let received = Arc::<AtomicU64>::default();
            let opening = match &route {
                Some(r) => {
                    let request = request(&who.0, s.nla)?;
                    Some(relais::open(r.clone(), request, received.clone()).await?)
                }
                None => None,
            };
            let xrdp = opening.as_ref().is_some_and(|o| is_xrdp(&o.answer));
            let plain = (
                o.certificates.with_file_name("serveurs-sans-h264"),
                format!("{}:{}", s.host, s.port.unwrap_or(3389)),
            );
            let shared = Arc::new(Shared {
                picture: Mutex::default(),
                meter: Mutex::new(Meter {
                    trip: opening.as_ref().map(|o| o.trip),
                    ..Default::default()
                }),
                received,
                sender: Default::default(),
                screen: screen.clone(),
                live: Default::default(),
                failure: Mutex::default(),
                touched: Mutex::default(),
                sizing: Mutex::default(),
                xrdp,
                h264: tuning(&s, None).h264
                    && crate::h264::available()
                    && !(xrdp && is_plain(&plain)),
                plain,
            });
            let relay = opening.as_ref().map(|o| o.port);
            let result = attempt(&o, &trust, relay, &who, shared, &screen, &mut input).await?;
            // Certificat refusé : la question d'abord, puis un nouvel essai avec les mêmes identifiants.
            if trust.ask(&*screen).await? {
                password = Some(who.1);
                continue;
            }
            match result {
                Ok(end) => return Ok(end),
                Err(refused) => why = format!("{refused}\n"),
            }
        }
    }
    .await;
    screen.ended(end.unwrap_or_else(|e: Error| End::Lost(e.to_string())));
}

mod clipboard {
    use super::{Arc, Error, Mutex, RdpClient, RdpInputSender};
    use ironrdp_cliprdr::backend::{
        ClipboardMessage, ClipboardMessageProxy, CliprdrBackend, CliprdrBackendFactory,
    };
    #[cfg(target_os = "linux")]
    use ironrdp_cliprdr_native::LinuxClipboard as Native;
    #[cfg(target_os = "macos")]
    use ironrdp_cliprdr_native::MacClipboard as Native;
    #[cfg(windows)]
    use ironrdp_cliprdr_native::WinClipboard as Native;

    /// Connexion à laquelle parler : une nouvelle tentative remplace la précédente.
    #[derive(Clone, Default)]
    struct Proxy(Arc<Mutex<Option<RdpInputSender>>>);

    impl std::fmt::Debug for Proxy {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("Proxy")
        }
    }
    impl ClipboardMessageProxy for Proxy {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            if let Some(sender) = &*self.0.lock().unwrap() {
                let _ = sender.send_clipboard(message);
            }
        }
    }

    type Factory = Arc<Mutex<Box<dyn CliprdrBackendFactory + Send>>>;
    struct Shared(Factory);
    impl CliprdrBackendFactory for Shared {
        fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
            self.0.lock().unwrap().build_cliprdr_backend()
        }
    }

    /// Presse-papiers du système : texte et images, et fichiers sur Mac. Créé, interrogé et détruit par le fil de l'interface.
    pub struct Clipboard(Native, Proxy);

    impl Clipboard {
        pub fn new() -> Result<Self, Error> {
            let proxy = Proxy::default();
            Ok(Self(Native::new(proxy.clone())?, proxy))
        }
        pub fn link(&self) -> ClipboardLink {
            ClipboardLink(
                Arc::new(Mutex::new(self.0.backend_factory())),
                self.1.clone(),
            )
        }
        pub fn poll(&mut self) {
            // Linux et Windows préviennent d'eux-mêmes.
            #[cfg(target_os = "macos")]
            self.0.poll();
        }
    }

    pub struct ClipboardLink(Factory, Proxy);

    impl ClipboardLink {
        pub(super) fn attach(&self, client: RdpClient) -> RdpClient {
            *self.1.0.lock().unwrap() = Some(client.input_sender());
            client.with_cliprdr_backend_factory(Box::new(Shared(self.0.clone())))
        }
    }
}

pub use clipboard::{Clipboard, ClipboardLink};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_follows_the_tab_in_pixels_unless_fixed() {
        let mut s = Session::default();
        let tab = (2561, 1500, 200);
        assert_eq!(
            sizes(&s, tab, None, false),
            ((2560, 1500, 200), Follow::Pixels(0))
        );
        assert_eq!(
            sizes(&s, tab, None, true),
            ((1280, 750, 100), Follow::Points)
        );
        assert_eq!(
            sizes(&s, tab, Some(true), true),
            ((2560, 1500, 200), Follow::Pixels(0))
        );
        assert_eq!(
            sizes(&s, tab, Some(false), false),
            ((1280, 750, 100), Follow::Points)
        );
        s.zoom = 150;
        assert_eq!(
            sizes(&s, tab, None, true),
            ((2560, 1500, 150), Follow::Pixels(150))
        );
        s.resolution = "1920x1080".into();
        assert_eq!(sizes(&s, tab, None, true), ((1920, 1080, 100), Follow::No));
        assert_eq!(fit((10, 9000, 0)), (200, 8192, 100));
    }

    #[test]
    fn xrdp_is_told_from_windows_even_without_nla() {
        let answer = |kind, flags, protocol| {
            let mut a = [
                3, 0, 0, 19, 14, 0xd0, 0, 0, 0x12, 0x34, 0, 0, 0, 8, 0, 0, 0, 0, 0,
            ];
            (a[11], a[12], a[15]) = (kind, flags, protocol);
            is_xrdp(&a)
        };
        assert!(answer(2, 1, 1) && answer(2, 1, 0)); // TLS, puis sécurité RDP d'origine
        assert!(!answer(2, 0x1f, 2)); // Windows avec NLA
        assert!(!answer(2, 0x1f, 1)); // Windows sans NLA
        assert!(!answer(3, 0, 1)); // refus : la valeur est alors un code d'erreur
        assert!(!is_xrdp(&[3, 0, 0, 11, 6, 0xd0, 0, 0, 0, 0, 0])); // serveur ancien, sans négociation
    }

    #[test]
    fn automatic_profile_follows_the_distance_and_the_others_decide() {
        let mut s = Session::default();
        let far = Some(Duration::from_millis(90));
        assert_eq!(tuning(&s, far).link, ConnectionType::Wan);
        assert_eq!(
            tuning(&s, Some(Duration::from_millis(3))).link,
            ConnectionType::Lan
        );
        s.profile = Profile::Retina;
        assert_eq!(tuning(&s, far).link, ConnectionType::Lan);
        assert_eq!(tuning(&s, far).retina, Some(true));
        s.profile = Profile::Slow;
        assert!(performance(tuning(&s, None)).contains(PerformanceFlags::DISABLE_WALLPAPER));
        assert!(!performance(tuning(&s, None)).contains(PerformanceFlags::ENABLE_FONT_SMOOTHING));
        (s.profile, s.h264) = (Profile::Custom, false);
        assert!(!tuning(&s, None).h264);
    }
}
