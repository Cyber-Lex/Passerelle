//! Programmes graphiques distants : l'écran X11 à utiliser, et le relais des canaux ouverts par le serveur SSH.
use crate::Error;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::OnceCell,
};

pub const PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
pub type Cookie = [u8; 16];

/// Écran X11 en service.
pub struct Display {
    /// « :3 », « localhost:10 », ou un chemin de prise pour XQuartz.
    pub name: String,
    pub cookie: Vec<u8>,
    /// Présent pour l'écran intégré.
    pub server: Option<Server>,
    /// Serveur de Windows démarré par Passerelle, avec le fichier de son jeton : arrêtés avec elle.
    _windows: Option<(Child, tempfile::NamedTempFile)>,
}

/// Écran intégré : le serveur X de TigerVNC, montré dans un onglet par notre client VNC.
/// Tout passe par des prises locales dans un dossier privé : rien n'est ouvert sur le réseau.
pub struct Server {
    pub socket: PathBuf,
    windows: Arc<AtomicUsize>,
    folder: tempfile::TempDir,
    // Ce tube fermé, le gestionnaire de fenêtres arrête le serveur, même si Passerelle est tuée.
    _alive: Option<tokio::process::ChildStdin>,
    _processes: [Child; 2],
}

impl Server {
    /// À la fermeture de l'application, dont les fils ne libèrent pas toujours tout.
    pub fn clean(&self) {
        let _ = std::fs::remove_dir_all(self.folder.path());
    }
    /// Fenêtres ouvertes par les programmes.
    pub fn windows(&self) -> usize {
        self.windows.load(Ordering::Relaxed)
    }
}

/// Démarré à la première demande, partagé par toutes les sessions.
pub struct Screen11 {
    /// Dossier contenant `bin` et `xkb` ; absent : l'écran du système.
    tools: Option<PathBuf>,
    changed: Box<dyn Fn() + Send + Sync>,
    display: OnceCell<Arc<Display>>,
}

impl Screen11 {
    pub fn new(tools: Option<PathBuf>, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            tools,
            changed: Box::new(changed),
            display: OnceCell::new(),
        })
    }
    /// L'écran, s'il est déjà démarré.
    pub fn started(&self) -> Option<&Arc<Display>> {
        self.display.get()
    }
    pub async fn get(self: &Arc<Self>) -> Result<Arc<Display>, Error> {
        let start = || async {
            Ok::<_, Error>(Arc::new(match &self.tools {
                Some(tools) => self.embedded(tools).await?,
                None => system().await?,
            }))
        };
        self.display.get_or_try_init(start).await.cloned()
    }

    async fn embedded(self: &Arc<Self>, tools: &Path) -> Result<Display, Error> {
        let bin = tools.join("bin");
        if !bin.join("Xvnc").exists() {
            return Err("L'écran X11 intégré est absent de cette copie de Passerelle.".into());
        }
        // Chemin court : une prise Unix est limitée à 104 octets. Le dossier n'est lisible que par l'utilisateur.
        let folder = tempfile::Builder::new().prefix("psl-x").tempdir()?;
        let (auth, socket) = (folder.path().join("jeton"), folder.path().join("vnc"));
        let cookie: Cookie = rand::random();
        std::fs::write(&auth, authority(&cookie))?;
        let log = std::fs::File::create(folder.path().join("journal"))?;
        let command = |name: &str| -> Result<Command, Error> {
            let mut c = Command::new(bin.join(name));
            c.env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("XAUTHORITY", &auth)
                .env("TMPDIR", std::env::temp_dir())
                .stdout(Stdio::piped())
                .stderr(log.try_clone()?)
                .kill_on_drop(true);
            Ok(c)
        };
        // Mémoire partagée : impossible à travers ssh, et Mesa (GTK 4) affiche du noir quand il la croit disponible.
        let mut server = command("Xvnc")?
            .args(["-extension", "MIT-SHM", "-displayfd", "1", "-auth"])
            .arg(&auth)
            .args(["-geometry", "1280x800", "-depth", "24", "-dpi", "96"])
            .args(["-rfbport", "-1", "-rfbunixmode", "0600", "-rfbunixpath"])
            .arg(&socket)
            .args(["-SecurityTypes", "None", "-desktop", "Écran X11", "-xkbdir"])
            .arg(tools.join("xkb"))
            .stdin(Stdio::null())
            .spawn()?;
        // Le numéro n'arrive qu'une fois l'écran prêt ; la fin du programme donne une ligne vide.
        let mut number = String::new();
        let out = server.stdout.take().ok_or("Xvnc sans sortie")?;
        BufReader::new(out).read_line(&mut number).await?;
        let number: u32 = number.trim().parse().map_err(|_| {
            let log = std::fs::read_to_string(folder.path().join("journal")).unwrap_or_default();
            let last: Vec<_> = log.lines().rev().take(4).collect();
            format!("L'écran X11 n'a pas démarré : {}", last.join(" / "))
        })?;
        let name = format!(":{number}");
        let pid = server.id().ok_or("Xvnc s'est arrêté")?.to_string();
        let mut manager = command("gestionnaire")?
            .arg(pid)
            .env("DISPLAY", &name)
            .stdin(Stdio::piped())
            .spawn()?;
        let windows = Arc::new(AtomicUsize::new(0));
        let lines = manager.stdout.take().ok_or("gestionnaire sans sortie")?;
        let (count, me) = (windows.clone(), Arc::downgrade(self));
        tokio::spawn(async move {
            let mut lines = BufReader::new(lines).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(n) = line.strip_prefix("fenetres ")
                    && let Ok(n) = n.trim().parse()
                {
                    count.store(n, Ordering::Relaxed);
                    if let Some(me) = me.upgrade() {
                        (me.changed)();
                    }
                }
            }
        });
        Ok(Display {
            name,
            cookie: cookie.into(),
            server: Some(Server {
                socket,
                windows,
                folder,
                _alive: manager.stdin.take(),
                _processes: [server, manager],
            }),
            _windows: None,
        })
    }
}

/// Une entrée au format Xauthority, valable pour toute adresse (famille 0xFFFF).
fn authority(cookie: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, 0xff];
    for field in [b"", b"", PROTOCOL.as_bytes(), cookie] {
        out.extend((field.len() as u16).to_be_bytes());
        out.extend(field);
    }
    out
}

/// Écran du système : celui du bureau sous Linux, XQuartz sur Mac.
#[cfg(unix)]
async fn system() -> Result<Display, Error> {
    let output = async |program: &str, args: &[&str]| {
        let out = Command::new(program).args(args).output().await.ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    let mut name = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty());
    if name.is_none() && cfg!(target_os = "macos") {
        // Une application lancée depuis le Finder n'a pas la variable.
        name = output("/bin/launchctl", &["getenv", "DISPLAY"]).await;
    }
    let name = name.ok_or("Aucun écran X11 sur cet ordinateur.")?;
    let xauth = if cfg!(target_os = "macos") {
        "/opt/X11/bin/xauth"
    } else {
        "xauth"
    };
    let list = output(xauth, &["list", &name]).await.unwrap_or_default();
    let cookie = list
        .lines()
        .filter_map(|l| l.split_once(PROTOCOL)?.1.trim().into())
        .find_map(unhex)
        .unwrap_or_default();
    Ok(Display {
        name,
        cookie,
        server: None,
        _windows: None,
    })
}

/// VcXsrv : celui qui tourne déjà, sinon celui qui est installé.
#[cfg(windows)]
async fn system() -> Result<Display, Error> {
    let display = |name: &str, cookie, own| Display {
        name: name.into(),
        cookie,
        server: None,
        _windows: own,
    };
    if let Some(name) = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty()) {
        return Ok(display(&name, Vec::new(), None));
    }
    let ready = || tokio::net::TcpStream::connect(("127.0.0.1", 6000));
    let name = "127.0.0.1:0";
    if ready().await.is_ok() {
        return Ok(display(name, Vec::new(), None));
    }
    let folder = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join("VcXsrv");
    let program = folder.join("vcxsrv.exe");
    if !program.exists() {
        return Err("Aucun écran X11 sur cet ordinateur : installez VcXsrv, gratuit.".into());
    }
    let cookie: Cookie = rand::random();
    let mut auth = tempfile::NamedTempFile::new()?;
    std::io::Write::write_all(&mut auth, &authority(&cookie))?;
    let server = Command::new(program)
        .args([":0", "-multiwindow", "-clipboard", "-silent-dup-error"])
        .args(["-nolisten", "inet6", "-auth"])
        .arg(auth.path())
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    for _ in 0..50 {
        if ready().await.is_ok() {
            return Ok(display(name, cookie.into(), Some((server, auth))));
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    Err("VcXsrv n'a pas démarré.".into())
}

#[cfg(unix)]
fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok();
    (0..text.len()).step_by(2).map(digit).collect()
}
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) trait Both: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Both for T {}

impl Display {
    async fn open(&self) -> Result<Box<dyn Both>, Error> {
        #[cfg(unix)]
        {
            use tokio::net::UnixStream;
            if self.name.starts_with('/') {
                // XQuartz : la prise porte le nom complet, avec ou sans numéro d'écran.
                let short = self.name.rsplit_once('.').map_or(&*self.name, |n| n.0);
                return Ok(match UnixStream::connect(&self.name).await {
                    Ok(s) => Box::new(s),
                    Err(_) => Box::new(UnixStream::connect(short).await?),
                });
            }
        }
        let (host, number) = self.name.rsplit_once(':').ok_or("DISPLAY illisible")?;
        let number: u16 = number.split('.').next().unwrap_or_default().parse()?;
        #[cfg(unix)]
        if host.is_empty() || host == "unix" {
            let path = format!("/tmp/.X11-unix/X{number}");
            return Ok(Box::new(tokio::net::UnixStream::connect(path).await?));
        }
        let host = if host.is_empty() { "127.0.0.1" } else { host };
        let port = 6000u16.checked_add(number).ok_or("DISPLAY illisible")?;
        Ok(Box::new(
            tokio::net::TcpStream::connect((host, port)).await?,
        ))
    }

    /// Relie un programme distant à l'écran. Il présente le jeton `fake`, seul connu du serveur SSH ;
    /// le vrai jeton ne quitte pas cet ordinateur.
    pub(crate) async fn relay(&self, mut remote: impl Both, fake: &Cookie) -> Result<(), Error> {
        let mut head = [0; 12];
        remote.read_exact(&mut head).await?;
        let read = |i: usize| {
            let b = [head[i], head[i + 1]];
            usize::from(match head[0] {
                b'B' => u16::from_be_bytes(b),
                _ => u16::from_le_bytes(b),
            })
        };
        let (name, data) = (read(6), read(8));
        if !matches!(head[0], b'B' | b'l') || name > 256 || data > 256 {
            return Err("Ouverture X11 illisible".into());
        }
        let padded = |n: usize| n.next_multiple_of(4);
        let mut rest = vec![0; padded(name) + padded(data)];
        remote.read_exact(&mut rest).await?;
        let given = &rest[padded(name)..][..data];
        if &rest[..name] != PROTOCOL.as_bytes() || given != fake {
            return Err("Jeton X11 refusé".into());
        }
        let mut local = self.open().await?;
        let size = |n: usize| match head[0] {
            b'B' => (n as u16).to_be_bytes(),
            _ => (n as u16).to_le_bytes(),
        };
        let name: &[u8] = if self.cookie.is_empty() {
            b""
        } else {
            PROTOCOL.as_bytes()
        };
        let mut start = head[..6].to_vec();
        start.extend(size(name.len()));
        start.extend(size(self.cookie.len()));
        start.extend([0; 2]);
        for part in [name, &self.cookie] {
            start.extend(part);
            start.resize(padded(start.len()), 0);
        }
        local.write_all(&start).await?;
        tokio::io::copy_bidirectional(&mut remote, &mut local).await?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn hello(cookie: &[u8]) -> Vec<u8> {
        let mut m = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
        m.extend(PROTOCOL.as_bytes());
        m.extend([0; 2]);
        m.extend(cookie);
        m
    }

    #[tokio::test]
    async fn the_real_cookie_replaces_the_fake_one() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("x");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let display = Arc::new(Display {
            name: path.to_str().unwrap().into(),
            cookie: vec![9; 16],
            server: None,
            _windows: None,
        });
        let run = |given: Cookie| {
            let (mut program, remote) = tokio::io::duplex(1024);
            let display = display.clone();
            let task = tokio::spawn(async move {
                display
                    .relay(remote, &[1; 16])
                    .await
                    .map_err(|e| e.to_string())
            });
            async move {
                program.write_all(&hello(&given)).await.unwrap();
                (program, task)
            }
        };
        let (program, task) = run([1; 16]).await;
        let (mut screen, _) = listener.accept().await.unwrap();
        let mut got = vec![0; 48];
        screen.read_exact(&mut got).await.unwrap();
        assert_eq!(got, hello(&[9; 16]));
        drop((program, screen));
        assert!(task.await.unwrap().is_ok());
        let (_program, task) = run([2; 16]).await;
        assert!(task.await.unwrap().unwrap_err().contains("refusé"));
    }

    #[test]
    fn hexadecimal() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
        assert_eq!(unhex("0é"), None);
    }
}
