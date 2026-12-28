//! État de l'application et actions. L'interface ne fait que demander des actions, appliquées après le dessin.
use crate::{
    dialogs::Dialog,
    files::{Cmd, Host},
    network::Network,
    servers::Servers,
    tab::{Find, Status, Tab},
    terminal::Look,
    theme::{self, Settings, Theme},
};
use coeur::{
    Session, archive, imports,
    session::Kind,
    stockage::{Macro, Store},
};
use connexions::{End, bureau::ctrl_alt_delete, x11::Screen11};
use eframe::egui::{self, ViewportCommand, ViewportId};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::runtime::{Builder, Runtime};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    One,
    Columns,
    Rows,
    Grid,
}

impl Layout {
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::One, "Un volet", "#rectangle violet"),
        (
            Self::Columns,
            "Deux colonnes",
            "#rectangle.split.2x1 violet",
        ),
        (Self::Rows, "Deux lignes", "#rectangle.split.1x2 violet"),
        (Self::Grid, "Quatre volets", "#square.split.2x2.fill violet"),
    ];
    fn count(self) -> usize {
        match self {
            Self::One => 1,
            Self::Columns | Self::Rows => 2,
            Self::Grid => 4,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Sessions,
    Files,
    Tools,
    Macros,
}

#[derive(Clone)]
pub enum Action {
    New(Kind),
    Edit(String),
    Save(Box<Session>, bool),
    OpenIds(Vec<String>),
    Shell(String, String),
    Quick(String),
    Home,
    Show(u64),
    Focus(u64),
    Close(u64),
    CloseNow(Vec<u64>),
    CloseOthers(u64),
    Copy(u64),
    Reconnect(u64),
    MoveTab(u64, usize),
    RenameTab(u64),
    Renamed(u64, String),
    Color(u64, String),
    Detach(u64, bool),
    SaveOutput(u64),
    Paste(u64, String),
    Find(u64),
    Step(isize),
    Split(Layout),
    Palette,
    Settings,
    Zoom(f32),
    Sidebar,
    ToggleTheme,
    FullScreen,
    DuplicateSession(String),
    Delete(Vec<String>),
    DeleteNow(Vec<String>),
    MoveTo(Vec<String>, String),
    /// Sessions à y ranger, et dossier où le créer.
    NewFolder(Vec<String>, String),
    AddFolder(String),
    RemoveFolder(String),
    Stats,
    Export(Vec<String>),
    Import,
    ImportSsh,
    ImportMoba,
    Restore,
    /// Onglet, puis vrai pour le panneau de cet ordinateur.
    Files(u64, bool, Cmd),
    Tunnels,
    /// Adresse déjà remplie, si elle est connue.
    Network(Option<String>),
    /// Session à compléter, déjà remplie en partie.
    Draft(Box<Session>),
    /// Adresse MAC.
    Wake(String),
    Servers,
    Keygen,
    Shortcuts,
    X11,
    CtrlAltDel(u64),
    Broadcast(bool),
    /// Commence ou termine l'enregistrement d'une macro.
    Record,
    Play(String),
    EditMacro(String),
    SaveMacro(Macro),
    DeleteMacro(String),
    Replace(Vec<Session>),
    Quit,
    QuitNow,
}

pub struct App {
    runtime: Runtime,
    store: Store<Session>,
    /// Fichier de sessions illisible : ne jamais écraser ce qu'on n'a pas su relire.
    read_only: bool,
    bold_font: bool,
    pub settings: Settings,
    saved_settings: Settings,
    pub sessions: Vec<Session>,
    pub tabs: Vec<Tab>,
    /// Onglets visibles, dans l'ordre des volets.
    pub panes: Vec<u64>,
    pub focused: Option<u64>,
    pub layout: Layout,
    pub split: [f32; 2],
    pub side: Side,
    pub quick: String,
    pub filter: String,
    pub search: String,
    pub selected: BTreeSet<String>,
    pub dialog: Option<Dialog>,
    pub error: Option<String>,
    pub todo: Vec<Action>,
    /// Sessions ouvertes à la fermeture précédente.
    pub previous: Vec<String>,
    pub network: Network,
    pub servers: Servers,
    pub x11: Arc<Screen11>,
    /// Fenêtres de l'écran X11 à la dernière image.
    windows: usize,
    /// Place d'un onglet, en points.
    pub area: egui::Vec2,
    /// MultiExec : la saisie part vers tous les terminaux visibles.
    pub broadcast: bool,
    pub macros: Vec<Macro>,
    macro_store: Store<Macro>,
    macros_read_only: bool,
    /// Onglet enregistré, et ce qui y a été tapé.
    pub recording: Option<(u64, Vec<u8>)>,
    pub logo: Option<egui::TextureHandle>,
    next: u64,
    quitting: bool,
}

fn copies() -> std::path::PathBuf {
    systeme::data().join("copies")
}

/// Chemin de dossier tapé à la main : ni espace autour des noms, ni nom vide.
fn tidy(folder: &str) -> String {
    let parts = folder.split('/').map(str::trim);
    parts
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

impl App {
    pub fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        let bold_font = theme::fonts(ctx, &systeme::system().fonts());
        theme::style(ctx);
        let settings = Settings::load();
        theme::apply(ctx, settings.theme);
        let path = systeme::data().join("sessions.json");
        let first = !path.exists();
        let store = Store::<Session>::new(path, Some(copies()));
        let macro_path = systeme::data().join("macros.json");
        let first_macros = !macro_path.exists();
        let redraw = ctx.clone();
        let mut app = Self {
            runtime: Runtime::new()?,
            store,
            read_only: false,
            bold_font,
            previous: settings.open.clone(),
            saved_settings: settings.clone(),
            settings,
            sessions: Vec::new(),
            tabs: Vec::new(),
            panes: Vec::new(),
            focused: None,
            layout: Layout::One,
            split: [0.5, 0.5],
            side: Side::Sessions,
            quick: String::new(),
            filter: String::new(),
            search: String::new(),
            selected: BTreeSet::new(),
            dialog: None,
            error: None,
            todo: Vec::new(),
            network: Network::default(),
            servers: Servers::default(),
            x11: Screen11::new(systeme::system().x11(), move || redraw.request_repaint()),
            windows: 0,
            area: egui::vec2(1024.0, 700.0),
            broadcast: false,
            macros: Vec::new(),
            macro_store: Store::new(macro_path, None),
            macros_read_only: false,
            recording: None,
            logo: None,
            next: 0,
            quitting: false,
        };
        match app.store.load() {
            Ok(list) => app.sessions = list,
            Err(e) => {
                app.read_only = true;
                app.error = Some(format!(
                    "Sessions illisibles, enregistrement désactivé.\n{e}"
                ));
            }
        }
        if first && let Some(old) = systeme::old_data() {
            // Premier lancement : les sessions de la 0.10 sont copiées, son fichier n'est que lu.
            match Store::<Session>::new(old.join("sessions.json"), None).load() {
                Ok(list) if !list.is_empty() => {
                    app.commit(list);
                }
                Ok(_) => {}
                Err(e) => app.error = Some(format!("Sessions de la 0.10 illisibles : {e}")),
            }
        }
        match app.macro_store.load() {
            Ok(list) => app.macros = list,
            Err(e) => {
                app.macros_read_only = true;
                app.error = Some(format!("Macros illisibles, enregistrement désactivé.\n{e}"));
            }
        }
        if first_macros && let Some(old) = systeme::old_data() {
            match Store::<Macro>::new(old.join("macros.json"), None).load() {
                Ok(list) if !list.is_empty() => app.save_macros(list),
                Ok(_) => {}
                Err(e) => app.error = Some(format!("Macros de la 0.10 illisibles : {e}")),
            }
        }
        Ok(app)
    }

    /// Efface les copies de travail et arrête les connexions, sans attendre un serveur muet.
    pub fn finish(&mut self) {
        self.tabs.clear();
        if let Some(s) = self.x11.started().and_then(|d| d.server.as_ref()) {
            s.clean();
        }
        if let Ok(empty) = Builder::new_current_thread().build() {
            std::mem::replace(&mut self.runtime, empty).shutdown_timeout(Duration::from_secs(1));
        }
    }
    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }
    pub fn tab(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    fn pick(&self, ids: &[String]) -> Vec<Session> {
        self.sessions
            .iter()
            .filter(|s| ids.contains(&s.id))
            .cloned()
            .collect()
    }
    pub fn look(&self, ctx: &egui::Context) -> Look {
        self.settings
            .look(ctx.theme() == egui::Theme::Dark, self.bold_font)
    }

    pub fn host(&self, ctx: &egui::Context) -> Host {
        Host {
            ctx: ctx.clone(),
            runtime: self.runtime.handle().clone(),
        }
    }

    fn fail<T>(&mut self, r: Result<T, impl std::fmt::Display>) -> Option<T> {
        r.map_err(|e| self.error = Some(e.to_string())).ok()
    }

    fn commit(&mut self, list: Vec<Session>) -> bool {
        if self.read_only {
            self.error =
                Some("Enregistrement désactivé : le fichier de sessions est illisible.".into());
            return false;
        }
        let saved = self.store.save(&list);
        let done = self.fail(saved).is_some();
        if done {
            self.sessions = list;
        }
        done
    }

    fn change(&mut self, ids: &[String], change: impl Fn(&mut Session)) -> bool {
        let mut list = self.sessions.clone();
        list.iter_mut()
            .filter(|s| ids.contains(&s.id))
            .for_each(change);
        self.commit(list)
    }

    fn save_macros(&mut self, list: Vec<Macro>) {
        if self.macros_read_only {
            self.error =
                Some("Enregistrement désactivé : le fichier de macros est illisible.".into());
            return;
        }
        let saved = self.macro_store.save(&list);
        if self.fail(saved).is_some() {
            self.macros = list;
        }
    }

    /// Terminaux qui reçoivent la saisie de cet onglet : lui, ou avec MultiExec tous ceux qu'on voit.
    pub fn targets(&self, from: u64) -> Vec<u64> {
        let visible = |t: &&Tab| t.detached || self.panes.contains(&t.id);
        let ready = |t: &&Tab| t.is_terminal() && t.status() == Status::Running;
        if !self.broadcast {
            return vec![from];
        }
        let all = self.tabs.iter().filter(visible).filter(ready);
        all.map(|t| t.id).collect()
    }

    /// Envoie du texte à un terminal, et aux autres avec MultiExec.
    fn write(&mut self, id: u64, text: &str, paste: bool) {
        if let Some((_, typed)) = self.recording.as_mut().filter(|r| r.0 == id) {
            typed.extend(text.as_bytes());
        }
        for to in self.targets(id) {
            if let Some(t) = self.tab(to).filter(|t| t.is_terminal()) {
                if paste {
                    t.terminal.paste(text);
                } else {
                    t.terminal.send(text.as_bytes().to_vec());
                }
            }
        }
    }

    /// Ce qui vient d'être tapé : gardé pour la macro en cours, copié aux autres terminaux.
    // shortcut: mêmes octets pour tous ; une flèche peut manquer là où un programme plein écran attend l'autre forme.
    fn typed(&mut self) {
        let typed: Vec<_> = self
            .tabs
            .iter_mut()
            .map(|t| (t.id, std::mem::take(&mut t.terminal.typed)))
            .filter(|(_, bytes)| !bytes.is_empty())
            .collect();
        for (from, bytes) in typed {
            if let Some((_, all)) = self.recording.as_mut().filter(|r| r.0 == from) {
                all.extend(&bytes);
            }
            let others = self.targets(from).into_iter().filter(|t| *t != from);
            for to in others.collect::<Vec<_>>() {
                if let Some(t) = self.tab(to) {
                    t.terminal.send(bytes.clone());
                }
            }
        }
    }

    fn show_x11(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.tabs.iter().find(|t| t.x11.is_some()).map(|t| t.id) {
            return self.show(id);
        }
        let display = self.x11.started().cloned();
        let Some(server) = display.as_ref().and_then(|d| d.server.as_ref()) else {
            self.error = Some(
                "Aucun programme graphique distant. Cochez « programmes graphiques (X11) » dans une session SSH, puis lancez-en un dans son terminal.".into(),
            );
            return;
        };
        let s = Session {
            kind: Kind::Vnc,
            name: "Écran X11".into(),
            host: "écran".into(),
            icon: "#macwindow.on.rectangle bleu".into(),
            ..Default::default()
        };
        self.launch(ctx, s, Some(server.socket.clone()));
    }

    /// Ajoute des sessions importées, sans doubler celles déjà présentes.
    fn add(&mut self, found: Vec<Session>) {
        let mut list = self.sessions.clone();
        let before = list.len();
        for f in found {
            if !list
                .iter()
                .any(|s| (&s.name, &s.folder, &s.host) == (&f.name, &f.folder, &f.host))
            {
                list.push(f);
            }
        }
        let added = list.len() - before;
        if added == 0 {
            self.error = Some("Aucune nouvelle session trouvée.".into());
        } else {
            self.commit(list);
        }
    }

    fn open(&mut self, ctx: &egui::Context, s: Session) {
        let checked = s.validate();
        if self.fail(checked).is_none() {
            return;
        }
        if s.kind == Kind::Web {
            if let Ok(url) = s.web_url() {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            return;
        }
        if self.session(&s.id).is_some() {
            self.settings.recent.retain(|r| *r != s.id);
            self.settings.recent.insert(0, s.id.clone());
            self.settings.recent.truncate(9);
        }
        self.launch(ctx, s, None);
    }

    fn launch(&mut self, ctx: &egui::Context, s: Session, x11: Option<std::path::PathBuf>) {
        self.next += 1;
        let mut tab = Tab::new(self.next, s, ctx, self.settings.scrollback);
        tab.area = self.area;
        tab.x11 = x11;
        tab.start(ctx, self.runtime.handle(), &self.x11);
        self.tabs.push(tab);
        self.show(self.next);
    }

    fn show(&mut self, id: u64) {
        if !self.panes.contains(&id) {
            if self.panes.len() < self.layout.count() {
                self.panes.push(id);
            } else {
                let i = self
                    .panes
                    .iter()
                    .position(|p| Some(*p) == self.focused)
                    .unwrap_or(0);
                self.panes[i] = id;
            }
        }
        self.focused = Some(id);
    }

    fn split(&mut self, layout: Layout) {
        self.layout = layout;
        self.broadcast &= layout != Layout::One;
        let mut ids: Vec<u64> = Vec::new();
        let attached = self.tabs.iter().filter(|t| !t.detached).map(|t| t.id);
        let kept: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| !self.broadcast || t.is_terminal())
            .map(|t| t.id)
            .collect();
        for id in self
            .focused
            .into_iter()
            .chain(self.panes.iter().copied())
            .chain(attached)
        {
            if !ids.contains(&id) && kept.contains(&id) {
                ids.push(id);
            }
        }
        ids.truncate(layout.count());
        self.panes = self
            .tabs
            .iter()
            .map(|t| t.id)
            .filter(|id| ids.contains(id))
            .collect();
        self.focused = self
            .focused
            .filter(|f| self.panes.contains(f))
            .or(self.panes.first().copied());
    }

    /// Retire un onglet des volets ; un voisin prend sa place.
    fn leave(&mut self, id: u64) {
        let order: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| !t.detached || t.id == id)
            .map(|t| t.id)
            .collect();
        let at = order.iter().position(|i| *i == id).unwrap_or(0);
        let near = order[at + 1..]
            .iter()
            .chain(order[..at].iter().rev())
            .copied()
            .find(|i| !self.panes.contains(i));
        if let Some(p) = self.panes.iter().position(|p| *p == id) {
            match near {
                Some(n) => self.panes[p] = n,
                None => {
                    self.panes.remove(p);
                }
            }
            if self.focused == Some(id) {
                self.focused = self
                    .panes
                    .get(p.min(self.panes.len().saturating_sub(1)))
                    .copied();
            }
        }
    }

    fn close(&mut self, ids: &[u64]) {
        for id in ids {
            self.leave(*id);
            self.tabs.retain(|t| t.id != *id);
            if self.recording.as_ref().is_some_and(|r| r.0 == *id) {
                self.record();
            }
        }
        if self.side == Side::Files && self.tabs.iter().all(|t| t.files.is_none()) {
            self.side = Side::Sessions;
        }
    }

    fn record(&mut self) {
        let Some((_, typed)) = self.recording.take() else {
            let current = self.tabs.iter().find(|t| Some(t.id) == self.focused);
            if let Some(t) = current.filter(|t| t.is_terminal()) {
                self.recording = Some((t.id, Vec::new()));
            } else {
                self.error = Some("Une macro s'enregistre dans un terminal : ouvrez-en un.".into());
            }
            return;
        };
        let text = String::from_utf8_lossy(&typed).into_owned();
        if !text.is_empty() {
            let mut list = self.macros.clone();
            list.push(Macro {
                id: coeur::session::new_id(),
                name: format!("Macro {}", list.len() + 1),
                text,
            });
            self.save_macros(list);
        }
    }

    fn ask(&mut self, title: String, detail: &str, action: &str, then: Action) {
        self.dialog = Some(Dialog::Confirm {
            title,
            detail: detail.into(),
            action: action.into(),
            then: Box::new(then),
        });
    }

    fn close_asking(&mut self, ids: Vec<u64>) {
        let live: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| ids.contains(&t.id) && t.is_remote())
            .map(|t| (t.title().to_string(), t.warning()))
            .collect();
        match &live[..] {
            [] => self.close(&ids),
            [(one, warning)] => {
                let title = format!("Fermer « {one} » ?");
                let detail = format!("La connexion sera coupée.{warning}");
                self.ask(title, &detail, "Fermer", Action::CloseNow(ids));
            }
            many => {
                let title = format!("Fermer {} connexions ?", many.len());
                let lines: Vec<_> = many.iter().map(|(t, w)| format!("{t}{w}")).collect();
                self.ask(title, &lines.join("\n"), "Fermer", Action::CloseNow(ids));
            }
        }
    }

    fn quick(&mut self, ctx: &egui::Context, text: &str) {
        let mut s = Session::default();
        let text = text.trim();
        let (user, rest) = text.rsplit_once('@').unwrap_or(("", text));
        s.user = user.into();
        s.host = rest.into();
        // Une adresse IPv6 contient plusieurs « : » et n'a alors pas de port.
        if let Some((host, port)) = rest.split_once(':')
            && !port.contains(':')
        {
            match port.parse() {
                Ok(p) => s.port = Some(p),
                Err(_) => {
                    self.error = Some("Port invalide".into());
                    return;
                }
            }
            s.host = host.into();
        }
        self.open(ctx, s);
    }

    fn save(&mut self, ctx: &egui::Context, s: Session, open: bool) {
        let mut list = self.sessions.clone();
        match list.iter_mut().find(|o| o.id == s.id) {
            Some(old) => *old = s.clone(),
            None => list.push(s.clone()),
        }
        if self.commit(list) && open {
            self.open(ctx, s);
        }
    }

    fn import(&mut self, message: &str) -> Option<Vec<u8>> {
        let path = rfd::FileDialog::new().set_title(message).pick_file()?;
        let data = std::fs::read(path);
        self.fail(data)
    }

    pub fn apply(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.todo) {
            self.act(ctx, action);
            // L'effet doit être visible tout de suite, surtout une confirmation.
            ctx.request_repaint();
            // Demandé depuis une fenêtre détachée : la question s'affiche dans la principale.
            if self.dialog.is_some() && self.tabs.iter().any(|t| t.detached) {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
            }
        }
    }

    fn act(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::New(kind) => {
                let s = Session {
                    kind,
                    ..Default::default()
                };
                self.dialog = Some(Dialog::editor(s, true));
            }
            Action::Draft(s) => self.dialog = Some(Dialog::editor(*s, true)),
            Action::Edit(id) => {
                if let Some(s) = self.session(&id) {
                    self.dialog = Some(Dialog::editor(s.clone(), false));
                }
            }
            Action::Save(s, open) => self.save(ctx, *s, open),
            Action::OpenIds(ids) => {
                for s in self.pick(&ids) {
                    self.open(ctx, s);
                }
            }
            Action::Shell(command, name) => {
                let s = Session {
                    kind: Kind::Shell,
                    command,
                    name,
                    ..Default::default()
                };
                self.open(ctx, s);
            }
            Action::Quick(text) => self.quick(ctx, &text),
            Action::Home => self.focused = None,
            Action::Show(id) => self.show(id),
            Action::Focus(id) => self.focused = Some(id),
            Action::Close(id) => self.close_asking(vec![id]),
            Action::CloseNow(ids) => self.close(&ids),
            Action::CloseOthers(id) => {
                let others = self.tabs.iter().map(|t| t.id).filter(|t| *t != id);
                self.close_asking(others.collect());
            }
            Action::Copy(id) => {
                if let Some(s) = self
                    .tab(id)
                    .filter(|t| t.x11.is_none())
                    .map(|t| t.session.clone())
                {
                    self.open(ctx, s);
                }
            }
            Action::Reconnect(id) => {
                let (runtime, x11) = (self.runtime.handle().clone(), self.x11.clone());
                if let Some(t) = self.tab(id) {
                    t.start(ctx, &runtime, &x11);
                }
            }
            Action::MoveTab(id, to) => {
                if let Some(from) = self.tabs.iter().position(|t| t.id == id) {
                    let t = self.tabs.remove(from);
                    self.tabs.insert(to.min(self.tabs.len()), t);
                }
            }
            Action::RenameTab(id) => {
                if let Some(t) = self.tab(id) {
                    self.dialog = Some(Dialog::Rename(id, t.title().to_string()));
                }
            }
            Action::Renamed(id, name) => {
                if let Some(t) = self.tab(id) {
                    t.renamed = Some(name).filter(|n| !n.trim().is_empty());
                }
            }
            Action::Color(id, color) => {
                if let Some(t) = self.tab(id) {
                    t.color = color;
                }
            }
            Action::Detach(id, detached) => {
                if detached {
                    self.leave(id);
                }
                if let Some(t) = self.tab(id) {
                    t.detached = detached;
                }
                if !detached {
                    self.show(id);
                }
            }
            Action::SaveOutput(id) => {
                let Some((title, text)) = self
                    .tab(id)
                    .map(|t| (t.title().replace(['/', ':'], "-"), t.terminal.contents()))
                else {
                    return;
                };
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(format!("{title}.txt"))
                    .save_file()
                {
                    let r = std::fs::write(path, text);
                    self.fail(r);
                }
            }
            Action::Paste(id, text) => {
                self.write(id, &text, true);
            }
            Action::Network(host) => {
                if let Some(h) = host.filter(|h| !h.is_empty()) {
                    self.network.host = h;
                }
                self.network.open = true;
            }
            Action::Wake(mac) => {
                let host = self.host(ctx);
                self.network.wake(mac, &host);
            }
            Action::Servers => self.servers.open = true,
            Action::Keygen => self.dialog = Some(Dialog::Keygen(Box::default())),
            Action::Shortcuts => self.dialog = Some(Dialog::Shortcuts(Default::default())),
            Action::X11 => self.show_x11(ctx),
            Action::CtrlAltDel(id) => {
                let desktop = self.tab(id).and_then(|t| t.services.desktop.clone());
                if let Some(d) = desktop {
                    ctrl_alt_delete().into_iter().for_each(|a| d.act(a));
                }
            }
            Action::Broadcast(on) => {
                self.broadcast = on;
                let n = self.tabs.iter().filter(|t| t.is_terminal() && !t.detached);
                let n = n.count();
                if on && self.layout == Layout::One && n > 1 {
                    self.split(if n > 2 { Layout::Grid } else { Layout::Columns });
                } else if on {
                    self.split(self.layout);
                    // Un seul volet : rien à diviser, mais des fenêtres détachées peuvent recevoir.
                    self.broadcast = true;
                }
            }
            Action::Record => self.record(),
            Action::Play(id) => {
                let text = self.macros.iter().find(|m| m.id == id);
                if let (Some(text), Some(tab)) = (text.map(|m| m.text.clone()), self.focused) {
                    self.write(tab, &text, false);
                }
            }
            Action::EditMacro(id) => {
                let found = self.macros.iter().find(|m| m.id == id);
                self.dialog = found.map(|m| Dialog::Macro(m.clone()));
            }
            Action::SaveMacro(new) => {
                let mut list = self.macros.clone();
                if let Some(m) = list.iter_mut().find(|m| m.id == new.id) {
                    *m = new;
                    self.save_macros(list);
                }
            }
            Action::DeleteMacro(id) => {
                let mut list = self.macros.clone();
                list.retain(|m| m.id != id);
                self.save_macros(list);
            }
            Action::Files(id, local, cmd) => {
                let host = self.host(ctx);
                if let Some(Tab {
                    files: Some(files),
                    terminal,
                    ..
                }) = self.tab(id)
                {
                    let write = |text: String| terminal.send(text.into_bytes());
                    if let Some(dialog) = files.act(&host, (id, local), cmd, write) {
                        self.dialog = Some(dialog);
                    }
                }
            }
            Action::Tunnels => {
                let id = self.focused.unwrap_or_default();
                if self.tab(id).is_some_and(|t| t.services.tunnels.is_some()) {
                    self.dialog = Some(Dialog::tunnels(id));
                } else {
                    self.error = Some(
                        "Les tunnels passent par une connexion SSH : ouvrez d'abord une session SSH ou SFTP, ou revenez sur son onglet.".into(),
                    );
                }
            }
            Action::Find(id) => {
                if let Some(t) = self.tab(id).filter(|t| t.is_terminal()) {
                    t.find.get_or_insert_with(Find::default).focus = true;
                }
            }
            Action::Step(by) => {
                let ids: Vec<u64> = self
                    .tabs
                    .iter()
                    .filter(|t| !t.detached)
                    .map(|t| t.id)
                    .collect();
                if !ids.is_empty() {
                    let at = ids.iter().position(|i| Some(*i) == self.focused);
                    let next = at.map_or(0, |i| {
                        (i as isize + by).rem_euclid(ids.len() as isize) as usize
                    });
                    self.show(ids[next]);
                }
            }
            Action::Split(layout) => self.split(layout),
            Action::Palette => self.dialog = Some(Dialog::palette()),
            Action::Settings => self.dialog = Some(Dialog::Settings),
            Action::Zoom(by) => {
                self.settings.font_size = (self.settings.font_size + by).clamp(8.0, 32.0);
            }
            Action::Sidebar => self.settings.sidebar = !self.settings.sidebar,
            Action::ToggleTheme => {
                self.settings.theme = if ctx.theme() == egui::Theme::Dark {
                    Theme::Light
                } else {
                    Theme::Dark
                };
            }
            Action::FullScreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!on));
            }
            Action::DuplicateSession(id) => {
                if let Some(s) = self.session(&id).cloned() {
                    let copy = Session {
                        id: coeur::session::new_id(),
                        name: format!("{} (copie)", s.title()),
                        saved_password: false,
                        ..s
                    };
                    self.save(ctx, copy, false);
                }
            }
            Action::Delete(ids) => {
                let list = self.pick(&ids);
                let title = match &list[..] {
                    [] => return,
                    [one] => format!("Supprimer la session « {} » ?", one.title()),
                    many => format!("Supprimer {} sessions ?", many.len()),
                };
                self.ask(
                    title,
                    "Les mots de passe enregistrés avec la 0.20 seront effacés du trousseau. \
                     Une copie des sessions, sans mots de passe, reste dans les copies automatiques.",
                    "Supprimer",
                    Action::DeleteNow(ids),
                );
            }
            Action::DeleteNow(ids) => {
                let mut list = self.sessions.clone();
                list.retain(|s| !ids.contains(&s.id));
                if self.commit(list) {
                    self.selected.clear();
                    for id in ids {
                        let r = systeme::trousseau::delete(&id);
                        self.fail(r);
                    }
                }
            }
            Action::MoveTo(ids, folder) => {
                let folder = tidy(&folder);
                self.change(&ids, |s| s.folder.clone_from(&folder));
            }
            Action::NewFolder(ids, parent) => {
                self.dialog = Some(Dialog::Folder(ids, parent, String::new()));
            }
            Action::AddFolder(folder) => {
                let folder = tidy(&folder);
                if !folder.is_empty() {
                    self.settings.folders.insert(folder);
                }
            }
            Action::RemoveFolder(folder) => {
                let inside = format!("{folder}/");
                let keep = |f: &String| *f != folder && !f.starts_with(&inside);
                self.settings.folders.retain(keep);
            }
            Action::Stats => self.settings.stats = !self.settings.stats,
            Action::Export(ids) => {
                let list = self.pick(&ids);
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("Sessions Passerelle.json")
                    .save_file()
                {
                    let r = archive::export(&list)
                        .map_err(Into::into)
                        .and_then(|d| coeur::stockage::write_private(&path, &d));
                    self.fail(r);
                }
            }
            Action::Import => {
                if let Some(data) = self.import("Fichier exporté par Passerelle") {
                    let found = archive::read_export(&data, &self.sessions);
                    if let Some(found) = self.fail(found) {
                        // Ouvrir une telle session exécute sa commande ici : elle vient peut-être d'un autre que l'utilisateur.
                        let local = |s: &&Session| s.kind == Kind::Shell && !s.command.is_empty();
                        let names: Vec<_> =
                            found.iter().filter(local).map(Session::title).collect();
                        let warning = (!names.is_empty()).then(|| {
                            format!(
                                "Ces sessions lancent une commande sur cet ordinateur : {}.\nVérifiez-la avant de les ouvrir, si ce fichier ne vient pas de vous.",
                                names.join(", ")
                            )
                        });
                        self.add(found);
                        self.error = self.error.take().or(warning);
                    }
                }
            }
            Action::ImportSsh => {
                let text = std::fs::read_to_string(systeme::home().join(".ssh/config"))
                    .map_err(|e| format!("~/.ssh/config : {e}"));
                if let Some(text) = self.fail(text) {
                    self.add(imports::ssh_config(&text));
                }
            }
            Action::ImportMoba => {
                if let Some(data) = self.import("Fichier .mxtsessions ou MobaXterm.ini") {
                    self.add(imports::mobaxterm(&data));
                }
            }
            Action::Restore => {
                if !copies().exists() {
                    self.error = Some(
                        "Aucune copie automatique pour l'instant : la première est faite à la prochaine modification d'une session.".into(),
                    );
                    return;
                }
                let Some(path) = rfd::FileDialog::new().set_directory(copies()).pick_file() else {
                    return;
                };
                let old = Store::<Session>::new(path, None).load();
                if let Some(old) = self.fail(old) {
                    let title = format!(
                        "Remplacer vos {} sessions par cette copie de {} ?",
                        self.sessions.len(),
                        old.len()
                    );
                    self.ask(
                        title,
                        "L'état actuel sera copié avant.",
                        "Remplacer",
                        Action::Replace(old),
                    );
                }
            }
            Action::Replace(list) => {
                // Choix explicite : il répare aussi un fichier illisible, lui-même copié avant.
                let locked = std::mem::take(&mut self.read_only);
                if !self.commit(list) {
                    self.read_only = locked;
                }
            }
            Action::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            Action::QuitNow => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// À chaque image : onglets finis, réglages modifiés, demande de fermeture.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let host = self.host(ctx);
        for t in &mut self.tabs {
            if t.tick(&host) && Some(t.id) == self.focused && !t.is_dual() {
                self.side = Side::Files;
                self.settings.sidebar = true;
            }
        }
        self.typed();
        self.network.show(&host, &mut self.todo);
        self.servers.show(&host);
        // Un programme graphique distant vient d'ouvrir sa première fenêtre : son écran s'affiche.
        let server = self.x11.started().and_then(|d| d.server.as_ref());
        let windows = server.map_or(0, |s| s.windows());
        if windows > 0 && self.windows == 0 {
            self.show_x11(ctx);
        }
        self.windows = windows;
        // Après `exit`, l'onglet se ferme ; après une erreur, il reste pour qu'on puisse la lire.
        // Il attend aussi la fin des transferts et des renvois, qui gardent la connexion ouverte.
        let done: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| t.status() == Status::Ended(End::Exited) && !t.has_work())
            .map(|t| t.id)
            .collect();
        self.close(&done);

        if !self.tabs.is_empty() {
            // Sans onglet, la liste précédente reste proposée.
            self.settings.open = self
                .tabs
                .iter()
                .map(|t| t.session.id.clone())
                .filter(|id| self.session(id).is_some())
                .collect();
        }
        if self.settings != self.saved_settings {
            theme::apply(ctx, self.settings.theme);
            let r = self.settings.save();
            self.fail(r);
            self.saved_settings = self.settings.clone();
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            let live: Vec<_> = self.tabs.iter().filter(|t| t.is_remote()).collect();
            let n = live.len();
            let warnings: std::collections::BTreeSet<_> =
                live.iter().map(|t| t.warning()).collect();
            let warnings: String = warnings.into_iter().collect();
            if n > 0 {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.ask(
                    "Quitter Passerelle ?".into(),
                    &format!("{n} connexion(s) active(s) seront coupées.{warnings}"),
                    "Quitter",
                    Action::QuitNow,
                );
            }
        }
    }
}

/// Raccourcis de la fenêtre active ; `current` : l'onglet qui y a le clavier.
pub fn shortcuts(
    ctx: &egui::Context,
    custom: &crate::keys::Custom,
    current: Option<&Tab>,
    todo: &mut Vec<Action>,
) {
    let ended = current.is_some_and(|t| matches!(t.status(), Status::Ended(_)));
    let text = current.filter(|t| t.is_terminal()).map(|t| t.id);
    let current = current.map(|t| t.id);
    // Dans un bureau distant, ⌘F et ⇧⌘S vont au serveur.
    let ready = |id: &str| match id {
        "chercher" | "sortie" => text.is_some(),
        "dupliquer" => current.is_some(),
        "reconnecter" => ended,
        _ => true,
    };
    for id in crate::keys::pressed(ctx, custom, ready) {
        let tab = current.unwrap_or_default();
        todo.push(match id {
            "terminal" => Action::Shell(String::new(), String::new()),
            "session" => Action::New(Kind::Ssh),
            "palette" => Action::Palette,
            "fermer" => current.map_or(Action::Quit, Action::Close),
            "dupliquer" => Action::Copy(tab),
            "reconnecter" => Action::Reconnect(tab),
            "suivant" => Action::Step(1),
            "precedent" => Action::Step(-1),
            "chercher" => Action::Find(tab),
            "sortie" => Action::SaveOutput(tab),
            "lateral" => Action::Sidebar,
            "un" => Action::Split(Layout::One),
            "colonnes" => Action::Split(Layout::Columns),
            "lignes" => Action::Split(Layout::Rows),
            "grille" => Action::Split(Layout::Grid),
            "agrandir" => Action::Zoom(1.0),
            "reduire" => Action::Zoom(-1.0),
            "reglages" => Action::Settings,
            "quitter" => Action::Quit,
            _ => continue,
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn folder_names_are_tidied() {
        assert_eq!(super::tidy(" Production / Web// "), "Production/Web");
        assert_eq!(super::tidy(" / "), "");
    }
}
