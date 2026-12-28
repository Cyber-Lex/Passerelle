//! Outils réseau : ping et traceroute du système, lus ligne à ligne ; DNS, ports, appareils et réveil sans programme.
use crate::Error;
use hickory_resolver::{Resolver, proto::rr::RecordType};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::{TcpStream, UdpSocket},
    process::Command,
    sync::mpsc::UnboundedSender,
    task::JoinSet,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Ping,
    Route,
    Dns,
    Ports,
    Devices,
    Wake,
}

impl Tool {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Ping, "Ping"),
        (Self::Route, "Traceroute"),
        (Self::Dns, "DNS"),
        (Self::Ports, "Ports"),
        (Self::Devices, "Appareils"),
        (Self::Wake, "Réveil"),
    ];
    pub fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Ping => &["Paquet", "Temps"],
            Self::Route => &["Étape", "Machine", "Temps"],
            Self::Dns => &["Type", "Valeur", "Durée de vie"],
            Self::Ports => &["Port", "État"],
            Self::Devices => &["Adresse", "Nom", "Adresse MAC", "Services"],
            Self::Wake => &["Envoyé à"],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// Cases du tableau, et bon ou mauvais résultat.
    Row(Vec<String>, Option<bool>),
    Status(String),
    Failed(String),
}

/// Le nom part en argument d'un programme : ni option, ni espace, ni caractère de commande.
pub fn host(text: &str) -> Result<String, Error> {
    let mut h = text.trim();
    if let Some(inside) = h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        h = inside;
    }
    let first = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':');
    let ok = h.starts_with(first) && h.len() < 254;
    if !ok || !h.chars().all(|c| first(c) || matches!(c, '.' | '%' | '-')) {
        return Err("Nom ou adresse invalide".into());
    }
    Ok(h.into())
}

/// « 22, 80, 8000-8010 »
pub fn ports(text: &str) -> Result<BTreeSet<u16>, Error> {
    let mut out = BTreeSet::new();
    for part in text.split([',', ';', ' ']).filter(|p| !p.is_empty()) {
        let (a, z) = part.split_once('-').unwrap_or((part, part));
        let (Ok(a @ 1..), Ok(z)) = (a.parse::<u16>(), z.parse::<u16>()) else {
            return Err("Ports attendus : 22, 80, 8000-8010".into());
        };
        if a > z {
            return Err("Ports attendus : 22, 80, 8000-8010".into());
        }
        out.extend(a..=z);
    }
    match out.len() {
        0 => Err("Indiquez au moins un port".into()),
        1..=1024 => Ok(out),
        _ => Err("1024 ports au plus à la fois".into()),
    }
}

fn ms(v: f64) -> String {
    format!("{v:.*} ms", if v < 10.0 { 2 } else { 1 }).replace('.', ",")
}

/// Nombre qui suit `mark`.
#[cfg(any(unix, test))]
fn after(line: &str, mark: &str) -> Option<f64> {
    let rest = line.split_once(mark)?.1;
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.');
    rest[..end.unwrap_or(rest.len())].parse().ok()
}

/// Étape de traceroute : numéro, machine, temps.
fn hop(line: &str) -> Option<(u32, String, Option<f64>)> {
    let (n, rest) = line.trim_start().split_once(' ')?;
    let (n, rest) = (n.parse().ok()?, rest.trim());
    if let Some((before, _)) = rest.split_once(" ms") {
        let (name, time) = before.rsplit_once(' ')?;
        return Some((n, name.trim().into(), Some(time.parse().ok()?)));
    }
    Some((n, "aucune réponse".into(), None))
}

/// Temps d'une réponse de `ping` Windows. Le texte dépend de la langue : seul « =12ms » ou « <1ms » compte.
#[cfg(any(windows, test))]
fn windows_time(text: &str) -> Option<f64> {
    let packed: String = text.chars().filter(|c| c.is_ascii_graphic()).collect();
    packed.split(['=', '<']).skip(1).find_map(|p| {
        let end = p.find(|c: char| !c.is_ascii_digit())?;
        let time = p[..end].parse().ok()?;
        p[end..].starts_with("ms").then_some(time)
    })
}

/// Étape de `tracert` : numéro, trois temps ou étoiles, machine.
fn windows_hop(line: &str) -> Option<(u32, String, Option<f64>)> {
    let mut words = line.split_ascii_whitespace().peekable();
    let n = words.next()?.parse().ok()?;
    let mut best = None;
    for _ in 0..3 {
        let w = words.next()?;
        if w != "*" {
            let t: f64 = w.trim_start_matches('<').parse().ok()?;
            words.next_if_eq(&"ms")?;
            best = Some(best.map_or(t, |b: f64| b.min(t)));
        }
    }
    let name = match best {
        Some(_) => words.collect::<Vec<_>>().join(" "),
        None => "aucune réponse".into(),
    };
    Some((n, name, best))
}

/// Sortie d'un programme, au fil de l'eau. Abandonner la tâche arrête le programme.
async fn lines(program: &str, args: &[&str], mut each: impl FnMut(&str)) -> Result<(), Error> {
    let mut command = Command::new(program);
    #[cfg(unix)]
    command
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin:/sbin:/usr/sbin");
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // Sans fenêtre de console.
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{program} : {e}"))?;
    let out = child.stdout.take().ok_or("sortie absente")?;
    let err = child.stderr.take().ok_or("sortie absente")?;
    // Pas `lines()` : les accents d'une console Windows ne sont pas en UTF-8.
    let (mut out, mut err) = (
        BufReader::new(out).split(b'\n'),
        BufReader::new(err).split(b'\n'),
    );
    let (mut a, mut b) = (true, true);
    while a || b {
        let line = tokio::select! {
            l = out.next_segment(), if a => { let l = l?; a = l.is_some(); l }
            l = err.next_segment(), if b => { let l = l?; b = l.is_some(); l }
        };
        if let Some(line) = line {
            each(String::from_utf8_lossy(&line).trim_end());
        }
    }
    child.wait().await?;
    Ok(())
}

/// Un programme par paquet : seule façon de reconnaître une perte dans toutes les langues.
#[cfg(windows)]
async fn ping(host: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    if tokio::net::lookup_host((host, 0)).await.is_err() {
        return Err(format!("Nom introuvable : {host}").into());
    }
    let mut times = Vec::new();
    for sent in 1..=100 {
        let wait = tokio::time::sleep(Duration::from_secs(1));
        let time = windows_time(&output("ping", &["-n", "1", "-w", "2000", host]).await);
        times.extend(time);
        let shown = time.map_or("sans réponse".into(), ms);
        let _ = to.send(Line::Row(
            vec![sent.to_string(), shown],
            Some(time.is_some()),
        ));
        let _ = to.send(Line::Status(summary(&times, sent)));
        wait.await;
    }
    Ok(())
}

fn summary(times: &[f64], sent: u32) -> String {
    let lost = 100 - times.len() as u32 * 100 / sent.max(times.len() as u32);
    let mut status = format!("{} réponse(s) sur {sent}, {lost} % de perte", times.len());
    if !times.is_empty() {
        let (low, high) = times
            .iter()
            .fold((f64::MAX, 0f64), |(l, h), t| (l.min(*t), h.max(*t)));
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        let (l, m, h) = (ms(low), ms(mean), ms(high));
        status += &format!(" · min {l} · moyenne {m} · max {h}");
    }
    status
}

#[cfg(unix)]
async fn ping(host: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    let v6 = host.contains(':');
    let program = if v6 && cfg!(target_os = "macos") {
        "ping6"
    } else {
        "ping"
    };
    let (mut times, mut sent, mut other) = (Vec::new(), 0u32, String::new());
    lines(program, &["-c", "100", host], |line| {
        let number = after(line, "icmp_seq=").or(after(line, "icmp_seq "));
        // macOS compte les paquets à partir de zéro.
        let base = u32::from(cfg!(target_os = "macos"));
        if let (Some(n), Some(t)) = (number, after(line, "time=")) {
            let n = n as u32 + base;
            sent = sent.max(n);
            times.push(t);
            let _ = to.send(Line::Row(vec![n.to_string(), ms(t)], Some(true)));
        } else if let (Some(n), true) = (number, line.starts_with("Request timeout")) {
            let n = n as u32 + base;
            sent = sent.max(n);
            let cells = vec![n.to_string(), "sans réponse".into()];
            let _ = to.send(Line::Row(cells, Some(false)));
        } else if line.starts_with("ping") {
            other = line.into();
        }
        if sent > 0 {
            let _ = to.send(Line::Status(summary(&times, sent)));
        }
    })
    .await?;
    if sent == 0 {
        return Err(
            if other.contains("resolve") || other.contains("not known") {
                format!("Nom introuvable : {host}").into()
            } else if other.is_empty() {
                "Aucune réponse".into()
            } else {
                other.into()
            },
        );
    }
    Ok(())
}

async fn route(host: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    let program = if cfg!(windows) {
        "tracert"
    } else if host.contains(':') {
        "traceroute6"
    } else {
        "traceroute"
    };
    let (mut count, mut other) = (0, String::new());
    let args: &[&str] = if cfg!(windows) {
        &["-w", "2000", "-h", "30", host]
    } else {
        &["-q", "1", "-w", "2", "-m", "30", host]
    };
    let read = if cfg!(windows) { windows_hop } else { hop };
    lines(program, args, |line| {
        if let Some((n, name, time)) = read(line) {
            count += 1;
            let shown = time.map_or("—".into(), ms);
            let cells = vec![n.to_string(), name, shown];
            let _ = to.send(Line::Row(cells, Some(time.is_some())));
        } else if !line.starts_with("traceroute to") && !line.starts_with("traceroute6 to") {
            other = line.into();
        }
    })
    .await?;
    if count == 0 {
        // tracert ne parle qu'à propos du nom, et avec des accents illisibles.
        return Err(if cfg!(windows) || other.contains("unknown host") {
            format!("Nom introuvable : {host}").into()
        } else {
            other.into()
        });
    }
    let _ = to.send(Line::Status(format!("{count} étape(s)")));
    Ok(())
}

#[cfg(not(windows))]
fn resolver() -> Result<hickory_resolver::TokioResolver, Error> {
    Ok(Resolver::builder_tokio()?.build()?)
}
#[cfg(windows)]
fn resolver() -> Result<Resolver<windows::Client>, Error> {
    Ok(Resolver::builder(windows::Client::default())?.build()?)
}

/// Une prise UDP liée à un port passe pour un serveur : le pare-feu de Windows interrogerait l'utilisateur à chaque
/// recherche DNS. Connectée sans être liée, c'est un simple client.
#[cfg(windows)]
mod windows {
    use hickory_resolver::net::runtime::{RuntimeProvider, TokioRuntimeProvider};
    use socket2::{Domain, Socket, Type};
    use std::{io, net::SocketAddr, pin::Pin, time::Duration};
    use tokio::net::UdpSocket;

    type Opening<T> = Pin<Box<dyn Send + Future<Output = io::Result<T>>>>;

    #[derive(Clone, Default)]
    pub struct Client(TokioRuntimeProvider);

    impl RuntimeProvider for Client {
        type Handle = <TokioRuntimeProvider as RuntimeProvider>::Handle;
        type Timer = <TokioRuntimeProvider as RuntimeProvider>::Timer;
        type Udp = UdpSocket;
        type Tcp = <TokioRuntimeProvider as RuntimeProvider>::Tcp;

        fn create_handle(&self) -> Self::Handle {
            self.0.create_handle()
        }
        fn connect_tcp(
            &self,
            server: SocketAddr,
            local: Option<SocketAddr>,
            wait: Option<Duration>,
        ) -> Opening<Self::Tcp> {
            self.0.connect_tcp(server, local, wait)
        }
        fn bind_udp(&self, _: SocketAddr, server: SocketAddr) -> Opening<Self::Udp> {
            Box::pin(async move {
                let socket = Socket::new(Domain::for_address(server), Type::DGRAM, None)?;
                socket.set_nonblocking(true)?;
                socket.connect(&server.into())?;
                UdpSocket::from_std(socket.into())
            })
        }
    }
}

async fn dns(host: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    let resolver = resolver()?;
    let mut seen = BTreeSet::new();
    let mut show = |records: &[hickory_resolver::proto::rr::Record]| {
        for r in records {
            let (kind, value) = (r.record_type().to_string(), r.data.to_string());
            if seen.insert((kind.clone(), value.clone())) {
                let _ = to.send(Line::Row(vec![kind, value, format!("{} s", r.ttl)], None));
            }
        }
    };
    let mut why = None;
    if let Ok(ip) = host.parse::<IpAddr>() {
        match resolver.reverse_lookup(ip).await {
            Ok(found) => show(found.answers()),
            Err(e) => why = Some(e),
        }
    } else {
        // Point final : le nom est complet, sans suffixe de recherche ajouté.
        let name = format!("{}.", host.trim_end_matches('.'));
        for kind in [
            RecordType::A,
            RecordType::AAAA,
            RecordType::CNAME,
            RecordType::MX,
            RecordType::NS,
            RecordType::TXT,
        ] {
            match resolver.lookup(name.as_str(), kind).await {
                Ok(found) => show(found.answers()),
                Err(e) => why = Some(e),
            }
        }
    }
    let status = match (seen.len(), why) {
        (0, Some(e)) if !e.is_no_records_found() => return Err(e.into()),
        (0, _) => "Aucun enregistrement trouvé.".into(),
        (n, _) => format!("{n} enregistrement(s)"),
    };
    let _ = to.send(Line::Status(status));
    Ok(())
}

/// Une connexion TCP ordinaire, aussitôt refermée.
async fn test(host: String, port: u16) -> (u16, &'static str) {
    let open = TcpStream::connect((host.as_str(), port));
    let state = match tokio::time::timeout(Duration::from_secs(2), open).await {
        Ok(Ok(_)) => "Ouvert",
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => "Fermé",
        _ => "Sans réponse",
    };
    (port, state)
}

async fn scan(host: &str, list: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    let list: Vec<u16> = ports(list)?.into_iter().collect();
    if tokio::net::lookup_host((host, 0)).await.is_err() {
        return Err(format!("Nom introuvable : {host}").into());
    }
    let (mut open, mut done) = (0, 0);
    // Seize à la fois : assez rapide sans ressembler à une attaque.
    for some in list.chunks(16) {
        let tests: JoinSet<_> = some.iter().map(|p| test(host.into(), *p)).collect();
        let mut found = tests.join_all().await;
        found.sort_unstable();
        for (port, state) in found {
            let good = state == "Ouvert";
            open += usize::from(good);
            done += 1;
            let _ = to.send(Line::Row(vec![port.to_string(), state.into()], Some(good)));
        }
        let status = format!("{open} port(s) ouvert(s) sur {done} testé(s)");
        let _ = to.send(Line::Status(status));
    }
    Ok(())
}

/// Un réseau IPv4 de cet ordinateur.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub name: String,
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    broadcast: Option<Ipv4Addr>,
}

impl Local {
    /// Ce que le balayage propose : le réseau entier, ou les 256 adresses voisines s'il est trop grand.
    pub fn range(&self) -> String {
        let bits = self.mask.to_bits().leading_ones();
        let bits = if bits < 32 - RANGE_BITS { 24 } else { bits };
        let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
        format!("{}/{bits}", Ipv4Addr::from_bits(self.ip.to_bits() & mask))
    }
}

pub fn networks() -> Vec<Local> {
    let all = if_addrs::get_if_addrs().unwrap_or_default().into_iter();
    all.filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) => Some(Local {
                name: i.name,
                ip: a.ip,
                mask: a.netmask,
                broadcast: a.broadcast,
            }),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect()
}

/// 1024 adresses au plus.
const RANGE_BITS: u32 = 10;

/// « 192.168.1.0/24 », « 192.168.1.10-50 » ou une seule adresse.
fn range(text: &str) -> Result<Vec<Ipv4Addr>, Error> {
    let wrong = || Error::from("Plage attendue : 192.168.1.0/24 ou 192.168.1.10-50");
    let text = text.trim();
    let (first, last) = if let Some((ip, bits)) = text.split_once('/') {
        let ip: Ipv4Addr = ip.parse().map_err(|_| wrong())?;
        let bits: u32 = bits.parse().ok().filter(|b| *b <= 32).ok_or_else(wrong)?;
        if bits < 32 - RANGE_BITS {
            return Err("1024 adresses au plus à la fois (/22)".into());
        }
        let size = 1u32 << (32 - bits);
        let first = ip.to_bits() & !(size - 1);
        // Ni l'adresse du réseau ni celle de diffusion.
        match size {
            1 | 2 => (first, first + (size - 1)),
            _ => (first + 1, first + size - 2),
        }
    } else {
        let (ip, end) = text.split_once('-').unwrap_or((text, ""));
        let ip: Ipv4Addr = ip.trim().parse().map_err(|_| wrong())?;
        let [a, b, c, d] = ip.octets();
        let end: u8 = match end.trim() {
            "" => d,
            e => e.parse().map_err(|_| wrong())?,
        };
        if end < d {
            return Err(wrong());
        }
        (ip.to_bits(), Ipv4Addr::new(a, b, c, end).to_bits())
    };
    Ok((first..=last).map(Ipv4Addr::from_bits).collect())
}

/// Adresse MAC : « 0:1b:… » sur Mac, « 00-1B-… » sous Windows, ou douze chiffres collés.
pub fn mac(text: &str) -> Option<[u8; 6]> {
    let text = text.trim();
    let parts: Vec<&str> = if text.contains([':', '-']) {
        text.split([':', '-']).collect()
    } else {
        text.as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap_or(""))
            .collect()
    };
    let byte = |p: &&str| {
        let hex = matches!(p.len(), 1 | 2) && p.bytes().all(|b| b.is_ascii_hexdigit());
        hex.then(|| u8::from_str_radix(p, 16).ok()).flatten()
    };
    let bytes: Option<Vec<u8>> = parts.iter().map(byte).collect();
    let mac = bytes?.try_into().ok()?;
    // Ni entrée vide, ni diffusion.
    (mac != [0; 6] && mac != [0xff; 6]).then_some(mac)
}

fn mac_text(mac: [u8; 6]) -> String {
    mac.map(|b| format!("{b:02x}")).join(":")
}

/// Machines déjà vues par le système : une adresse IPv4 et une adresse MAC sur la même ligne.
fn neighbours(text: &str) -> BTreeMap<Ipv4Addr, [u8; 6]> {
    let line = |l: &str| {
        let words = || l.split([' ', '\t', '(', ')']).filter(|w| !w.is_empty());
        let ip = words().find_map(|w| w.parse().ok())?;
        let mac = words().filter(|w| w.contains([':', '-'])).find_map(mac)?;
        Some((ip, mac))
    };
    text.lines().filter_map(line).collect()
}

async fn table() -> BTreeMap<Ipv4Addr, [u8; 6]> {
    if cfg!(target_os = "linux") {
        let text = tokio::fs::read_to_string("/proc/net/arp").await;
        return neighbours(&text.unwrap_or_default());
    }
    let (program, args) = if cfg!(windows) {
        ("arp", "-a")
    } else {
        ("/usr/sbin/arp", "-an")
    };
    neighbours(&output(program, &[args]).await)
}

/// Sortie d'un programme bref, vide s'il échoue.
async fn output(program: &str, args: &[&str]) -> String {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // Sans fenêtre de console.
    let out = command.output().await;
    out.map_or_else(
        |_| String::new(),
        |o| String::from_utf8_lossy(&o.stdout).into_owned(),
    )
}

/// Un seul ping, pour les machines sans service ouvert.
async fn echo(ip: Ipv4Addr) -> bool {
    let ip = ip.to_string();
    let (program, args) = if cfg!(windows) {
        ("ping", ["-n", "1", "-w", "800", &ip])
    } else if cfg!(target_os = "macos") {
        ("/sbin/ping", ["-c", "1", "-W", "800", &ip])
    } else {
        ("ping", ["-c", "1", "-W", "1", &ip])
    };
    // Windows rend un succès même quand un routeur répond « inaccessible » : seule une vraie réponse a un TTL.
    let wait = tokio::time::timeout(Duration::from_secs(2), output(program, &args));
    wait.await.is_ok_and(|t| t.to_lowercase().contains("ttl="))
}

const SERVICES: [(u16, &str); 6] = [
    (22, "SSH"),
    (80, "HTTP"),
    (443, "HTTPS"),
    (445, "Partage Windows"),
    (3389, "RDP"),
    (5900, "VNC"),
];

/// Services ouverts, et vrai si la machine a répondu, même par un refus.
async fn probe(ip: Ipv4Addr) -> (Ipv4Addr, Vec<&'static str>, bool) {
    let tests = SERVICES.map(|(port, name)| async move {
        let open = TcpStream::connect((ip, port));
        match tokio::time::timeout(Duration::from_millis(800), open).await {
            Ok(Ok(_)) => (Some(name), true),
            Ok(Err(e)) => (None, e.kind() == std::io::ErrorKind::ConnectionRefused),
            Err(_) => (None, false),
        }
    });
    let (found, echo) = tokio::join!(futures_util::future::join_all(tests), echo(ip));
    let alive = echo || found.iter().any(|f| f.1);
    (ip, found.into_iter().filter_map(|f| f.0).collect(), alive)
}

async fn devices(list: &str, to: &UnboundedSender<Line>) -> Result<(), Error> {
    let list = range(list)?;
    let resolver = resolver()?;
    let (mut done, mut found, mut hidden) = (0, 0, true);
    // Seize à la fois, soit une centaine de connexions : un programme lancé du Finder n'a droit qu'à 256 fichiers.
    for some in list.chunks(16) {
        let tests: JoinSet<_> = some.iter().map(|ip| probe(*ip)).collect();
        let mut seen = tests.join_all().await;
        seen.sort_unstable();
        // Même muette, une machine du réseau local a dû donner son adresse MAC.
        let table = table().await;
        hidden &= table.is_empty();
        for (ip, services, alive) in seen {
            let mac = table.get(&ip);
            // Un routeur peut répondre pour des adresses vides : la même adresse MAC partout ne prouve rien.
            let own = mac.is_some_and(|m| table.values().filter(|o| *o == m).count() == 1);
            if !alive && !own {
                continue;
            }
            let mac = mac.copied().map(mac_text);
            found += 1;
            let name = tokio::time::timeout(
                Duration::from_secs(1),
                resolver.reverse_lookup(IpAddr::V4(ip)),
            );
            let name = match name.await {
                Ok(Ok(n)) => n.answers().first().map(|r| r.data.to_string()),
                _ => None,
            };
            let name = name.unwrap_or_default().trim_end_matches('.').to_string();
            let cells = vec![
                ip.to_string(),
                name,
                mac.unwrap_or_default(),
                services.join(", "),
            ];
            let _ = to.send(Line::Row(cells, Some(true)));
        }
        done += some.len();
        let all = list.len();
        let mut status = format!("{found} appareil(s), {done} adresse(s) essayée(s) sur {all}");
        if hidden {
            status += " · le système cache les adresses MAC";
        }
        let _ = to.send(Line::Status(status));
    }
    Ok(())
}

/// Six octets à 255, puis seize fois l'adresse.
fn magic(mac: [u8; 6]) -> Vec<u8> {
    [vec![0xff; 6], mac.repeat(16)].concat()
}

/// Paquet de réveil, sur chaque réseau de cet ordinateur. Rend les adresses où il est parti.
pub async fn wake(text: &str) -> Result<Vec<Ipv4Addr>, Error> {
    let mac = mac(text).ok_or("Adresse MAC attendue : 00:11:22:33:44:55")?;
    let mut sent = Vec::new();
    for n in networks() {
        let Some(to) = n.broadcast.filter(|b| *b != n.ip) else {
            continue;
        };
        // Lié à l'adresse de l'interface : sinon tout part par le réseau principal.
        let ok = async {
            let socket = UdpSocket::bind((n.ip, 0)).await?;
            socket.set_broadcast(true)?;
            socket.send_to(&magic(mac), (to, 9)).await
        };
        if ok.await.is_ok() {
            sent.push(to);
        }
    }
    if sent.is_empty() {
        return Err("Aucun réseau local où envoyer le réveil".into());
    }
    Ok(sent)
}

/// Lance un outil ; chaque résultat part aussitôt dans `to`, fermé à la fin.
pub async fn run(tool: Tool, target: String, list: String, to: UnboundedSender<Line>) {
    let result = async {
        // Une plage ou une adresse MAC ne sont pas des noms de machine.
        let h = match tool {
            Tool::Devices | Tool::Wake => String::new(),
            _ => host(&target)?,
        };
        match tool {
            Tool::Ping => ping(&h, &to).await,
            Tool::Route => route(&h, &to).await,
            Tool::Dns => dns(&h, &to).await,
            Tool::Ports => scan(&h, &list, &to).await,
            Tool::Devices => devices(&target, &to).await,
            Tool::Wake => {
                for ip in wake(&target).await? {
                    let _ = to.send(Line::Row(vec![ip.to_string()], Some(true)));
                }
                let status = "Demande envoyée. Une machine ne confirme jamais son réveil : essayez un ping dans une minute.";
                let _ = to.send(Line::Status(status.into()));
                Ok(())
            }
        }
    };
    if let Err(e) = result.await {
        let _ = to.send(Line::Failed(e.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked() {
        assert_eq!(host(" [::1] ").unwrap(), "::1");
        assert!(host("exemple.fr").is_ok() && host("fe80::1%en0").is_ok());
        for bad in ["-f", "a b", "a;b", "", "$(x)"] {
            assert!(host(bad).is_err(), "{bad}");
        }
        let p: Vec<_> = ports("80, 22 8000-8002").unwrap().into_iter().collect();
        assert_eq!(p, [22, 80, 8000, 8001, 8002]);
        for bad in ["", "0", "70000", "9-8", "x", "1-2000"] {
            assert!(ports(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ranges_and_addresses() {
        let r = |t: &str| range(t).map(|r| (r.len(), r[0].to_string()));
        assert_eq!(r("192.168.1.77/24").unwrap(), (254, "192.168.1.1".into()));
        assert_eq!(r("10.0.0.10-12").unwrap(), (3, "10.0.0.10".into()));
        assert_eq!(r("10.0.0.7").unwrap().0, 1);
        assert_eq!(r("10.0.0.0/22").unwrap().0, 1022);
        assert_eq!(
            (r("10.0.0.8/31").unwrap().0, r("10.0.0.8/32").unwrap().0),
            (2, 1)
        );
        for bad in [
            "",
            "10.0.0.0/21",
            "10.0.0.0/33",
            "10.0.0.9-3",
            "10.0.0.9-300",
            "x/24",
        ] {
            assert!(range(bad).is_err(), "{bad}");
        }
        let expected = [0, 0x1b, 0x63, 0x0a, 0xff, 1];
        for good in ["0:1b:63:a:ff:1", "00-1B-63-0A-FF-01", "001b630aff01"] {
            assert_eq!(mac(good), Some(expected), "{good}");
        }
        for bad in [
            "",
            "00:11",
            "ff:ff:ff:ff:ff:ff",
            "0:0:0:0:0:0",
            "+1:1:1:1:1:1",
            "éé:1",
        ] {
            assert_eq!(mac(bad), None, "{bad}");
        }
        let packet = magic(expected);
        assert_eq!((packet.len(), &packet[96..]), (102, &expected[..]));
        let table = neighbours(
            "? (192.168.1.1) at 0:1b:63:a:ff:1 on en0 ifscope [ethernet]\n? (192.168.1.9) at (incomplete) on en0\n  192.168.1.2           00-1b-63-0a-ff-01     dynamique\n192.168.1.3 0x1 0x2 00:1b:63:0a:ff:01 * eth0",
        );
        assert_eq!(table.len(), 3);
        let home = Local {
            name: "en0".into(),
            ip: Ipv4Addr::new(10, 0, 4, 38),
            mask: Ipv4Addr::new(255, 255, 128, 0),
            broadcast: None,
        };
        assert_eq!(home.range(), "10.0.4.0/24");
    }

    #[test]
    fn program_lines() {
        let l = "64 bytes from 127.0.0.1: icmp_seq=3 ttl=64 time=0.052 ms";
        assert_eq!(
            (after(l, "icmp_seq="), after(l, "time=")),
            (Some(3.0), Some(0.052))
        );
        let h = hop(" 2  box.lan (192.168.1.1)  1.234 ms").unwrap();
        assert_eq!(h, (2, "box.lan (192.168.1.1)".into(), Some(1.234)));
        assert_eq!(hop(" 3  *").unwrap().2, None);
        assert!(hop("traceroute to x (1.2.3.4), 30 hops max").is_none());
        // Windows, en français et en anglais ; l'espace insécable y est illisible.
        let ok = "Réponse de 1.1.1.1\u{fffd}: octets=32 temps=12\u{fffd}ms TTL=57";
        assert_eq!(windows_time(ok), Some(12.0));
        assert_eq!(windows_time("Reply from ::1: time<1ms"), Some(1.0));
        let no = "Réponse de 10.0.0.1 : Impossible de joindre l'hôte.\r\n Paquets : envoyés = 1, perdus = 0";
        assert_eq!(windows_time(no), None);
        let h = windows_hop("  1    <1 ms     2 ms     *     box.lan [192.168.1.1] ").unwrap();
        assert_eq!(h, (1, "box.lan [192.168.1.1]".into(), Some(1.0)));
        let h = windows_hop("  2     *        *        *     Délai dépassé.").unwrap();
        assert_eq!(h, (2, "aucune réponse".into(), None));
        assert_eq!(windows_hop("Détermination de l'itinéraire"), None);
        assert_eq!(ms(0.052), "0,05 ms");
    }
}
