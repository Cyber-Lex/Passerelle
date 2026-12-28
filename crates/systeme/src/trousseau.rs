//! Mots de passe des sessions, dans le trousseau du système : Trousseau macOS, Secret Service, Windows.
use keyring::{Entry, Error};

const OWN: &str = "Passerelle 0.20";

fn own() -> &'static str {
    if crate::trial().is_some() {
        "Passerelle essai"
    } else {
        OWN
    }
}

fn explain(e: Error) -> String {
    match e {
        Error::NoDefaultStore => "Aucun trousseau ne répond sur ce bureau : le mot de passe sera demandé à la connexion. Pour l'enregistrer, installez GNOME Keyring, KWallet ou KeePassXC.".into(),
        e => format!("Trousseau : {e}"),
    }
}

pub(crate) fn read(service: &str, id: &str) -> Result<Option<String>, String> {
    match Entry::new(service, id).and_then(|e| e.get_password()) {
        Ok(p) => Ok(Some(p)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(explain(e)),
    }
}

/// Peut attendre une réponse de l'utilisateur au système : ne pas appeler depuis l'interface.
pub fn get(id: &str) -> Result<Option<String>, String> {
    match read(own(), id)? {
        // Mot de passe enregistré par la 0.10 : lu, jamais modifié.
        None if crate::trial().is_none() => crate::system().old_password(id),
        found => Ok(found),
    }
}

pub fn set(id: &str, password: &str) -> Result<(), String> {
    Entry::new(own(), id)
        .and_then(|e| e.set_password(password))
        .map_err(explain)
}

pub fn delete(id: &str) -> Result<(), String> {
    match Entry::new(own(), id).and_then(|e| e.delete_credential()) {
        // Sans trousseau (Linux), rien à effacer : une session doit rester modifiable.
        Ok(()) | Err(Error::NoEntry | Error::NoDefaultStore) => Ok(()),
        Err(e) => Err(explain(e)),
    }
}
