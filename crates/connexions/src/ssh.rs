//! SSH par russh : une connexion pour le terminal, puis pour les fichiers et les tunnels.
use crate::{
    End, Error, Field, Input, Inputs, Screen, Secret, Services, ask, ask_secret,
    sftp::Sftp,
    tunnels::{Remote, Tunnels},
    x11::{Cookie, Display, Screen11},
};
use coeur::session::{Kind, Proxy, Session};
use russh::{
    ChannelMsg, MethodKind, Preferred, Pty,
    client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse},
    keys::{
        self, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
        agent::{AgentIdentity, client::AgentClient},
        known_hosts::{check_known_hosts_path, known_host_keys_path, learn_known_hosts_path},
    },
};
use ssh2_config::{HostParams, ParseRule, SshConfig};
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::BufReader,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional},
    net::TcpStream,
};

pub struct Options {
    pub session: Session,
    pub password: Option<Secret>,
    /// Dossier `.ssh` de l'utilisateur, seulement lu.
    pub ssh: PathBuf,
    /// Serveurs acceptés dans Passerelle.
    pub known_hosts: PathBuf,
    pub agent: Option<PathBuf>,
    pub local_user: String,
    /// Écran des programmes graphiques distants.
    pub x11: Option<Arc<Screen11>>,
}

/// Une étape du chemin : un rebond, ou le serveur lui-même.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hop {
    host: String,
    port: u16,
    user: String,
    keys: Vec<PathBuf>,
}

impl Hop {
    pub(crate) fn to(host: &str, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            user: String::new(),
            keys: Vec::new(),
        }
    }
}

/// « utilisateur@hôte:port », avec ou sans « ssh:// ». Une adresse IPv6 avec port est entre crochets.
pub(crate) fn address(text: &str) -> Result<(Option<&str>, &str, Option<u16>), Error> {
    let text = text.trim().trim_start_matches("ssh://");
    let (user, rest) = match text.rsplit_once('@') {
        Some((u, r)) => (Some(u), r),
        None => (None, text),
    };
    let (host, port) = if let Some(r) = rest.strip_prefix('[') {
        let (h, p) = r.split_once(']').ok_or("adresse IPv6 incomplète")?;
        (h, p.strip_prefix(':'))
    } else if rest.matches(':').count() == 1 {
        rest.split_once(':').map(|(h, p)| (h, Some(p))).unwrap()
    } else {
        (rest, None)
    };
    if host.is_empty() {
        return Err(format!("Adresse invalide : « {text} »").into());
    }
    let port = port
        .map(|p| p.parse().map_err(|_| format!("Port invalide : « {p} »")))
        .transpose()?;
    Ok((user.filter(|u| !u.is_empty()), host, port))
}

fn read_config(folder: &Path) -> Result<SshConfig, Error> {
    let Ok(file) = std::fs::File::open(folder.join("config")) else {
        return Ok(SshConfig::default());
    };
    SshConfig::default()
        .parse(&mut BufReader::new(file), ParseRule::ALLOW_UNKNOWN_FIELDS)
        .map_err(|e| format!("~/.ssh/config : {e}").into())
}

fn hop(
    config: &SshConfig,
    local_user: &str,
    (user, host, port): (Option<&str>, &str, Option<u16>),
) -> (Hop, HostParams) {
    let p = config.query(host);
    let hop = Hop {
        host: p.host_name.as_deref().unwrap_or(host).replace("%h", host),
        port: port.or(p.port).unwrap_or(22),
        user: user.or(p.user.as_deref()).unwrap_or(local_user).to_string(),
        keys: p.identity_file.clone().unwrap_or_default(),
    };
    (hop, p)
}

/// Le chemin complet, rebonds compris. Les réglages de la session passent avant `~/.ssh/config`.
fn route(o: &Options) -> Result<Vec<Hop>, Error> {
    let config = read_config(&o.ssh)?;
    let s = &o.session;
    let port = s.port.map(u16::try_from).transpose()?;
    let user = Some(s.user.as_str()).filter(|u| !u.is_empty());
    let (last, params) = hop(&config, &o.local_user, (user, &s.host, port));
    // Se connecter sans passer par ce programme contournerait un choix de l'utilisateur.
    if s.jump_hosts.is_empty()
        && s.proxy == Proxy::None
        && params
            .proxy_command
            .as_deref()
            .is_some_and(|c| !c.eq_ignore_ascii_case("none"))
    {
        return Err("~/.ssh/config demande « ProxyCommand » pour ce serveur, que Passerelle ne gère pas. Indiquez un rebond ou un proxy dans la session.".into());
    }
    let jumps: Vec<String> = if !s.jump_hosts.is_empty() {
        s.jump_hosts.split(',').map(Into::into).collect()
    } else if s.proxy != Proxy::None {
        Vec::new()
    } else {
        params
            .proxy_jump
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .filter(|j| !j.eq_ignore_ascii_case("none"))
            .collect()
    };
    let mut hops = jumps
        .iter()
        .map(|j| Ok(hop(&config, &o.local_user, address(j)?).0))
        .collect::<Result<Vec<_>, Error>>()?;
    hops.push(last);
    Ok(hops)
}

/// Réglages experts : une liste séparée par des virgules, vide pour le choix par défaut.
fn names<T>(list: &str, label: &str, parse: impl Fn(&str) -> Option<T>) -> Result<Vec<T>, Error> {
    list.split(',')
        .filter(|n| !n.is_empty())
        .map(|n| parse(n).ok_or_else(|| format!("{label} inconnu : « {n} »").into()))
        .collect()
}

fn config(o: &Options, hop: &Hop) -> Result<Arc<client::Config>, Error> {
    let s = &o.session;
    let mut p = Preferred::default();
    let kex = names(&s.kex, "Échange de clés", |n| n.try_into().ok())?;
    if !kex.is_empty() {
        p.kex = kex.into();
    }
    let ciphers = names(&s.ciphers, "Chiffrement", |n| n.try_into().ok())?;
    if !ciphers.is_empty() {
        p.cipher = ciphers.into();
    }
    let host_keys = names(&s.host_keys, "Type de clé d'hôte", |n| n.parse().ok())?;
    if host_keys.is_empty() {
        // Le type de clé déjà connu d'abord : sinon le serveur en montrerait une autre, à revalider.
        let known: Vec<_> = [&o.known_hosts, &o.ssh.join("known_hosts")]
            .into_iter()
            .filter_map(|f| known_host_keys_path(&hop.host, hop.port, f).ok())
            .flatten()
            .map(|(_, k)| k.algorithm())
            .collect();
        let mut list = p.key.into_owned();
        list.sort_by_key(|a| {
            !known
                .iter()
                .any(|k| k == a || (k.clone().is_rsa() && a.clone().is_rsa()))
        });
        p.key = list.into();
    } else {
        p.key = host_keys.into();
    }
    // Sans compression, ne pas la proposer du tout : elle ralentit un réseau rapide.
    let compression = if s.compression {
        vec![russh::compression::ZLIB_LEGACY, russh::compression::ZLIB]
    } else {
        Vec::new()
    };
    p.compression = Cow::Owned(
        compression
            .into_iter()
            .chain([russh::compression::NONE])
            .collect(),
    );
    let mut c = client::Config::default();
    c.preferred = p;
    c.keepalive_interval = u64::try_from(s.keep_alive)
        .ok()
        .filter(|&n| n > 0)
        .map(Duration::from_secs);
    c.keepalive_max = 3;
    c.nodelay = true;
    Ok(Arc::new(c))
}

pub struct Client {
    host: String,
    port: u16,
    user_known: PathBuf,
    own_known: PathBuf,
    /// Agent à prêter au serveur ; absent : toute demande est refusée.
    agent: Option<PathBuf>,
    screen: Arc<dyn Screen>,
    remote: Remote,
    x11: X11,
}

/// Jeton remis au serveur, et l'écran qu'il ouvre ; vide : tout canal X11 est refusé.
type X11 = Arc<OnceLock<(Cookie, Arc<Display>)>>;

/// `Ok(None)` : clé connue. `Ok(Some(détail))` : à demander. Une clé changée ou révoquée est toujours refusée.
fn check(
    host: &str,
    port: u16,
    files: [&Path; 2],
    key: &PublicKey,
) -> Result<Option<String>, Error> {
    let print = key.fingerprint(Default::default());
    let (mut start, mut warning) = (format!("Première connexion à {host}"), String::new());
    let text = key.to_openssh()?;
    let code = text.split(' ').nth(1);
    // Avant tout le reste : russh ne lit pas ces lignes.
    for file in files {
        let lines = std::fs::read(file).unwrap_or_default();
        let lines = String::from_utf8_lossy(&lines).into_owned();
        // « @revoked hôtes type clé ». Refusée quel que soit l'hôte : une clé révoquée n'est sûre nulle part.
        if lines.lines().any(|l| {
            let mut words = l.split_whitespace();
            words.next() == Some("@revoked") && words.nth(2) == code
        }) {
            return Err(format!(
                "La clé de {host} est révoquée dans {} : connexion refusée.\nClé reçue : {print}",
                file.display()
            )
            .into());
        }
    }
    for file in files {
        match check_known_hosts_path(host, port, key, file) {
            Ok(true) => return Ok(None),
            Ok(false) => {
                if known_host_keys_path(host, port, file).is_ok_and(|k| !k.is_empty()) {
                    start = format!(
                        "Attention : {host} est déjà connu avec une clé d'un autre type.\n\
                         Si son administrateur n'a rien changé, quelqu'un se fait peut-être passer pour lui : annulez.\n\n\
                         Connexion à {host}"
                    );
                }
            }
            Err(keys::Error::KeyChanged { line }) => {
                return Err(format!(
                    "La clé de {host} a changé : connexion refusée.\n\
                     Le serveur a peut-être été réinstallé, ou quelqu'un se fait passer pour lui.\n\
                     Clé reçue : {print}\n\
                     Si le changement est normal, retirez la ligne {line} de {}.",
                    file.display()
                )
                .into());
            }
            Err(e) => warning = format!("\n\nAttention : {} est illisible ({e}).", file.display()),
        }
    }
    Ok(Some(format!(
        "{start}, port {port}.\n{}\n{print}{warning}",
        key.algorithm()
    )))
}

impl client::Handler for Client {
    type Error = Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Err("certificat d'hôte non pris en charge".into());
        };
        let files = [&*self.own_known, &*self.user_known];
        let Some(detail) = check(&self.host, self.port, files, key)? else {
            return Ok(true);
        };
        if ask(
            &*self.screen,
            "Clé d'hôte inconnue",
            detail,
            "Faire confiance",
            vec![],
        )
        .await
        .is_none()
        {
            return Err("Connexion annulée.".into());
        }
        learn_known_hosts_path(&self.host, self.port, key, &self.own_known)?;
        Ok(true)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _address: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Error> {
        // Seulement les ports demandés par l'utilisateur : sans réponse, le canal est refusé.
        let Some((host, port)) = self.remote.lock().unwrap().get(&port).cloned() else {
            return Ok(());
        };
        // À part : joindre une machine lente ne doit pas figer le terminal.
        tokio::spawn(async move {
            if let Ok(mut stream) = TcpStream::connect((host.as_str(), port)).await {
                let _ = stream.set_nodelay(true);
                reply.accept().await;
                let _ = copy_bidirectional(&mut channel.into_stream(), &mut stream).await;
            }
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _address: &str,
        _port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Error> {
        if self.x11.get().is_some() {
            let x11 = self.x11.clone();
            reply.accept().await;
            tokio::spawn(async move {
                if let Some((fake, display)) = x11.get() {
                    let _ = display.relay(channel.into_stream(), fake).await;
                }
            });
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Error> {
        let Some(path) = &self.agent else {
            return Ok(());
        };
        let Ok(mut agent) = agent_stream(path).await else {
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _ = copy_bidirectional(&mut channel.into_stream(), &mut agent).await;
        });
        Ok(())
    }
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// HTTP CONNECT ; SOCKS4 et SOCKS5 passent par tokio-socks.
async fn http_connect(mut s: TcpStream, host: &str, port: u16) -> Result<TcpStream, Error> {
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    s.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
        .await?;
    // Octet par octet : ce qui suit l'en-tête appartient déjà à SSH.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16_384 {
            return Err("réponse du proxy trop longue".into());
        }
        head.push(s.read_u8().await?);
    }
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or_default();
    if status.split(' ').nth(1).is_some_and(|c| c.starts_with('2')) {
        Ok(s)
    } else {
        Err(format!("refus du proxy : {status}").into())
    }
}

pub(crate) async fn transport(s: &Session, hop: &Hop) -> Result<Box<dyn Stream>, Error> {
    let target = (hop.host.as_str(), hop.port);
    let port = u16::try_from(s.proxy_port).unwrap_or_default();
    let proxy = (s.proxy_host.as_str(), port);
    let open = async {
        Ok::<Box<dyn Stream>, Error>(match s.proxy {
            Proxy::None => {
                let stream = TcpStream::connect(target).await?;
                stream.set_nodelay(true)?;
                Box::new(stream)
            }
            Proxy::Http => {
                Box::new(http_connect(TcpStream::connect(proxy).await?, target.0, target.1).await?)
            }
            Proxy::Socks4 => {
                Box::new(tokio_socks::tcp::Socks4Stream::connect(proxy, target).await?)
            }
            Proxy::Socks5 => {
                Box::new(tokio_socks::tcp::Socks5Stream::connect(proxy, target).await?)
            }
        })
    };
    tokio::time::timeout(Duration::from_secs(20), open)
        .await
        .map_err(|_| format!("{} ne répond pas", hop.host))?
        .map_err(|e| format!("Connexion à {}:{} impossible : {e}", hop.host, hop.port).into())
}

/// Connexion établie, avec les rebonds qui la portent.
pub struct Connection {
    pub(crate) handle: Handle<Client>,
    pub(crate) remote: Remote,
    x11: X11,
    _hops: Vec<Handle<Client>>,
}

impl Connection {
    /// Machine vue du serveur.
    pub(crate) async fn dial(&self, host: &str, port: u16) -> Result<Box<dyn Stream>, Error> {
        let c = self
            .handle
            .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
            .await
            .map_err(|e| format!("Le rebond n'atteint pas {host}:{port} : {e}"))?;
        Ok(Box::new(c.into_stream()))
    }
}

pub async fn connect(o: &mut Options, screen: &Arc<dyn Screen>) -> Result<Connection, Error> {
    let route = route(o)?;
    let mut hops: Vec<Handle<Client>> = Vec::new();
    let last = route.len() - 1;
    let (remote, x11) = (Remote::default(), X11::default());
    for (i, hop) in route.iter().enumerate() {
        let stream: Box<dyn Stream> = match hops.last() {
            None => transport(&o.session, hop).await?,
            Some(previous) => Box::new(
                previous
                    .channel_open_direct_tcpip(&hop.host, hop.port.into(), "127.0.0.1", 0)
                    .await
                    .map_err(|e| {
                        format!("Le rebond n'atteint pas {}:{} : {e}", hop.host, hop.port)
                    })?
                    .into_stream(),
            ),
        };
        let client = Client {
            host: hop.host.clone(),
            port: hop.port,
            user_known: o.ssh.join("known_hosts"),
            own_known: o.known_hosts.clone(),
            agent: o
                .agent
                .clone()
                .filter(|_| i == last && o.session.agent_forwarding),
            remote: remote.clone(),
            x11: x11.clone(),
            screen: screen.clone(),
        };
        let mut handle = client::connect_stream(config(o, hop)?, stream, client).await?;
        // Le mot de passe enregistré n'est destiné qu'au serveur, jamais aux rebonds.
        let password = if i == last { o.password.take() } else { None };
        authenticate(&mut handle, hop, o, password, &**screen).await?;
        hops.push(handle);
    }
    let handle = hops.pop().ok_or("aucun serveur")?;
    Ok(Connection {
        handle,
        remote,
        x11,
        _hops: hops,
    })
}

async fn with_key(
    handle: &mut Handle<Client>,
    hop: &Hop,
    key: PrivateKey,
    certificate: &str,
) -> Result<AuthResult, Error> {
    let hash = handle.best_supported_rsa_hash().await?.flatten();
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
    Ok(if certificate.is_empty() {
        handle.authenticate_publickey(&hop.user, key).await?
    } else {
        let c = keys::load_openssh_certificate(certificate)
            .map_err(|e| format!("Certificat {certificate} : {e}"))?;
        handle.authenticate_openssh_cert(&hop.user, key, c).await?
    })
}

#[cfg(unix)]
async fn agent_stream(socket: &Path) -> std::io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(socket).await
}

#[cfg(windows)]
async fn agent_stream(
    pipe: &Path,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    // Occupé (231) : l'agent sert un autre programme, il se libère aussitôt.
    for _ in 0..20 {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(pipe) {
            Err(e) if e.raw_os_error() == Some(231) => {}
            other => return other,
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(std::io::ErrorKind::TimedOut.into())
}

async fn with_agent(
    handle: &mut Handle<Client>,
    hop: &Hop,
    socket: &Path,
    methods: &mut Vec<MethodKind>,
) -> Result<bool, Error> {
    // Pas d'agent lancé : ce n'est pas une erreur, les autres moyens suivent.
    let Ok(stream) = agent_stream(socket).await else {
        return Ok(false);
    };
    let mut agent = AgentClient::connect(stream);
    let hash = handle.best_supported_rsa_hash().await?.flatten();
    for identity in agent.request_identities().await.unwrap_or_default() {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        match handle
            .authenticate_publickey_with(&hop.user, key, hash, &mut agent)
            .await
        {
            Ok(r) if accepted(&r, methods) => return Ok(true),
            Ok(_) => {}
            Err(_) if !handle.is_closed() => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(false)
}

/// Note les moyens encore admis par le serveur.
fn accepted(r: &AuthResult, methods: &mut Vec<MethodKind>) -> bool {
    match r {
        AuthResult::Success => true,
        AuthResult::Failure {
            remaining_methods, ..
        } => {
            *methods = remaining_methods.to_vec();
            false
        }
    }
}

/// Même ordre qu'OpenSSH : clé choisie, agent, clés habituelles, puis mot de passe.
async fn authenticate(
    handle: &mut Handle<Client>,
    hop: &Hop,
    o: &Options,
    password: Option<Secret>,
    screen: &dyn Screen,
) -> Result<(), Error> {
    let s = &o.session;
    let place = format!("{}@{}", hop.user, hop.host);
    let mut methods = Vec::new();
    if accepted(&handle.authenticate_none(&hop.user).await?, &mut methods) {
        return Ok(());
    }
    let can = |methods: &[MethodKind], m| methods.contains(&m);

    let mut locked = VecDeque::new();
    if can(&methods, MethodKind::PublicKey) {
        let chosen = !s.key_path.is_empty();
        let mut files = if chosen {
            vec![PathBuf::from(&s.key_path)]
        } else {
            hop.keys.clone()
        };
        if files.is_empty() {
            files = ["id_ed25519", "id_ecdsa", "id_rsa"]
                .map(|n| o.ssh.join(n))
                .into();
        }
        let agent = o.agent.as_deref().filter(|_| s.agent);
        if let (false, Some(socket)) = (chosen, agent)
            && with_agent(handle, hop, socket, &mut methods).await?
        {
            return Ok(());
        }
        for file in files {
            match keys::load_secret_key(&file, None) {
                Ok(key) => {
                    if accepted(
                        &with_key(handle, hop, key, &s.certificate_path).await?,
                        &mut methods,
                    ) {
                        return Ok(());
                    }
                }
                Err(keys::Error::KeyIsEncrypted) => locked.push_back(file),
                Err(e) if chosen => {
                    return Err(format!("Clé privée {} : {e}", file.display()).into());
                }
                Err(_) => {}
            }
        }
        if let (true, Some(socket)) = (chosen && locked.is_empty(), agent)
            && with_agent(handle, hop, socket, &mut methods).await?
        {
            return Ok(());
        }
        if chosen && unlock(handle, hop, o, &mut locked, &mut methods, screen).await? {
            return Ok(());
        }
    }

    let mut saved = match password {
        Some(read)
            if can(&methods, MethodKind::Password)
                || can(&methods, MethodKind::KeyboardInteractive) =>
        {
            match tokio::task::spawn_blocking(read).await? {
                Ok(p) => p,
                Err(e) => {
                    screen.output(format!("[{e}]\r\n").as_bytes());
                    None
                }
            }
        }
        _ => None,
    };
    if saved.is_none() && unlock(handle, hop, o, &mut locked, &mut methods, screen).await? {
        return Ok(());
    }
    // Le mot de passe enregistré ne sert qu'une fois : périmé, il ne doit pas verrouiller le compte.
    for attempt in 0..4 {
        let detail = if attempt == 0 {
            format!("Mot de passe de {place}")
        } else {
            format!("Mot de passe refusé. Mot de passe de {place}")
        };
        if can(&methods, MethodKind::Password) {
            let p = match saved.take() {
                Some(p) => p,
                None => ask_secret(screen, "Mot de passe", detail).await?,
            };
            if accepted(
                &handle.authenticate_password(&hop.user, p).await?,
                &mut methods,
            ) {
                return Ok(());
            }
        } else if can(&methods, MethodKind::KeyboardInteractive) {
            if interactive(handle, hop, &place, saved.take(), &mut methods, screen).await? {
                return Ok(());
            }
        } else {
            break;
        }
    }
    Err(format!("{} refuse l'authentification de {}.", hop.host, hop.user).into())
}

/// Signataire qui renonce toujours : russh ne l'appelle que si le serveur accepte la clé.
struct Probe;
/// La clé est acceptée ; reste à la déverrouiller.
struct Wanted;

impl From<russh::SendError> for Wanted {
    fn from(_: russh::SendError) -> Self {
        // Connexion perdue : l'essai suivant le dira.
        Self
    }
}

impl russh::Signer for Probe {
    type Error = Wanted;
    async fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        _: Option<keys::HashAlg>,
        _: Vec<u8>,
    ) -> Result<Vec<u8>, Wanted> {
        Err(Wanted)
    }
}

/// Clés protégées : la phrase secrète est demandée, au plus trois fois par clé. Annuler passe à la suite.
async fn unlock(
    handle: &mut Handle<Client>,
    hop: &Hop,
    o: &Options,
    locked: &mut VecDeque<PathBuf>,
    methods: &mut Vec<MethodKind>,
    screen: &dyn Screen,
) -> Result<bool, Error> {
    while let Some(file) = locked.pop_front() {
        // Comme OpenSSH, ne rien demander pour une clé que le serveur ne connaît pas.
        let public = PathBuf::from(format!("{}.pub", file.display()));
        if o.session.certificate_path.is_empty()
            && let Ok(public) = keys::load_public_key(public)
        {
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            if let Ok(refused) = handle
                .authenticate_publickey_with(&hop.user, public, hash, &mut Probe)
                .await
            {
                accepted(&refused, methods);
                continue;
            }
        }
        for attempt in 0..3 {
            let again = if attempt > 0 {
                "Phrase secrète refusée. "
            } else {
                ""
            };
            let detail = format!("{again}Clé {}", file.display());
            let Ok(phrase) = ask_secret(screen, "Phrase secrète", detail).await else {
                break;
            };
            if let Ok(key) = keys::load_secret_key(&file, Some(&phrase)) {
                let r = with_key(handle, hop, key, &o.session.certificate_path).await?;
                if accepted(&r, methods) {
                    return Ok(true);
                }
                break;
            }
        }
    }
    Ok(false)
}

/// Questions posées par le serveur : mot de passe, code à usage unique…
async fn interactive(
    handle: &mut Handle<Client>,
    hop: &Hop,
    place: &str,
    mut saved: Option<String>,
    methods: &mut Vec<MethodKind>,
    screen: &dyn Screen,
) -> Result<bool, Error> {
    let mut step = handle
        .authenticate_keyboard_interactive_start(&hop.user, None)
        .await?;
    loop {
        step = match step {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods, ..
            } => {
                *methods = remaining_methods.to_vec();
                return Ok(false);
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let answers = if prompts.is_empty() {
                    Vec::new()
                } else if let ([p], Some(password)) = (&prompts[..], &saved)
                    && !p.echo
                {
                    let password = password.clone();
                    saved = None;
                    vec![password]
                } else {
                    let detail = [place, &name, &instructions]
                        .into_iter()
                        .filter(|t| !t.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let fields = prompts
                        .into_iter()
                        .map(|p| Field {
                            label: p.prompt.trim().into(),
                            secret: !p.echo,
                        })
                        .collect();
                    ask(screen, "Authentification", detail, "Se connecter", fields)
                        .await
                        .ok_or("Connexion annulée.")?
                };
                handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?
            }
        };
    }
}

/// Terminal interactif, jusqu'à la fin du programme distant ou la fermeture de `input`.
pub async fn shell(
    c: &Connection,
    s: &Session,
    x11: Option<&Arc<Screen11>>,
    screen: &dyn Screen,
    mut input: Inputs,
) -> Result<End, Error> {
    let channel = c.handle.channel_open_session().await?;
    if let Some(x11) = x11.filter(|_| s.x11) {
        match x11.get().await {
            Ok(display) => {
                let (fake, _) = c.x11.get_or_init(|| (rand::random(), display));
                let cookie = crate::x11::hex(fake);
                channel
                    .request_x11(false, false, crate::x11::PROTOCOL, cookie, 0)
                    .await?;
            }
            Err(e) => screen.output(format!("[X11 : {e}]\r\n").as_bytes()),
        }
    }
    if s.agent_forwarding && s.agent {
        channel.agent_forward(false).await?;
    }
    channel.set_env(false, "LANG", crate::lang()).await?;
    // La fenêtre a pu changer de taille pendant la connexion.
    let (mut size, mut typed) = ((80, 24), Vec::new());
    while let Ok(message) = input.try_recv() {
        match message {
            Input::Size(cols, rows) => size = (cols, rows),
            Input::Bytes(data) => typed.extend(data),
        }
    }
    // IUTF8 : sans lui, effacer un accent dans un programme simple n'en retire que la moitié.
    channel
        .request_pty(
            false,
            "xterm-256color",
            size.0.into(),
            size.1.into(),
            0,
            0,
            &[(Pty::IUTF8, 1)],
        )
        .await?;
    if s.command.is_empty() {
        channel.request_shell(false).await?;
    } else if s.keep_open {
        let command = format!("{}; exec \"$SHELL\" -l", s.command);
        channel.exec(false, command).await?;
    } else {
        channel.exec(false, s.command.as_str()).await?;
    }
    let (mut read, write) = channel.split();
    // Écriture à part : un gros collage attend le serveur sans bloquer la lecture de ses réponses.
    let writer = async move {
        if !typed.is_empty() {
            write.data(&typed[..]).await?;
        }
        while let Some(message) = input.recv().await {
            match message {
                Input::Bytes(data) => write.data(&data[..]).await?,
                Input::Size(cols, rows) => {
                    write.window_change(cols.into(), rows.into(), 0, 0).await?
                }
            }
        }
        Ok::<(), Error>(())
    };
    let reader = async {
        let mut finished = None;
        while let Some(message) = read.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    screen.output(&data)
                }
                ChannelMsg::ExitStatus { .. } => finished = Some(End::Exited),
                ChannelMsg::ExitSignal { signal_name, .. } => {
                    finished = Some(End::Lost(format!(
                        "Programme distant arrêté par le signal {signal_name:?}."
                    )))
                }
                _ => {}
            }
        }
        finished
    };
    tokio::pin!(reader);
    let finished = tokio::select! {
        end = &mut reader => end,
        r = writer => match r {
            // Onglet fermé.
            Ok(()) => return Ok(End::Exited),
            // Canal clos pendant une frappe : la lecture dira pourquoi.
            Err(_) => reader.await,
        },
    };
    // Une commande unique : sa sortie doit rester lisible.
    let once = !s.command.is_empty() && !s.keep_open;
    Ok(match finished {
        Some(End::Exited) if once => End::Lost("Commande terminée.".into()),
        Some(end) => end,
        None => End::Lost("Connexion perdue.".into()),
    })
}

/// Session sans terminal : dure jusqu'à la fermeture de l'onglet ou la perte de la connexion.
async fn hold(c: &Connection, mut input: Inputs) -> End {
    loop {
        tokio::select! {
            message = input.recv() => if message.is_none() {
                return End::Exited;
            },
            () = tokio::time::sleep(Duration::from_secs(1)) => if c.handle.is_closed() {
                return End::Lost("Connexion perdue.".into());
            },
        }
    }
}

/// Toute la vie d'une session SSH ou SFTP ; `screen.ended` est appelé une seule fois. La connexion elle-même
/// ne se ferme qu'avec le dernier service qui s'en sert : un transfert en cours survit à `exit`.
pub async fn run(mut o: Options, screen: Arc<dyn Screen>, input: Inputs) {
    let end = async {
        let c = Arc::new(connect(&mut o, &screen).await?);
        let tunnels = Arc::new(Tunnels::new(c.clone()));
        for t in o.session.tunnels.clone() {
            let name = t.listen_port;
            if let Err(e) = tunnels.start(t).await {
                screen.output(format!("[Tunnel {name} : {e}]\r\n").as_bytes());
            }
        }
        let has_files = o.session.browser || o.session.kind == Kind::Sftp;
        screen.connected(Services {
            files: has_files.then(|| Arc::new(Sftp::new(c.clone())) as _),
            ssh: has_files.then(|| c.clone()),
            tunnels: Some(tunnels),
            desktop: None,
        });
        if o.session.kind == Kind::Sftp {
            Ok(hold(&c, input).await)
        } else {
            shell(&c, &o.session, o.x11.as_ref(), &*screen, input).await
        }
    }
    .await;
    screen.ended(end.unwrap_or_else(|e: Error| End::Lost(e.to_string())));
}

/// Socket de l'agent SSH de l'utilisateur ; sous Windows, celui du service OpenSSH.
pub fn agent_socket() -> Option<PathBuf> {
    let own = std::env::var_os("SSH_AUTH_SOCK").map(Into::into);
    own.or_else(|| cfg!(windows).then(|| r"\\.\pipe\openssh-ssh-agent".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let a = |t| address(t).unwrap();
        assert_eq!(a("u@h:2222"), (Some("u"), "h", Some(2222)));
        assert_eq!(a("ssh://h"), (None, "h", None));
        assert_eq!(a("u@[::1]:22"), (Some("u"), "::1", Some(22)));
        assert_eq!(a("fe80::1"), (None, "fe80::1", None));
        assert!(address("h:abc").is_err());
        assert!(address("u@").is_err());
    }

    fn options(folder: &Path, session: Session) -> Options {
        Options {
            session,
            password: None,
            ssh: folder.into(),
            known_hosts: folder.join("connus"),
            agent: None,
            local_user: "moi".into(),
            x11: None,
        }
    }

    #[test]
    fn session_settings_win_over_ssh_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config"),
            "Host web\n HostName 10.0.0.5\n User deploy\n Port 2200\n ProxyJump saut\nHost saut\n HostName 10.0.0.1\nHost direct\n ProxyCommand nc %h %p\n",
        )
        .unwrap();
        let s = |host: &str| Session {
            host: host.into(),
            ..Default::default()
        };
        let r = route(&options(tmp.path(), s("web"))).unwrap();
        let short: Vec<_> = r
            .iter()
            .map(|h| (h.user.as_str(), h.host.as_str(), h.port))
            .collect();
        assert_eq!(
            short,
            [("moi", "10.0.0.1", 22), ("deploy", "10.0.0.5", 2200)]
        );
        let r = route(&options(
            tmp.path(),
            Session {
                user: "root".into(),
                port: Some(22),
                jump_hosts: "a@b:23".into(),
                ..s("web")
            },
        ))
        .unwrap();
        assert_eq!((r[0].host.as_str(), r[0].port), ("b", 23));
        assert_eq!((r[1].user.as_str(), r[1].port), ("root", 22));
        assert!(route(&options(tmp.path(), s("direct"))).is_err());
    }

    #[test]
    fn host_keys_are_compared_with_care() {
        let tmp = tempfile::tempdir().unwrap();
        let (own, user) = (tmp.path().join("a"), tmp.path().join("b"));
        let new = |kind| PrivateKey::random(&mut rand::rng(), kind).unwrap();
        let ecdsa = keys::Algorithm::Ecdsa {
            curve: keys::EcdsaCurve::NistP256,
        };
        let (key, other) = (new(keys::Algorithm::Ed25519), new(ecdsa));
        let seen = |k: &PrivateKey| check("h", 22, [&own, &user], k.public_key());
        let asked = |k| seen(k).unwrap().unwrap();
        assert!(asked(&key).starts_with("Première connexion"));
        learn_known_hosts_path("h", 22, key.public_key(), &own).unwrap();
        assert_eq!(seen(&key).unwrap(), None);
        // Un imposteur présente une clé d'un type que le vrai serveur n'a jamais montré.
        assert!(asked(&other).starts_with("Attention : h est déjà connu"));
        let changed = seen(&new(keys::Algorithm::Ed25519)).unwrap_err();
        assert!(changed.to_string().contains("a changé"));
        let line = key.public_key().to_openssh().unwrap();
        std::fs::write(&user, format!("@revoked * {line}\n")).unwrap();
        assert!(seen(&key).unwrap_err().to_string().contains("révoquée"));
    }

    #[test]
    fn unknown_algorithm_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let mut o = options(tmp.path(), Session::default());
        let hop = Hop {
            host: "h".into(),
            port: 22,
            user: "u".into(),
            keys: vec![],
        };
        o.session.ciphers = "aes256-gcm@openssh.com".into();
        assert_eq!(config(&o, &hop).unwrap().preferred.cipher.len(), 1);
        o.session.ciphers = "inventé".into();
        assert!(config(&o, &hop).is_err());
    }
}
