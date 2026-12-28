//! Listes JSON sur le disque. Aucun mot de passe n'y est écrit.
use crate::session::{from_json, new_id};
use regex::Regex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    io::Write,
    marker::PhantomData,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Macro {
    #[serde(default = "new_id")]
    pub id: String,
    pub name: String,
    pub text: String,
}

/// Le fichier existant est copié dans `backups` avant chaque modification ; une copie impossible arrête l'enregistrement.
pub struct Store<T> {
    path: PathBuf,
    backups: Option<PathBuf>,
    item: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned> Store<T> {
    pub fn new(path: impl Into<PathBuf>, backups: Option<PathBuf>) -> Self {
        Self {
            path: path.into(),
            backups,
            item: PhantomData,
        }
    }

    /// Fichier absent : liste vide. Fichier illisible : erreur, jamais une liste incomplète.
    pub fn load(&self) -> io::Result<Vec<T>> {
        match self.current()? {
            Some(data) => Ok(from_json(serde_json::from_slice(&data)?)?),
            None => Ok(Vec::new()),
        }
    }

    pub fn save(&self, items: &[T]) -> io::Result<()> {
        let new = to_pretty(&items)?;
        if let (Some(dir), Some(old)) = (&self.backups, self.current()?) {
            if old == new {
                return Ok(());
            }
            self.back_up(dir, &old)?;
        }
        write_private(&self.path, &new)
    }

    fn current(&self) -> io::Result<Option<Vec<u8>>> {
        match fs::read(&self.path) {
            Ok(data) => Ok(Some(data)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn back_up(&self, dir: &Path, old: &[u8]) -> io::Result<()> {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let now = stamp();
        write_private(&dir.join(format!("{stem} {now}.json")), old)?;
        let ours = Regex::new(&format!(
            r"^{} [0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}} [0-9.]{{12}}\.json$",
            regex::escape(&stem)
        ))
        .map_err(io::Error::other)?;
        let names = fs::read_dir(dir)?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| ours.is_match(n))
            .collect();
        for n in expired(names, stem.len() + 11) {
            // Une vieille copie de trop n'empêche pas d'enregistrer.
            let _ = fs::remove_file(dir.join(n));
        }
        Ok(())
    }
}

/// Date et heure locales, utilisables dans un nom de fichier.
pub fn stamp() -> String {
    chrono::Local::now()
        .format("%Y-%m-%d %H.%M.%S%.3f")
        .to_string()
}

/// Clés triées et fichier indenté, comme la 0.10.
pub(crate) fn to_pretty(v: &impl Serialize) -> serde_json::Result<Vec<u8>> {
    let v: Value = serde_json::to_value(v)?;
    serde_json::to_vec_pretty(&v)
}

/// Écrit à côté puis remplace : le fichier n'est jamais à moitié écrit, et seul son propriétaire peut le lire.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    // tempfile crée le fichier en 0600 sous Unix ; sous Windows, il hérite des droits du dossier personnel.
    let mut f = tempfile::Builder::new()
        .prefix(".passerelle-")
        .tempfile_in(dir)?;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}

/// À effacer : tout sauf les 30 dernières copies et la première de chacun des 30 derniers jours.
/// `day` : longueur de « nom AAAA-MM-JJ ».
fn expired(mut names: Vec<String>, day: usize) -> Vec<String> {
    names.sort();
    let mut days = BTreeMap::new();
    for n in &names {
        days.entry(&n[..day]).or_insert(n);
    }
    let keep: HashSet<String> = names
        .iter()
        .rev()
        .take(30)
        .chain(days.into_values().rev().take(30))
        .cloned()
        .collect();
    names.retain(|n| !keep.contains(n));
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn session(name: &str) -> Session {
        Session {
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn saves_with_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let (path, copies) = (
            tmp.path().join("a/sessions.json"),
            tmp.path().join("copies"),
        );
        let store = Store::<Session>::new(&path, Some(copies.clone()));
        assert!(store.load().unwrap().is_empty());
        store.save(&[session("é")]).unwrap();
        assert!(!copies.exists());
        let first = fs::read(&path).unwrap();
        let items = store.load().unwrap();
        store.save(&items).unwrap();
        assert!(!copies.exists(), "rien n'a changé : aucune copie");
        store.save(&[]).unwrap();
        let copy = fs::read_dir(&copies).unwrap().next().unwrap().unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), first);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        for (p, mode) in [(&path, 0o600), (&copy.path(), 0o600), (&copies, 0o700)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, mode);
        }
    }

    #[test]
    fn unreadable_file_is_an_error_and_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (path, copies) = (tmp.path().join("sessions.json"), tmp.path().join("copies"));
        let store = Store::<Session>::new(&path, Some(copies.clone()));
        for bad in [
            "{",
            "{}",
            r#"[{"kind":"?"}]"#,
            r#"[{"port":"22"}]"#,
            r#"[{"x11":"oui"}]"#,
            "[3]",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(store.load().is_err(), "{bad}");
        }
        store.save(&[]).unwrap();
        let copy = fs::read_dir(&copies).unwrap().next().unwrap().unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), b"[3]");
    }

    #[test]
    fn failed_backup_stops_the_save() {
        let tmp = tempfile::tempdir().unwrap();
        let (path, copies) = (tmp.path().join("sessions.json"), tmp.path().join("copies"));
        fs::write(&path, "[]").unwrap();
        fs::write(&copies, "un fichier à la place du dossier").unwrap();
        assert!(
            Store::new(&path, Some(copies))
                .save(&[session("n")])
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"[]");
    }

    #[test]
    fn old_backups_expire() {
        let name = |d: usize, i: usize| {
            format!(
                "s 2026-{:02}-{:02} 10.00.00.{i:03}.json",
                1 + d / 28,
                1 + d % 28
            )
        };
        // 40 jours d'une copie, puis 50 copies le même jour.
        let names: Vec<_> = (0..40)
            .map(|d| name(d, 0))
            .chain((0..50).map(|i| name(40, i)))
            .collect();
        let gone = expired(names.clone(), 12);
        // Restent : 30 dernières (jour 40), première du jour 40, et 29 jours précédents.
        assert_eq!(names.len() - gone.len(), 30 + 1 + 29);
        assert!(
            !gone.contains(&name(40, 0))
                && !gone.contains(&name(11, 0))
                && gone.contains(&name(10, 0))
        );
    }
}
