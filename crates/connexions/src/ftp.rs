//! FTP et FTPS (chiffrement demandé avant l'authentification).
use crate::{
    End, Error, Inputs, Screen, Secret, Services, ask_secret,
    fichiers::{File, Files, normalize, pump},
    tls::Trust,
};
use async_trait::async_trait;
use coeur::Session;
use std::{
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use suppaftp::{
    FtpError, Mode, Status,
    tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream, AsyncRustlsStream, TransferStream},
    tokio_rustls::TlsConnector,
    types::FileType,
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::TcpStream,
};

pub struct Options {
    pub session: Session,
    pub password: Option<Secret>,
    /// Certificats acceptés par l'utilisateur.
    pub certificates: PathBuf,
}

struct Tls {
    trust: Arc<Trust>,
    any: TlsConnector,
    old: TlsConnector,
}

struct Ftp {
    host: String,
    port: u16,
    user: String,
    password: String,
    tls: Option<Arc<Tls>>,
    /// Certains serveurs n'acceptent les données que si elles reprennent la session TLS à l'ancienne.
    tls12: AtomicBool,
    /// Connexions libres. Une opération abandonnée ne rend pas la sienne : son dialogue est resté au milieu.
    idle: Mutex<Vec<(AsyncRustlsFtpStream, Instant)>>,
}

/// Un nom ne doit pas pouvoir ajouter une commande.
fn line(s: &str) -> Result<&str, Error> {
    if s.chars().any(char::is_control) {
        return Err("Nom de fichier non pris en charge".into());
    }
    Ok(s)
}
fn explain(e: FtpError) -> Error {
    match e {
        FtpError::UnexpectedResponse(r) => {
            let text = String::from_utf8_lossy(&r.body);
            let text = text.trim();
            format!("Le serveur répond : {}", text.get(4..).unwrap_or(text)).into()
        }
        FtpError::ConnectionError(e) => format!("Connexion FTP : {e}").into(),
        e => e.to_string().into(),
    }
}
fn is_reply(e: &FtpError, code: u32) -> bool {
    matches!(e, FtpError::UnexpectedResponse(r) if r.status.code() == code)
}

impl Ftp {
    async fn connect(&self) -> Result<AsyncRustlsFtpStream, FtpError> {
        let open = async {
            let stream = TcpStream::connect((self.host.as_str(), self.port))
                .await
                .map_err(FtpError::ConnectionError)?;
            let v6 = stream.peer_addr().is_ok_and(|a| a.is_ipv6());
            let mut ftp = AsyncRustlsFtpStream::connect_with_stream(stream).await?;
            if let Some(tls) = &self.tls {
                let connector = if self.tls12.load(Relaxed) {
                    &tls.old
                } else {
                    &tls.any
                };
                ftp = ftp
                    .into_secure(AsyncRustlsConnector::from(connector.clone()), &self.host)
                    .await?;
            }
            ftp.set_mode(if v6 {
                Mode::ExtendedPassive
            } else {
                Mode::Passive
            });
            // Un serveur derrière un routeur annonce souvent son adresse interne.
            ftp.set_passive_nat_workaround(true);
            ftp.login(self.user.as_str(), self.password.as_str())
                .await?;
            ftp.transfer_type(FileType::Binary).await?;
            Ok(ftp)
        };
        tokio::time::timeout(Duration::from_secs(20), open)
            .await
            .unwrap_or_else(|_| {
                Err(FtpError::ConnectionError(std::io::Error::other(
                    "le serveur ne répond pas",
                )))
            })
    }
    async fn take(&self) -> Result<AsyncRustlsFtpStream, Error> {
        loop {
            let free = self.idle.lock().unwrap().pop();
            let Some((mut ftp, since)) = free else {
                return self.connect().await.map_err(explain);
            };
            // Le serveur ferme les connexions inactives.
            let mut good = since.elapsed() < Duration::from_secs(10);
            if !good {
                let check = tokio::time::timeout(Duration::from_secs(5), ftp.noop()).await;
                good = matches!(check, Ok(Ok(())));
            }
            if good {
                return Ok(ftp);
            }
        }
    }
    fn free(&self, ftp: AsyncRustlsFtpStream) {
        self.idle.lock().unwrap().push((ftp, Instant::now()));
    }
    /// Rend la connexion si le serveur a répondu, même par un refus.
    fn done<T>(&self, ftp: AsyncRustlsFtpStream, r: Result<T, FtpError>) -> Result<T, Error> {
        if matches!(&r, Ok(_) | Err(FtpError::UnexpectedResponse(_))) {
            self.free(ftp);
        }
        r.map_err(explain)
    }
    async fn command(&self, text: String, ok: &[Status]) -> Result<(), Error> {
        line(&text)?;
        let mut ftp = self.take().await?;
        let r = ftp.custom_command(text, ok).await;
        self.done(ftp, r).map(drop)
    }
    async fn lines(&self, dir: &str) -> Result<Vec<String>, FtpError> {
        let mut ftp = self
            .take()
            .await
            .map_err(|e| FtpError::ConnectionError(std::io::Error::other(e.to_string())))?;
        let r = async {
            ftp.cwd(dir).await?;
            ftp.list(None).await
        }
        .await;
        if matches!(&r, Ok(_) | Err(FtpError::UnexpectedResponse(_))) {
            self.free(ftp);
        }
        r
    }
}

/// Données en route. Un transfert abandonné se termine proprement : coupé net, le serveur peut perdre ce qui
/// était arrivé, ou attendre la suite en gardant le fichier verrouillé.
struct Data(Option<TransferStream<AsyncRustlsStream>>);
impl Data {
    fn stream(&mut self) -> &mut TransferStream<AsyncRustlsStream> {
        self.0.as_mut().expect("présent jusqu'à la fin")
    }
    async fn finish(mut self) -> Result<(), FtpError> {
        match self.0.take() {
            Some(d) => d.finish().await,
            None => Ok(()),
        }
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        if let (Some(mut d), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) {
            runtime.spawn(tokio::time::timeout(Duration::from_secs(5), async move {
                let _ = d.shutdown().await;
                let _ = d.read(&mut [0; 1024]).await;
            }));
        }
    }
}

const DONE: [Status; 2] = [Status::RequestedFileActionOk, Status::CommandOk];

#[async_trait]
impl Files for Ftp {
    fn label(&self) -> &'static str {
        if self.tls.is_some() { "FTPS" } else { "FTP" }
    }
    fn parallel(&self) -> usize {
        1
    }
    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error> {
        let dir = if path.is_empty() {
            let mut ftp = self.take().await?;
            let r = ftp.pwd().await;
            self.done(ftp, r)?
        } else {
            path.into()
        };
        let dir = normalize(line(&dir)?);
        let lines = match self.lines(&dir).await {
            Err(e)
                if self.tls.is_some() && !self.tls12.load(Relaxed) && is_reply(&e, 425)
                    || matches!(&e, FtpError::UnexpectedResponse(r) if r.status.code() == 522) =>
            {
                self.tls12.store(true, Relaxed);
                self.idle.lock().unwrap().clear();
                self.lines(&dir).await
            }
            r => r,
        };
        let lines = lines.map_err(explain)?;
        Ok((dir, lines.iter().filter_map(|l| File::parse(l)).collect()))
    }
    async fn read(
        &self,
        path: &str,
        from: u64,
        out: &mut fs::File,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let mut ftp = self.take().await?;
        ftp.resume_transfer(usize::try_from(from)?)
            .await
            .map_err(explain)?;
        let mut data = match ftp.retr_as_stream(line(path)?).await {
            Ok(d) => Data(Some(d)),
            Err(e) => return self.done(ftp, Err(e)),
        };
        match pump(data.stream(), out, done).await {
            // Beaucoup de serveurs coupent sans fin TLS propre ; leur réponse et la taille du fichier font foi.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => out.flush().await?,
            r => r?,
        }
        let r = data.finish().await;
        self.done(ftp, r)
    }
    async fn write(
        &self,
        local: &Path,
        path: &str,
        from: u64,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let path = line(path)?;
        let mut source = fs::File::open(local).await?;
        source.seek(SeekFrom::Start(from)).await?;
        let mut ftp = self.take().await?;
        ftp.resume_transfer(usize::try_from(from)?)
            .await
            .map_err(explain)?;
        let mut data = match ftp.put_with_stream(path).await {
            Ok(d) => Data(Some(d)),
            Err(e) => return self.done(ftp, Err(e)),
        };
        pump(&mut source, data.stream(), done).await?;
        let r = data.finish().await;
        self.done(ftp, r)
    }
    async fn make_folder(&self, path: &str) -> Result<(), Error> {
        let ok = [Status::PathCreated, Status::CommandOk];
        self.command(format!("MKD {path}"), &ok).await
    }
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
        let mut ftp = self.take().await?;
        let r = ftp.rename(line(from)?, line(to)?).await;
        self.done(ftp, r)
    }
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), Error> {
        self.command(format!("SITE CHMOD {mode:o} {path}"), &DONE)
            .await
    }
    async fn remove_file(&self, path: &str) -> Result<(), Error> {
        self.command(format!("DELE {path}"), &DONE).await
    }
    async fn remove_folder(&self, path: &str) -> Result<(), Error> {
        self.command(format!("RMD {path}"), &DONE).await
    }
}

async fn open(o: Options, screen: &dyn Screen) -> Result<Ftp, Error> {
    let s = o.session;
    s.validate()?;
    let port = u16::try_from(s.port.unwrap_or(21))?;
    let tls = if s.tls {
        let trust = Trust::new(format!("{}:{port}", s.host), o.certificates)?;
        let connector = |versions: &[&'static _]| -> Result<_, Error> {
            Ok(TlsConnector::from(Arc::new(trust.config(versions)?)))
        };
        Some(Arc::new(Tls {
            any: connector(rustls::ALL_VERSIONS)?,
            old: connector(&[&rustls::version::TLS12])?,
            trust,
        }))
    } else {
        None
    };
    let anonymous = s.user.is_empty();
    let mut ftp = Ftp {
        user: if anonymous {
            "anonymous".into()
        } else {
            s.user
        },
        host: s.host,
        port,
        password: String::new(),
        tls,
        tls12: AtomicBool::new(false),
        idle: Mutex::default(),
    };
    let place = format!("{}@{}", ftp.user, ftp.host);
    let ask = |detail: String| ask_secret(screen, "Mot de passe", detail);
    if !anonymous {
        let saved = match o.password {
            Some(read) => tokio::task::spawn_blocking(read).await??,
            None => None,
        };
        ftp.password = match saved {
            Some(p) => p,
            None => ask(format!("Mot de passe de {place}")).await?,
        };
    }
    let mut refused = 0;
    loop {
        let e = match ftp.connect().await {
            Ok(first) => {
                ftp.free(first);
                return Ok(ftp);
            }
            Err(e) => e,
        };
        if is_reply(&e, 530) && !anonymous && refused < 3 {
            refused += 1;
            ftp.password = ask(format!("Mot de passe refusé. Mot de passe de {place}")).await?;
        } else if let Some(tls) = &ftp.tls
            && tls.trust.ask(screen).await?
        {
        } else {
            return Err(explain(e));
        }
    }
}

/// Toute la vie d'une session FTP. Chaque commande se reconnecte au besoin : seule la fermeture de l'onglet y met fin.
pub async fn run(o: Options, screen: Arc<dyn Screen>, mut input: Inputs) {
    let end = match open(o, &*screen).await {
        Ok(ftp) => {
            screen.connected(Services {
                files: Some(Arc::new(ftp)),
                ..Default::default()
            });
            while input.recv().await.is_some() {}
            End::Exited
        }
        Err(e) => End::Lost(e.to_string()),
    };
    screen.ended(end);
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_cannot_add_commands() {
        assert!(super::line("été 1.txt").is_ok());
        assert!(super::line("a\r\nDELE b").is_err());
    }
}
