//! Fichiers de Passerelle 0.10 : relus sans perte, et réécrits à l'identique.
use coeur::{
    Session,
    session::Kind,
    stockage::{Macro, Store},
};
use serde_json::Value;
use std::{collections::HashSet, fs, path::Path};

/// Relit une copie, la réécrit ailleurs et compare champ par champ avec le fichier d'origine.
fn check(source: &Path) -> Vec<Session> {
    let sessions = Store::<Session>::new(source, None).load().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("sessions.json");
    Store::new(&out, None).save(&sessions).unwrap();
    let json = |p: &Path| -> Value { serde_json::from_slice(&fs::read(p).unwrap()).unwrap() };
    let (Value::Array(before), Value::Array(after)) = (json(source), json(&out)) else {
        panic!("liste attendue")
    };
    assert_eq!(before.len(), after.len());
    for (i, (b, a)) in before.iter().zip(&after).enumerate() {
        for (key, value) in b.as_object().unwrap() {
            // Sans afficher la valeur : elle peut venir d'un vrai fichier.
            assert!(a.get(key) == Some(value), "session {i}, champ « {key} »");
        }
    }
    sessions
}

/// Écrit par le code de la version 0.10 pour Mac, avec des données inventées.
#[test]
fn reads_a_0_10_file() {
    let sessions = check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sessions-0.10.json"));
    let kinds: HashSet<_> = sessions.iter().map(|s| s.kind).collect();
    assert_eq!(kinds.len(), Kind::ALL.len());
}

#[test]
fn reads_0_10_macros() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("macros.json");
    fs::write(
        &path,
        r#"[{"id":"3F2504E0-4F89-11D3-9A0C-0305E82C3301","name":"é","text":"ls\r"}]"#,
    )
    .unwrap();
    assert_eq!(
        Store::<Macro>::new(path, None).load().unwrap()[0].text,
        "ls\r"
    );
}

#[test]
fn missing_and_null_fields_take_their_default() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions.json");
    fs::write(&path, r#"[{"host":"h","user":null,"port":null,"inconnu":1,"tunnels":[{"kind":"D","listenPort":1}]}]"#).unwrap();
    let s = &Store::<Session>::new(path, None).load().unwrap()[0];
    assert!(
        s.agent && s.tls && s.nla && s.keep_alive == 60 && s.port.is_none() && s.user.is_empty()
    );
    assert_eq!(s.tunnels[0].listen_port, 1);
}

#[test]
#[ignore = "demande PASSERELLE_COPIE : un dossier contenant des copies de sessions.json"]
fn reads_a_real_copy() {
    let dir = std::env::var_os("PASSERELLE_COPIE").expect("PASSERELLE_COPIE");
    let mut files = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let sessions = check(&path);
            assert!(
                sessions.iter().all(|s| s.validate().is_ok()),
                "session refusée"
            );
            println!("{} : {} sessions", path.display(), sessions.len());
            files += 1;
        }
    }
    assert!(files > 0, "aucun fichier .json");
}
