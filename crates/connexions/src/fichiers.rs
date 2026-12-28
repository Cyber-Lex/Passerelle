//! Ce que le panneau de fichiers sait faire, quel que soit le protocole. Les chemins sont absolus, séparés par « / ».
use crate::Error;
use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Folder,
    File,
    Link,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub name: String,
    pub kind: Type,
    /// Droits Unix (07777) ; absents si le serveur n'en donne pas.
    pub mode: Option<u32>,
    pub owner: String,
    pub group: String,
    pub size: u64,
    /// Secondes depuis 1970.
    pub modified: Option<i64>,
    pub hidden: bool,
}

impl File {
    /// Le nom vient du serveur : aucun séparateur de chemin accepté. Sur cet ordinateur, voir `local_name`.
    pub fn new(name: impl Into<String>, kind: Type) -> Option<Self> {
        let name = name.into();
        let safe = !matches!(name.as_str(), "" | "." | "..") && !name.contains(['/', '\0']);
        safe.then(|| Self {
            hidden: name.starts_with('.'),
            name,
            kind,
            mode: None,
            owner: String::new(),
            group: String::new(),
            size: 0,
            modified: None,
        })
    }
    pub fn is_folder(&self) -> bool {
        self.kind == Type::Folder
    }
    /// Change si le contenu a sans doute changé.
    pub(crate) fn version(&self) -> (u64, Option<i64>) {
        (self.size, self.modified)
    }
    /// « 27/12/2026 09:30 », à l'heure de cet ordinateur.
    pub fn date(&self) -> String {
        self.modified
            .and_then(|s| Local.timestamp_opt(s, 0).single())
            .map_or_else(String::new, |d| d.format("%d/%m/%Y %H:%M").to_string())
    }
    /// « drwxr-xr-x ».
    pub fn rights(&self) -> String {
        let Some(mode) = self.mode else {
            return String::new();
        };
        let first = match self.kind {
            Type::Folder => 'd',
            Type::Link => 'l',
            Type::File => '-',
            Type::Other => '?',
        };
        let mut out = String::from(first);
        for (i, c) in "rwxrwxrwx".chars().enumerate() {
            let on = mode & (0o400 >> i) != 0;
            let special = i % 3 == 2 && mode & (0o4000 >> (i / 3)) != 0;
            let mark = if i == 8 { 't' } else { 's' };
            out.push(match (special, on) {
                (true, true) => mark,
                (true, false) => mark.to_ascii_uppercase(),
                (false, true) => c,
                (false, false) => '-',
            });
        }
        out
    }

    /// Ligne « ls -l », ou celle d'un serveur FTP Windows : « 12-24-26  10:00AM  <DIR>  nom ».
    pub fn parse(line: &str) -> Option<Self> {
        Self::parse_unix(line).or_else(|| Self::parse_dos(line))
    }
    fn parse_unix(line: &str) -> Option<Self> {
        let mut rest = line;
        let mut next = || {
            rest = rest.trim_start_matches(' ');
            let (field, after) = rest.split_at(rest.find(' ')?);
            rest = after;
            Some(field)
        };
        let rights = next()?;
        if rights.len() < 10 || !rights.is_ascii() {
            return None;
        }
        let kind = match rights.as_bytes()[0] {
            b'd' => Type::Folder,
            b'-' => Type::File,
            b'l' => Type::Link,
            b'b' | b'c' | b'p' | b's' => Type::Other,
            _ => return None,
        };
        next()?;
        let (owner, group) = (next()?, next()?);
        let size = next()?;
        // Un périphérique a deux numéros à la place de sa taille.
        let size = if size.ends_with(',') {
            next()?;
            0
        } else {
            size.parse().ok()?
        };
        let date = next()?;
        let modified = match date.parse::<i64>() {
            // « ls --time-style=+%s ».
            Ok(seconds) if date.len() > 6 => Some(seconds),
            _ => date_from(date, next()?, next()?),
        };
        // Une seule espace, puis le nom tel quel ; « ls » y ajoute la cible d'un lien.
        let name = rest.strip_prefix(' ')?;
        let name = match kind {
            Type::Link => name.split(" -> ").next()?,
            _ => name,
        };
        Some(Self {
            mode: Some(octal(&rights.as_bytes()[1..10])),
            owner: owner.into(),
            group: group.into(),
            size,
            modified,
            ..Self::new(name, kind)?
        })
    }
    fn parse_dos(line: &str) -> Option<Self> {
        let (date, rest) = line.trim_start().split_once(' ')?;
        let (time, rest) = rest.trim_start().split_once(' ')?;
        let (size, name) = rest.trim_start().split_once(' ')?;
        let when = ["%m-%d-%y %I:%M%p", "%m-%d-%Y %I:%M%p", "%m-%d-%Y %H:%M"]
            .iter()
            .find_map(|f| {
                chrono::NaiveDateTime::parse_from_str(&format!("{date} {time}"), f).ok()
            })?;
        let folder = size == "<DIR>";
        Some(Self {
            size: if folder { 0 } else { size.parse().ok()? },
            modified: Local
                .from_local_datetime(&when)
                .earliest()
                .map(|d| d.timestamp()),
            ..Self::new(name.trim(), if folder { Type::Folder } else { Type::File })?
        })
    }
}

/// « Dec 27 10:14 » ou « Dec 27 2025 » : sans année, la dernière fois que ce jour est passé.
fn date_from(month: &str, day: &str, last: &str) -> Option<i64> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = 1 + months.iter().position(|m| *m == month)? as u32;
    let day = day.parse().ok()?;
    let now = Local::now();
    let at = |year, h, m| {
        let date = NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(h, m, 0)?;
        Local.from_local_datetime(&date).earliest()
    };
    let found = match last.split_once(':') {
        Some((h, m)) => {
            let (h, m) = (h.parse().ok()?, m.parse().ok()?);
            // Un jour de marge : le serveur n'est pas forcément dans le même fuseau.
            at(now.year(), h, m)
                .filter(|d| *d <= now + chrono::Duration::days(1))
                .or_else(|| at(now.year() - 1, h, m))?
        }
        None => at(last.parse().ok()?, 0, 0)?,
    };
    Some(found.timestamp())
}

/// « rwxr-sr-x » en nombre.
fn octal(m: &[u8]) -> u32 {
    let mut bits = 0;
    for (i, c) in m.iter().enumerate() {
        if !b"-ST".contains(c) {
            bits |= 0o400 >> i;
        }
        if b"sStT".contains(c) {
            bits |= 0o4000 >> (i / 3);
        }
    }
    bits
}

pub fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}
/// Dossier et nom.
pub fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some(parts) => parts,
        None => ("/", path),
    }
}
pub fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    format!("/{}", out.join("/"))
}

/// Le fichier du serveur a changé depuis son ouverture.
#[derive(Debug)]
pub struct Conflict;
impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Le fichier a été modifié ou supprimé sur le serveur depuis son ouverture.")
    }
}
impl std::error::Error for Conflict {}

/// Abandonner un de ces travaux (le futur est détruit) l'arrête sans gêner les suivants.
#[async_trait]
pub trait Files: Send + Sync {
    fn label(&self) -> &'static str;
    fn has_modes(&self) -> bool {
        true
    }
    /// Faux une fois la connexion fermée.
    fn is_open(&self) -> bool {
        true
    }
    /// Octets à renvoyer avant la fin d'un envoi interrompu : les derniers blocs ont pu arriver dans le désordre.
    fn overlap(&self) -> u64 {
        0
    }
    /// Petits fichiers transférés en même temps.
    fn parallel(&self) -> usize {
        4
    }

    /// Dossier vide : dossier de départ. Rend aussi le chemin complet du dossier lu.
    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error>;
    async fn stat(&self, path: &str) -> Result<Option<File>, Error> {
        let (dir, name) = split(path);
        let files = self.list(dir).await?.1;
        Ok(files.into_iter().find(|f| f.name == name))
    }
    /// Ajoute à `out` le contenu du fichier à partir de `from`. `done` avance au fil des octets.
    async fn read(
        &self,
        path: &str,
        from: u64,
        out: &mut fs::File,
        done: &AtomicU64,
    ) -> Result<(), Error>;
    /// `from` : octets déjà arrivés, gardés. 0 remplace le fichier.
    async fn write(
        &self,
        local: &Path,
        path: &str,
        from: u64,
        done: &AtomicU64,
    ) -> Result<(), Error>;
    /// Octets déjà arrivés d'un envoi interrompu.
    async fn sent(&self, path: &str) -> Result<u64, Error> {
        Ok(self.stat(path).await?.map_or(0, |f| f.size))
    }
    /// Efface ce qu'un envoi abandonné a laissé. `created` : le fichier n'existait pas avant lui.
    /// Faux : il reste un fichier incomplet.
    async fn give_up(&self, path: &str, created: bool) -> bool {
        created && self.remove_file(path).await.is_ok()
    }
    async fn make_folder(&self, path: &str) -> Result<(), Error>;
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error>;
    /// Renomme en remplaçant un fichier existant.
    async fn replace(&self, from: &str, to: &str) -> Result<(), Error> {
        self.rename(from, to).await
    }
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), Error>;
    async fn remove_file(&self, path: &str) -> Result<(), Error>;
    /// Dossier vide.
    async fn remove_folder(&self, path: &str) -> Result<(), Error>;
    /// Efface aussi le contenu des dossiers, sans suivre les liens.
    async fn remove(&self, path: &str, folder: bool) -> Result<(), Error> {
        if !folder {
            return self.remove_file(path).await;
        }
        let mut folders = vec![path.to_string()];
        let mut i = 0;
        while i < folders.len() {
            let dir = folders[i].clone();
            for f in self.list(&dir).await?.1 {
                let path = join(&dir, &f.name);
                if f.is_folder() {
                    folders.push(path);
                } else {
                    self.remove_file(&path).await?;
                }
            }
            i += 1;
        }
        for dir in folders.iter().rev() {
            self.remove_folder(dir).await?;
        }
        Ok(())
    }
    /// Remplace un fichier modifié sans jamais le laisser à moitié écrit. `original` : copie locale de la version ouverte.
    /// Rend `Conflict` si le serveur a une autre version, sauf avec `force`.
    async fn save(
        &self,
        local: &Path,
        path: &str,
        original: &Path,
        force: bool,
    ) -> Result<(), Error> {
        save_by_rename(self, local, path, original, force).await
    }
}

/// Copie en comptant les octets.
pub(crate) async fn pump(
    from: &mut (impl AsyncRead + Unpin + ?Sized),
    to: &mut (impl AsyncWrite + Unpin + ?Sized),
    done: &AtomicU64,
) -> std::io::Result<()> {
    let mut buffer = vec![0; 128 << 10];
    loop {
        let n = from.read(&mut buffer).await?;
        if n == 0 {
            return to.flush().await;
        }
        to.write_all(&buffer[..n]).await?;
        done.fetch_add(n as u64, Relaxed);
    }
}

pub(crate) fn random() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn same(a: &Path, b: &Path) -> std::io::Result<bool> {
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Télécharge dans un nouveau fichier, lisible par le seul utilisateur.
pub(crate) async fn fetch<F: Files + ?Sized>(fs: &F, path: &str, to: &Path) -> Result<(), Error> {
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut out = options.open(to).await?;
    fs.read(path, 0, &mut out, &AtomicU64::new(0)).await?;
    out.sync_all().await?;
    Ok(())
}

/// Vrai si le serveur a déjà le contenu voulu.
pub(crate) async fn check<F: Files + ?Sized>(
    fs: &F,
    local: &Path,
    path: &str,
    original: Option<&Path>,
) -> Result<bool, Error> {
    if fs.stat(path).await?.is_none() {
        return match original {
            Some(_) => Err(Conflict.into()),
            None => Ok(false),
        };
    }
    let folder = tempfile::tempdir()?;
    let now = folder.path().join("serveur");
    fetch(fs, path, &now).await?;
    if same(&now, local)? {
        return Ok(true);
    }
    match original {
        Some(o) if !same(&now, o)? => Err(Conflict.into()),
        _ => Ok(false),
    }
}

/// Pour les serveurs sans shell : envoi sous un nom provisoire, puis renommage.
pub(crate) async fn save_by_rename<F: Files + ?Sized>(
    fs: &F,
    local: &Path,
    path: &str,
    original: &Path,
    force: bool,
) -> Result<(), Error> {
    if check(fs, local, path, (!force).then_some(original)).await? {
        return Ok(());
    }
    let (dir, name) = split(path);
    let before = fs.stat(path).await?;
    let nothing = AtomicU64::new(0);
    // Renommer remplacerait un lien par un fichier : on écrit alors dans sa cible.
    if before.as_ref().is_none_or(|b| b.kind != Type::Link) {
        // Pas de point en tête : beaucoup de serveurs FTP ne listent pas les fichiers cachés.
        let short: String = name.chars().take(40).collect();
        let temp = join(dir, &format!("{short}.passerelle-{}", &random()[..8]));
        let sent = async {
            fs.write(local, &temp, 0, &nothing).await?;
            if let Some(mode) = before.as_ref().and_then(|b| b.mode) {
                let _ = fs.chmod(&temp, mode).await;
            }
            let sent = fs.stat(&temp).await?;
            match sent {
                Some(s) if s.size == fs::metadata(local).await?.len() => Ok(s),
                _ => Err(Error::from(
                    "Transfert incomplet : le fichier du serveur n'a pas été modifié.",
                )),
            }
        }
        .await;
        let same_owner = |s: &File| {
            before
                .as_ref()
                .is_none_or(|b| (&s.owner, &s.group, s.mode) == (&b.owner, &b.group, b.mode))
        };
        match sent {
            Ok(s) if same_owner(&s) && fs.replace(&temp, path).await.is_ok() => return Ok(()),
            Ok(_) => {
                let _ = fs.remove_file(&temp).await;
            }
            Err(e) => {
                let _ = fs.remove_file(&temp).await;
                return Err(e);
            }
        }
    }
    // Le renommage changerait le propriétaire ou les droits, ou il est refusé : écriture directe, annulée en cas d'échec.
    let written = async {
        fs.write(local, path, 0, &nothing).await?;
        match check(fs, local, path, None).await? {
            true => Ok(()),
            false => Err(Error::from("Le contenu relu sur le serveur est différent.")),
        }
    }
    .await;
    if let Err(e) = written {
        return Err(match fs.write(original, path, 0, &nothing).await {
            Ok(()) => format!("{e}\nL'ancien contenu a été rétabli."),
            Err(_) => format!(
                "{e}\nLe fichier du serveur est peut-être incomplet. Copie d'origine : {}",
                original.display()
            ),
        }
        .into());
    }
    Ok(())
}

/// Nom sur cet ordinateur d'un fichier du serveur.
pub fn local_name(name: &str) -> String {
    if cfg!(windows) {
        windows_name(name)
    } else {
        name.into()
    }
}

/// « .. », « \ » ou « C: » ne doivent mener nulle part ailleurs, et « NUL » avalerait le contenu.
fn windows_name(name: &str) -> String {
    let bad = |c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c);
    let clean = name.replace(bad, "_");
    let clean = clean.trim_end_matches(['.', ' ']);
    let stem = clean.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    let numbered = |p| {
        stem.strip_prefix(p)
            .is_some_and(|n: &str| n.chars().count() == 1 && "123456789¹²³".contains(n))
    };
    let reserved = ["", "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&&*stem)
        && !clean.starts_with('.');
    if clean.is_empty() || reserved || numbered("COM") || numbered("LPT") {
        return format!("_{clean}");
    }
    clean.into()
}

/// Fichiers de cet ordinateur, pour le panneau de gauche.
pub struct LocalFiles {
    pub home: PathBuf,
}

/// Sous Windows, « C:\Users » s'écrit « /C:/Users » dans le panneau, et « / » liste les disques.
pub fn local_path(path: &str) -> PathBuf {
    if cfg!(windows) {
        let p = path.trim_start_matches('/');
        PathBuf::from(if p.ends_with(':') {
            format!("{p}/")
        } else {
            p.into()
        })
    } else {
        path.into()
    }
}
/// Chemin de cet ordinateur sous la forme du panneau.
pub fn panel_path(path: &Path) -> String {
    normalize(
        &path
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/"),
    )
}

/// Commence par un point ou, sous Windows, porte l'attribut « caché ».
pub(crate) fn is_hidden(path: &Path) -> bool {
    #[cfg(windows)]
    if path.symlink_metadata().is_ok_and(|m| {
        const HIDDEN: u32 = 2;
        std::os::windows::fs::MetadataExt::file_attributes(&m) & HIDDEN != 0
    }) {
        return true;
    }
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work).await?
}

#[async_trait]
impl Files for LocalFiles {
    fn label(&self) -> &'static str {
        "Cet ordinateur"
    }
    fn has_modes(&self) -> bool {
        cfg!(unix)
    }
    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error> {
        let home = panel_path(&self.home);
        let dir = match path.strip_prefix('~') {
            Some(rest) => normalize(&format!("{home}/{rest}")),
            None if path.is_empty() => home,
            None => normalize(path),
        };
        blocking(move || {
            if cfg!(windows) && dir == "/" {
                let drives = ('A'..='Z').map(|c| format!("{c}:"));
                let found = drives.filter(|d| Path::new(&format!("{d}/")).exists());
                // « : » est refusé dans un nom de fichier, mais c'est ici un disque.
                let folders = found.filter_map(|d| {
                    let mut f = File::new("disque", Type::Folder)?;
                    f.name = d;
                    Some(f)
                });
                return Ok((dir, folders.collect()));
            }
            let mut out = Vec::new();
            for entry in std::fs::read_dir(local_path(&dir))? {
                let entry = entry?;
                // Un nom illisible est ignoré plutôt que montré faux : agir dessus viserait un autre fichier.
                let (Ok(name), Ok(about)) = (entry.file_name().into_string(), entry.metadata())
                else {
                    continue;
                };
                let kind = if about.is_dir() {
                    Type::Folder
                } else if about.is_symlink() {
                    Type::Link
                } else if about.is_file() {
                    Type::File
                } else {
                    Type::Other
                };
                let Some(mut f) = File::new(name, kind) else {
                    continue;
                };
                f.size = about.len();
                f.modified = about.modified().ok().and_then(seconds);
                #[cfg(unix)]
                {
                    f.mode = Some(std::os::unix::fs::MetadataExt::mode(&about) & 0o7777);
                }
                f.hidden = is_hidden(&entry.path());
                out.push(f);
            }
            Ok((dir, out))
        })
        .await
    }
    async fn read(&self, _: &str, _: u64, _: &mut fs::File, _: &AtomicU64) -> Result<(), Error> {
        Err("ce fichier est déjà sur cet ordinateur".into())
    }
    /// Ne sert qu'à créer un fichier : jamais de remplacement.
    async fn write(&self, local: &Path, path: &str, _: u64, _: &AtomicU64) -> Result<(), Error> {
        let mut from = fs::File::open(local).await?;
        let mut to = fs::File::options()
            .write(true)
            .create_new(true)
            .open(local_path(path))
            .await?;
        tokio::io::copy(&mut from, &mut to).await?;
        Ok(())
    }
    async fn make_folder(&self, path: &str) -> Result<(), Error> {
        Ok(fs::create_dir(local_path(path)).await?)
    }
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
        Ok(fs::rename(local_path(from), local_path(to)).await?)
    }
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), Error> {
        #[cfg(unix)]
        {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
            Ok(fs::set_permissions(local_path(path), mode).await?)
        }
        #[cfg(not(unix))]
        Err(format!("droits {mode:o} sans objet pour {path}").into())
    }
    async fn remove_file(&self, path: &str) -> Result<(), Error> {
        self.remove(path, false).await
    }
    async fn remove_folder(&self, path: &str) -> Result<(), Error> {
        self.remove(path, true).await
    }
    /// Vers la corbeille : une erreur reste réparable.
    async fn remove(&self, path: &str, _: bool) -> Result<(), Error> {
        let path = local_path(path);
        blocking(move || Ok(trash::delete(path)?)).await
    }
}

pub(crate) fn seconds(t: std::time::SystemTime) -> Option<i64> {
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings() {
        let f = File::parse("-rwsr-x--T 1 root adm 1234 1766830440 deux  mots -> x").unwrap();
        assert_eq!((f.name.as_str(), f.size), ("deux  mots -> x", 1234));
        assert_eq!(f.mode, Some(0o5750));
        assert_eq!(f.rights(), "-rwsr-x--T");
        assert_eq!(f.modified, Some(1_766_830_440));
        let f = File::parse("lrwxrwxrwx   1 a b   7 Jan  5  2024 lien -> /etc/x").unwrap();
        assert_eq!((f.name.as_str(), f.kind), ("lien", Type::Link));
        let day = Local.timestamp_opt(f.modified.unwrap(), 0).unwrap();
        assert_eq!((day.year(), day.month(), day.day()), (2024, 1, 5));
        // Sans année : jamais dans le futur.
        let f = File::parse("drwxr-xr-x 2 a b 64 Dec 31 23:59 d").unwrap();
        assert!(f.is_folder());
        assert!(f.modified.unwrap() <= Local::now().timestamp() + 86_400);
        let f = File::parse("crw-rw-rw- 1 root root 1, 3 Dec 27 10:00 null").unwrap();
        assert_eq!((f.name.as_str(), f.kind), ("null", Type::Other));
        let f = File::parse("12-24-26  10:00AM       <DIR>          Mes documents").unwrap();
        assert_eq!((f.name.as_str(), f.is_folder()), ("Mes documents", true));
        let f = File::parse("12-24-2026  01:05PM   42 a.txt").unwrap();
        assert_eq!((f.name.as_str(), f.size), ("a.txt", 42));
        for line in [
            "total 12",
            "",
            "drwxr-xr-x 2 a b 64 Dec 31 23:59 ..",
            "-rw-r--r-- 1 a b 1 1766830440 ../x",
        ] {
            assert_eq!(File::parse(line), None, "{line}");
        }
    }

    #[test]
    fn server_names_are_safe_on_windows() {
        for (name, here) in [
            ("été 1.txt", "été 1.txt"),
            (".bashrc", ".bashrc"),
            ("..\\..\\x", ".._.._x"),
            ("C:x", "C_x"),
            ("10:30?.log", "10_30_.log"),
            ("NUL", "_NUL"),
            ("nul.txt", "_nul.txt"),
            ("com1.a.b", "_com1.a.b"),
            ("COM10", "COM10"),
            ("console", "console"),
            ("a. .", "a"),
            (". .", "_"),
        ] {
            assert_eq!(windows_name(name), here, "{name}");
        }
    }

    #[test]
    fn paths() {
        assert_eq!(normalize("/a/./b/../../../c//d/"), "/c/d");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(split("/a"), ("/", "a"));
        assert_eq!(split("/a/b"), ("/a", "b"));
    }
}
