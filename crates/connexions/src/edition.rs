//! Fichiers distants ouverts dans un éditeur de cet ordinateur, renvoyés à chaque enregistrement.
//! La copie locale n'est effacée qu'une fois renvoyée.
use crate::{
    Error,
    fichiers::{Conflict, Files, fetch, local_name, random, split},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, SystemTime},
};
use tokio::{fs, runtime::Handle};

/// Au-delà, un éditeur de texte devient pénible : l'interface demande confirmation.
pub const LARGE: u64 = 20 << 20;

#[derive(Clone)]
pub struct Failure {
    pub text: String,
    pub conflict: bool,
}

struct State {
    fs: Arc<dyn Files>,
    sent: Option<SystemTime>,
    failed: Option<SystemTime>,
    failure: Option<Failure>,
    sending: bool,
}

pub struct Edit {
    pub name: String,
    pub remote: String,
    pub local: PathBuf,
    pub sudo: bool,
    folder: PathBuf,
    state: Mutex<State>,
}

impl Edit {
    fn modified(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.local).ok()?.modified().ok()
    }
    /// Vrai si l'éditeur a enregistré quelque chose que le serveur n'a pas.
    pub fn is_dirty(&self) -> bool {
        let m = self.modified();
        m.is_some() && m != self.state.lock().unwrap().sent
    }
    pub fn failure(&self) -> Option<Failure> {
        self.state.lock().unwrap().failure.clone()
    }
    pub fn is_sending(&self) -> bool {
        self.state.lock().unwrap().sending
    }

    async fn open(
        fs: Arc<dyn Files>,
        remote: String,
        sudo: bool,
        parent: &Path,
    ) -> Result<Self, Error> {
        let folder = parent.join(random());
        let name = split(&remote).1.to_string();
        let local = folder.join("copie").join(local_name(&name));
        let work = async {
            fs::create_dir(&folder).await?;
            fs::create_dir(folder.join("copie")).await?;
            fetch(&*fs, &remote, &local).await?;
            fs::copy(&local, folder.join("origine")).await?;
            Ok::<_, Error>(())
        };
        if let Err(e) = work.await {
            let _ = fs::remove_dir_all(&folder).await;
            return Err(e);
        }
        let edit = Self {
            name,
            remote,
            local,
            sudo,
            folder,
            state: Mutex::new(State {
                fs,
                sent: None,
                failed: None,
                failure: None,
                sending: false,
            }),
        };
        let now = edit.modified();
        edit.state.lock().unwrap().sent = now;
        Ok(edit)
    }

    /// Renvoie le fichier s'il a changé. Après un échec, attend un nouvel enregistrement ou `retry`.
    /// `force` : écrase une version plus récente du serveur. Vrai si le serveur a été mis à jour.
    async fn sync(&self, retry: bool, force: bool) -> bool {
        let Some(now) = self.modified() else {
            return false;
        };
        let fs = {
            let mut s = self.state.lock().unwrap();
            let again = retry || force;
            // L'éditeur écrit peut-être encore.
            let settled = now.elapsed().is_ok_and(|d| d > Duration::from_millis(300));
            if s.sending
                || s.sent == Some(now)
                || !again && s.failed == Some(now)
                || !again && !settled
            {
                return false;
            }
            if !s.fs.is_open() {
                s.failed = Some(now);
                s.failure = Some(Failure {
                    text: "La connexion est fermée. Reconnectez l'onglet puis réessayez.".into(),
                    conflict: false,
                });
                return false;
            }
            s.sending = true;
            s.fs.clone()
        };
        let (snapshot, original) = (self.folder.join("envoi"), self.folder.join("origine"));
        let result = async {
            fs::copy(&self.local, &snapshot).await?;
            if self.modified() != Some(now) {
                return Ok(None);
            }
            // Enregistré sans rien changer : le serveur n'a pas à le savoir.
            let changed = force || fs::read(&snapshot).await? != fs::read(&original).await?;
            if changed {
                fs.save(&snapshot, &self.remote, &original, force).await?;
                fs::rename(&snapshot, &original).await?;
            }
            Ok::<_, Error>(Some(changed))
        }
        .await;
        let mut s = self.state.lock().unwrap();
        s.sending = false;
        match result {
            Ok(None) => false,
            Ok(Some(changed)) => {
                (s.sent, s.failed, s.failure) = (Some(now), None, None);
                changed
            }
            Err(e) => {
                s.failed = Some(now);
                s.failure = Some(Failure {
                    conflict: e.is::<Conflict>(),
                    text: e.to_string(),
                });
                false
            }
        }
    }
}

/// Fichiers ouverts d'un onglet.
pub struct Edits {
    list: Mutex<Vec<Arc<Edit>>>,
    /// Dernier renvoi réussi, pour l'affichage.
    saved: Mutex<Option<String>>,
    folder: PathBuf,
    runtime: Handle,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Edits {
    /// `changed` : appelé quand il y a du nouveau à afficher.
    pub fn new(runtime: Handle, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let edits = Arc::new(Self {
            list: Mutex::default(),
            saved: Mutex::default(),
            folder: std::env::temp_dir().join(format!("passerelle-{}", random())),
            runtime: runtime.clone(),
            changed: Box::new(changed),
        });
        runtime.spawn(watch(Arc::downgrade(&edits)));
        edits
    }
    pub fn list(&self) -> Vec<Arc<Edit>> {
        self.list.lock().unwrap().clone()
    }
    /// Nom du fichier qui vient d'être renvoyé ; rendu une seule fois.
    pub fn saved(&self) -> Option<String> {
        self.saved.lock().unwrap().take()
    }
    /// Télécharge le fichier dans un dossier privé et rend cette copie.
    pub async fn open(
        &self,
        fs: Arc<dyn Files>,
        remote: String,
        sudo: bool,
    ) -> Result<Arc<Edit>, Error> {
        if self.list().iter().any(|e| e.remote == remote) {
            return Err(format!("« {} » est déjà ouvert.", split(&remote).1).into());
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(&self.folder).await?;
        let e = Arc::new(Edit::open(fs, remote, sudo, &self.folder).await?);
        self.list.lock().unwrap().push(e.clone());
        Ok(e)
    }
    /// Nouvel essai demandé par l'utilisateur.
    pub fn send(self: &Arc<Self>, e: &Arc<Edit>, force: bool) {
        let (edits, e) = (self.clone(), e.clone());
        self.runtime
            .spawn(async move { edits.sync(&e, true, force).await });
    }
    async fn sync(&self, e: &Edit, retry: bool, force: bool) {
        let before = e.failure().is_some();
        let sent = e.sync(retry, force).await;
        if sent {
            *self.saved.lock().unwrap() = Some(e.name.clone());
        }
        if sent || retry || before != e.failure().is_some() {
            (self.changed)();
        }
    }
    /// Ne plus suivre ce fichier : sa copie locale est effacée.
    pub fn close(&self, e: &Arc<Edit>) {
        self.list.lock().unwrap().retain(|o| !Arc::ptr_eq(o, e));
        let _ = std::fs::remove_dir_all(&e.folder);
    }
    /// Nouvelle connexion. `sudo` à part : ses fichiers ne passent que sur une connexion administrateur.
    pub fn reconnect(&self, fs: &Arc<dyn Files>, sudo: bool) {
        for e in self.list().iter().filter(|e| e.sudo == sudo) {
            e.state.lock().unwrap().fs = fs.clone();
        }
    }
    /// Fin de l'onglet. Une copie non renvoyée est gardée sur cet ordinateur.
    pub fn finish(&self) {
        for e in self.list().iter().filter(|e| !e.is_dirty()) {
            self.close(e);
        }
        // Échoue, volontairement, s'il reste une copie non renvoyée.
        let _ = std::fs::remove_dir(&self.folder);
    }
}

// shortcut: relève les dates chaque seconde ; passer aux notifications du système si beaucoup de fichiers sont ouverts.
async fn watch(edits: Weak<Edits>) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(edits) = edits.upgrade() else {
            return;
        };
        for e in edits.list() {
            edits.sync(&e, false, false).await;
        }
    }
}
