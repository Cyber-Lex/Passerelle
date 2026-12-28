//! Création d'une paire de clés SSH, au format d'OpenSSH.
use crate::Error;
use russh::keys::{Algorithm, PrivateKey, ssh_key::LineEnding};
use std::{ffi::OsString, fs::OpenOptions, io::Write, path::Path};

/// Écrit la clé et son « .pub », sans jamais remplacer un fichier. Rend la clé publique.
pub fn create(rsa: bool, comment: &str, phrase: &str, path: &Path) -> Result<String, Error> {
    let mut public = OsString::from(path);
    public.push(".pub");
    for p in [path, Path::new(&public)] {
        if p.symlink_metadata().is_ok() {
            let shown = p.display();
            return Err(format!("{shown} existe déjà : choisissez un autre nom.").into());
        }
    }
    let mut rng = rand::rng();
    let kind = if rsa {
        Algorithm::Rsa { hash: None }
    } else {
        Algorithm::Ed25519
    };
    let mut key = PrivateKey::random(&mut rng, kind)?;
    key.set_comment(comment.trim());
    // Avant le chiffrement, qui retire le commentaire de la partie publique.
    let line = key.public_key().to_openssh()?;
    if !phrase.is_empty() {
        key = key.encrypt(&mut rng, phrase)?;
    }
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(path.parent().ok_or("Emplacement invalide")?)?;
    let write = |path: &Path, text: &str, mode: u32| {
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, mode);
        #[cfg(not(unix))]
        let _ = mode;
        let mut f = o.open(path)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    write(path, &key.to_openssh(LineEnding::LF)?, 0o600)?;
    write(Path::new(&public), &format!("{line}\n"), 0o644)?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::load_secret_key;

    #[test]
    fn keys_are_private_encrypted_and_never_replaced() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("ssh/id_essai");
        let line = create(false, "poste de travail", "phrase", &path).unwrap();
        assert!(line.starts_with("ssh-ed25519 ") && line.ends_with(" poste de travail"));
        assert!(load_secret_key(&path, None).is_err());
        let back = load_secret_key(&path, Some("phrase")).unwrap();
        let back = back.public_key().to_openssh().unwrap();
        assert_eq!(back.split(' ').nth(1), line.split(' ').nth(1));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let before = std::fs::read(&path).unwrap();
        assert!(create(false, "", "", &path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
