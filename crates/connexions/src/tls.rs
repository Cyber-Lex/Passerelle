//! Certificats des serveurs : ceux que le système reconnaît, et ceux que l'utilisateur a acceptés un par un.
use crate::{Error, Screen, ask};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme, SupportedProtocolVersion,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use rustls_platform_verifier::Verifier;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Vérifie un seul serveur, `place` (« hôte:port »). Fichier : une ligne « hôte:port empreinte » par certificat accepté.
#[derive(Debug)]
pub(crate) struct Trust {
    place: String,
    file: PathBuf,
    system: Verifier,
    refused: Mutex<Option<String>>,
}

impl Trust {
    pub fn new(place: String, file: PathBuf) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            place,
            file,
            system: Verifier::new(provider())?,
            refused: Mutex::new(None),
        }))
    }
    pub fn config(
        self: &Arc<Self>,
        versions: &[&'static SupportedProtocolVersion],
    ) -> Result<ClientConfig, Error> {
        Ok(ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(versions)?
            .dangerous()
            .with_custom_certificate_verifier(self.clone())
            .with_no_client_auth())
    }
    fn accepted(&self) -> Vec<String> {
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        let lines = text.lines().filter_map(|l| l.split_once(' '));
        lines
            .filter(|(place, _)| *place == self.place)
            .map(|(_, print)| print.to_string())
            .collect()
    }
    /// Certificat que le système refuse déjà : vrai si l'utilisateur l'a accepté. Sinon, `ask` posera la question.
    pub fn check(&self, cert: &[u8]) -> bool {
        let print = fingerprint(cert);
        let known = self.accepted().contains(&print);
        if !known {
            *self.refused.lock().unwrap() = Some(print);
        }
        known
    }
    /// Après un échec de connexion : si c'est le certificat, demande quoi faire. Vrai : réessayer.
    pub async fn ask(&self, screen: &dyn Screen) -> Result<bool, Error> {
        let Some(print) = self.refused.lock().unwrap().take() else {
            return Ok(false);
        };
        let mut detail = format!(
            "Ce système ne reconnaît pas le certificat de {}. Il est peut-être signé par le serveur lui-même, expiré, ou fait pour un autre nom.\n\nEmpreinte SHA-256 :\n{print}\n\n\
             Vérifiez cette empreinte auprès de la personne qui gère le serveur.",
            self.place
        );
        if !self.accepted().is_empty() {
            detail.insert_str(
                0,
                "Attention : ce certificat n'est pas celui que vous aviez accepté pour ce serveur.\n\n",
            );
        }
        if ask(
            screen,
            "Certificat non reconnu",
            detail,
            "Faire confiance",
            vec![],
        )
        .await
        .is_none()
        {
            return Err("Connexion annulée.".into());
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::File::options()
            .append(true)
            .create(true)
            .open(&self.file)?;
        writeln!(f, "{} {print}", self.place)?;
        Ok(true)
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn fingerprint(cert: &[u8]) -> String {
    let bytes = Sha256::digest(cert);
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    hex.join(":")
}

impl ServerCertVerifier for Trust {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let e = match self.system.verify_server_cert(cert, chain, name, ocsp, now) {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        if self.check(cert) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(e)
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}
