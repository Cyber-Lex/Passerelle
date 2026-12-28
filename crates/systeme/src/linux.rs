use crate::{Mono, System, home};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Linux;

impl System for Linux {
    fn data(&self) -> PathBuf {
        directories::BaseDirs::new().map_or_else(PathBuf::new, |d| d.data_dir().into())
    }
    fn logs(&self) -> PathBuf {
        home().join(".local/state/passerelle/journaux")
    }
    fn old_data(&self) -> PathBuf {
        directories::BaseDirs::new()
            .map_or_else(PathBuf::new, |d| d.config_dir().join("passerelle"))
    }
    fn old_password(&self, id: &str) -> Result<Option<String>, String> {
        use secret_service::{EncryptionType, blocking::SecretService};
        let read = || {
            let service = SecretService::connect(EncryptionType::Dh)?;
            let schema = "io.github.passerelle.Passerelle";
            let found = service.search_items([("session", id), ("xdg:schema", schema)].into())?;
            let Some(item) = found.unlocked.first().or(found.locked.first()) else {
                return Ok(None);
            };
            item.ensure_unlocked().or_else(|_| item.unlock())?;
            item.get_secret().map(Some)
        };
        let secret = read().map_err(|e: secret_service::Error| format!("Trousseau : {e}"))?;
        Ok(secret.and_then(|s| String::from_utf8(s).ok()))
    }
    fn fonts(&self) -> Vec<Mono> {
        // Debian et Ubuntu, Fedora, openSUSE, Arch, Alpine.
        let folders = [
            "truetype/dejavu",
            "dejavu-sans-mono-fonts",
            "truetype",
            "TTF",
            "dejavu",
            "truetype/liberation",
            "liberation-mono-fonts",
            "liberation",
        ];
        [
            ("DejaVuSansMono", "", "-Bold", "-Oblique"),
            ("LiberationMono", "-Regular", "-Bold", "-Italic"),
        ]
        .into_iter()
        .flat_map(|(name, regular, bold, italic)| {
            folders.map(|folder| {
                let base = Path::new("/usr/share/fonts").join(folder);
                let file = |v| (base.join(format!("{name}{v}.ttf")), 0);
                Mono {
                    regular: file(regular),
                    bold: file(bold),
                    italic: file(italic),
                }
            })
        })
        .collect()
    }
    fn keyboard(&self) -> u32 {
        let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
        let sources = "org.gnome.desktop.input-sources";
        [
            // Sous Wayland, l'écran X11 ne connaît pas la vraie disposition.
            (!wayland).then_some(("setxkbmap", vec!["-query"])),
            Some(("gsettings", vec!["get", sources, "mru-sources"])),
            Some(("gsettings", vec!["get", sources, "sources"])),
            Some(("localectl", vec!["status"])),
        ]
        .into_iter()
        .flatten()
        .find_map(|(program, args)| {
            let out = Command::new(program).args(args).output().ok()?;
            layout(&String::from_utf8_lossy(&out.stdout))
        })
        .unwrap_or(0x040c)
    }
    fn reveal(&self, path: &Path) -> std::io::Result<()> {
        Command::new("xdg-open")
            .arg(path.parent().unwrap_or(path))
            .spawn()
            .map(drop)
    }
    fn edit(&self, path: &Path) -> std::io::Result<()> {
        // Pas `xdg-open` : selon le type du fichier, il pourrait le lancer.
        let editor = Command::new("xdg-mime")
            .args(["query", "default", "text/plain"])
            .output()?;
        let editor = String::from_utf8_lossy(&editor.stdout).trim().to_string();
        if editor.is_empty() {
            return Err(std::io::Error::other("Aucun éditeur de texte par défaut."));
        }
        // L'éditeur hérite des sorties : les lire ferait attendre sa fermeture.
        let status = Command::new("gtk-launch")
            .arg(editor)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let why = match status {
            Ok(s) if s.success() => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                "Installez gtk-launch (paquet GTK 3) pour ouvrir l'éditeur."
            }
            _ => "L'éditeur de texte par défaut ne s'ouvre pas.",
        };
        Err(std::io::Error::other(why))
    }
    fn tools(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        &[
            ("Clés de l'agent SSH", "🗝️", "ssh-add -l"),
            ("Ports réseau ouverts", "🚪", "ss -ltnp"),
            ("Processus", "📈", "top"),
            ("Interfaces réseau", "🌐", "ip addr"),
        ]
    }
}

/// Réponse de `setxkbmap`, `gsettings` ou `localectl` → identifiant Windows de la disposition.
fn layout(answer: &str) -> Option<u32> {
    let after = |mark: &str| Some(answer.split_once(mark)?.1.trim_start());
    let name = after("('xkb', '")
        .or_else(|| after("X11 Layout:"))
        .or_else(|| after("layout:"))?;
    let code = name.split(|c: char| !c.is_ascii_alphabetic()).next()?;
    let romand = name.starts_with("ch+fr")
        || after("ariant:").is_some_and(|v| code == "ch" && v.starts_with("fr"));
    Some(match code {
        "fr" => 0x040c,
        "be" => 0x080c,
        "ca" => 0x0c0c,
        "ch" if romand => 0x100c,
        "ch" => 0x0807,
        "us" => 0x0409,
        "gb" => 0x0809,
        "de" | "at" => 0x0407,
        "es" => 0x040a,
        "latam" => 0x080a,
        "it" => 0x0410,
        "pt" => 0x0816,
        "br" => 0x0416,
        "nl" => 0x0413,
        "pl" => 0x0415,
        "cz" => 0x0405,
        "dk" => 0x0406,
        "no" => 0x0414,
        "se" => 0x041d,
        "fi" => 0x040b,
        "tr" => 0x041f,
        "ru" => 0x0419,
        "jp" => 0x0411,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn keyboard_layouts() {
        for (answer, id) in [
            (
                "rules:  evdev\nlayout:     fr,us\nvariant:    oss,\n",
                Some(0x040c),
            ),
            ("[('xkb', 'be'), ('xkb', 'us')]", Some(0x080c)),
            ("[('xkb', 'ch+fr')]", Some(0x100c)),
            ("layout:     ch\nvariant:    fr\n", Some(0x100c)),
            (
                "   VC Keymap: fr\n  X11 Layout: ch\n X11 Variant: de\n",
                Some(0x0807),
            ),
            ("@a(ss) []", None),
            ("X11 Layout: (unset)", None),
            ("", None),
        ] {
            assert_eq!(super::layout(answer), id, "{answer}");
        }
    }
}
