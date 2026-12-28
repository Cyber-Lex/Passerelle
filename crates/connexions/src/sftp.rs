//! Fichiers d'un serveur SSH : SFTP, et les mêmes opérations en administrateur par `sudo`.
use crate::{
    Error, Field, Screen, ask,
    fichiers::{Conflict, File, Files, Type, join, save_by_rename},
    ssh::Connection,
};
use async_trait::async_trait;
use futures_util::{StreamExt, stream::FuturesOrdered};
use russh::ChannelMsg;
use russh_sftp::{
    client::RawSftpSession,
    protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode},
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Mutex, OnceCell},
};

/// Bloc que tout serveur accepte, et nombre de blocs en route : sans cela, le débit s'effondre avec la distance.
const BLOCK: usize = 32 << 10;
const FLYING: usize = 64;

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Connection {
    /// Lance `command` par `sh` : le shell de l'utilisateur peut être fish ou csh. `input`, puis le contenu de `source`,
    /// vont à son entrée ; sa sortie va dans `sink`, ou est rendue.
    pub(crate) async fn exec(
        &self,
        command: &str,
        input: &[u8],
        source: Option<&mut fs::File>,
        mut sink: Option<&mut fs::File>,
        done: &AtomicU64,
    ) -> Result<Vec<u8>, Error> {
        // Un serveur limite les canaux ouverts à la fois (10 par défaut) : attendre qu'un autre se termine.
        let mut tries = 0;
        let channel = loop {
            match self.handle.channel_open_session().await {
                Err(russh::Error::ChannelOpenFailure(_)) if tries < 20 => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
                r => break r?,
            }
        };
        channel
            .exec(true, format!("sh -c {}", quote(command)))
            .await?;
        let (mut read, write) = channel.split();
        let feed = async {
            if !input.is_empty() {
                write.data(input).await?;
            }
            if let Some(source) = source {
                let mut block = vec![0; BLOCK];
                loop {
                    let n = source.read(&mut block).await?;
                    if n == 0 {
                        break;
                    }
                    write.data(&block[..n]).await?;
                    done.fetch_add(n as u64, Relaxed);
                }
            }
            write.eof().await?;
            Ok::<(), Error>(())
        };
        let collect = async {
            let (mut out, mut errors, mut code) = (Vec::new(), Vec::new(), None);
            while let Some(message) = read.wait().await {
                match message {
                    ChannelMsg::Data { data } => match &mut sink {
                        Some(f) => {
                            f.write_all(&data).await?;
                            done.fetch_add(data.len() as u64, Relaxed);
                        }
                        None => out.extend_from_slice(&data),
                    },
                    ChannelMsg::ExtendedData { data, .. } if errors.len() < 1 << 16 => {
                        errors.extend_from_slice(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    ChannelMsg::Failure => return Err("Le serveur refuse les commandes.".into()),
                    _ => {}
                }
            }
            if let Some(f) = &mut sink {
                f.flush().await?;
            }
            let errors = String::from_utf8_lossy(&errors).trim().to_string();
            match code {
                Some(0) => Ok(out),
                Some(c) if errors.is_empty() => Err(format!("Échec (code {c})").into()),
                Some(_) => Err(errors.into()),
                None => Err(Error::from("La connexion a été coupée.")),
            }
        };
        // Un programme fini avant d'avoir tout lu : c'est sa réponse qui dit pourquoi.
        let (fed, collected) = tokio::join!(feed, collect);
        let out = collected?;
        fed?;
        Ok(out)
    }

    pub(crate) async fn run(&self, command: &str, input: &[u8]) -> Result<String, Error> {
        let out = self
            .exec(command, input, None, None, &AtomicU64::new(0))
            .await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    async fn sftp(&self) -> Result<Arc<RawSftpSession>, Error> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::WindowAdjusted { .. }) => {}
                _ => return Err("Ce serveur n'offre pas SFTP.".into()),
            }
        }
        let sftp = RawSftpSession::new(channel.into_stream());
        // Une fenêtre pleine peut attendre longtemps sur une liaison lente ; une connexion morte est vue par SSH.
        sftp.set_timeout(300);
        sftp.init().await.map_err(explain)?;
        Ok(Arc::new(sftp))
    }
}

fn explain(e: russh_sftp::client::error::Error) -> Error {
    use russh_sftp::client::error::Error as E;
    match e {
        E::Status(s) => match s.status_code {
            StatusCode::NoSuchFile => "Fichier ou dossier introuvable".into(),
            StatusCode::PermissionDenied => "Accès refusé".into(),
            StatusCode::Failure if s.error_message.is_empty() || s.error_message == "Failure" => {
                "Refusé par le serveur : existe déjà, dossier non vide ou disque plein ?".into()
            }
            _ => s.error_message.into(),
        },
        E::Timeout => "Le serveur ne répond plus.".into(),
        E::UnexpectedBehavior(_) | E::IO(_) => "La connexion est fermée.".into(),
        e => e.to_string().into(),
    }
}
fn missing(e: &russh_sftp::client::error::Error) -> bool {
    matches!(e, russh_sftp::client::error::Error::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

/// Fichier ouvert sur le serveur, refermé même si le transfert est abandonné.
struct Open {
    sftp: Arc<RawSftpSession>,
    handle: Option<SftpHandle>,
}
impl Open {
    fn id(&self) -> SftpHandle {
        self.handle.clone().unwrap_or_else(|| Vec::new().into())
    }
    /// Une erreur d'écriture peut n'apparaître qu'ici.
    async fn close(mut self) -> Result<(), Error> {
        if let Some(h) = self.handle.take() {
            self.sftp.close(h).await.map_err(explain)?;
        }
        Ok(())
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        if let (Some(h), Ok(runtime)) = (self.handle.take(), tokio::runtime::Handle::try_current())
        {
            let sftp = self.sftp.clone();
            runtime.spawn(async move { sftp.close(h).await });
        }
    }
}

pub struct Sftp {
    pub(crate) ssh: Arc<Connection>,
    /// Un canal pour parcourir, un pour les transferts : la liste reste rapide pendant un gros envoi.
    browse: Mutex<Option<Arc<RawSftpSession>>>,
    bulk: Mutex<Option<Arc<RawSftpSession>>>,
    has_shell: OnceCell<bool>,
}

impl Sftp {
    pub fn new(ssh: Arc<Connection>) -> Self {
        Self {
            ssh,
            browse: Mutex::new(None),
            bulk: Mutex::new(None),
            has_shell: OnceCell::new(),
        }
    }
    async fn channel(
        &self,
        slot: &Mutex<Option<Arc<RawSftpSession>>>,
    ) -> Result<Arc<RawSftpSession>, Error> {
        let mut slot = slot.lock().await;
        if let Some(s) = &*slot {
            return Ok(s.clone());
        }
        let s = self.ssh.sftp().await?;
        *slot = Some(s.clone());
        Ok(s)
    }
    /// Certains comptes n'ont que SFTP, sans shell.
    async fn has_shell(&self) -> bool {
        *self
            .has_shell
            .get_or_init(|| async {
                let r = self.ssh.run("echo passerelle", b"").await;
                r.is_ok_and(|t| t.trim() == "passerelle")
            })
            .await
    }
}

#[async_trait]
impl Files for Sftp {
    fn label(&self) -> &'static str {
        "SFTP"
    }
    fn is_open(&self) -> bool {
        !self.ssh.handle.is_closed()
    }
    fn overlap(&self) -> u64 {
        (BLOCK * FLYING) as u64
    }

    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error> {
        let sftp = self.channel(&self.browse).await?;
        let path = if path.is_empty() { "." } else { path };
        let real = sftp.realpath(path).await.map_err(explain)?;
        let dir = real.files.first().ok_or("Réponse SFTP inattendue")?;
        let dir = dir.filename.to_string_lossy().into_owned();
        let handle = sftp.opendir(dir.as_str()).await.map_err(explain)?.handle;
        let open = Open {
            sftp: sftp.clone(),
            handle: Some(handle),
        };
        let mut out = Vec::new();
        loop {
            let page = match sftp.readdir(open.id()).await {
                Ok(page) => page,
                Err(russh_sftp::client::error::Error::Status(s))
                    if s.status_code == StatusCode::Eof =>
                {
                    break;
                }
                Err(e) => return Err(explain(e)),
            };
            for f in page.files {
                // Un nom qui n'est pas en UTF-8 est ignoré : agir dessus viserait un autre fichier.
                let Ok(name) = f.filename.into_string() else {
                    continue;
                };
                // Le propriétaire en toutes lettres n'est que dans la ligne « ls -l ».
                let mut words = f.longname.split_whitespace().skip(2).map(String::from);
                let names = (words.next(), words.next());
                if let Some(mut f) = file(&name, &f.attrs) {
                    f.owner = names.0.unwrap_or(f.owner);
                    f.group = names.1.unwrap_or(f.group);
                    out.push(f);
                }
            }
        }
        open.close().await?;
        Ok((dir, out))
    }

    async fn stat(&self, path: &str) -> Result<Option<File>, Error> {
        let sftp = self.channel(&self.browse).await?;
        match sftp.lstat(path).await {
            Ok(a) => Ok(file(crate::fichiers::split(path).1, &a.attrs)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(explain(e)),
        }
    }

    async fn read(
        &self,
        path: &str,
        from: u64,
        out: &mut fs::File,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let sftp = self.channel(&self.bulk).await?;
        let handle = sftp
            .open(path, OpenFlags::READ, FileAttributes::default())
            .await
            .map_err(explain)?
            .handle;
        let open = Open {
            sftp: sftp.clone(),
            handle: Some(handle),
        };
        let id = open.id();
        let size = sftp.fstat(&id).await.map_err(explain)?.attrs.size;
        let size = size.unwrap_or(0);
        // Rend toujours le bloc entier, sauf en fin de fichier : un serveur peut répondre par petits morceaux.
        let block = |at: u64, len: usize| {
            let (sftp, id) = (&sftp, &id);
            async move {
                let mut data = Vec::new();
                while data.len() < len {
                    let rest = (len - data.len()) as u32;
                    match sftp.read(id, at + data.len() as u64, rest).await {
                        Ok(d) if d.data.is_empty() => break,
                        Ok(d) if data.is_empty() => data = d.data,
                        Ok(d) => data.extend(d.data),
                        Err(russh_sftp::client::error::Error::Status(s))
                            if s.status_code == StatusCode::Eof =>
                        {
                            break;
                        }
                        Err(e) => return Err(explain(e)),
                    }
                }
                Ok(data)
            }
        };
        let mut next = from;
        let mut flying = FuturesOrdered::new();
        loop {
            while next < size && flying.len() < FLYING {
                let len = BLOCK.min(usize::try_from(size - next).unwrap_or(BLOCK));
                flying.push_back(block(next, len));
                next += len as u64;
            }
            let Some(data) = flying.next().await else {
                break;
            };
            let data = data?;
            if data.is_empty() {
                break;
            }
            out.write_all(&data).await?;
            done.fetch_add(data.len() as u64, Relaxed);
        }
        drop(flying);
        // Fichier sans taille annoncée, comme dans /proc.
        let unknown = size == 0;
        loop {
            let data = if unknown {
                block(next, BLOCK).await?
            } else {
                Vec::new()
            };
            if data.is_empty() {
                break;
            }
            out.write_all(&data).await?;
            next += data.len() as u64;
            done.fetch_add(data.len() as u64, Relaxed);
        }
        out.flush().await?;
        open.close().await
    }

    async fn write(
        &self,
        local: &Path,
        path: &str,
        from: u64,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let sftp = self.channel(&self.bulk).await?;
        let mut source = fs::File::open(local).await?;
        #[allow(unused_mut)]
        let mut attrs = FileAttributes::default();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // Comme sftp : un script envoyé reste exécutable.
            attrs.permissions = Some(source.metadata().await?.mode() & 0o777);
        }
        let mut flags = OpenFlags::WRITE | OpenFlags::CREATE;
        if from == 0 {
            flags |= OpenFlags::TRUNCATE;
        }
        let handle = sftp.open(path, flags, attrs).await.map_err(explain)?.handle;
        let open = Open {
            sftp: sftp.clone(),
            handle: Some(handle),
        };
        let id = open.id();
        tokio::io::AsyncSeekExt::seek(&mut source, std::io::SeekFrom::Start(from)).await?;
        let mut at = from;
        let mut flying = FuturesOrdered::new();
        let mut block = vec![0; BLOCK];
        let mut more = true;
        while more || !flying.is_empty() {
            while more && flying.len() < FLYING {
                let n = source.read(&mut block).await?;
                if n == 0 {
                    more = false;
                    break;
                }
                let sent = sftp.write_nowait(&id, at, &block[..n]).map_err(explain)?;
                flying.push_back(async move { sent.await.map(|_| n) });
                at += n as u64;
            }
            if let Some(n) = flying.next().await {
                done.fetch_add(n.map_err(explain)? as u64, Relaxed);
            }
        }
        open.close().await
    }

    async fn make_folder(&self, path: &str) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        sftp.mkdir(path, FileAttributes::default())
            .await
            .map_err(explain)?;
        Ok(())
    }
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        sftp.rename(from, to).await.map_err(explain)?;
        Ok(())
    }
    async fn replace(&self, from: &str, to: &str) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        sftp.posix_rename(from, to).await.map_err(explain)?;
        Ok(())
    }
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        let attrs = FileAttributes {
            permissions: Some(mode),
            ..Default::default()
        };
        sftp.setstat(path, attrs).await.map_err(explain)?;
        Ok(())
    }
    async fn remove_file(&self, path: &str) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        sftp.remove(path).await.map_err(explain)?;
        Ok(())
    }
    async fn remove_folder(&self, path: &str) -> Result<(), Error> {
        let sftp = self.channel(&self.browse).await?;
        sftp.rmdir(path).await.map_err(explain)?;
        Ok(())
    }
    async fn save(
        &self,
        local: &Path,
        path: &str,
        original: &Path,
        force: bool,
    ) -> Result<(), Error> {
        if self.has_shell().await {
            commit(&self.ssh, &Plain, local, path, original, force).await
        } else {
            save_by_rename(self, local, path, original, force).await
        }
    }
}

fn file(name: &str, a: &FileAttributes) -> Option<File> {
    let kind = match a.permissions.map(|p| p & 0o170000) {
        Some(0o040000) => Type::Folder,
        Some(0o120000) => Type::Link,
        Some(0o100000) | None => Type::File,
        Some(_) => Type::Other,
    };
    let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
    Some(File {
        mode: a.permissions.map(|p| p & 0o7777),
        owner: number(a.uid),
        group: number(a.gid),
        size: a.size.unwrap_or(0),
        modified: a.mtime.map(i64::from),
        ..File::new(name, kind)?
    })
}

/// Façon de lancer une commande : telle quelle, ou en administrateur.
trait Runner: Sync {
    /// La commande complète et ce qui doit précéder son entrée.
    fn wrap(&self, command: &str) -> (String, Vec<u8>);
}
struct Plain;
impl Runner for Plain {
    fn wrap(&self, command: &str) -> (String, Vec<u8>) {
        (command.into(), Vec::new())
    }
}

/// Somme POSIX « cksum », présente sur tous les Unix.
fn cksum(data: &[u8]) -> String {
    let step = |crc: u32, byte: u8| {
        (0..8).fold(crc ^ u32::from(byte) << 24, |c, _| {
            c << 1 ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    };
    let mut crc = data.iter().fold(0, |c, b| step(c, *b));
    let mut n = data.len();
    while n > 0 {
        crc = step(crc, n as u8);
        n >>= 8;
    }
    format!("{} {}", !crc, data.len())
}

/// Le fichier arrive entier dans un dossier privé, puis le serveur le vérifie et le recopie dans l'original :
/// propriétaire, groupe, droits, ACL et liens sont conservés, et une coupure du réseau ne touche pas l'original.
async fn commit(
    ssh: &Connection,
    runner: &impl Runner,
    local: &Path,
    path: &str,
    original: &Path,
    force: bool,
) -> Result<(), Error> {
    let new = cksum(&fs::read(local).await?);
    let old = if force {
        String::new()
    } else {
        cksum(&fs::read(original).await?)
    };
    let dir = ssh
        .run("umask 077; mktemp -d", b"")
        .await?
        .trim()
        .to_string();
    if !dir.starts_with('/') || dir.len() < 6 {
        return Err("Dossier temporaire introuvable".into());
    }
    let staged = join(&dir, "f");
    let work = async {
        let mut source = fs::File::open(local).await?;
        let put = format!("umask 077; cat > {}", quote(&staged));
        ssh.exec(&put, b"", Some(&mut source), None, &AtomicU64::new(0))
            .await?;
        let script = commit_script(&staged, path, &join(&dir, "ancien"), &new, &old);
        let (command, input) = runner.wrap(&script);
        ssh.run(&command, &input).await
    };
    let result = work.await.map(drop);
    // La copie de secours est la seule version saine : ne pas l'effacer.
    if !matches!(&result, Err(e) if e.to_string().contains("Copie de secours")) {
        let (command, input) = runner.wrap(&format!("rm -rf -- {}", quote(&dir)));
        let _ = ssh.run(&command, &input).await;
    }
    result.map_err(|e| {
        if e.to_string().contains("PASSERELLE_CONFLIT") {
            Conflict.into()
        } else {
            e
        }
    })
}

/// `new`, `old` : sommes du fichier envoyé et de la version ouverte (vide : ne pas comparer).
fn commit_script(staged: &str, target: &str, backup: &str, new: &str, old: &str) -> String {
    let (n, t, b) = (quote(staged), quote(target), quote(backup));
    format!(
        r#"trap '' HUP INT TERM PIPE; umask 077
n={n}; t={t}; b={b}; new='{new}'; old='{old}'
say() {{ echo "$1" >&2; exit 1; }}
[ "$(cksum < "$n")" = "$new" ] || say "Transfert incomplet : le fichier du serveur n'a pas été modifié."
if [ -e "$t" ]; then
  [ -f "$t" ] || say "Ce n'est pas un fichier ordinaire."
  now=$(cksum < "$t") || exit 1
  [ "$now" = "$new" ] && exit 0
  [ -z "$old" ] || [ "$now" = "$old" ] || say PASSERELLE_CONFLIT
  cat "$t" > "$b" || exit 1
  [ "$(cksum < "$b")" = "$now" ] || say "Sauvegarde impossible : le fichier du serveur n'a pas été modifié."
else [ -z "$old" ] || say PASSERELLE_CONFLIT; umask 022
fi
cat "$n" > "$t" && [ "$(cksum < "$t")" = "$new" ] && exit 0
[ -f "$b" ] || {{ rm -f "$t"; exit 1; }}
[ "$(cksum < "$t")" = "$now" ] && exit 1
cat "$b" > "$t" && [ "$(cksum < "$t")" = "$now" ] && say "Écriture impossible : l'ancien contenu a été rétabli."
say "Écriture interrompue. Copie de secours sur le serveur : $b""#
    )
}

/// Mêmes opérations avec les droits d'administration, par `sudo` sur la connexion ouverte.
pub struct Sudo {
    ssh: Arc<Connection>,
    /// Absent : sudo n'en demande pas à ce compte. Gardé en mémoire seulement.
    password: Option<String>,
}

impl Sudo {
    /// Vrai si `sudo` demande un mot de passe à ce compte.
    pub async fn needs_password(ssh: &Connection) -> bool {
        ssh.run("sudo -k -n true", b"").await.is_err()
    }
    /// Demande le mot de passe à l'utilisateur s'il en faut un.
    pub async fn open(ssh: Arc<Connection>, screen: &dyn Screen) -> Result<Self, Error> {
        let mut password = None;
        if Self::needs_password(&ssh).await {
            let field = Field {
                label: "Mot de passe".into(),
                secret: true,
            };
            let detail = "Mot de passe de votre compte sur le serveur. Il n'est gardé qu'en mémoire, jusqu'à la fin de la session.";
            let title = "Mode administrateur (sudo)";
            let answer = ask(screen, title, detail.into(), "Valider", vec![field]).await;
            password = answer.and_then(|mut a| a.pop());
            if password.is_none() {
                return Err("Mode administrateur annulé.".into());
            }
        }
        Self::new(ssh, password).await
    }
    /// Vérifie le mot de passe avant de rendre la main.
    pub async fn new(ssh: Arc<Connection>, password: Option<String>) -> Result<Self, Error> {
        let sudo = Self { ssh, password };
        sudo.run("true")
            .await
            .map_err(|e| format!("sudo a refusé : {e}"))?;
        Ok(sudo)
    }
    async fn run(&self, command: &str) -> Result<String, Error> {
        let (command, input) = self.wrap(command);
        self.ssh.run(&command, &input).await
    }
}
impl Runner for Sudo {
    /// Le mot de passe passe par l'entrée standard, jamais dans les arguments. `-k` : sudo le demande à chaque fois,
    /// il ne peut donc pas rester dans l'entrée de la commande.
    fn wrap(&self, command: &str) -> (String, Vec<u8>) {
        let options = match self.password {
            None => "-n",
            Some(_) => "-S -p ''",
        };
        let input = self.password.as_ref().map(|p| format!("{p}\n"));
        (
            format!("sudo -k {options} sh -c {}", quote(command)),
            input.unwrap_or_default().into_bytes(),
        )
    }
}

#[async_trait]
impl Files for Sudo {
    fn label(&self) -> &'static str {
        "sudo"
    }
    fn is_open(&self) -> bool {
        !self.ssh.handle.is_closed()
    }
    fn parallel(&self) -> usize {
        2
    }
    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error> {
        let dir = if path.is_empty() { "/" } else { path };
        // Date en secondes quand « ls » sait le faire, sinon au format C ; les noms restent en UTF-8.
        let out = self
            .run(&format!(
                "unset LC_ALL; LC_TIME=C; export LC_TIME; cd {} && pwd && \
                 if ls -d --time-style=+%s / >/dev/null 2>&1; then ls -la --time-style=+%s; else ls -la; fi; \
                 [ $? -le 1 ]",
                quote(dir)
            ))
            .await?;
        let mut lines = out.lines();
        let dir = lines.next().filter(|l| l.starts_with('/'));
        let dir = dir.ok_or("Réponse inattendue")?.to_string();
        Ok((dir, lines.filter_map(File::parse).collect()))
    }
    async fn read(
        &self,
        path: &str,
        from: u64,
        out: &mut fs::File,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let p = quote(path);
        let (command, input) = self.wrap(&format!(
            "[ -f {p} ] || {{ echo 'Fichier absent ou spécial' >&2; exit 1; }}; tail -c +{} < {p}",
            from + 1
        ));
        self.ssh
            .exec(&command, &input, None, Some(out), done)
            .await?;
        Ok(())
    }
    /// « cat > » garde le propriétaire et les droits du fichier d'origine.
    async fn write(
        &self,
        local: &Path,
        path: &str,
        from: u64,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let mut source = fs::File::open(local).await?;
        tokio::io::AsyncSeekExt::seek(&mut source, std::io::SeekFrom::Start(from)).await?;
        let p = quote(path);
        let command = if from == 0 {
            format!("cat > {p}")
        } else {
            format!("[ $(wc -c < {p}) -eq {from} ] || exit 1; cat >> {p}")
        };
        let (command, input) = self.wrap(&command);
        self.ssh
            .exec(&command, &input, Some(&mut source), None, done)
            .await?;
        Ok(())
    }
    async fn make_folder(&self, path: &str) -> Result<(), Error> {
        self.run(&format!("mkdir -- {}", quote(path)))
            .await
            .map(drop)
    }
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
        let (from, to) = (quote(from), quote(to));
        // Vers un dossier existant, « mv » déplacerait dedans.
        self.run(&format!(
            "[ ! -e {to} ] || {{ echo 'Ce nom existe déjà' >&2; exit 1; }}; mv -- {from} {to}"
        ))
        .await
        .map(drop)
    }
    async fn chmod(&self, path: &str, mode: u32) -> Result<(), Error> {
        self.run(&format!("chmod {mode:o} {}", quote(path)))
            .await
            .map(drop)
    }
    async fn remove_file(&self, path: &str) -> Result<(), Error> {
        self.run(&format!("rm -f -- {}", quote(path)))
            .await
            .map(drop)
    }
    async fn remove_folder(&self, path: &str) -> Result<(), Error> {
        self.run(&format!("rmdir -- {}", quote(path)))
            .await
            .map(drop)
    }
    async fn remove(&self, path: &str, _: bool) -> Result<(), Error> {
        self.run(&format!("rm -rf -- {}", quote(path)))
            .await
            .map(drop)
    }
    async fn save(
        &self,
        local: &Path,
        path: &str,
        original: &Path,
        force: bool,
    ) -> Result<(), Error> {
        commit(&self.ssh, self, local, path, original, force).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_checksum() {
        // Valeurs de la commande « cksum ».
        assert_eq!(cksum(b""), "4294967295 0");
        assert_eq!(cksum(b"123456789"), "930766865 9");
    }
    #[test]
    fn quoting() {
        assert_eq!(quote("l'a $(x)"), r"'l'\''a $(x)'");
    }
}
