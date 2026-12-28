//! Un onglet : sa session, son terminal et l'état de sa connexion.
use crate::{
    desktop::View,
    files::{Host, Panels},
    terminal::{Feed, Terminal},
};
use coeur::{Session, session::Kind};
use connexions::{
    End, Question, Screen, Services, console, ftp, rdp, s3, shell, ssh, vnc, x11::Screen11,
};
use eframe::egui;
use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{runtime::Handle, task::AbortHandle};

#[derive(Clone, PartialEq)]
pub enum Status {
    Connecting,
    Running,
    Ended(End),
}

struct State {
    status: Status,
    questions: VecDeque<Question>,
    /// Offerts par la connexion, pas encore repris par l'onglet.
    services: Option<Services>,
}

/// Côté connexion de l'onglet. Une nouvelle connexion a le sien : l'ancienne ne peut plus rien y écrire.
struct Link {
    feed: Feed,
    state: Mutex<State>,
    log: Mutex<Option<File>>,
    ctx: egui::Context,
}

impl Screen for Link {
    fn output(&self, data: &[u8]) {
        let mut log = self.log.lock().unwrap();
        if let Some(Err(e)) = log.as_mut().map(|f| f.write_all(data)) {
            *log = None;
            self.feed
                .receive(format!("\r\n[Journal interrompu : {e}]\r\n").as_bytes());
        }
        drop(log);
        self.feed.receive(data);
    }
    fn connected(&self, services: Services) {
        let mut state = self.state.lock().unwrap();
        state.status = Status::Running;
        state.services = Some(services);
        drop(state);
        self.ctx.request_repaint();
    }
    fn ask(&self, question: Question) {
        self.state.lock().unwrap().questions.push_back(question);
        self.ctx.request_repaint();
    }
    fn ended(&self, end: End) {
        if let End::Lost(why) = &end {
            // Un message du programme distant ne doit pas pouvoir agir sur le terminal.
            let why: String = why
                .replace('\n', "\r\n")
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\r' | '\n'))
                .collect();
            self.feed.receive(format!("\r\n{why}\r\n").as_bytes());
        }
        self.state.lock().unwrap().status = Status::Ended(end);
        *self.log.lock().unwrap() = None;
        self.ctx.request_repaint();
    }
    fn refresh(&self) {
        self.ctx.request_repaint();
    }
}

pub struct Tab {
    pub id: u64,
    pub session: Session,
    pub color: String,
    /// Nom donné à la main.
    pub renamed: Option<String>,
    pub detached: bool,
    pub terminal: Terminal,
    /// Recherche ouverte dans cet onglet.
    pub find: Option<Find>,
    /// Réponses en cours de saisie à la question affichée.
    pub answers: Vec<String>,
    pub files: Option<Panels>,
    /// Le panneau de fichiers suit le dossier du terminal.
    pub follow: bool,
    pub services: Services,
    pub view: View,
    /// Place de l'onglet, en points : taille demandée à l'ouverture d'un bureau.
    pub area: egui::Vec2,
    /// Prise de l'écran X11 intégré, si cet onglet le montre.
    pub x11: Option<PathBuf>,
    /// Lié au fil de l'interface, qui doit l'interroger même au repos.
    clipboard: Option<rdp::Clipboard>,
    link: Option<Arc<Link>>,
    task: Option<AbortHandle>,
}

#[derive(Default)]
pub struct Find {
    pub text: String,
    pub missing: bool,
    pub focus: bool,
}

impl Tab {
    pub fn new(id: u64, session: Session, ctx: &egui::Context, history: usize) -> Self {
        Self {
            id,
            color: session.color.clone(),
            follow: session.follow_folder,
            session,
            renamed: None,
            detached: false,
            terminal: Terminal::new(ctx.clone(), history.clamp(500, 200_000)),
            find: None,
            answers: Vec::new(),
            files: None,
            services: Services::default(),
            view: View::default(),
            area: egui::vec2(1024.0, 700.0),
            x11: None,
            clipboard: None,
            link: None,
            task: None,
        }
    }

    pub fn title(&self) -> &str {
        match (&self.renamed, &self.terminal.title) {
            (Some(name), _) => name,
            (None, Some(title)) if self.session.name.is_empty() => title,
            _ => self.session.title(),
        }
    }

    pub fn status(&self) -> Status {
        self.link.as_ref().map_or(Status::Ended(End::Exited), |l| {
            l.state.lock().unwrap().status.clone()
        })
    }

    /// Affiche la question en attente, s'il y en a une.
    pub fn question<T>(&self, show: impl FnOnce(&Question) -> T) -> Option<T> {
        self.link
            .as_ref()
            .and_then(|l| l.state.lock().unwrap().questions.front().map(show))
    }

    pub fn answer(&mut self, answers: Option<Vec<String>>) {
        self.answers.clear();
        if let Some(l) = &self.link
            && let Some(q) = l.state.lock().unwrap().questions.pop_front()
        {
            let _ = q.reply.send(answers);
        }
    }

    pub fn start(&mut self, ctx: &egui::Context, runtime: &Handle, x11: &Arc<Screen11>) {
        self.stop();
        self.answers.clear();
        let (feed, input) = self.terminal.link();
        let link = Arc::new(Link {
            feed,
            state: Mutex::new(State {
                status: Status::Connecting,
                questions: VecDeque::new(),
                services: None,
            }),
            log: Mutex::new(None),
            ctx: ctx.clone(),
        });
        self.link = Some(link.clone());
        if self.session.log {
            match open_log(self.session.title()) {
                Ok(f) => *link.log.lock().unwrap() = Some(f),
                Err(e) => {
                    return link.ended(End::Lost(format!("Journal impossible à ouvrir : {e}")));
                }
            }
        }
        if self.session.kind != Kind::Shell {
            let place = if self.session.host.is_empty() {
                self.session.title()
            } else {
                &self.session.host
            };
            self.terminal.print(&format!("Connexion à {place}…\r\n"));
        }
        let id = self.session.id.clone();
        let read = Box::new(move || systeme::trousseau::get(&id)) as connexions::Secret;
        let password = self.session.saved_password.then_some(read);
        let session = self.session.clone();
        let certificates = systeme::data().join("certificats-connus");
        let options = |session, password| ssh::Options {
            password,
            session,
            ssh: systeme::home().join(".ssh"),
            known_hosts: systeme::data().join("serveurs-connus"),
            agent: ssh::agent_socket(),
            local_user: ["USER", "USERNAME"]
                .iter()
                .find_map(|v| std::env::var(v).ok())
                .unwrap_or_default(),
            x11: Some(x11.clone()),
        };
        match self.session.kind {
            Kind::Rdp => {
                let clipboard = session.clipboard.then(rdp::Clipboard::new);
                let clipboard = clipboard.and_then(|c| {
                    c.map_err(|e| self.terminal.print(&format!("[Presse-papiers : {e}]\r\n")))
                        .ok()
                });
                let options = rdp::Options {
                    ssh: options(session, password),
                    certificates,
                    size: crate::desktop::pixels(self.area, ctx.pixels_per_point()),
                    keyboard: systeme::system().keyboard(),
                    clipboard: clipboard.as_ref().map(rdp::Clipboard::link),
                };
                self.clipboard = clipboard;
                self.task = Some(runtime.spawn(rdp::run(options, link, input)).abort_handle());
            }
            Kind::Vnc => {
                let place = match &self.x11 {
                    Some(socket) => vnc::Place::Socket(socket.clone()),
                    None => vnc::Place::Remote,
                };
                let work = vnc::run(options(session, password), place, link, input);
                self.task = Some(runtime.spawn(work).abort_handle());
            }
            Kind::Telnet => {
                let work = console::telnet(options(session, None), link, input);
                self.task = Some(runtime.spawn(work).abort_handle());
            }
            Kind::Serial => console::serial(&session, link, input),
            Kind::Mosh if cfg!(windows) => link.ended(End::Lost(
                "Mosh n'est pas disponible sous Windows : choisissez SSH pour cette session."
                    .into(),
            )),
            Kind::Mosh => {
                let folder = systeme::home();
                if let Err(e) = shell::open(&shell::mosh(&session), &folder, link.clone(), input) {
                    link.ended(End::Lost(format!("Mosh : {e}")));
                }
            }
            // Ouvert dans le navigateur, sans onglet.
            Kind::Web => {}
            Kind::Shell => {
                let folder = systeme::home();
                if let Err(e) = shell::open(&self.session.command, &folder, link.clone(), input) {
                    link.ended(End::Lost(format!("Shell local : {e}")));
                }
            }
            Kind::Ssh | Kind::Sftp => {
                let work = ssh::run(options(session, password), link, input);
                self.task = Some(runtime.spawn(work).abort_handle());
            }
            Kind::Ftp => {
                let options = ftp::Options {
                    session,
                    password,
                    certificates,
                };
                self.task = Some(runtime.spawn(ftp::run(options, link, input)).abort_handle());
            }
            Kind::S3 => {
                let options = s3::Options {
                    session,
                    secret: password,
                    certificates,
                };
                self.task = Some(runtime.spawn(s3::run(options, link, input)).abort_handle());
            }
        }
    }

    /// Ferme la connexion. Établie, elle prévient le serveur ; sinon elle est abandonnée.
    pub fn stop(&mut self) {
        self.terminal.unlink();
        if let (Some(task), Status::Connecting) = (&self.task, self.status()) {
            task.abort();
        }
        self.task = None;
        self.link = None;
        self.services = Services::default();
        self.view = View::default();
        self.clipboard = None;
    }

    /// Connexion distante que fermer couperait, ou travail qu'il perdrait.
    pub fn is_remote(&self) -> bool {
        // Fermer l'onglet de l'écran X11 n'arrête pas ses programmes.
        self.session.kind != Kind::Shell && self.x11.is_none() && self.status() == Status::Running
            || self.has_work()
    }
    /// Transferts à finir ou modifications pas encore renvoyées.
    pub fn has_work(&self) -> bool {
        let files = self.files.as_ref();
        files.is_some_and(|f| f.is_transferring() || f.unsent() > 0)
    }
    /// Ce que fermer l'onglet interromprait.
    pub fn warning(&self) -> String {
        let mut out = String::new();
        if let Some(f) = &self.files {
            if f.is_transferring() {
                out += "\nDes transferts ne sont pas terminés : un envoi arrêté peut laisser un fichier incomplet sur le serveur.";
            }
            if f.unsent() > 0 {
                out += "\nDes modifications n'ont pas été renvoyées au serveur ; leur copie est gardée sur cet ordinateur.";
            }
        }
        out
    }
    /// Session de fichiers : deux panneaux à la place du terminal.
    pub fn is_dual(&self) -> bool {
        matches!(self.session.kind, Kind::Sftp | Kind::Ftp | Kind::S3)
    }

    /// La saisie va à un terminal : seuls ces onglets reçoivent MultiExec et les macros.
    pub fn is_terminal(&self) -> bool {
        !self.is_dual() && !matches!(self.session.kind, Kind::Rdp | Kind::Vnc)
    }

    /// À chaque image. Vrai si un panneau de fichiers vient de s'ouvrir.
    pub fn tick(&mut self, host: &Host) -> bool {
        let mut opened = false;
        if let Some(c) = &mut self.clipboard {
            c.poll();
            host.ctx
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some(link) = self.link.clone()
            && let Some(services) = link.state.lock().unwrap().services.take()
        {
            self.services = services.clone();
            if let Some(fs) = services.files.clone() {
                if let Some(f) = &mut self.files {
                    f.reconnect(host, services, fs, link.clone());
                } else {
                    let dual = self.is_dual();
                    self.files = Some(Panels::new(host, services, fs, link.clone(), dual));
                    opened = true;
                }
            }
        }
        if let Some(f) = &mut self.files {
            if self.follow
                && let Some(folder) = self.terminal.folder()
                && folder != f.remote.path
            {
                f.remote.open(host, folder);
            }
            f.tick(host);
        }
        opened
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.stop();
    }
}

fn open_log(title: &str) -> std::io::Result<File> {
    let folder = systeme::logs();
    let name: String = title
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let stamp = coeur::stockage::stamp();
    let path = folder.join(format!("{name} {stamp}.log"));
    // Créé vide avec les droits du seul utilisateur, puis complété.
    coeur::stockage::write_private(&path, b"")?;
    File::options().append(true).open(path)
}
