//! Moteur d'image RDP : le canal graphique ([MS-RDPEGFX]) décodé sur son propre fil, puis posé droit dans l'image partagée.
//! Le fil du réseau ne fait que ranger les messages : ni le clavier ni la souris n'attendent la fin d'un décodage.
use crate::{
    Screen,
    bureau::{Meter, Picture},
};
use ironrdp_client::rdp::{RdpInputEvent, RdpInputSender};
use ironrdp_core::{encode_vec, impl_as_any};
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::{DvcClientProcessor, DvcMessage, DvcProcessor, encode_dvc_messages};
use ironrdp_egfx::{
    CHANNEL_NAME,
    client::{BitmapUpdate, GraphicsPipelineClient, GraphicsPipelineHandler},
    decode::H264Decoder,
    pdu::{Codec1Type, FrameAcknowledgePdu, GfxPdu, QueueDepth, WireToSurface2Pdu},
};
use ironrdp_graphics::progressive::{TileExecutor, TileJob};
use ironrdp_pdu::PduResult;
use ironrdp_svc::ChannelFlags;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

/// Ce que se partagent la connexion, le décodeur et l'interface.
pub(crate) struct Shared {
    pub picture: Mutex<Picture>,
    pub meter: Mutex<Meter>,
    /// Octets reçus, comptés par le relais.
    pub received: Arc<AtomicU64>,
    pub sender: OnceLock<RdpInputSender>,
    pub screen: Arc<dyn Screen>,
    /// Le canal graphique a pris la main : les anciennes mises à jour n'ont plus de sens.
    pub live: AtomicBool,
    pub failure: Mutex<Option<String>>,
    /// Première frappe ou premier clic dont l'effet n'est pas encore visible.
    pub touched: Mutex<Option<Instant>>,
    pub sizing: Mutex<Sizing>,
    pub xrdp: bool,
    pub h264: bool,
    /// Où retenir que ce serveur ne fait pas de H.264, et son adresse.
    pub plain: (PathBuf, String),
}

/// Serveurs vus sans H.264. Liste oubliée au bout d'un mois sans ajout : ils ont pu être mis à jour.
fn plain_places(file: &Path) -> String {
    let month = Duration::from_secs(30 * 86_400);
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .filter(|age| *age < month)
        .and_then(|_| std::fs::read_to_string(file).ok())
        .unwrap_or_default()
}

pub(crate) fn is_plain((file, place): &(PathBuf, String)) -> bool {
    plain_places(file).lines().any(|l| l == place)
}

fn note_plain((file, place): &(PathBuf, String)) -> std::io::Result<()> {
    let all = format!("{}{place}\n", plain_places(file));
    coeur::stockage::write_private(file, all.as_bytes())
}

/// Une demande de taille à la fois : la suivante attend que le serveur ait suivi.
#[derive(Default)]
pub(crate) struct Sizing {
    channel: Option<(u32, DisplayControlClient)>,
    sent: Option<Instant>,
    next: Option<(u16, u16, u32)>,
    /// Le serveur a eu le temps d'ouvrir ses canaux : ce qui manque ne viendra plus.
    pub late: bool,
}

impl Shared {
    fn send(&self, id: u32, messages: Vec<DvcMessage>) {
        let Ok(messages) = encode_dvc_messages(id, messages, ChannelFlags::empty()) else {
            return;
        };
        self.push(RdpInputEvent::SendDvcMessages {
            channel_id: id,
            messages,
        });
    }
    /// Un accusé perdu figerait le serveur : on attend une place s'il le faut.
    pub fn push(&self, mut event: RdpInputEvent) {
        use tokio::sync::mpsc::error::TrySendError;
        let Some(sender) = self.sender.get() else {
            return;
        };
        while let Err(TrySendError::Full(back)) = sender.try_send(event) {
            event = back;
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Demande une taille, ou la garde pour l'ouverture du canal. Rend celle qu'il faut demander autrement.
    pub fn resize(&self, size: (u16, u16, u32)) -> Option<(u16, u16, u32)> {
        self.sizing.lock().unwrap().next = Some(size);
        self.advance()
    }

    /// À appeler dès que quelque chose a changé : canal ouvert, nouvelle taille en place, délai passé.
    pub fn advance(&self) -> Option<(u16, u16, u32)> {
        let mut s = self.sizing.lock().unwrap();
        // Sans réponse après cinq secondes, le serveur a refusé : la nouvelle demande part quand même.
        if s.sent.is_some_and(|t| t.elapsed() < Duration::from_secs(5))
            || !(s.late || self.live.load(Relaxed) && s.channel.is_some())
        {
            return None;
        }
        let size = s.next.take()?;
        let Some((id, client)) = &s.channel else {
            return Some(size);
        };
        let (w, h) = (size.0.into(), size.1.into());
        if let Ok(messages) = client.encode_single_primary_monitor(*id, w, h, Some(size.2), None)
            && let Some(sender) = self.sender.get()
        {
            let _ = sender.try_send(RdpInputEvent::SendDvcMessages {
                channel_id: *id,
                messages,
            });
            s.sent = Some(Instant::now());
        }
        None
    }

    pub fn resized(&self) {
        self.sizing.lock().unwrap().sent = None;
        self.advance();
    }

    /// Les canaux sont ceux d'une connexion : une nouvelle les rouvre.
    pub fn closed(&self) {
        self.live.store(false, Relaxed);
        let mut s = self.sizing.lock().unwrap();
        (s.channel, s.sent, s.late) = (None, None, false);
    }
}

/// Canal de changement de taille : garde de quoi écrire au serveur dès qu'il est prêt.
pub(crate) struct Resizer(pub Arc<Shared>);
impl_as_any!(Resizer);
impl DvcClientProcessor for Resizer {}
impl DvcProcessor for Resizer {
    fn channel_name(&self) -> &str {
        ironrdp_displaycontrol::CHANNEL_NAME
    }
    fn start(&mut self, _: u32) -> PduResult<Vec<DvcMessage>> {
        Ok(Vec::new())
    }
    fn process(&mut self, id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        let mut client = DisplayControlClient::new(|_| Ok(Vec::new()));
        let answer = client.process(id, payload)?;
        self.0.sizing.lock().unwrap().channel = Some((id, client));
        self.0.advance();
        Ok(answer)
    }
    fn close(&mut self, _: u32) {
        self.0.sizing.lock().unwrap().channel = None;
    }
}

/// Canal graphique. Fermer l'émetteur arrête le fil de décodage.
pub(crate) struct Graphics(pub Arc<Shared>, Option<Sender<(Instant, Vec<u8>)>>);

impl Graphics {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self(shared, None)
    }
}
impl_as_any!(Graphics);
impl DvcClientProcessor for Graphics {}
impl DvcProcessor for Graphics {
    fn channel_name(&self) -> &str {
        CHANNEL_NAME
    }
    fn start(&mut self, id: u32) -> PduResult<Vec<DvcMessage>> {
        let shared = self.0.clone();
        let decoder = shared.h264.then(crate::h264::decoder).flatten();
        let mut pipeline = GraphicsPipelineClient::new(Box::new(Watch(shared.clone())), decoder)
            .with_h264_decoder_factory(Box::new(crate::h264::decoder))
            .with_progressive_tile_executor(Box::new(Cores));
        let hello = pipeline.start(id)?;
        let (work, todo) = channel();
        self.1 = Some(work);
        let thread = std::thread::Builder::new().name("rdp-image".into());
        thread
            .spawn(move || paint(pipeline, id, &todo, &shared))
            .map_err(|e| ironrdp_pdu::pdu_other_err!("fil de décodage", source: e))?;
        Ok(hello)
    }
    fn process(&mut self, _: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        if let Some(work) = &self.1 {
            let _ = work.send((Instant::now(), payload.to_vec()));
        }
        Ok(Vec::new())
    }
    fn close(&mut self, _: u32) {
        self.1 = None;
    }
}

const PROGRESSIVE: &str = "RemoteFX progressif";

/// Relève le codec employé ; le reste est fait par le compositeur d'IronRDP.
struct Watch(Arc<Shared>);
impl Watch {
    fn codec(&self, name: &'static str) {
        self.0.meter.lock().unwrap().codec = name;
    }
}
impl GraphicsPipelineHandler for Watch {
    fn on_bitmap_updated(&mut self, u: &BitmapUpdate) {
        match u.codec_id {
            Codec1Type::Avc420 => self.codec("H.264 (AVC420)"),
            Codec1Type::Avc444 | Codec1Type::Avc444v2 => self.codec("H.264 (AVC444)"),
            Codec1Type::ClearCodec => self.codec("ClearCodec"),
            Codec1Type::Planar => self.codec("Planar"),
            Codec1Type::RemoteFx => self.codec("RemoteFX"),
            // Les tuiles progressives arrivent sous ce nom ; `on_wire_to_surface2` les annonce.
            Codec1Type::Uncompressed | Codec1Type::Alpha => {}
        }
    }
    fn on_wire_to_surface2(&mut self, _: &WireToSurface2Pdu) {
        let first = self.0.meter.lock().unwrap().codec != PROGRESSIVE;
        self.codec(PROGRESSIVE);
        if first && self.0.xrdp && self.0.h264 {
            // Au pire, la prochaine connexion reposera la question.
            let _ = note_plain(&self.0.plain);
        }
    }
}

/// Répartit les tuiles sur les cœurs ; les petites mises à jour restent sur place, un fil coûterait plus qu'il ne rapporte.
struct Cores;
impl TileExecutor for Cores {
    fn run(&self, jobs: &mut [TileJob<'_>]) {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
        let share = jobs.len().div_ceil(cores).max(12);
        std::thread::scope(|s| {
            let mut parts = jobs.chunks_mut(share);
            let mine = parts.next();
            for part in parts {
                s.spawn(move || part.iter_mut().for_each(TileJob::run));
            }
            mine.into_iter().flatten().for_each(TileJob::run);
        });
    }
}

fn paint(
    mut pipeline: GraphicsPipelineClient,
    id: u32,
    todo: &Receiver<(Instant, Vec<u8>)>,
    shared: &Shared,
) {
    let mut pace = Pace::new(shared.xrdp);
    let acknowledge = |ack: Ack| {
        let ack = GfxPdu::FrameAcknowledge(FrameAcknowledgePdu {
            queue_depth: ack.depth,
            frame_id: ack.frame,
            total_frames_decoded: ack.total,
        });
        shared.send(id, vec![Box::new(ack)]);
    };
    let mut spent = Duration::ZERO;
    loop {
        let next = match pace.due() {
            Some(at) => todo.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => todo.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let (arrived, payload) = match next {
            Ok(next) => next,
            Err(RecvTimeoutError::Timeout) => {
                pace.release().into_iter().for_each(acknowledge);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let started = Instant::now();
        pace.message(arrived);
        let replies = match pipeline.process(id, &payload) {
            Ok(replies) => replies,
            Err(e) => {
                *shared.failure.lock().unwrap() = Some(format!("Image illisible : {e}"));
                if let Some(sender) = shared.sender.get() {
                    sender.request_close();
                }
                return;
            }
        };
        if let Some((w, h)) = pipeline.take_output_reset() {
            shared.live.store(true, Relaxed);
            shared.picture.lock().unwrap().resize(w.into(), h.into());
            pace = Pace::new(shared.xrdp);
            shared.resized();
        }
        let updates = pipeline.drain_output();
        drop(pipeline.drain_window_updates());
        let changed = !updates.is_empty();
        if changed {
            let mut p = shared.picture.lock().unwrap();
            for u in &updates {
                let r = &u.region;
                let width = usize::from(r.right - r.left);
                p.blit_rgba(r.left.into(), r.top.into(), width, &u.data);
            }
        }
        spent += started.elapsed();
        for reply in replies {
            match frame(&reply) {
                Some((frame, total)) => {
                    measure(shared, spent);
                    spent = Duration::ZERO;
                    pace.frame(arrived, frame, total)
                        .into_iter()
                        .for_each(acknowledge);
                }
                None => shared.send(id, vec![reply]),
            }
        }
        if changed {
            shared.screen.refresh();
        }
    }
}

/// Numéro de l'image et nombre d'images décodées, si ce message est un accusé (2.2.2.13).
fn frame(message: &DvcMessage) -> Option<(u32, u32)> {
    let bytes = encode_vec(message.as_ref()).ok()?;
    let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    (bytes.starts_with(&[0x0d, 0])).then_some((word(12)?, word(16)?))
}

fn measure(shared: &Shared, spent: Duration) {
    let touched = shared.touched.lock().unwrap().take();
    let mut m = shared.meter.lock().unwrap();
    m.frames += 1;
    m.decode = (m.decode * 7 + spent) / 8;
    if let Some(t) = touched.map(|t| t.elapsed()) {
        m.reaction = Some(m.reaction.map_or(t, |old| (old * 3 + t) / 4));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ack {
    depth: QueueDepth,
    frame: u32,
    total: u32,
}

/// Régulateur des accusés de réception.
///
/// xrdp n'a jamais plus de deux images non confirmées : sur une liaison lointaine, il passe son temps à attendre.
/// Images courtes et liaison au repos entre elles : les accusés sont suspendus (`SUSPEND_FRAME_ACKNOWLEDGEMENT`,
/// 2.2.2.13), et le serveur va à sa cadence. Dès que les images se suivent sans pause, une file se forme : les
/// accusés reviennent, puis sont retardés juste assez pour que l'image suivante parte au moment où la liaison se libère.
struct Pace {
    regulates: bool,
    free: bool,
    start: Option<Instant>,
    end: Option<Instant>,
    gap: Duration,
    /// Images de suite qui confirment un changement de régime.
    streak: u32,
    delay: Duration,
    held: Option<(Instant, Ack)>,
}

/// xorgxrdp laisse au moins 40 ms entre deux images.
const PERIOD: Duration = Duration::from_millis(40);

impl Pace {
    fn new(regulates: bool) -> Self {
        Self {
            regulates,
            free: false,
            start: None,
            end: None,
            gap: Duration::MAX,
            streak: 0,
            delay: Duration::ZERO,
            held: None,
        }
    }
    fn due(&self) -> Option<Instant> {
        self.held.map(|h| h.0)
    }
    fn release(&mut self) -> Option<Ack> {
        self.held.take().map(|h| h.1)
    }
    fn message(&mut self, arrived: Instant) {
        if self.start.is_none() {
            self.start = Some(arrived);
            self.gap = self
                .end
                .map_or(Duration::MAX, |end| arrived.saturating_duration_since(end));
        }
    }
    /// Une image vient d'être peinte : les accusés à envoyer tout de suite.
    fn frame(&mut self, arrived: Instant, frame: u32, total: u32) -> Vec<Ack> {
        let ack = |depth| Ack {
            depth,
            frame,
            total,
        };
        let normal = ack(QueueDepth::Unavailable);
        let start = self.start.take().unwrap_or(arrived);
        self.end = Some(arrived);
        if !self.regulates {
            return vec![normal];
        }
        let length = arrived.saturating_duration_since(start);
        let mut now: Vec<_> = self.release().into_iter().collect();
        // Décoder prend du retard : même remède qu'une liaison pleine.
        let idle =
            self.gap > Duration::from_millis(3) && arrived.elapsed() < Duration::from_millis(60);
        if self.free {
            self.streak = if idle { 0 } else { self.streak + 1 };
            if self.streak >= 3 || length > PERIOD {
                (self.free, self.streak, self.delay) = (false, 0, Duration::ZERO);
                now.push(normal);
            }
            return now;
        }
        self.streak = if idle && length < PERIOD * 7 / 10 {
            self.streak + 1
        } else {
            0
        };
        if self.streak >= 3 {
            (self.free, self.streak) = (true, 0);
            now.push(ack(QueueDepth::Suspend));
            return now;
        }
        if !idle {
            self.delay += length / 8;
        } else if self.gap > Duration::from_millis(12) {
            self.delay = self.delay * 3 / 4;
        }
        self.delay = self.delay.min(length * 3 / 4);
        if self.delay < Duration::from_millis(2) {
            now.push(normal);
        } else {
            self.held = Some((Instant::now() + self.delay, normal));
        }
        now
    }
}

pub(crate) type Decoder = Box<dyn H264Decoder>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Déroule des images de `length` ms séparées de `gap` ms, et rend les accusés émis.
    fn run(p: &mut Pace, at: &mut Instant, n: u32, length: u64, gap: u64) -> Vec<QueueDepth> {
        let mut out = Vec::new();
        for i in 0..n {
            *at += Duration::from_millis(gap);
            p.message(*at);
            *at += Duration::from_millis(length);
            out.extend(p.frame(*at, i, i).iter().map(|a| a.depth));
        }
        out
    }

    #[test]
    fn short_frames_free_the_server_and_a_queue_takes_it_back() {
        // Dans le futur : `arrived.elapsed()` vaut alors zéro, le décodage ne paraît jamais en retard.
        let mut at = Instant::now() + Duration::from_secs(3600);
        let mut p = Pace::new(true);
        let sent = run(&mut p, &mut at, 5, 10, 30);
        assert_eq!(sent.last(), Some(&QueueDepth::Suspend));
        assert!(p.free);
        // Images collées : une file se forme, les accusés reviennent.
        run(&mut p, &mut at, 3, 20, 0);
        assert!(!p.free);
    }

    #[test]
    fn servers_without_h264_are_remembered() {
        let file = std::env::temp_dir().join(format!("passerelle-h264-{}", std::process::id()));
        let place = |n: &str| (file.clone(), n.to_string());
        assert!(!is_plain(&place("a:3389")));
        note_plain(&place("a:3389")).unwrap();
        note_plain(&place("b:3389")).unwrap();
        assert!(is_plain(&place("a:3389")) && is_plain(&place("b:3389")));
        assert!(!is_plain(&place("a:33")));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn long_frames_are_acknowledged_later_and_never_forgotten() {
        let mut at = Instant::now() + Duration::from_secs(3600);
        let mut p = Pace::new(true);
        run(&mut p, &mut at, 20, 200, 0);
        assert!(!p.free && p.due().is_some());
        assert!(p.delay <= Duration::from_millis(150), "{:?}", p.delay);
        assert!(p.delay > Duration::from_millis(100), "{:?}", p.delay);
        assert!(p.release().is_some() && p.due().is_none());
        // Windows règle lui-même son débit : accusé simple, tout de suite.
        let mut p = Pace::new(false);
        assert_eq!(
            run(&mut p, &mut at, 2, 200, 0),
            [QueueDepth::Unavailable; 2]
        );
    }
}
