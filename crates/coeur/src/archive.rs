//! Fichier d'export des sessions. Les mots de passe restent dans le trousseau : ils n'y figurent jamais.
use crate::{
    session::{Invalid, Kind, Session, from_json, new_id},
    stockage::to_pretty,
};
use serde_json::{Value, json};
use std::collections::HashSet;

const FORMAT: &str = "passerelle-sessions";

pub fn export(sessions: &[Session]) -> serde_json::Result<Vec<u8>> {
    let sessions: Vec<_> = sessions
        .iter()
        .map(|s| Session {
            saved_password: false,
            ..s.clone()
        })
        .collect();
    to_pretty(&json!({"format": FORMAT, "version": 1, "sessions": sessions}))
}

/// Lit un export ou une copie automatique (simple liste). Les sessions invalides sont écartées, sauf un port série
/// d'un autre système, à rechoisir. Une session dont l'identifiant est dans `known` en reçoit un nouveau.
pub fn read_export(data: &[u8], known: &[Session]) -> Result<Vec<Session>, Invalid> {
    let list = match serde_json::from_slice(data) {
        Ok(Value::Array(list)) => list,
        Ok(Value::Object(mut m)) if m.get("format").is_some_and(|f| f == FORMAT) => {
            if m.get("version")
                .and_then(Value::as_f64)
                .is_some_and(|v| v > 1.0)
            {
                return Err(Invalid(
                    "Ce fichier vient d'une version plus récente de Passerelle.".into(),
                ));
            }
            match m.remove("sessions") {
                Some(Value::Array(list)) => list,
                _ => return Err(not_an_export()),
            }
        }
        _ => return Err(not_an_export()),
    };
    let mut ids: HashSet<String> = known.iter().map(|s| s.id.clone()).collect();
    let mut out = Vec::new();
    for raw in list {
        let Ok(mut s) = from_json::<Session>(raw) else {
            continue;
        };
        if s.validate().is_err() {
            if s.kind != Kind::Serial {
                continue;
            }
            s.device.clear();
        }
        s.saved_password = false;
        if ids.contains(&s.id) {
            s.id = new_id();
        }
        ids.insert(s.id.clone());
        out.push(s);
    }
    Ok(out)
}

fn not_an_export() -> Invalid {
    Invalid("Ce fichier n'est pas un export de sessions Passerelle.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_and_back() {
        let ssh = Session {
            host: "h".into(),
            saved_password: true,
            ..Default::default()
        };
        let serial = Session {
            kind: Kind::Serial,
            device: "/ailleurs/port".into(),
            ..Default::default()
        };
        let bad = Session {
            host: "-x".into(),
            ..Default::default()
        };
        let data = export(&[ssh.clone(), serial.clone(), bad]).unwrap();
        let r = read_export(&data, std::slice::from_ref(&ssh)).unwrap();
        assert_eq!(r.len(), 2);
        assert!(r[0].id != ssh.id && r[0].host == "h" && !r[0].saved_password);
        assert!(r[1].id == serial.id && r[1].device.is_empty());
    }

    #[test]
    fn other_files_are_refused() {
        for bad in ["{}", "3", "", r#"{"format":"passerelle-sessions"}"#] {
            assert_eq!(
                read_export(bad.as_bytes(), &[]),
                Err(not_an_export()),
                "{bad}"
            );
        }
        let newer = r#"{"format":"passerelle-sessions","version":2,"sessions":[]}"#;
        assert!(
            read_export(newer.as_bytes(), &[])
                .unwrap_err()
                .0
                .contains("plus récente")
        );
        assert_eq!(
            read_export(br#"[{"host":"h"},{"kind":"?"},4]"#, &[])
                .unwrap()
                .len(),
            1
        );
    }
}
