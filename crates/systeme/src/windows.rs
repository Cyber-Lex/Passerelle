use crate::{Mono, System};
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Windows;

fn local() -> PathBuf {
    directories::BaseDirs::new().map_or_else(PathBuf::new, |d| d.data_local_dir().into())
}

impl System for Windows {
    fn data(&self) -> PathBuf {
        local()
    }
    fn logs(&self) -> PathBuf {
        local().join("Passerelle 0.20").join("journaux")
    }
    fn old_password(&self, id: &str) -> Result<Option<String>, String> {
        use keyring_core::{Entry, Error};
        // Prépare le trousseau commun.
        keyring::Entry::store_status()
            .as_ref()
            .map_err(|e| format!("Trousseau : {e}"))?;
        let target = format!("Passerelle/{id}");
        let entry = Entry::new_with_modifiers("Passerelle", id, &[("target", &*target)].into());
        // La 0.10 écrivait en UTF-8, et non en UTF-16 comme la 0.20.
        match entry.and_then(|e| e.get_secret()) {
            Ok(secret) => Ok(String::from_utf8(secret).ok()),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("Trousseau : {e}")),
        }
    }
    fn fonts(&self) -> Vec<Mono> {
        let file = |n: &str| (PathBuf::from(r"C:\Windows\Fonts").join(n), 0);
        vec![Mono {
            regular: file("consola.ttf"),
            bold: file("consolab.ttf"),
            italic: file("consolai.ttf"),
        }]
    }
    fn interface_font(&self) -> Option<PathBuf> {
        Some(r"C:\Windows\Fonts\segoeui.ttf".into())
    }
    fn keyboard(&self) -> u32 {
        let mut name = [0; 9];
        // SAFETY: Windows y écrit huit chiffres et un zéro final.
        let ok = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW(
                name.as_mut_ptr(),
            )
        };
        let name = String::from_utf16_lossy(&name[..8]);
        let id = u32::from_str_radix(&name, 16).ok().filter(|_| ok != 0);
        id.map_or(0x040c, known)
    }
    fn reveal(&self, path: &Path) -> std::io::Result<()> {
        // L'Explorateur a sa propre syntaxe : les guillemets n'entourent que le chemin, qui ne peut pas en contenir.
        let path = path.to_string_lossy().replace('/', "\\");
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map(drop)
    }
    fn edit(&self, path: &Path) -> std::io::Result<()> {
        Command::new("notepad.exe").arg(path).spawn().map(drop)
    }
    fn tools(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        &[
            ("Invite de commandes", "🖥️", "cmd.exe"),
            ("Linux (WSL)", "🐧", "wsl.exe"),
            ("Clés de l'agent SSH", "🗝️", "ssh-add -l"),
            (
                "Ports réseau ouverts",
                "🚪",
                "Get-NetTCPConnection -State Listen | Sort-Object LocalPort | Format-Table LocalAddress, LocalPort, @{n='Programme';e={(Get-Process -Id $_.OwningProcess).Name}}",
            ),
            (
                "Processus",
                "📈",
                "Get-Process | Sort-Object CPU -Descending | Select-Object -First 25",
            ),
            ("Interfaces réseau", "🌐", "ipconfig /all"),
        ]
    }
}

/// Une disposition ajoutée par un logiciel (« Axxx », Parallels par exemple) est inconnue du serveur : celle de sa langue la remplace.
fn known(id: u32) -> u32 {
    if id >> 28 == 0xa { id & 0xffff } else { id }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_layouts_fall_back_to_their_language() {
        assert_eq!(known(0xa000_040c), 0x040c);
        assert_eq!(known(0x0001_040c), 0x0001_040c);
        assert_ne!(Windows.keyboard(), 0);
    }

    #[test]
    fn passwords_of_the_old_version_are_read() {
        let id = "essai-0.20";
        keyring::Entry::store_status().as_ref().unwrap();
        let target = [("target", "Passerelle/essai-0.20")].into();
        let e = keyring_core::Entry::new_with_modifiers("Passerelle", id, &target).unwrap();
        e.set_secret("été€".as_bytes()).unwrap();
        let read = Windows.old_password(id);
        e.delete_credential().unwrap();
        assert_eq!(read.unwrap().unwrap(), "été€");
        assert_eq!(Windows.old_password(id).unwrap(), None);
    }
}
