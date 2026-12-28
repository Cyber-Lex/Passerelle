//! Ce qui change d'un système à l'autre, derrière un même trait.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod trousseau;
#[cfg(target_os = "windows")]
mod windows;

use std::path::{Path, PathBuf};

/// Police à chasse fixe du système : fichier et numéro de la variante dans ce fichier.
pub struct Mono {
    pub regular: (PathBuf, u32),
    pub bold: (PathBuf, u32),
    pub italic: (PathBuf, u32),
}

pub trait System: Sync {
    /// Dossier des données d'application de l'utilisateur.
    fn data(&self) -> PathBuf;
    fn logs(&self) -> PathBuf;
    /// Données de la 0.10.
    fn old_data(&self) -> PathBuf {
        self.data().join("Passerelle")
    }
    /// Mot de passe enregistré par la 0.10.
    fn old_password(&self, id: &str) -> Result<Option<String>, String> {
        trousseau::read("Passerelle", id)
    }
    /// La première police présente est retenue ; aucune : celle d'egui.
    fn fonts(&self) -> Vec<Mono>;
    /// Police de l'interface ; absente : celle d'egui.
    fn interface_font(&self) -> Option<PathBuf> {
        None
    }
    /// Montre un fichier dans le gestionnaire de fichiers.
    fn reveal(&self, path: &Path) -> std::io::Result<()>;
    /// Ouvre un fichier dans l'éditeur de texte, sans jamais l'exécuter.
    fn edit(&self, path: &Path) -> std::io::Result<()>;
    /// Disposition du clavier, en identifiant Windows.
    fn keyboard(&self) -> u32 {
        0x040c
    }
    /// Dossier de l'écran X11 livré avec l'application ; absent : celui du système.
    fn x11(&self) -> Option<PathBuf> {
        None
    }
    /// Outils affichés dans le menu : nom, icône, commande.
    fn tools(&self) -> &'static [(&'static str, &'static str, &'static str)];
}

/// Lance `command` et rend son échec éventuel.
#[cfg(target_os = "macos")]
fn check(command: &mut std::process::Command) -> std::io::Result<()> {
    let out = command.output()?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(std::io::Error::other(why))
}

pub fn system() -> &'static dyn System {
    #[cfg(target_os = "macos")]
    return &macos::MacOs;
    #[cfg(target_os = "linux")]
    return &linux::Linux;
    #[cfg(target_os = "windows")]
    return &windows::Windows;
}

pub fn home() -> PathBuf {
    directories::BaseDirs::new().map_or_else(PathBuf::new, |d| d.home_dir().into())
}

/// Dossier d'essai, à la place des vraies données et du vrai trousseau.
fn trial() -> Option<PathBuf> {
    std::env::var_os("PASSERELLE_DONNEES").map(Into::into)
}

/// Données de la 0.20, à part de celles de la 0.10 : les deux versions peuvent servir en parallèle.
pub fn data() -> PathBuf {
    trial().unwrap_or_else(|| system().data().join("Passerelle 0.20"))
}

/// Données de la 0.10, seulement lues.
pub fn old_data() -> Option<PathBuf> {
    trial().is_none().then(|| system().old_data())
}

/// Journaux des sessions.
pub fn logs() -> PathBuf {
    trial().map_or_else(|| system().logs(), |d| d.join("journaux"))
}
