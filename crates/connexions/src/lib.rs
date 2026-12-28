//! Connexions, sans interface. Chaque protocole parle à l'écran par le trait `Screen` : en changer un ne touche pas l'application.
pub mod bureau;
pub mod cles;
pub mod console;
pub mod edition;
pub mod fichiers;
pub mod ftp;
mod h264;
mod image;
#[cfg_attr(windows, path = "partage_windows.rs")]
mod partage;
pub mod rdp;
mod relais;
pub mod reseau;
pub mod s3;
pub mod serveurs;
pub mod sftp;
pub mod shell;
pub mod ssh;
mod tls;
pub mod transferts;
pub mod tunnels;
pub mod vnc;
pub mod x11;

use fichiers::Files;
use std::sync::Arc;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Absente quand l'application est lancée depuis le Finder : les accents seraient perdus.
fn lang() -> String {
    std::env::var("LANG").unwrap_or_else(|_| "fr_FR.UTF-8".into())
}

/// De l'utilisateur vers le programme. Fermer l'émetteur met fin à la connexion.
pub enum Input {
    Bytes(Vec<u8>),
    Size(u16, u16),
}
pub type Inputs = UnboundedReceiver<Input>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Le programme s'est terminé de lui-même, par exemple après `exit`.
    Exited,
    /// Fin anormale ou à lire avant de fermer.
    Lost(String),
}

pub struct Field {
    pub label: String,
    pub secret: bool,
}

pub struct Question {
    pub title: String,
    pub detail: String,
    pub action: String,
    /// Vide : simple confirmation.
    pub fields: Vec<Field>,
    /// `None` : l'utilisateur renonce.
    pub reply: oneshot::Sender<Option<Vec<String>>>,
}

/// Ce qu'une connexion établie offre en plus du terminal.
#[derive(Default, Clone)]
pub struct Services {
    pub files: Option<Arc<dyn Files>>,
    /// Connexion SSH qui porte `files`, pour passer en administrateur.
    pub ssh: Option<Arc<ssh::Connection>>,
    pub tunnels: Option<Arc<tunnels::Tunnels>>,
    pub desktop: Option<Arc<dyn bureau::Desktop>>,
}

/// Lecture du mot de passe enregistré, faite hors de l'interface : le système peut interroger l'utilisateur.
pub type Secret = Box<dyn FnOnce() -> Result<Option<String>, String> + Send + Sync>;

/// Ce qu'un protocole annonce ou demande.
pub trait Screen: Send + Sync {
    fn output(&self, data: &[u8]);
    fn connected(&self, services: Services);
    fn ask(&self, question: Question);
    fn ended(&self, end: End);
    /// L'image d'un bureau a changé.
    fn refresh(&self) {}
}

async fn ask(
    screen: &dyn Screen,
    title: &str,
    detail: String,
    action: &str,
    fields: Vec<Field>,
) -> Option<Vec<String>> {
    let (reply, answer) = oneshot::channel();
    screen.ask(Question {
        title: title.into(),
        detail,
        action: action.into(),
        fields,
        reply,
    });
    answer.await.ok().flatten()
}

async fn ask_secret(screen: &dyn Screen, title: &str, detail: String) -> Result<String, Error> {
    let field = Field {
        label: title.into(),
        secret: true,
    };
    ask(screen, title, detail, "Se connecter", vec![field])
        .await
        .and_then(|mut a| a.pop())
        .ok_or_else(|| "Connexion annulée.".into())
}
