use crate::{Mono, System, home};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub struct MacOs;

impl System for MacOs {
    fn data(&self) -> PathBuf {
        home().join("Library/Application Support")
    }
    fn logs(&self) -> PathBuf {
        home().join("Library/Logs/Passerelle")
    }
    fn fonts(&self) -> Vec<Mono> {
        let menlo = |i| (PathBuf::from("/System/Library/Fonts/Menlo.ttc"), i);
        vec![Mono {
            regular: menlo(0),
            bold: menlo(1),
            italic: menlo(2),
        }]
    }
    fn interface_font(&self) -> Option<PathBuf> {
        Some("/System/Library/Fonts/SFNS.ttf".into())
    }
    fn reveal(&self, path: &Path) -> std::io::Result<()> {
        Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()
            .map(drop)
    }
    fn edit(&self, path: &Path) -> std::io::Result<()> {
        crate::check(Command::new("/usr/bin/open").arg("-t").arg(path))
    }
    fn keyboard(&self) -> u32 {
        let read = Command::new("/usr/bin/defaults")
            .args(["read", "com.apple.HIToolbox"])
            .arg("AppleCurrentKeyboardLayoutInputSourceID")
            .output();
        let name = read.map_or_else(
            |_| String::new(),
            |o| String::from_utf8_lossy(&o.stdout).into_owned(),
        );
        layout(name.trim())
    }
    fn x11(&self) -> Option<PathBuf> {
        let program = std::env::current_exe().ok()?;
        let tools = program.parent()?.parent()?.join("Resources/x11");
        tools.is_dir().then_some(tools)
    }
    fn tools(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        &[
            ("Clés de l'agent SSH", "🗝️", "ssh-add -l"),
            ("Ports réseau ouverts", "🚪", "lsof -nP -iTCP -sTCP:LISTEN"),
            ("Processus", "📈", "top -o cpu"),
            ("Interfaces réseau", "🌐", "ifconfig"),
            (
                "Matériel et système",
                "💻",
                "system_profiler SPSoftwareDataType SPHardwareDataType",
            ),
            ("Table ASCII", "🔤", "man ascii"),
        ]
    }
}

/// « com.apple.keylayout.French » → identifiant Windows de la disposition.
fn layout(name: &str) -> u32 {
    let name = name.rsplit('.').next().unwrap_or_default();
    for (start, id) in [
        ("SwissFrench", 0x100c),
        ("SwissGerman", 0x0807),
        ("Canadian", 0x0c0c),
        ("Belgian", 0x080c),
        ("French", 0x040c),
        ("British", 0x0809),
        ("German", 0x0407),
        ("Spanish", 0x040a),
        ("Italian", 0x0410),
        ("Portuguese", 0x0816),
        ("US", 0x0409),
        ("ABC", 0x0409),
    ] {
        if name.starts_with(start) {
            return if name == "ABC-AZERTY" { 0x040c } else { id };
        }
    }
    0x040c
}

#[cfg(test)]
mod tests {
    #[test]
    fn keyboard_layouts() {
        for (name, id) in [
            ("com.apple.keylayout.French-PC", 0x040c),
            ("com.apple.keylayout.ABC-AZERTY", 0x040c),
            ("com.apple.keylayout.SwissFrench", 0x100c),
            ("com.apple.keylayout.USInternational-PC", 0x0409),
            ("", 0x040c),
        ] {
            assert_eq!(super::layout(name), id, "{name}");
        }
    }
}
