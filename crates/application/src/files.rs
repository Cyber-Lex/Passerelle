//! Panneau de fichiers : dossier affiché, actions, fichiers ouverts dans un éditeur et file de transferts.
use crate::{
    app::Action,
    art,
    dialogs::Dialog,
    theme::ACCENT,
    view::{name, tile},
};
use connexions::{
    Error, Screen, Services,
    edition::{Edit, Edits, LARGE},
    fichiers::{
        File, Files, LocalFiles, Type, join, local_name, local_path, normalize, panel_path,
    },
    sftp::{Sudo, quote},
    transferts::{Queue, State, Transfer},
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, ProgressBar, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, TextEdit, Ui, UiBuilder, vec2,
};
use std::{
    cmp::Ordering,
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};
use tokio::{runtime::Handle, task::AbortHandle};

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Size,
    Modified,
    Owner,
    Rights,
}

/// Nom ou mode demandé à l'utilisateur.
#[derive(Clone)]
pub enum Prompt {
    Folder,
    File,
    Rename(File),
    Mode(File),
}

#[derive(Clone)]
pub enum Cmd {
    Open(String),
    /// Double clic : un lien peut viser un dossier ou un fichier.
    Enter(File),
    Edit(File),
    EditNow(File),
    PickUpload,
    Upload(Vec<PathBuf>),
    UploadNow(Vec<PathBuf>),
    PickDownload(Vec<File>),
    Download(Vec<File>, PathBuf),
    DownloadNow(Vec<File>, PathBuf),
    Ask(Prompt),
    Answer(Prompt, String),
    Delete(Vec<File>),
    DeleteNow(Vec<File>),
    WritePaths(Vec<File>),
    Sudo,
    Send(Arc<Edit>, bool),
    CloseEdit(Arc<Edit>),
    CloseEditNow(Arc<Edit>),
}

#[derive(Default)]
struct Update {
    listing: Option<(String, Vec<File>)>,
    fs: Option<Arc<dyn Files>>,
    problem: Option<String>,
}

/// Un dossier affiché, de cet ordinateur ou du serveur.
pub struct Browser {
    fs: Arc<dyn Files>,
    pub path: String,
    all: Vec<File>,
    selected: BTreeSet<String>,
    /// Dernier fichier cliqué : début d'une sélection avec Maj.
    anchor: Option<String>,
    hidden: bool,
    /// L'onglet a aussi un terminal.
    terminal: bool,
    sort: (Column, bool),
    typed: String,
    status: String,
    /// Change à chaque dossier ouvert : la réponse tardive d'un ancien dossier est ignorée.
    visit: u64,
    tasks: Vec<AbortHandle>,
    results: (Sender<Answer>, Receiver<Answer>),
}

type Work = Result<Update, Error>;
/// Numéro de la visite qui l'a demandée, puis la réponse.
type Answer = (u64, Update);

impl Browser {
    fn new(fs: Arc<dyn Files>) -> Self {
        Self {
            fs,
            path: String::new(),
            all: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            hidden: false,
            terminal: false,
            sort: (Column::Name, false),
            typed: String::new(),
            status: String::new(),
            visit: 0,
            tasks: Vec::new(),
            results: channel(),
        }
    }
    fn spawn(
        &mut self,
        host: &Host,
        label: &str,
        work: impl Future<Output = Work> + Send + 'static,
    ) {
        self.status = label.into();
        let (send, ctx, visit) = (self.results.0.clone(), host.ctx.clone(), self.visit);
        let task = host.runtime.spawn(async move {
            let update = work.await.unwrap_or_else(|e| Update {
                problem: Some(e.to_string()),
                ..Default::default()
            });
            let _ = send.send((visit, update));
            ctx.request_repaint();
        });
        self.tasks.push(task.abort_handle());
    }
    pub fn open(&mut self, host: &Host, path: String) {
        self.visit += 1;
        let fs = self.fs.clone();
        self.spawn(host, "Lecture…", async move {
            Ok(Update {
                listing: Some(fs.list(&path).await?),
                ..Default::default()
            })
        });
    }
    fn refresh(&mut self, host: &Host) {
        if !self.path.is_empty() {
            self.open(host, self.path.clone());
        }
    }
    /// Modifie puis relit le dossier ; l'erreur éventuelle reste affichée.
    fn change<F: Future<Output = Result<(), Error>> + Send>(
        &mut self,
        host: &Host,
        label: &str,
        work: impl FnOnce(Arc<dyn Files>) -> F + Send + 'static,
    ) {
        let (fs, path) = (self.fs.clone(), self.path.clone());
        self.spawn(host, label, async move {
            let problem = work(fs.clone()).await.err().map(|e| e.to_string());
            Ok(Update {
                listing: fs.list(&path).await.ok(),
                problem,
                ..Default::default()
            })
        });
    }
    fn is_busy(&self) -> bool {
        self.tasks.iter().any(|t| !t.is_finished())
    }
    fn cancel(&mut self) {
        self.visit += 1;
        self.tasks.drain(..).for_each(|t| t.abort());
        self.status = "Opération annulée.".into();
    }
    /// Résultats arrivés. Rend le nouveau système de fichiers après un passage en administrateur.
    fn poll(&mut self) -> Option<Arc<dyn Files>> {
        let mut changed = None;
        while let Ok((visit, u)) = self.results.1.try_recv() {
            // « Lecture… » s'efface ; un résultat annoncé reste.
            if u.problem.is_some() || self.status.ends_with('…') {
                self.status = u.problem.unwrap_or_default();
            }
            if let Some(fs) = u.fs {
                self.fs = fs.clone();
                changed = Some(fs);
            }
            if let Some((path, files)) = u.listing
                && visit == self.visit
            {
                if path != self.path {
                    self.selected.clear();
                    self.anchor = None;
                    self.typed.clone_from(&path);
                }
                self.path = path;
                self.all = files;
                let all = &self.all;
                self.selected
                    .retain(|name| all.iter().any(|f| f.name == *name));
            }
        }
        self.tasks.retain(|t| !t.is_finished());
        changed
    }
    fn full(&self, f: &File) -> String {
        join(&self.path, &f.name)
    }
    fn picked(&self) -> Vec<File> {
        let shown = self.shown().into_iter();
        shown
            .filter(|f| self.selected.contains(&f.name))
            .cloned()
            .collect()
    }
    /// Dossiers d'abord, dans l'ordre de la colonne choisie.
    fn shown(&self) -> Vec<&File> {
        let mut list: Vec<_> = self
            .all
            .iter()
            .filter(|f| self.hidden || !f.hidden)
            .collect();
        let (column, down) = self.sort;
        list.sort_by(|a, b| {
            let order = match column {
                Column::Name => Ordering::Equal,
                Column::Size => a.size.cmp(&b.size),
                Column::Modified => a.modified.cmp(&b.modified),
                Column::Owner => a.owner.cmp(&b.owner),
                Column::Rights => a.mode.cmp(&b.mode),
            };
            let order = order.then_with(|| natural(&a.name, &b.name));
            let order = if down { order.reverse() } else { order };
            b.is_folder().cmp(&a.is_folder()).then(order)
        });
        list
    }
    fn fresh(&self, name: &str) -> Result<String, String> {
        if self.all.iter().any(|f| f.name == name) {
            return Err(format!("« {name} » existe déjà."));
        }
        match File::new(name, Type::File) {
            Some(_) => Ok(join(&self.path, name)),
            None => Err("Nom invalide.".into()),
        }
    }
}

/// « fichier 9 » avant « fichier 10 », sans tenir compte des majuscules.
fn natural(a: &str, b: &str) -> Ordering {
    let key = |s: &str| {
        let mut out: Vec<(u64, String)> = Vec::new();
        for c in s.to_lowercase().chars() {
            match (c.to_digit(10), out.last_mut()) {
                (Some(d), Some((n, text))) if text.is_empty() => {
                    *n = n.saturating_mul(10).saturating_add(d.into());
                }
                (Some(d), _) => out.push((d.into(), String::new())),
                (None, Some((_, text))) if !text.is_empty() => text.push(c),
                (None, _) => out.push((u64::MAX, c.into())),
            }
        }
        out
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

pub fn bytes(n: u64) -> String {
    let mut value = n as f64;
    if n < 1000 {
        return format!("{n} o");
    }
    for unit in ["ko", "Mo", "Go"] {
        value /= 1000.0;
        if value < 999.5 {
            let digits = usize::from(value < 9.95);
            return format!("{value:.digits$} {unit}").replace('.', ",");
        }
    }
    format!("{:.1} To", value / 1000.0).replace('.', ",")
}
fn duration(s: u64) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// Ce dont une action a besoin en dehors du panneau.
pub struct Host {
    pub ctx: egui::Context,
    pub runtime: Handle,
}

/// Fichiers d'un onglet. La file et les fichiers ouverts survivent à une reconnexion.
pub struct Panels {
    pub remote: Browser,
    pub local: Option<Browser>,
    services: Services,
    screen: Arc<dyn Screen>,
    queue: Arc<Queue>,
    edits: Arc<Edits>,
    /// Transferts finis lors de la dernière image.
    finished: usize,
}

impl Panels {
    /// `dual` : cet ordinateur à gauche, le serveur à droite.
    pub fn new(
        host: &Host,
        services: Services,
        fs: Arc<dyn Files>,
        screen: Arc<dyn Screen>,
        dual: bool,
    ) -> Self {
        let ctx = host.ctx.clone();
        let mut remote = Browser::new(fs);
        remote.terminal = !dual;
        remote.open(host, String::new());
        let local = dual.then(|| {
            let home = systeme::home();
            let path = panel_path(&home);
            let mut local = Browser::new(Arc::new(LocalFiles { home }));
            local.open(host, path);
            local
        });
        Self {
            remote,
            local,
            services,
            screen,
            queue: Queue::new(host.runtime.clone()),
            edits: Edits::new(host.runtime.clone(), move || ctx.request_repaint()),
            finished: 0,
        }
    }
    pub fn reconnect(
        &mut self,
        host: &Host,
        services: Services,
        fs: Arc<dyn Files>,
        screen: Arc<dyn Screen>,
    ) {
        self.services = services;
        self.screen = screen;
        self.adopt(&fs, false);
        self.remote.fs = fs;
        self.remote.open(host, self.remote.path.clone());
    }
    fn adopt(&self, fs: &Arc<dyn Files>, sudo: bool) {
        self.queue.reconnect(fs);
        self.edits.reconnect(fs, sudo);
    }
    fn is_sudo(&self) -> bool {
        self.remote.fs.label() == "sudo"
    }
    pub fn is_transferring(&self) -> bool {
        self.queue.is_active()
    }
    pub fn unsent(&self) -> usize {
        self.edits.list().iter().filter(|e| e.is_dirty()).count()
    }
    fn side(&mut self, local: bool) -> &mut Browser {
        match &mut self.local {
            Some(l) if local => l,
            _ => &mut self.remote,
        }
    }

    /// À chaque image : réponses arrivées, dossiers à relire.
    pub fn tick(&mut self, host: &Host) {
        if let Some(fs) = self.remote.poll()
            && fs.label() == "sudo"
        {
            self.adopt(&fs, true);
        }
        if let Some(l) = &mut self.local {
            l.poll();
        }
        let done = self.queue.items();
        let done = done.iter().filter(|t| t.view().state == State::Done);
        let done = done.count();
        if done > self.finished {
            self.remote.refresh(host);
            if let Some(l) = &mut self.local {
                l.refresh(host);
            }
        }
        self.finished = done;
        if let Some(name) = self.edits.saved() {
            self.remote.refresh(host);
            self.remote.status = format!("« {name} » enregistré sur le serveur.");
        }
        if self.queue.is_working() {
            let soon = std::time::Duration::from_millis(400);
            host.ctx.request_repaint_after(soon);
        }
    }

    /// `write` : écrit dans le terminal de l'onglet. Rend une fenêtre à ouvrir, s'il en faut une.
    pub fn act(
        &mut self,
        host: &Host,
        (tab, local): (u64, bool),
        cmd: Cmd,
        write: impl FnOnce(String),
    ) -> Option<Dialog> {
        let ask = |title: String, detail: String, action: &str, then: Cmd| {
            Some(Dialog::Confirm {
                title,
                detail,
                action: action.into(),
                then: Box::new(Action::Files(tab, local, then)),
            })
        };
        let names = |f: &[File]| f.iter().map(|f| &*f.name).collect::<Vec<_>>().join("\n");
        let sudo = self.is_sudo();
        match cmd {
            Cmd::Open(path) => {
                let b = self.side(local);
                // Ce qui est tapé peut être relatif au dossier affiché.
                let path = match path.trim() {
                    p if p.is_empty() || p.starts_with('/') || p.starts_with('~') => p.into(),
                    p if cfg!(windows) && local => panel_path(Path::new(p)),
                    p => normalize(&join(&b.path, p)),
                };
                let path = match path.strip_prefix('~') {
                    Some(rest) if local => format!("{}{rest}", panel_path(&systeme::home())),
                    Some("" | "/") => String::new(),
                    _ => path,
                };
                b.open(host, path);
            }
            Cmd::Enter(f) if f.kind == Type::Link => {
                let b = self.side(local);
                b.visit += 1;
                let (fs, path) = (b.fs.clone(), b.full(&f));
                let missing = format!(
                    "« {} » n'est pas un dossier. Clic droit pour le modifier.",
                    f.name
                );
                b.spawn(host, "Lecture…", async move {
                    let listing = fs.list(&path).await.map_err(|_| missing)?;
                    Ok(Update {
                        listing: Some(listing),
                        ..Default::default()
                    })
                });
            }
            Cmd::Enter(f) => {
                let path = self.side(local).full(&f);
                if f.is_folder() {
                    self.side(local).open(host, path);
                } else if local {
                    if let Err(e) = systeme::system().reveal(&local_path(&path)) {
                        self.side(local).status = e.to_string();
                    }
                } else {
                    return self.act(host, (tab, local), Cmd::Edit(f), write);
                }
            }
            Cmd::Edit(f) => {
                if !matches!(f.kind, Type::File | Type::Link) {
                    self.side(local).status = "Seul un fichier ordinaire peut être modifié.".into();
                } else if f.size > LARGE && !local {
                    let detail = format!(
                        "« {} » fait {}. Il sera téléchargé puis renvoyé en entier, et l'éditeur peut devenir lent.",
                        f.name,
                        bytes(f.size)
                    );
                    let title = "Ouvrir ce gros fichier ?".into();
                    return ask(title, detail, "Ouvrir", Cmd::EditNow(f));
                } else {
                    return self.act(host, (tab, local), Cmd::EditNow(f), write);
                }
            }
            Cmd::EditNow(f) => {
                let edits = self.edits.clone();
                let b = self.side(local);
                let (fs, path) = (b.fs.clone(), b.full(&f));
                b.spawn(host, "Ouverture…", async move {
                    // Toujours un éditeur de texte : ne jamais lancer un programme venu du serveur.
                    let open = |p: PathBuf| {
                        tokio::task::spawn_blocking(move || systeme::system().edit(&p))
                    };
                    if local {
                        open(local_path(&path)).await??;
                    } else {
                        let e = edits.open(fs, path, sudo).await?;
                        if let Err(why) = open(e.local.clone()).await? {
                            edits.close(&e);
                            return Err(why.into());
                        }
                    }
                    Ok(Update::default())
                });
            }
            Cmd::PickUpload => {
                // Le sélecteur du Mac accepte fichiers et dossiers ensemble ; les autres systèmes, non.
                let d = rfd::FileDialog::new().set_title("Envoyer dans ce dossier");
                #[cfg(target_os = "macos")]
                let picked = d.pick_files_or_folders();
                #[cfg(not(target_os = "macos"))]
                let picked = d.pick_files();
                if let Some(paths) = picked {
                    return self.act(host, (tab, local), Cmd::Upload(paths), write);
                }
            }
            Cmd::Upload(paths) => {
                let clash: Vec<_> = paths
                    .iter()
                    .filter_map(|p| p.file_name()?.to_str())
                    .filter(|n| self.remote.all.iter().any(|f| f.name == *n))
                    .collect();
                if !clash.is_empty() {
                    let title = "Remplacer sur le serveur ?".into();
                    let detail = clash.join("\n");
                    return ask(title, detail, "Remplacer", Cmd::UploadNow(paths));
                }
                return self.act(host, (tab, local), Cmd::UploadNow(paths), write);
            }
            Cmd::UploadNow(paths) => {
                if self.remote.path.is_empty() {
                    self.remote.status = "Le dossier du serveur n'est pas encore ouvert.".into();
                    return None;
                }
                let (dir, fs) = (&self.remote.path, &self.remote.fs);
                self.queue.add(
                    paths
                        .into_iter()
                        .filter_map(|p| Transfer::upload(p, dir, fs)),
                );
            }
            Cmd::PickDownload(files) => {
                let d = rfd::FileDialog::new().set_title("Télécharger dans…");
                if let Some(dir) = d.set_directory(systeme::home()).pick_folder() {
                    return self.act(host, (tab, local), Cmd::Download(files, dir), write);
                }
            }
            Cmd::Download(files, dir) => {
                let clash: Vec<_> = files
                    .iter()
                    .filter(|f| dir.join(local_name(&f.name)).exists())
                    .cloned()
                    .collect();
                if !clash.is_empty() {
                    let title = "Remplacer sur cet ordinateur ?".into();
                    let then = Cmd::DownloadNow(files, dir);
                    return ask(title, names(&clash), "Remplacer", then);
                }
                return self.act(host, (tab, local), Cmd::DownloadNow(files, dir), write);
            }
            Cmd::DownloadNow(files, dir) => {
                let (from, fs) = (&self.remote.path, &self.remote.fs);
                let new = files
                    .into_iter()
                    .map(|f| Transfer::download(f, from, &dir, fs));
                self.queue.add(new);
            }
            Cmd::Ask(what) => {
                let text = match &what {
                    Prompt::Rename(f) => f.name.clone(),
                    Prompt::Mode(f) => format!("{:o}", f.mode.unwrap_or(0o644)),
                    _ => String::new(),
                };
                return Some(Dialog::Files(tab, local, what, text));
            }
            Cmd::Answer(what, text) => {
                let b = self.side(local);
                let text = text.trim();
                let target = match &what {
                    Prompt::Mode(f) => Ok(b.full(f)),
                    _ => b.fresh(text),
                };
                let target = match target {
                    Ok(t) => t,
                    Err(e) => {
                        b.status = e;
                        return None;
                    }
                };
                match what {
                    Prompt::Folder => b.change(host, "Création…", |fs| async move {
                        fs.make_folder(&target).await
                    }),
                    Prompt::File => b.change(host, "Création…", |fs| async move {
                        let empty = Empty::new()?;
                        let zero = Default::default();
                        fs.write(&empty.0, &target, 0, &zero).await
                    }),
                    Prompt::Rename(f) => {
                        let from = b.full(&f);
                        b.change(host, "Renommage…", |fs| async move {
                            fs.rename(&from, &target).await
                        });
                    }
                    Prompt::Mode(_) => match u32::from_str_radix(text, 8) {
                        Ok(mode) if matches!(text.len(), 3 | 4) => {
                            b.change(host, "Permissions…", move |fs| async move {
                                fs.chmod(&target, mode).await
                            });
                        }
                        _ => b.status = "Mode octal attendu, par exemple 644.".into(),
                    },
                }
            }
            Cmd::Delete(files) => {
                let folders = files.iter().filter(|f| f.is_folder()).count();
                let mut detail = names(&files);
                if !local {
                    if folders > 0 {
                        detail += &format!("\n\n{folders} dossier(s) avec tout leur contenu.");
                    }
                    detail += "\n\nCette action est définitive.";
                }
                let title = if local {
                    "Mettre à la corbeille ?"
                } else if sudo {
                    "Supprimer du serveur en tant qu'administrateur ?"
                } else {
                    "Supprimer du serveur ?"
                };
                return ask(title.into(), detail, "Supprimer", Cmd::DeleteNow(files));
            }
            Cmd::DeleteNow(files) => {
                let b = self.side(local);
                let paths: Vec<_> = files.iter().map(|f| (b.full(f), f.is_folder())).collect();
                b.change(host, "Suppression…", |fs| async move {
                    for (path, folder) in paths {
                        fs.remove(&path, folder).await?;
                    }
                    Ok(())
                });
            }
            Cmd::WritePaths(files) => {
                let paths: Vec<_> = files.iter().map(|f| quote(&self.remote.full(f))).collect();
                write(paths.join(" "));
            }
            Cmd::Sudo if sudo => {
                if let Some(fs) = self.services.files.clone() {
                    self.remote.fs = fs;
                    // Le dossier affiché peut être interdit sans les droits de root.
                    let (fs, path) = (self.remote.fs.clone(), self.remote.path.clone());
                    self.remote.visit += 1;
                    self.remote.spawn(host, "Lecture…", async move {
                        let listing = match fs.list(&path).await {
                            Ok(l) => l,
                            Err(_) => fs.list("").await?,
                        };
                        Ok(Update {
                            listing: Some(listing),
                            ..Default::default()
                        })
                    });
                }
            }
            Cmd::Sudo => {
                let (Some(ssh), screen) = (self.services.ssh.clone(), self.screen.clone()) else {
                    return None;
                };
                let path = self.remote.path.clone();
                self.remote.spawn(host, "Vérification…", async move {
                    let fs: Arc<dyn Files> = Arc::new(Sudo::open(ssh, &*screen).await?);
                    Ok(Update {
                        listing: Some(fs.list(&path).await?),
                        fs: Some(fs),
                        ..Default::default()
                    })
                });
            }
            Cmd::Send(e, true) => self.edits.send(&e, true),
            Cmd::Send(e, false) => {
                if e.failure().is_some_and(|f| f.conflict) {
                    let detail = format!(
                        "« {} » a changé sur le serveur depuis que vous l'avez ouvert. Ces changements seront perdus.",
                        e.name
                    );
                    let title = "Écraser la version du serveur ?".into();
                    return ask(title, detail, "Écraser", Cmd::Send(e, true));
                }
                self.edits.send(&e, false);
            }
            Cmd::CloseEdit(e) => {
                if e.is_dirty() {
                    let title = format!("Abandonner les modifications de « {} » ?", e.name);
                    let detail = "Elles n'ont pas été renvoyées au serveur et la copie de cet ordinateur sera effacée.";
                    return ask(title, detail.into(), "Abandonner", Cmd::CloseEditNow(e));
                }
                self.edits.close(&e);
            }
            Cmd::CloseEditNow(e) => self.edits.close(&e),
        }
        None
    }

    // MARK: affichage

    /// Deux panneaux : cet ordinateur à gauche, le serveur à droite.
    pub fn dual(&mut self, ui: &mut Ui, tab: u64, title: &str, todo: &mut Vec<Action>) {
        let whole = ui.max_rect();
        let bottom = self.bottom_height().min(whole.height() * 0.45);
        let top = whole.with_max_y(whole.bottom() - bottom);
        let middle = 44.0;
        let width = (top.width() - middle) / 2.0;
        let left = top.with_max_x(top.left() + width);
        let right = top.with_min_x(top.right() - width);
        let mut part = |rect: Rect, id: &str, show: &mut dyn FnMut(&mut Ui)| {
            let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            show(&mut child);
        };
        let modes = (false, self.is_sudo());
        if let Some(l) = &mut self.local {
            part(left, "local", &mut |ui| {
                panel(ui, l, (tab, true), modes, "Cet ordinateur", todo);
            });
        }
        let modes = (self.services.ssh.is_some(), modes.1);
        part(right, "distant", &mut |ui| {
            panel(ui, &mut self.remote, (tab, false), modes, title, todo);
        });
        let Some(l) = &self.local else { return };
        let (send, get) = (l.picked(), self.remote.picked());
        let between = Rect::from_center_size(top.center(), vec2(32.0, 76.0));
        part(between, "sens", &mut |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if tool(
                ui,
                "#arrow.right vert",
                "Envoyer vers le serveur",
                !send.is_empty(),
            ) {
                let paths = send.iter().map(|f| local_path(&l.full(f))).collect();
                todo.push(Action::Files(tab, false, Cmd::Upload(paths)));
            }
            if tool(
                ui,
                "#arrow.left bleu",
                "Copier sur cet ordinateur",
                !get.is_empty(),
            ) {
                let cmd = Cmd::Download(get.clone(), local_path(&l.path));
                todo.push(Action::Files(tab, false, cmd));
            }
        });
        if bottom > 0.0 {
            let rect = whole.with_min_y(top.bottom());
            part(rect, "suivi", &mut |ui| self.bottom(ui, tab, todo));
        }
    }

    /// Panneau du serveur seul, dans la barre latérale.
    pub fn single(&mut self, ui: &mut Ui, tab: u64, follow: &mut bool, todo: &mut Vec<Action>) {
        let whole = ui.available_rect_before_wrap();
        let bottom = self.bottom_height().min(whole.height() * 0.5);
        let line = 24.0;
        let split = whole.bottom() - bottom - line;
        let mut part = |rect: Rect, id: &str, show: &mut dyn FnMut(&mut Ui)| {
            let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            show(&mut child);
        };
        let modes = (self.services.ssh.is_some(), self.is_sudo());
        part(whole.with_max_y(split), "distant", &mut |ui| {
            panel(ui, &mut self.remote, (tab, false), modes, "", todo);
        });
        let rest = whole.with_min_y(split + line);
        if bottom > 0.0 {
            part(rest, "suivi", &mut |ui| self.bottom(ui, tab, todo));
        }
        let row = whole.with_min_y(split).with_max_y(split + line);
        part(row, "suivre", &mut |ui| {
            ui.checkbox(follow, "Suivre le dossier du terminal")
                .on_hover_text(
                    "Fonctionne si le shell du serveur annonce son dossier (séquence OSC 7)",
                );
        });
        ui.advance_cursor_after_rect(whole);
    }

    fn bottom_height(&self) -> f32 {
        let edits = self.edits.list();
        let failed = edits.iter().filter(|e| e.failure().is_some()).count();
        let edits = edits.len() as f32 * 26.0 + failed as f32 * 62.0;
        let transfers = self.queue.items().len();
        let transfers = if transfers > 0 {
            30.0 + 46.0 * transfers.min(4) as f32
        } else {
            0.0
        };
        if edits + transfers > 0.0 {
            edits + transfers + 14.0
        } else {
            0.0
        }
    }

    fn bottom(&mut self, ui: &mut Ui, tab: u64, todo: &mut Vec<Action>) {
        ui.separator();
        ScrollArea::vertical()
            .id_salt("suivi")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for e in self.edits.list() {
                    edit(ui, &e, tab, todo);
                }
                let items = self.queue.items();
                if items.is_empty() {
                    return;
                }
                ui.horizontal(|ui| {
                    ui.strong("Transferts");
                    let held = |s| matches!(s, State::Paused | State::Failed(_));
                    if items.iter().any(|t| held(t.view().state))
                        && ui.small_button("Tout reprendre").clicked()
                    {
                        self.queue.resume_all();
                    }
                    if items.iter().any(|t| t.is_finished())
                        && ui.small_button("Effacer les terminés").clicked()
                    {
                        self.queue.clear();
                    }
                });
                // Ceux qui restent à faire d'abord, puis les derniers finis.
                let (over, active): (Vec<_>, Vec<_>) =
                    items.into_iter().partition(|t| t.is_finished());
                for t in active.iter().chain(over.iter().rev()) {
                    transfer(ui, &self.queue, t);
                }
            });
    }
}

impl Drop for Panels {
    fn drop(&mut self) {
        self.queue.abandon();
        self.edits.finish();
    }
}

/// Fichier vide de cet ordinateur, le temps d'en créer un sur le serveur.
struct Empty(PathBuf);
impl Empty {
    fn new() -> std::io::Result<Self> {
        let name = format!("passerelle-vide-{}", coeur::session::new_id());
        let path = std::env::temp_dir().join(name);
        std::fs::File::create_new(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Empty {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn tool(ui: &mut Ui, icon: &str, label: &str, on: bool) -> bool {
    let sense = if on { Sense::click() } else { Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(vec2(23.0, 25.0), sense);
    tile(ui, rect, &r, false, false);
    let mut p = ui.painter().clone();
    if !on {
        p.multiply_opacity(0.35);
    }
    art::paint(&p, rect.shrink(3.0), icon);
    name(&r, label, false);
    r.on_hover_text(label).clicked()
}

fn edit(ui: &mut Ui, e: &Arc<Edit>, tab: u64, todo: &mut Vec<Action>) {
    let failure = e.failure();
    let mut push = |cmd| todo.push(Action::Files(tab, false, cmd));
    ui.push_id(&e.remote, |ui| {
        ui.add_enabled_ui(!e.is_sending(), |ui| {
            ui.horizontal_wrapped(|ui| {
                art::icon(ui, if failure.is_some() { "⚠️" } else { "📝" }, 16.0);
                ui.label(&e.name).on_hover_text(&e.remote);
                if e.sudo {
                    ui.small(RichText::new("sudo").color(ui.visuals().error_fg_color));
                }
                if let Some(f) = &failure {
                    let label = if f.conflict { "Écraser" } else { "Réessayer" };
                    if ui.small_button(label).clicked() {
                        push(Cmd::Send(e.clone(), false));
                    }
                    if ui.small_button("Voir ma copie").clicked() {
                        let _ = systeme::system().reveal(&e.local);
                    }
                }
                let close = ui.small_button("Fermer");
                if close.on_hover_text("Ne plus renvoyer ce fichier").clicked() {
                    push(Cmd::CloseEdit(e.clone()));
                }
            });
        });
        if let Some(f) = failure {
            ui.add(egui::Label::new(RichText::new(f.text).small().color(ORANGE)).wrap());
        }
    });
}

const ORANGE: Color32 = Color32::from_rgb(226, 134, 30);

fn transfer(ui: &mut Ui, queue: &Arc<Queue>, t: &Arc<Transfer>) {
    let v = t.view();
    let amount = v.total.map_or("Préparation…".into(), |total| {
        format!("{} sur {}", bytes(v.done.min(total)), bytes(total))
    });
    let (icon, detail) = match &v.state {
        State::Waiting => ("", "En attente".into()),
        State::Paused if v.total.is_none() => ("", "En pause".into()),
        State::Paused => ("", format!("En pause · {amount}")),
        State::Done => ("✅", format!("Terminé · {}", bytes(v.total.unwrap_or(0)))),
        State::Cancelled if v.note.is_empty() => ("⛔", "Annulé".into()),
        State::Cancelled => ("⛔", format!("Annulé. {}", v.note)),
        State::Failed(why) => ("⚠️", why.clone()),
        State::Running => {
            let mut text = amount;
            if v.speed >= 1.0 {
                text += &format!(" · {}/s", bytes(v.speed as u64));
                let left = v.total.unwrap_or(0).saturating_sub(v.done) as f64 / v.speed;
                text += &format!(" · reste {}", duration(left.ceil() as u64));
            }
            ("", text)
        }
    };
    let icon = match (icon, t.upload) {
        ("", true) => "#arrow.up orange",
        ("", false) => "#arrow.down bleu",
        _ => icon,
    };
    ui.push_id(Arc::as_ptr(t), |ui| {
        ui.horizontal(|ui| {
            art::icon(ui, icon, 18.0);
            let buttons = if t.is_finished() { 0.0 } else { 58.0 };
            let width = (ui.available_width() - buttons).max(60.0);
            ui.allocate_ui(vec2(width, 40.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.set_width(width);
                    ui.add(egui::Label::new(&t.name).truncate())
                        .on_hover_text(&t.destination);
                    if !t.is_finished() {
                        let total = v.total.unwrap_or(0).max(1);
                        let part = (v.done as f32 / total as f32).min(1.0);
                        ui.add(ProgressBar::new(part).desired_height(5.0).fill(ACCENT));
                    }
                    let failed = matches!(v.state, State::Failed(_)) || !v.note.is_empty();
                    let color = if failed {
                        ORANGE
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    let text = RichText::new(&detail).small().color(color);
                    ui.add(egui::Label::new(text).truncate())
                        .on_hover_text(&detail);
                });
            });
            if t.is_finished() {
                return;
            }
            if matches!(v.state, State::Running | State::Waiting) {
                if tool(ui, "#pause.fill gris", "Mettre en pause", true) {
                    t.pause();
                }
            } else if tool(ui, "#play.fill vert", "Reprendre", true) {
                queue.resume(t);
            }
            if tool(ui, "#xmark rouge", "Annuler le transfert", true) {
                queue.cancel(t);
            }
        });
    });
}

fn icon(f: &File) -> &'static str {
    match f.kind {
        Type::Folder => "dossier",
        Type::Link => "🔗",
        Type::Other => "#cpu gris",
        Type::File => {
            let end = f.name.rsplit_once('.').map_or("", |e| e.1).to_lowercase();
            match &*end {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" => "🖼️",
                "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tar" | "deb"
                | "rpm" => "📦",
                "mp3" | "wav" | "flac" | "ogg" | "m4a" => "🎵",
                "mp4" | "mkv" | "mov" | "avi" | "webm" => "🎬",
                "sh" | "py" | "rs" | "js" | "ts" | "c" | "h" | "go" | "pl" | "rb" | "php" => "📜",
                "conf" | "cfg" | "ini" | "yml" | "yaml" | "toml" | "json" | "service" => "⚙️",
                "pem" | "key" | "crt" | "pub" => "🔑",
                _ if f.mode.is_some_and(|m| m & 0o111 != 0) => "🚀",
                _ => "📄",
            }
        }
    }
}

/// `can_sudo`, `is_sudo` : mode administrateur possible, en cours.
fn panel(
    ui: &mut Ui,
    b: &mut Browser,
    (tab, local): (u64, bool),
    (can_sudo, is_sudo): (bool, bool),
    title: &str,
    todo: &mut Vec<Action>,
) {
    ui.spacing_mut().item_spacing = vec2(1.0, 3.0);
    let picked = b.picked();
    let mut push = |cmd| todo.push(Action::Files(tab, local, cmd));
    if !title.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        let ink = ui.visuals().strong_text_color();
        ui.painter()
            .rect_filled(rect, 5.0, ink.gamma_multiply(0.06));
        ui.painter().with_clip_rect(rect).text(
            rect.center(),
            Align2::CENTER_CENTER,
            title,
            FontId::proportional(12.5),
            ink,
        );
    }
    ui.horizontal_wrapped(|ui| {
        if tool(ui, "#arrow.up vert", "Dossier parent", b.path != "/") {
            push(Cmd::Open("..".into()));
        }
        if !local {
            let some = !picked.is_empty();
            if tool(
                ui,
                "#arrow.down.to.line bleu",
                "Télécharger la sélection",
                some,
            ) {
                push(Cmd::PickDownload(picked.clone()));
            }
            if tool(
                ui,
                "#arrow.up.to.line orange",
                "Envoyer dans ce dossier",
                true,
            ) {
                push(Cmd::PickUpload);
            }
        }
        if tool(ui, "#arrow.clockwise cyan", "Actualiser", true) {
            push(Cmd::Open(b.path.clone()));
        }
        if tool(ui, "dossier+#plus vert", "Nouveau dossier", true) {
            push(Cmd::Ask(Prompt::Folder));
        }
        if tool(ui, "📄+#plus vert", "Nouveau fichier", true) {
            push(Cmd::Ask(Prompt::File));
        }
        if tool(
            ui,
            "#xmark rouge",
            "Supprimer la sélection",
            !picked.is_empty(),
        ) {
            push(Cmd::Delete(picked.clone()));
        }
        let (eye, label) = if b.hidden {
            ("#eye.fill bleu", "Masquer les fichiers cachés")
        } else {
            ("#eye.fill gris", "Afficher les fichiers cachés")
        };
        if tool(ui, eye, label, true) {
            b.hidden = !b.hidden;
        }
        if can_sudo {
            let (lock, label) = if is_sudo {
                ("🔓", "Quitter le mode administrateur")
            } else {
                ("🔒", "Mode administrateur (sudo)")
            };
            if tool(ui, lock, label, true) {
                push(Cmd::Sudo);
            }
        }
        if b.is_busy() {
            ui.add(egui::Spinner::new().size(16.0));
            if tool(ui, "⛔", "Annuler l'opération", true) {
                b.cancel();
            }
        }
    });
    let r = ui.add(
        TextEdit::singleline(&mut b.typed)
            .hint_text("Dossier")
            .desired_width(f32::INFINITY),
    );
    if r.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            push(Cmd::Open(b.typed.clone()));
        } else {
            b.typed.clone_from(&b.path);
        }
    }
    if is_sudo && !local {
        let text = "Mode administrateur : tout se fait avec les droits de root.";
        let red = ui.visuals().error_fg_color;
        egui::Frame::new()
            .fill(red.gamma_multiply(0.15))
            .corner_radius(5)
            .inner_margin(5)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(text).small().color(red)).wrap());
            });
    }
    let status = if b.status.is_empty() { 0.0 } else { 36.0 };
    let height = (ui.available_height() - status).max(60.0);
    ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
        ui.set_min_height(height);
        table(ui, b, local, &mut push);
    });
    if !b.status.is_empty() {
        ScrollArea::vertical().id_salt("message").show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&b.status).small()).wrap());
        });
    }
}

const LINE: f32 = 22.0;
const COLUMNS: [(Column, &str, f32); 5] = [
    (Column::Name, "Nom", 130.0),
    (Column::Size, "Taille", 66.0),
    (Column::Modified, "Modifié", 108.0),
    (Column::Owner, "Propriétaire", 72.0),
    (Column::Rights, "Droits", 74.0),
];

fn table(ui: &mut Ui, b: &mut Browser, local: bool, push: &mut dyn FnMut(Cmd)) {
    // Pas de colonne vide : S3 n'a ni propriétaire ni droits.
    let owners = b.all.iter().any(|f| !f.owner.is_empty());
    let modes = b.all.iter().any(|f| f.mode.is_some());
    let columns: Vec<_> = COLUMNS
        .into_iter()
        .filter(|c| c.0 != Column::Owner || owners)
        .filter(|c| c.0 != Column::Rights || modes)
        .collect();
    let others: f32 = columns[1..].iter().map(|c| c.2).sum();
    let first = (ui.available_width() - others - 14.0).max(columns[0].2);
    let widths: Vec<f32> = std::iter::once(first)
        .chain(columns[1..].iter().map(|c| c.2))
        .collect();
    let total: f32 = widths.iter().sum();
    ScrollArea::horizontal()
        .id_salt("largeur")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.horizontal(|ui| {
                for ((column, label, _), w) in columns.iter().zip(&widths) {
                    let (rect, r) = ui.allocate_exact_size(vec2(*w, 20.0), Sense::click());
                    tile(ui, rect, &r, false, false);
                    let mark = match b.sort {
                        (c, down) if c == *column => ["  ▴", "  ▾"][usize::from(down)],
                        _ => "",
                    };
                    ui.painter().with_clip_rect(rect).text(
                        rect.left_center() + vec2(6.0, 0.0),
                        Align2::LEFT_CENTER,
                        format!("{label}{mark}"),
                        FontId::proportional(11.5),
                        ui.visuals().weak_text_color(),
                    );
                    name(&r, &format!("Trier par {label}"), !mark.is_empty());
                    if r.clicked() {
                        b.sort = (*column, b.sort.0 == *column && !b.sort.1);
                    }
                }
            });
            let shown: Vec<File> = b.shown().into_iter().cloned().collect();
            ScrollArea::vertical()
                .id_salt("fichiers")
                .auto_shrink(false)
                .show_rows(ui, LINE, shown.len(), |ui, range| {
                    ui.set_width(total);
                    for f in &shown[range] {
                        line(ui, b, f, &shown, (&columns, &widths), local, push);
                    }
                    let rest = ui.available_rect_before_wrap();
                    if rest.height() > 1.0
                        && ui
                            .interact(rest, ui.scope_id().with("vide"), Sense::click())
                            .clicked()
                    {
                        b.selected.clear();
                    }
                });
        });
}

fn line(
    ui: &mut Ui,
    b: &mut Browser,
    f: &File,
    shown: &[File],
    (columns, widths): (&[(Column, &str, f32)], &[f32]),
    local: bool,
    push: &mut dyn FnMut(Cmd),
) {
    let (rect, r) = ui.allocate_exact_size(vec2(widths.iter().sum(), LINE), Sense::click());
    let on = b.selected.contains(&f.name);
    if on || r.hovered() {
        let fill = ACCENT.gamma_multiply(if on { 0.32 } else { 0.1 });
        ui.painter().rect_filled(rect, 4.0, fill);
    }
    if r.has_focus() {
        let pen = Stroke::new(1.5, ACCENT);
        ui.painter().rect_stroke(rect, 4.0, pen, StrokeKind::Inside);
    }
    let mut x = rect.left();
    let size = if f.is_folder() || f.kind == Type::Other {
        String::new()
    } else {
        bytes(f.size)
    };
    for ((column, ..), w) in columns.iter().zip(widths) {
        let text = match column {
            Column::Name => f.name.clone(),
            Column::Size => size.clone(),
            Column::Modified => f.date(),
            Column::Owner => f.owner.clone(),
            Column::Rights => f.rights(),
        };
        let first = *column == Column::Name;
        let mut cell = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(*w, LINE));
        x += w;
        cell = cell.shrink2(vec2(5.0, 0.0));
        if first {
            let at = Rect::from_center_size(cell.left_center() + vec2(8.0, 0.0), vec2(16.0, 16.0));
            art::paint(ui.painter(), at, icon(f));
            cell.min.x += 21.0;
        }
        let ink = if first {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let font = if *column == Column::Rights {
            FontId::monospace(10.5)
        } else {
            FontId::proportional(if first { 12.5 } else { 11.5 })
        };
        let mut job = egui::text::LayoutJob::simple_singleline(text, font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(cell.width());
        let galley = ui.painter().layout_job(job);
        let left = if *column == Column::Size {
            cell.right() - galley.size().x
        } else {
            cell.left()
        };
        let at = egui::pos2(left, cell.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, ink);
    }
    name(&r, &f.name, on);
    let keys = ui.input(|i| i.modifiers);
    if r.clicked() {
        let at = |n: &str| shown.iter().position(|f| f.name == n);
        let from = b.anchor.as_deref().and_then(at);
        if let (true, Some(a), Some(z)) = (keys.shift, from, at(&f.name)) {
            let range = &shown[a.min(z)..=a.max(z)];
            b.selected = range.iter().map(|f| f.name.clone()).collect();
        } else if keys.command {
            if !b.selected.remove(&f.name) {
                b.selected.insert(f.name.clone());
            }
            b.anchor = Some(f.name.clone());
        } else {
            b.selected = [f.name.clone()].into();
            b.anchor = Some(f.name.clone());
        }
    }
    if r.secondary_clicked() && !on {
        b.selected = [f.name.clone()].into();
        b.anchor = Some(f.name.clone());
    }
    if r.double_clicked() {
        push(Cmd::Enter(f.clone()));
    }
    r.context_menu(|ui| {
        let files = b.picked();
        if let [one] = &files[..] {
            if one.is_folder() {
                if ui.button("Ouvrir").clicked() {
                    push(Cmd::Enter(one.clone()));
                }
            } else if ui.button("Modifier").clicked() {
                push(Cmd::Edit(one.clone()));
            }
            if local && ui.button("Montrer dans son dossier").clicked() {
                let _ = systeme::system().reveal(&local_path(&b.full(one)));
            }
            if ui.button("Renommer…").clicked() {
                push(Cmd::Ask(Prompt::Rename(one.clone())));
            }
            if b.fs.has_modes() && ui.button("Permissions…").clicked() {
                push(Cmd::Ask(Prompt::Mode(one.clone())));
            }
        }
        if ui.button("Copier le chemin").clicked() {
            let paths: Vec<_> = files.iter().map(|f| b.full(f)).collect();
            ui.ctx().copy_text(paths.join("\n"));
        }
        if !local {
            if b.terminal && ui.button("Écrire le chemin dans le terminal").clicked() {
                push(Cmd::WritePaths(files.clone()));
            }
            if ui.button("Télécharger…").clicked() {
                push(Cmd::PickDownload(files.clone()));
            }
        }
        ui.separator();
        if ui.button("Supprimer…").clicked() {
            push(Cmd::Delete(files));
        }
    });
}

/// Question posée avant de créer, renommer ou changer les droits. `Some(true)` : validé.
pub fn prompt(ui: &mut Ui, what: &Prompt, text: &mut String) {
    let (title, hint) = match what {
        Prompt::Folder => ("Nouveau dossier".into(), "Nom"),
        Prompt::File => ("Nouveau fichier".into(), "Nom"),
        Prompt::Rename(f) => (format!("Renommer « {} »", f.name), "Nom"),
        Prompt::Mode(f) => (format!("Permissions de « {} »", f.name), "644"),
    };
    ui.heading(title);
    if matches!(what, Prompt::Mode(_)) {
        ui.label("En octal : 644 pour un fichier, 755 pour un dossier ou un programme.");
    }
    ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
        crate::dialogs::only_field(ui, text, hint);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_and_sizes() {
        let mut names = ["b10", "B9", "a", "2", "10", "b9.txt"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["2", "10", "a", "B9", "b9.txt", "b10"]);
        assert_eq!(bytes(999), "999 o");
        assert_eq!(bytes(1_250), "1,2 ko");
        assert_eq!(bytes(999_700), "1,0 Mo");
        assert_eq!(bytes(24_000_000_000), "24 Go");
        assert_eq!(duration(3_725), "1 h 02 min");
    }

    #[test]
    fn folders_first_and_late_answers_ignored() {
        let mut b = Browser::new(Arc::new(LocalFiles {
            home: PathBuf::new(),
        }));
        let file = |n: &str, kind, size| File {
            size,
            ..File::new(n, kind).unwrap()
        };
        let files = vec![
            file("grand", Type::File, 9),
            file(".caché", Type::File, 0),
            file("petit", Type::File, 1),
            file("dossier", Type::Folder, 0),
        ];
        let answer = |path: &str, files| Update {
            listing: Some((path.into(), files)),
            ..Default::default()
        };
        b.visit = 2;
        b.results.0.send((2, answer("/a", files))).unwrap();
        b.results.0.send((1, answer("/ancien", vec![]))).unwrap();
        b.poll();
        assert_eq!(b.path, "/a");
        let shown = |b: &Browser| b.shown().iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&b), ["dossier", "grand", "petit"]);
        b.sort = (Column::Size, false);
        assert_eq!(shown(&b), ["dossier", "petit", "grand"]);
        b.hidden = true;
        assert_eq!(shown(&b).len(), 4);
        assert!(b.fresh("petit").is_err() && b.fresh("a/b").is_err() && b.fresh("..").is_err());
        assert_eq!(b.fresh("neuf").unwrap(), "/a/neuf");
    }
}
