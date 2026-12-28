//! Import de `~/.ssh/config` et des sessions MobaXterm (observation du format).
use crate::session::{Kind, Session};
use encoding_rs::{UTF_8, WINDOWS_1252};

/// Une session par alias : les réglages de l'hôte restent dans le fichier, relu à la connexion.
pub fn ssh_config(text: &str) -> Vec<Session> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.replace('=', " ");
        let mut words = line.split_whitespace();
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            continue;
        }
        for name in words.take_while(|w| !w.starts_with('#')) {
            if !name.contains(['*', '?', '!', '"']) {
                out.push(Session {
                    name: name.into(),
                    host: name.into(),
                    folder: "Configuration SSH".into(),
                    ..Default::default()
                });
            }
        }
    }
    out
}

/// Icône par défaut de chaque type, d'après la description publique du format (gist de Ruzgfpegk).
fn icon_kind(number: &str) -> Option<&'static str> {
    Some(match number {
        "109" => "ssh",
        "98" => "telnet",
        "91" => "rdp",
        "128" => "vnc",
        "130" => "ftp",
        "140" => "sftp",
        "131" => "serial",
        "97" => "shell",
        "313" => "web",
        "145" => "mosh",
        "343" => "s3",
        _ => return None,
    })
}

/// Sections `[Bookmarks…]`, entrées `nom=#icône#type%hôte%port%utilisateur%…`. Les mots de passe ne sont jamais lus.
pub fn mobaxterm(data: &[u8]) -> Vec<Session> {
    let (utf8, _, broken) = UTF_8.decode(data);
    let text = if broken {
        WINDOWS_1252.decode(data).0
    } else {
        utf8
    };
    let (mut out, mut active, mut folder) = (Vec::new(), false, String::new());
    for line in text.lines() {
        if line.starts_with('[') {
            active = line.starts_with("[Bookmarks");
            folder.clear();
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| active) else {
            continue;
        };
        if key == "SubRep" {
            folder = value.replace('\\', "/");
            continue;
        }
        let mut parts = value.split('#').skip(1);
        let (Some(icon), Some(fields)) = (parts.next(), parts.next()) else {
            continue;
        };
        let f: Vec<_> = fields.split('%').collect();
        if f.len() < 3 {
            continue;
        }
        let (kind, kind_name) = match f[0] {
            "0" => (Kind::Ssh, "ssh"),
            "4" => (Kind::Rdp, "rdp"),
            "5" => (Kind::Vnc, "vnc"),
            "7" => (Kind::Sftp, "sftp"),
            "11" => (Kind::Web, "web"),
            _ => continue,
        };
        let mut s = Session {
            name: key.into(),
            folder: folder.clone(),
            kind,
            host: f[1].into(),
            ..Default::default()
        };
        if kind != Kind::Web {
            s.port = f[2].parse().ok();
        }
        // « <…> » désigne une demande à la connexion ou un identifiant du coffre.
        if let Some(user) = f.get(3).filter(|u| !u.starts_with(['<', '[']))
            && !matches!(kind, Kind::Vnc | Kind::Web)
        {
            s.user = (*user).into();
        }
        if let Some(other) = icon_kind(icon).filter(|k| *k != kind_name) {
            s.icon = format!("type:{other}");
        }
        if s.validate().is_ok() {
            out.push(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_aliases() {
        let hosts: Vec<_> = ssh_config("Host a b* !c\n  HostName x\nHost=d # e")
            .into_iter()
            .map(|s| s.host)
            .collect();
        assert_eq!(hosts, ["a", "d"]);
    }

    #[test]
    fn mobaxterm_bookmarks() {
        let text = "[Bookmarks_1]\r\nSubRep=Prod\\Été\r\nsrv=#109#0%h%22%bob%x\r\nwin=#128#4%w%3389%<demander>\r\nmal=#1#0%-x%22%a\r\n[Autre]\nz=#109#0%h%22%b";
        let latin = WINDOWS_1252.encode(text).0;
        let bom = [b"\xef\xbb\xbf", text.as_bytes()].concat();
        for data in [text.as_bytes(), &latin, &bom] {
            let r = mobaxterm(data);
            let seen: Vec<_> = r
                .iter()
                .map(|s| (&*s.name, &*s.folder, s.kind, s.port, &*s.user, &*s.icon))
                .collect();
            assert_eq!(
                seen,
                [
                    ("srv", "Prod/Été", Kind::Ssh, Some(22), "bob", ""),
                    ("win", "Prod/Été", Kind::Rdp, Some(3389), "", "type:vnc")
                ]
            );
        }
    }
}
