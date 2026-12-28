//! File de transferts d'un onglet : un fichier ou dossier à la fois, avec pause et reprise là où il en était.
use crate::{
    Error,
    fichiers::{File, Files, Type, join, local_name, seconds},
};
use futures_util::{FutureExt, StreamExt, TryStreamExt, future::BoxFuture};
use std::{
    collections::BTreeSet,
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::{fs, io::AsyncSeekExt, runtime::Handle, sync::oneshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    Paused,
    Done,
    Cancelled,
    Failed(String),
}

type Version = (u64, Option<i64>);

/// Un fichier à transférer.
#[derive(Clone)]
struct Piece {
    remote: String,
    local: PathBuf,
    size: u64,
    version: Version,
    #[cfg_attr(windows, expect(dead_code, reason = "droits Unix"))]
    mode: Option<u32>,
}

#[derive(Default)]
struct Job {
    pieces: Option<Vec<Piece>>,
    next: usize,
    /// Le fichier suivant est commencé : son début est déjà arrivé.
    partial: bool,
    /// Il n'existait pas avant nous.
    created: bool,
}

struct Shared {
    state: State,
    /// Absent tant que le contenu n'est pas compté.
    total: Option<u64>,
    /// Octets par seconde.
    speed: f64,
    /// Reste à signaler après une annulation.
    note: String,
    fs: Arc<dyn Files>,
    /// Ce que devient l'état une fois le travail arrêté, et de quoi l'arrêter.
    wanted: State,
    stop: Option<oneshot::Sender<()>>,
    /// Fichiers provisoires sur cet ordinateur.
    parts: BTreeSet<PathBuf>,
}

pub struct Transfer {
    pub name: String,
    pub upload: bool,
    /// Dossier d'arrivée.
    pub destination: String,
    local: PathBuf,
    remote: String,
    file: Option<File>,
    done: AtomicU64,
    shared: Mutex<Shared>,
    job: tokio::sync::Mutex<Job>,
}

/// Ce que l'interface affiche.
pub struct View {
    pub state: State,
    pub total: Option<u64>,
    pub done: u64,
    pub speed: f64,
    pub note: String,
}

const SMALL: u64 = 4 << 20;
const LOT: usize = 40;

fn part(p: &Piece) -> PathBuf {
    let mut name = p.local.clone().into_os_string();
    name.push(".passerelle-part");
    name.into()
}
async fn local_version(path: &Path) -> Result<Version, Error> {
    let about = fs::metadata(path)
        .await
        .map_err(|e| format!("{} : {e}", path.display()))?;
    Ok((about.len(), about.modified().ok().and_then(seconds)))
}

impl Transfer {
    fn new(
        name: String,
        upload: bool,
        destination: String,
        (local, remote): (PathBuf, String),
        file: Option<File>,
        fs: &Arc<dyn Files>,
    ) -> Self {
        Self {
            name,
            upload,
            destination,
            local,
            remote,
            file,
            done: AtomicU64::new(0),
            shared: Mutex::new(Shared {
                state: State::Waiting,
                total: None,
                speed: 0.0,
                note: String::new(),
                fs: fs.clone(),
                wanted: State::Paused,
                stop: None,
                parts: BTreeSet::new(),
            }),
            job: tokio::sync::Mutex::default(),
        }
    }
    /// Rien si le chemin n'a pas de nom, comme « / ».
    pub fn upload(local: PathBuf, dir: &str, fs: &Arc<dyn Files>) -> Option<Self> {
        let name = local.file_name()?.to_str()?.to_string();
        let remote = join(dir, &name);
        Some(Self::new(name, true, dir.into(), (local, remote), None, fs))
    }
    pub fn download(f: File, from: &str, to: &Path, fs: &Arc<dyn Files>) -> Self {
        let paths = (to.join(local_name(&f.name)), join(from, &f.name));
        let to = crate::fichiers::panel_path(to);
        Self::new(f.name.clone(), false, to, paths, Some(f), fs)
    }

    pub fn view(&self) -> View {
        let s = self.shared.lock().unwrap();
        View {
            state: s.state.clone(),
            total: s.total,
            done: self.done.load(Relaxed),
            speed: s.speed,
            note: s.note.clone(),
        }
    }
    pub fn is_finished(&self) -> bool {
        matches!(
            self.shared.lock().unwrap().state,
            State::Done | State::Cancelled
        )
    }
    fn end(&self, wanted: State) {
        let mut s = self.shared.lock().unwrap();
        match s.state {
            State::Done | State::Cancelled => {}
            State::Running => {
                s.wanted = wanted;
                if let Some(stop) = s.stop.take() {
                    let _ = stop.send(());
                }
            }
            State::Waiting | State::Paused | State::Failed(_) => s.state = wanted,
        }
    }
    pub fn pause(&self) {
        if matches!(self.view().state, State::Waiting | State::Running) {
            self.end(State::Paused);
        }
    }
    fn retry(&self) {
        let mut s = self.shared.lock().unwrap();
        if matches!(s.state, State::Paused | State::Failed(_)) {
            s.state = State::Waiting;
        }
    }

    async fn run(&self) {
        let (stop, mut stopped) = oneshot::channel();
        let fs = {
            let mut s = self.shared.lock().unwrap();
            if s.state != State::Waiting {
                return;
            }
            s.state = State::Running;
            s.note.clear();
            s.stop = Some(stop);
            s.fs.clone()
        };
        // Tout abandonner d'un coup arrête aussi les blocs en route.
        let result = tokio::select! {
            r = self.work(&*fs) => Some(r),
            _ = &mut stopped => None,
            () = self.measure() => None,
        };
        let cancelled = {
            let mut s = self.shared.lock().unwrap();
            s.stop = None;
            s.state = match result {
                Some(Ok(())) => State::Done,
                Some(Err(e)) => State::Failed(e.to_string()),
                None => s.wanted.clone(),
            };
            s.speed = 0.0;
            s.state == State::Cancelled
        };
        if cancelled {
            self.clean(&*fs).await;
        }
    }

    async fn measure(&self) {
        let (mut last, mut since) = (self.done.load(Relaxed), Instant::now());
        loop {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let now = self.done.load(Relaxed);
            let v = now.saturating_sub(last) as f64 / since.elapsed().as_secs_f64();
            (last, since) = (now, Instant::now());
            let mut s = self.shared.lock().unwrap();
            s.speed = if s.speed == 0.0 {
                v
            } else {
                s.speed * 0.7 + v * 0.3
            };
        }
    }

    fn drop_parts(&self) {
        let parts = std::mem::take(&mut self.shared.lock().unwrap().parts);
        for p in parts {
            let _ = std::fs::remove_file(p);
        }
    }
    async fn clean(&self, fs: &dyn Files) {
        self.drop_parts();
        let job = self.job.lock().await;
        if let (true, true, Some(p)) = (
            self.upload,
            job.partial,
            job.pieces.as_ref().and_then(|p| p.get(job.next)),
        ) && !fs.give_up(&p.remote, job.created).await
        {
            self.shared.lock().unwrap().note =
                format!("Fichier incomplet sur le serveur : {}", p.remote);
        }
    }

    // MARK: travail

    async fn work(&self, fs: &dyn Files) -> Result<(), Error> {
        if !fs.is_open() {
            let sudo = if fs.label() == "sudo" {
                ", rouvrez le mode administrateur"
            } else {
                ""
            };
            return Err(format!(
                "La connexion est fermée. Reconnectez l'onglet{sudo} puis reprenez."
            )
            .into());
        }
        let mut job = self.job.lock().await;
        let pieces = match job.pieces.take() {
            Some(p) => p,
            None if self.upload => self.plan_upload(fs).await?,
            None => self.plan_download(fs).await?,
        };
        self.shared.lock().unwrap().total = Some(pieces.iter().map(|p| p.size).sum());
        job.pieces = Some(pieces.clone());
        let finished = |next: usize| pieces[..next].iter().map(|p| p.size).sum::<u64>();
        while let Some(p) = pieces.get(job.next) {
            self.done.store(finished(job.next), Relaxed);
            // Les petits fichiers partent par lots : un par un, un dossier bien rempli serait lent.
            let lot = if job.partial {
                0
            } else {
                let next = pieces[job.next..].iter().take(LOT);
                next.take_while(|p| p.size < SMALL).count()
            };
            if lot > 1 {
                // En boîte : le compilateur ne sait pas déduire la durée de vie d'une fermeture paresseuse.
                let small: Vec<BoxFuture<_>> = pieces[job.next..job.next + lot]
                    .iter()
                    .map(|p| self.small(fs, p).boxed())
                    .collect();
                futures_util::stream::iter(small)
                    .buffer_unordered(fs.parallel())
                    .try_collect::<()>()
                    .await?;
                job.next += lot;
            } else {
                if self.upload {
                    self.send(fs, p, &mut job).await?;
                } else {
                    self.receive(fs, p, &mut job).await?;
                }
                job.next += 1;
                job.partial = false;
            }
        }
        self.done.store(finished(pieces.len()), Relaxed);
        Ok(())
    }

    async fn small(&self, fs: &dyn Files, p: &Piece) -> Result<(), Error> {
        if self.upload {
            return fs.write(&p.local, &p.remote, 0, &self.done).await;
        }
        self.fill(fs, p, 0).await?;
        self.land(p).await
    }

    /// Ajoute au fichier provisoire ce qui lui manque après `from`.
    async fn fill(&self, fs: &dyn Files, p: &Piece, from: u64) -> Result<(), Error> {
        let part = part(p);
        self.shared.lock().unwrap().parts.insert(part.clone());
        let mut options = fs::File::options();
        options.write(true).create(true).truncate(from == 0);
        #[cfg(unix)]
        options.mode(p.mode.unwrap_or(0o644) & 0o777 | 0o600);
        let mut out = options.open(&part).await?;
        out.set_len(from).await?;
        out.seek(SeekFrom::Start(from)).await?;
        fs.read(&p.remote, from, &mut out, &self.done).await
    }
    async fn land(&self, p: &Piece) -> Result<(), Error> {
        let part = part(p);
        fs::rename(&part, &p.local)
            .await
            .map_err(|e| format!("{} : {e}", p.local.display()))?;
        self.shared.lock().unwrap().parts.remove(&part);
        Ok(())
    }

    async fn receive(&self, fs: &dyn Files, p: &Piece, job: &mut Job) -> Result<(), Error> {
        let mut have = 0;
        if job.partial {
            have = fs::metadata(part(p)).await.map_or(0, |m| m.len());
            // Reprise seulement si le fichier du serveur est resté le même.
            if have > 0 {
                let now = fs.stat(&p.remote).await?;
                if now.is_some_and(|f| f.kind == Type::File && f.version() != p.version)
                    || have > p.size
                {
                    have = 0;
                }
            }
        }
        job.partial = true;
        if have == 0 || have < p.size {
            self.done.fetch_add(have, Relaxed);
            self.fill(fs, p, have).await?;
        }
        // Un journal peut grossir pendant la lecture ; plus court, il manque quelque chose.
        let link = self.file.as_ref().is_some_and(|f| f.kind == Type::Link);
        if !link && fs::metadata(part(p)).await?.len() < p.size {
            return Err("Transfert incomplet. Reprenez pour continuer.".into());
        }
        self.land(p).await
    }

    async fn send(&self, fs: &dyn Files, p: &Piece, job: &mut Job) -> Result<(), Error> {
        let changed = || {
            let name = p.local.file_name().unwrap_or_default().to_string_lossy();
            format!(
                "« {name} » a changé pendant l'envoi. Reprenez pour envoyer la nouvelle version."
            )
        };
        // Reprise seulement si le fichier de cet ordinateur est resté le même.
        let now = local_version(&p.local).await?;
        if now != p.version {
            job.partial = false;
            if let Some(p) = job.pieces.as_mut().and_then(|all| all.get_mut(job.next)) {
                (p.size, p.version) = (now.0, now);
            }
            return Err(changed().into());
        }
        let mut from = 0;
        if job.partial {
            from = fs.sent(&p.remote).await?;
            if from > p.size {
                from = 0;
            } else if from < p.size {
                from = from.saturating_sub(fs.overlap());
            }
        } else {
            job.created = fs.stat(&p.remote).await?.is_none();
        }
        job.partial = true;
        if from == 0 || from < p.size {
            self.done.fetch_add(from, Relaxed);
            fs.write(&p.local, &p.remote, from, &self.done).await?;
        }
        if let Some(there) = fs.stat(&p.remote).await?
            && there.kind != Type::Link
            && there.size != p.size
        {
            return Err(format!(
                "Transfert incomplet : {} octets arrivés sur {}. Reprenez pour continuer.",
                there.size, p.size
            )
            .into());
        }
        if local_version(&p.local).await? != p.version {
            return Err(changed().into());
        }
        Ok(())
    }

    async fn plan_download(&self, fs: &dyn Files) -> Result<Vec<Piece>, Error> {
        let mut out = Vec::new();
        let file = self.file.clone().ok_or("rien à télécharger")?;
        let mut todo = vec![(file, self.remote.clone(), self.local.clone())];
        while let Some((f, remote, local)) = todo.pop() {
            if f.is_folder() {
                fs::create_dir_all(&local)
                    .await
                    .map_err(|e| format!("{} : {e}", local.display()))?;
                for c in fs.list(&remote).await?.1 {
                    // Un lien vers un dossier peut boucler ; un périphérique ne finit jamais.
                    if matches!(c.kind, Type::File | Type::Folder) {
                        let (r, l) = (join(&remote, &c.name), local.join(local_name(&c.name)));
                        todo.push((c, r, l));
                    }
                }
            } else {
                out.push(Piece {
                    remote,
                    local,
                    size: if f.kind == Type::Link { 0 } else { f.size },
                    version: f.version(),
                    mode: f.mode,
                });
            }
        }
        Ok(out)
    }

    async fn plan_upload(&self, fs: &dyn Files) -> Result<Vec<Piece>, Error> {
        let mut out = Vec::new();
        let mut todo = vec![(self.local.clone(), self.remote.clone())];
        while let Some((local, remote)) = todo.pop() {
            let version = local_version(&local).await?;
            if !fs::metadata(&local).await?.is_dir() {
                out.push(Piece {
                    remote,
                    local,
                    size: version.0,
                    version,
                    mode: None,
                });
                continue;
            }
            if let Err(e) = fs.make_folder(&remote).await {
                // Existe peut-être déjà : son contenu est alors complété.
                if !fs
                    .stat(&remote)
                    .await?
                    .is_some_and(|f| f.kind != Type::File)
                {
                    return Err(e);
                }
            }
            let mut entries = fs::read_dir(&local).await?;
            while let Some(e) = entries.next_entry().await? {
                let kind = e.file_type().await?;
                let Some(name) = e.file_name().to_str().map(String::from) else {
                    let shown = e.path().display().to_string();
                    return Err(format!("Nom de fichier non pris en charge : {shown}").into());
                };
                // Un lien n'est suivi que vers un fichier : vers un dossier, il peut boucler.
                let file = fs::metadata(e.path()).await.is_ok_and(|m| m.is_file());
                if kind.is_dir() || file {
                    todo.push((e.path(), join(&remote, &name)));
                }
            }
        }
        Ok(out)
    }
}

pub struct Queue {
    items: Mutex<Vec<Arc<Transfer>>>,
    working: Mutex<bool>,
    runtime: Handle,
}

// shortcut: un seul transfert à la fois par onglet ; en lancer deux si les liaisons rapides restent sous-employées.
impl Queue {
    pub fn new(runtime: Handle) -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::default(),
            working: Mutex::new(false),
            runtime,
        })
    }
    pub fn items(&self) -> Vec<Arc<Transfer>> {
        self.items.lock().unwrap().clone()
    }
    pub fn is_active(&self) -> bool {
        self.items().iter().any(|t| !t.is_finished())
    }
    /// Du travail avance tout seul.
    pub fn is_working(&self) -> bool {
        *self.working.lock().unwrap()
    }
    pub fn add(self: &Arc<Self>, new: impl IntoIterator<Item = Transfer>) {
        self.items
            .lock()
            .unwrap()
            .extend(new.into_iter().map(Arc::new));
        self.start();
    }
    fn next(&self) -> Option<Arc<Transfer>> {
        // Sous le même verrou que `start` : un ajout n'est jamais oublié entre deux.
        let mut working = self.working.lock().unwrap();
        let next = self
            .items()
            .into_iter()
            .find(|t| t.view().state == State::Waiting);
        *working = next.is_some();
        next
    }
    fn start(self: &Arc<Self>) {
        let mut working = self.working.lock().unwrap();
        if !*working {
            *working = true;
            let queue = self.clone();
            self.runtime.spawn(async move {
                while let Some(t) = queue.next() {
                    t.run().await;
                }
            });
        }
    }
    pub fn resume(self: &Arc<Self>, t: &Transfer) {
        t.retry();
        self.start();
    }
    pub fn resume_all(self: &Arc<Self>) {
        self.items().iter().for_each(|t| t.retry());
        self.start();
    }
    pub fn cancel(&self, t: &Arc<Transfer>) {
        let running = t.view().state == State::Running;
        t.end(State::Cancelled);
        if !running {
            let t = t.clone();
            self.runtime.spawn(async move {
                let fs = t.shared.lock().unwrap().fs.clone();
                t.clean(&*fs).await;
            });
        }
    }
    pub fn clear(&self) {
        self.items.lock().unwrap().retain(|t| !t.is_finished());
    }
    /// Nouvelle connexion : ce qui a échoué ou attendait passe dessus et reprendra à la demande.
    pub fn reconnect(&self, fs: &Arc<dyn Files>) {
        for t in self.items() {
            let mut s = t.shared.lock().unwrap();
            // Un transfert d'administrateur attend que ce mode soit rouvert.
            if s.fs.label() == fs.label() {
                s.fs = fs.clone();
            }
        }
    }
    /// L'onglet se ferme : rien ne doit rester à moitié sur cet ordinateur.
    pub fn abandon(&self) {
        for t in self.items().iter().filter(|t| !t.is_finished()) {
            self.cancel(t);
            t.drop_parts();
        }
    }
}
