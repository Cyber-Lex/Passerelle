//! Mini-serveurs HTTP et TFTP : un dossier prêté au réseau local, sans mot de passe, tant que la tâche vit.
//! HTTP : RFC 9110 et 9112, lecture seule. TFTP : RFC 1350, options RFC 2347, 2348 et 2349.
// shortcut: IPv4 seulement et pas de reprise (Range) en HTTP, à ajouter si un client en a besoin.
use crate::{Error, reseau::Line};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    fmt::Write,
    net::{Ipv4Addr, SocketAddr},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc::UnboundedSender,
    task::JoinSet,
    time::timeout,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Http,
    Tftp,
}

const CLIENTS: usize = 64;
const MAX_UPLOAD: u64 = 1 << 30;

/// Un nom venu du réseau s'affiche sans caractère de commande.
fn visible(text: &str) -> String {
    let safe = |c: char| if c.is_control() { '?' } else { c };
    text.chars().take(200).map(safe).collect()
}

/// Morceaux d'un nom demandé ; aucun ne peut remonter, changer de disque ou viser un fichier caché.
fn parts(name: &str) -> Option<Vec<&str>> {
    let parts: Vec<_> = name.split('/').filter(|p| !p.is_empty()).collect();
    let plain = |p: &&str| {
        let mut c = Path::new(p).components();
        let one = matches!(c.next(), Some(Component::Normal(n)) if n == *p) && c.next().is_none();
        one && !p.starts_with('.') && !p.contains(['\0', ':'])
    };
    parts.iter().all(plain).then_some(parts)
}

/// Chemin réel, liens suivis, s'il reste dans le dossier prêté.
fn resolve(root: &Path, name: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    path.extend(parts(name)?);
    let real = path.canonicalize().ok()?;
    let inside = real.strip_prefix(root).ok()?;
    let mut step = root.to_path_buf();
    let hidden = |c: Component| {
        step.push(c);
        crate::fichiers::is_hidden(&step)
    };
    (!inside.components().any(hidden)).then_some(real)
}

/// Un fichier ordinaire et sa taille ; un tube ou un périphérique bloquerait.
async fn open(path: &Path) -> Option<(File, u64)> {
    if !tokio::fs::metadata(path).await.ok()?.is_file() {
        return None;
    }
    let f = File::open(path).await.ok()?;
    let size = f.metadata().await.ok()?.len();
    Some((f, size))
}

/// Sert `root` jusqu'à l'abandon de la tâche. Les adresses partent en `Status`, chaque demande en `Row`.
pub async fn serve(
    kind: Kind,
    root: PathBuf,
    port: u16,
    writable: bool,
    to: UnboundedSender<Line>,
) {
    if let Err(e) = start(kind, &root, port, writable, &to).await {
        let _ = to.send(Line::Failed(e.to_string()));
    }
}

async fn start(
    kind: Kind,
    root: &Path,
    port: u16,
    writable: bool,
    to: &UnboundedSender<Line>,
) -> Result<(), Error> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("{} : {e}", root.display()))?;
    if !root.is_dir() {
        return Err(format!("{} n'est pas un dossier", root.display()).into());
    }
    let root: Arc<Path> = root.into();
    let all = (Ipv4Addr::UNSPECIFIED, port);
    let refused = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::AddrInUse => format!("Le port {port} est déjà pris."),
        std::io::ErrorKind::PermissionDenied => {
            format!("Le système refuse le port {port} : choisissez-en un au-dessus de 1024.")
        }
        _ => format!("Port {port} : {e}"),
    };
    let ready = |port: u16| {
        let list = crate::reseau::networks().into_iter().map(|n| match kind {
            Kind::Http => format!("http://{}:{port}/", n.ip),
            Kind::Tftp => format!("{} (port {port})", n.ip),
        });
        let _ = to.send(Line::Status(list.collect::<Vec<_>>().join("\n")));
    };
    match kind {
        Kind::Http => {
            let listener = TcpListener::bind(all).await.map_err(refused)?;
            ready(listener.local_addr()?.port());
            http(root, listener, to).await;
        }
        Kind::Tftp => {
            let socket = UdpSocket::bind(all).await.map_err(refused)?;
            ready(socket.local_addr()?.port());
            tftp(root, socket, writable, to).await;
        }
    }
    Ok(())
}

/// Attend une place, puis fait le ménage des tâches finies.
async fn room(tasks: &mut JoinSet<()>) {
    while tasks.len() >= CLIENTS {
        tasks.join_next().await;
    }
    while tasks.try_join_next().is_some() {}
}

async fn http(root: Arc<Path>, listener: TcpListener, to: &UnboundedSender<Line>) {
    let mut tasks = JoinSet::new();
    loop {
        let Ok((mut client, peer)) = listener.accept().await else {
            // Trop de fichiers ouverts, par exemple : passager.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        room(&mut tasks).await;
        let (root, to) = (root.clone(), to.clone());
        tasks.spawn(async move {
            if let Ok(Some((what, good))) = answer(&root, &mut client).await {
                let cells = vec![peer.ip().to_string(), what];
                let _ = to.send(Line::Row(cells, Some(good)));
            }
        });
    }
}

const SLOW: Duration = Duration::from_secs(15);

async fn head(client: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > 16_384 || client.read_buf(&mut head).await? == 0 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    Ok(head)
}

/// Répond à une demande ; rend ce qu'il faut en écrire au journal.
async fn answer(root: &Path, client: &mut TcpStream) -> std::io::Result<Option<(String, bool)>> {
    let head = timeout(SLOW, head(client)).await??;
    let end = head.iter().position(|b| *b == b'\r').unwrap_or(0);
    let line = String::from_utf8_lossy(&head[..end]).into_owned();
    let words: Vec<_> = line.split(' ').collect();
    let (method, target) = (words[0], *words.get(1).unwrap_or(&""));
    let text = "text/plain; charset=utf-8";
    let (mut extra, mut file) = (String::new(), None);
    let raw = target.split('?').next().unwrap_or_default();
    let path = percent_decode_str(raw).decode_utf8().unwrap_or_default();
    let real = resolve(root, &path).filter(|_| path.starts_with('/'));
    let (status, kind, body) = if words.len() != 3 || !words[2].starts_with("HTTP/1.") {
        ("400 Bad Request", text, "Requête invalide\n".into())
    } else if !["GET", "HEAD"].contains(&method) {
        extra = "Allow: GET, HEAD\r\n".into();
        ("405 Method Not Allowed", text, "Lecture seule\n".into())
    } else if let Some(real) = real {
        if real.is_dir() && path.ends_with('/') {
            let root = root.to_path_buf();
            let shown = path.to_string();
            let page = tokio::task::spawn_blocking(move || page(&root, &real, &shown)).await?;
            ("200 OK", "text/html; charset=utf-8", page)
        } else if real.is_dir() {
            // Reconstruite à partir des morceaux : « //site » ne doit pas renvoyer ailleurs.
            extra = "Location: /".into();
            for p in parts(&path).unwrap_or_default() {
                let _ = write!(extra, "{}/", utf8_percent_encode(p, NON_ALPHANUMERIC));
            }
            extra += "\r\n";
            ("301 Moved Permanently", text, String::new())
        } else {
            file = open(&real).await;
            match file {
                Some(_) => ("200 OK", mime(&real), String::new()),
                None => ("403 Forbidden", text, "Lecture refusée\n".into()),
            }
        }
    } else {
        ("404 Not Found", text, "Introuvable\n".into())
    };
    let size = file.as_ref().map_or(body.len() as u64, |f| f.1);
    let mut reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {size}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}\r\n"
    )
    .into_bytes();
    let good = status.starts_with(['2', '3']);
    let mut done = format!("{} → {}", visible(&path), &status[..3]);
    if method != "HEAD" {
        reply.extend(body.as_bytes());
    }
    timeout(SLOW, client.write_all(&reply)).await??;
    if let Some((f, size)) = file.filter(|_| method == "GET") {
        // La taille annoncée est tenue même si le fichier grandit.
        let (mut f, mut sent) = (f.take(size), 0);
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let n = f.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            let ok = matches!(
                timeout(SLOW, client.write_all(&buffer[..n])).await,
                Ok(Ok(()))
            );
            if !ok {
                let _ = write!(done, ", interrompu après {sent} octets");
                return Ok(Some((done, false)));
            }
            sent += n as u64;
        }
        let _ = write!(done, ", {sent} octets");
    }
    client.shutdown().await?;
    Ok(Some((done, good)))
}

fn mime(path: &Path) -> &'static str {
    let end = path.extension().unwrap_or_default().to_string_lossy();
    match end.to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "txt" | "log" | "md" | "cfg" | "conf" | "ini" | "sh" | "yml" | "yaml" | "csv" => {
            "text/plain; charset=utf-8"
        }
        "json" => "application/json",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(root: &Path, dir: &Path, path: &str) -> String {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| Some((resolve(root, &format!("{path}/{n}"))?.metadata().ok()?, n)))
        .collect();
    names.sort_by_key(|(m, n)| (!m.is_dir(), n.to_lowercase()));
    let mut rows = String::new();
    if path != "/" {
        rows += "<li><a href=\"../\">Dossier parent</a></li>\n";
    }
    for (m, n) in names {
        let (link, name) = (utf8_percent_encode(&n, NON_ALPHANUMERIC), escape(&n));
        let _ = if m.is_dir() {
            writeln!(rows, "<li><a href=\"{link}/\">{name}/</a></li>")
        } else {
            let size = m.len();
            writeln!(
                rows,
                "<li><a href=\"{link}\">{name}</a> — {size} octets</li>"
            )
        };
    }
    let title = escape(path);
    format!(
        "<!DOCTYPE html><html lang=\"fr\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>:root{{color-scheme:light dark}}body{{font:16px system-ui,sans-serif;margin:2em}}li{{margin:.4em 0}}</style><h1>{title}</h1><ul>\n{rows}</ul></html>"
    )
}

async fn tftp(root: Arc<Path>, socket: UdpSocket, writable: bool, to: &UnboundedSender<Line>) {
    let mut tasks = JoinSet::new();
    let mut buffer = [0; 2048];
    loop {
        // Windows rend ici l'erreur d'un envoi précédent refusé par l'autre bout.
        let Ok((n, peer)) = socket.recv_from(&mut buffer).await else {
            tokio::time::sleep(Duration::from_millis(10)).await;
            continue;
        };
        room(&mut tasks).await;
        let (root, to, request) = (root.clone(), to.clone(), buffer[..n].to_vec());
        tasks.spawn(async move {
            let Some((what, result)) = transfer(&root, &request, peer, writable).await else {
                return;
            };
            let good = result.is_ok();
            let end = result.map_or_else(|e| e, |n| format!("{n} octets"));
            let cells = vec![peer.ip().to_string(), format!("{} : {end}", visible(&what))];
            let _ = to.send(Line::Row(cells, Some(good)));
        });
    }
}

/// Un transfert, sur son propre port (RFC 1350, §4). `None` : ce n'était pas une demande.
async fn transfer(
    root: &Path,
    request: &[u8],
    peer: SocketAddr,
    writable: bool,
) -> Option<(String, Result<u64, String>)> {
    let reading = match request.get(..2)? {
        [0, 1] => true,
        [0, 2] => false,
        _ => return None,
    };
    let fields: Vec<_> = request[2..]
        .split(|b| *b == 0)
        .map(String::from_utf8_lossy)
        .collect();
    let [name, mode, options @ ..] = &fields[..] else {
        return None;
    };
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    socket.connect(peer).await.ok()?;
    let link = Link(socket);
    let result = if !mode.eq_ignore_ascii_case("octet") {
        Err((4, "mode binaire (octet) seulement".into()))
    } else if reading {
        send(&link, root, name, options).await
    } else if writable {
        receive(&link, root, name, options).await
    } else {
        Err((2, "serveur en lecture seule".into()))
    };
    let result = match result {
        Err((code, why)) => {
            let packet = [&[0, 5, 0, code], why.as_bytes(), &[0]].concat();
            let _ = link.0.send(&packet).await;
            Err(why)
        }
        Ok(n) => Ok(n),
    };
    let what = if reading { "lecture" } else { "envoi" };
    Some((format!("{what} de {name}"), result))
}

/// Code d'erreur TFTP et explication.
type Refusal = (u8, String);

struct Link(UdpSocket);

impl Link {
    /// Envoie `packet` jusqu'à recevoir le type et le numéro attendus.
    async fn exchange(&self, packet: &[u8], kind: u8, n: u16) -> Result<Vec<u8>, Refusal> {
        let lost = || (0, "interrompu".to_string());
        let mut buffer = vec![0; 2048];
        for _ in 0..6 {
            self.0.send(packet).await.map_err(|_| lost())?;
            let wait = timeout(Duration::from_secs(1), async {
                loop {
                    let c = self.0.recv(&mut buffer).await.map_err(|_| lost())?;
                    if c >= 4 && buffer[1] == 5 {
                        return Err(lost());
                    }
                    if c >= 4 && buffer[1] == kind && buffer[2..4] == n.to_be_bytes() {
                        return Ok(buffer[4..c].to_vec());
                    }
                }
            });
            if let Ok(result) = wait.await {
                return result;
            }
        }
        Err(lost())
    }
}

/// Taille de bloc retenue, et réponse aux options demandées.
fn options(
    asked: &[std::borrow::Cow<str>],
    size: Option<u64>,
) -> Result<(usize, Vec<u8>), Refusal> {
    let (mut block, mut reply) = (512, vec![0, 6]);
    for pair in asked.as_chunks::<2>().0 {
        let (name, Ok(value)) = (pair[0].to_lowercase(), pair[1].parse::<u64>()) else {
            continue;
        };
        let value = match name.as_str() {
            // 1468 : tient dans une trame Ethernet sans découpage.
            "blksize" if value >= 8 => {
                block = value.min(1468) as usize;
                block as u64
            }
            "tsize" if size.is_none() && value > MAX_UPLOAD => {
                return Err((3, "fichier trop gros".into()));
            }
            "tsize" => size.unwrap_or(value),
            _ => continue,
        };
        reply.extend(format!("{name}\0{value}\0").as_bytes());
    }
    Ok((block, reply))
}

async fn send(
    link: &Link,
    root: &Path,
    name: &str,
    asked: &[std::borrow::Cow<'_, str>],
) -> Result<u64, Refusal> {
    let missing = || (1, "fichier introuvable".to_string());
    let path = resolve(root, name).ok_or_else(missing)?;
    let (mut file, size) = open(&path).await.ok_or_else(missing)?;
    let (block, reply) = options(asked, Some(size))?;
    if reply.len() > 2 {
        link.exchange(&reply, 4, 0).await?;
    }
    let (mut total, mut n) = (0, 1u16);
    loop {
        let mut packet = [&[0, 3], &n.to_be_bytes()[..]].concat();
        let read = (&mut file)
            .take(block as u64)
            .read_to_end(&mut packet)
            .await;
        let count = read.map_err(|_| (0, "erreur de lecture".to_string()))?;
        link.exchange(&packet, 4, n).await?;
        total += count as u64;
        n = n.wrapping_add(1);
        if count < block {
            return Ok(total);
        }
    }
}

async fn receive(
    link: &Link,
    root: &Path,
    name: &str,
    asked: &[std::borrow::Cow<'_, str>],
) -> Result<u64, Refusal> {
    let no = || (2, "nom refusé".to_string());
    let list = parts(name).ok_or_else(no)?;
    let (last, dirs) = list.split_last().ok_or_else(no)?;
    let dir = resolve(root, &dirs.join("/")).ok_or_else(no)?;
    let target = dir.join(last);
    let exists = || (6, "le fichier existe déjà".to_string());
    if target.symlink_metadata().is_ok() {
        return Err(exists());
    }
    let (block, reply) = options(asked, None)?;
    let mut new = tempfile::Builder::new();
    new.prefix(".passerelle-");
    #[cfg(unix)]
    new.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644));
    let part = new
        .tempfile_in(dir)
        .map_err(|_| (2, "écriture refusée".to_string()))?;
    let full = |_| (3, "disque plein".to_string());
    let mut file = File::from_std(part.reopen().map_err(full)?);
    let mut ack = if reply.len() > 2 {
        reply
    } else {
        vec![0, 4, 0, 0]
    };
    let (mut total, mut n) = (0, 1u16);
    loop {
        let data = link.exchange(&ack, 3, n).await?;
        total += data.len() as u64;
        if total > MAX_UPLOAD {
            return Err((3, "fichier trop gros".into()));
        }
        file.write_all(&data).await.map_err(full)?;
        ack = [&[0, 4], &n.to_be_bytes()[..]].concat();
        if data.len() < block {
            break;
        }
        n = n.wrapping_add(1);
    }
    file.sync_all().await.map_err(full)?;
    // Le dernier accusé ne part qu'une fois le fichier en place, sans jamais en remplacer un apparu entre-temps.
    part.persist_noclobber(target).map_err(|_| exists())?;
    // Si cet accusé se perd, l'appareil renvoie son dernier bloc.
    let mut buffer = [0; 2048];
    for _ in 0..6 {
        let _ = link.0.send(&ack).await;
        if timeout(Duration::from_secs(1), link.0.recv(&mut buffer))
            .await
            .is_err()
        {
            break;
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    async fn port(rx: &mut UnboundedReceiver<Line>) -> u16 {
        match rx.recv().await {
            Some(Line::Status(s)) => {
                let digits = s.lines().next().unwrap().trim_end_matches(['/', ')']);
                digits.rsplit([':', ' ']).next().unwrap().parse().unwrap()
            }
            other => panic!("{other:?}"),
        }
    }

    /// Nom à échapper, sa forme dans la page, puis dans l'adresse. Windows interdit « < ».
    const ODD: [&str; 3] = if cfg!(windows) {
        ["é&b.txt", "é&amp;b.txt", "%C3%A9%26b.txt"]
    } else {
        ["é<b>.txt", "é&lt;b&gt;.txt", "%C3%A9%3Cb%3E.txt"]
    };

    fn folder() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("sous dossier")).unwrap();
        std::fs::write(d.path().join("sous dossier").join(ODD[0]), "bonjour").unwrap();
        std::fs::write(d.path().join(".secret"), "non").unwrap();
        std::fs::write(d.path().join("gros"), vec![7; 1024 * 3]).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let mut hidden = std::fs::File::options();
            hidden.write(true).create(true).attributes(2);
            hidden.open(d.path().join("secret.txt")).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", d.path().join("dehors")).unwrap();
        d
    }

    async fn ask(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let _ = s.write_all(request.as_bytes()).await;
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out).await;
        String::from_utf8_lossy(&out).into_owned()
    }

    #[tokio::test]
    async fn http_stays_in_the_folder() {
        let d = folder();
        let (to, mut rx) = unbounded_channel();
        let server = tokio::spawn(serve(Kind::Http, d.path().into(), 0, false, to));
        let port = port(&mut rx).await;
        let get = async |p: &str| ask(port, &format!("GET {p} HTTP/1.1\r\n\r\n")).await;
        let home = get("/").await;
        assert!(
            home.contains("sous dossier/") && home.contains("gros"),
            "{home}"
        );
        assert!(
            !home.contains("secret") && !home.contains("dehors"),
            "{home}"
        );
        let page = get("/sous%20dossier/").await;
        assert!(page.contains(ODD[1]) && !page.contains(ODD[0]), "{page}");
        assert!(
            get(&format!("/sous%20dossier/{}", ODD[2]))
                .await
                .ends_with("bonjour")
        );
        assert!(
            get("//sous%20dossier")
                .await
                .contains("Location: /sous%20dossier/\r\n")
        );
        for bad in [
            "/.secret",
            "/../",
            "/%2e%2e/etc/passwd",
            "/dehors/hosts",
            "/rien",
            "/a%00b",
            "gros",
            "/sous%20dossier/..%2f.secret",
            "/sous%20dossier/../.secret",
            "/sous%20dossier/..%5c.secret",
            "/C:/Windows/win.ini",
            "/C%3a%5cWindows%5cwin.ini",
            "/%5c%5clocalhost%5cC$/Windows/win.ini",
            "/gros::$DATA",
            "/secret.txt",
        ] {
            assert!(get(bad).await.starts_with("HTTP/1.1 404"), "{bad}");
        }
        let head = ask(port, "HEAD /gros HTTP/1.1\r\n\r\n").await;
        assert!(head.contains("Content-Length: 3072") && head.ends_with("\r\n\r\n"));
        assert!(ask(port, "PUT /x HTTP/1.1\r\n\r\n").await.contains(" 405 "));
        assert!(ask(port, "n'importe quoi\r\n\r\n").await.contains(" 400 "));
        server.abort();
    }

    #[tokio::test]
    async fn tftp_reads_and_adds_but_never_replaces() {
        let d = folder();
        let (to, mut rx) = unbounded_channel();
        let server = tokio::spawn(serve(Kind::Tftp, d.path().into(), 0, true, to));
        let port = port(&mut rx).await;
        let client = || async { UdpSocket::bind("127.0.0.1:0").await.unwrap() };
        let mut b = [0; 2048];
        // Lecture par blocs de 1024 : trois pleins puis un vide.
        let c = client().await;
        let ask = b"\0\x01gros\0octet\0blksize\x001024\0tsize\x000\0";
        c.send_to(ask, ("127.0.0.1", port)).await.unwrap();
        let (n, from) = c.recv_from(&mut b).await.unwrap();
        assert_eq!(&b[..n], b"\0\x06blksize\x001024\0tsize\x003072\0");
        c.send_to(&[0, 4, 0, 0], from).await.unwrap();
        for (i, size) in [(1, 1024), (2, 1024), (3, 1024), (4, 0)] {
            let n = c.recv_from(&mut b).await.unwrap().0;
            assert_eq!((b[1], b[3], n), (3, i, size + 4));
            c.send_to(&[0, 4, 0, i], from).await.unwrap();
        }
        // Envoi, puis second envoi du même nom.
        let c = client().await;
        c.send_to(b"\0\x02neuf\0octet\0", ("127.0.0.1", port))
            .await
            .unwrap();
        let (n, from) = c.recv_from(&mut b).await.unwrap();
        assert_eq!(&b[..n], [0, 4, 0, 0]);
        c.send_to(b"\0\x03\0\x01contenu", from).await.unwrap();
        let n = c.recv_from(&mut b).await.unwrap().0;
        assert_eq!(&b[..n], [0, 4, 0, 1]);
        assert_eq!(std::fs::read(d.path().join("neuf")).unwrap(), b"contenu");
        for (bad, code) in [
            (&b"\0\x02neuf\0octet\0"[..], 6),
            (b"\0\x02../neuf2\0octet\0", 2),
            (b"\0\x02dehors/x\0octet\0", 2),
            (b"\0\x01.secret\0octet\0", 1),
            (b"\0\x01gros\0netascii\0", 4),
        ] {
            let c = client().await;
            c.send_to(bad, ("127.0.0.1", port)).await.unwrap();
            c.recv_from(&mut b).await.unwrap();
            assert_eq!((b[1], b[3]), (5, code), "{bad:?}");
        }
        server.abort();
    }
}
