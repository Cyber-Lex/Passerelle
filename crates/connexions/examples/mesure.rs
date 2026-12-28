//! Mesure un bureau RDP affichant la mire du banc : `mesure utilisateur:motdepasse@hôte:port largeurxhauteur page|saisie|suivi [secondes]`.
//! La mire inscrit l'heure en code-barres en haut à gauche ; `PASSERELLE_REBOND=utilisateur:motdepasse@hôte:port` passe par SSH.
use coeur::session::{Kind, Session};
use connexions::{
    End, Question, Screen, Services,
    bureau::{Act, Desktop},
    rdp, ssh,
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
struct Seen {
    desktop: Option<Arc<dyn Desktop>>,
    connected: Option<Instant>,
    /// Instant, valeur lue, et retard en millisecondes.
    codes: Vec<(Instant, u32, u32)>,
    end: Option<End>,
}

#[derive(Default)]
struct Eye {
    seen: Mutex<Seen>,
    password: String,
    jump: String,
}

fn code(pixels: &[u32], width: usize) -> Option<u32> {
    let bit = |k: usize| pixels.get((k / 16 * 16 + 8) * width + k % 16 * 16 + 8);
    let mut c = 0u32;
    for k in 0..32 {
        c |= u32::from(bit(k)? >> 8 & 0xff < 128) << k;
    }
    let m = c & 0xff_ffff;
    (c != 0 && c != u32::MAX && (m ^ m >> 8 ^ m >> 16) & 0xff == c >> 24).then_some(m)
}

impl Screen for Eye {
    fn output(&self, _: &[u8]) {}
    fn connected(&self, s: Services) {
        let mut seen = self.seen.lock().unwrap();
        seen.connected.get_or_insert_with(Instant::now);
        seen.desktop = s.desktop;
    }
    fn ask(&self, q: Question) {
        let secret = if q.detail.starts_with("Bureau") || q.detail.contains("\nBureau") {
            &self.password
        } else {
            &self.jump
        };
        let _ = q
            .reply
            .send(Some(q.fields.iter().map(|_| secret.clone()).collect()));
    }
    fn ended(&self, end: End) {
        self.seen.lock().unwrap().end = Some(end);
    }
    fn refresh(&self) {
        let mut seen = self.seen.lock().unwrap();
        let Some(d) = seen.desktop.clone() else {
            return;
        };
        let p = d.picture().lock().unwrap();
        if let Some(c) = code(&p.pixels, p.size[0])
            && seen.codes.last().is_none_or(|l| l.1 != c)
        {
            let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let late = (ms.as_millis() as u32 & 0xff_ffff).wrapping_sub(c) & 0xff_ffff;
            seen.codes.push((Instant::now(), c, late));
        }
    }
}

fn split(text: &str) -> (&str, &str, &str, i64) {
    let (login, address) = text.rsplit_once('@').unwrap();
    let (user, password) = login.split_once(':').unwrap();
    let (host, port) = address.rsplit_once(':').unwrap();
    (user, password, host, port.parse().unwrap())
}

fn middle(mut v: Vec<u32>) -> String {
    v.sort_unstable();
    let at = |k: usize| v[(v.len() * k / 100).min(v.len() - 1)];
    format!("médian {} ms, p95 {} ms, max {}", at(50), at(95), at(100))
}

/// Temps processeur du programme, en secondes.
fn cpu() -> f64 {
    let ps = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output();
    let text = String::from_utf8(ps.unwrap().stdout).unwrap();
    text.trim()
        .split(':')
        .fold(0.0, |t, part| t * 60.0 + part.parse::<f64>().unwrap_or(0.0))
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (user, password, host, port) = split(&a[1]);
    let (w, h) = a[2].split_once('x').unwrap();
    let jump = std::env::var("PASSERELLE_REBOND").unwrap_or_default();
    let mut session = Session {
        kind: Kind::Rdp,
        host: host.into(),
        port: Some(port),
        user: user.into(),
        agent: false,
        clipboard: false,
        ..Default::default()
    };
    // PROFIL='"Haute qualité"' : comme dans le fichier des sessions.
    if let Ok(profile) = std::env::var("PROFIL") {
        session.profile = serde_json::from_str(&profile).unwrap();
    }
    let mut secret = String::new();
    if !jump.is_empty() {
        let (u, p, h, port) = split(&jump);
        session.jump_hosts = format!("{u}@{h}:{port}");
        secret = p.into();
    }
    let tmp = tempfile::tempdir().unwrap();
    let eye = Arc::new(Eye {
        password: password.into(),
        jump: secret,
        ..Default::default()
    });
    let o = rdp::Options {
        ssh: ssh::Options {
            session,
            password: None,
            ssh: tmp.path().join("ssh"),
            known_hosts: tmp.path().join("connus"),
            agent: None,
            local_user: "personne".into(),
            x11: None,
        },
        certificates: tmp.path().join("certificats"),
        size: (w.parse().unwrap(), h.parse().unwrap(), 100),
        keyboard: 0x0409,
        clipboard: None,
    };
    let (_keep, input) = tokio::sync::mpsc::unbounded_channel();
    let start = Instant::now();
    tokio::spawn(rdp::run(o, eye.clone(), input));
    let wait = |ms| tokio::time::sleep(Duration::from_millis(ms));
    while eye.seen.lock().unwrap().codes.is_empty() {
        if let Some(end) = &eye.seen.lock().unwrap().end {
            println!("échec : {end:?}");
            return;
        }
        if start.elapsed() > Duration::from_secs(40) {
            println!("mire jamais vue");
            return;
        }
        wait(2).await;
    }
    let ms = |i: Instant| (i - start).as_millis();
    let (connected, first) = {
        let s = eye.seen.lock().unwrap();
        (ms(s.connected.unwrap()), ms(s.codes[0].0))
    };
    wait(2000).await;
    if a[3] == "saisie" {
        let d = eye.seen.lock().unwrap().desktop.clone().unwrap();
        let mut late = Vec::new();
        wait(2000).await;
        for _ in 0..30 {
            let (n, t) = (eye.seen.lock().unwrap().codes.len(), Instant::now());
            d.act(Act::Text("j".into()));
            while t.elapsed() < Duration::from_secs(2) {
                if let Some(c) = eye.seen.lock().unwrap().codes.get(n) {
                    late.push((c.0 - t).as_millis() as u32);
                    break;
                }
                wait(1).await;
            }
            wait(150).await;
        }
        println!("frappe {}/30 {}", late.len(), middle(late));
        return;
    }
    if a[3] == "suivi" {
        let d = eye.seen.lock().unwrap().desktop.clone().unwrap();
        wait(2000).await;
        let n = eye.seen.lock().unwrap().codes.len();
        let mut sent = std::collections::HashMap::new();
        let mut beat = tokio::time::interval(Duration::from_millis(16));
        for x in (300..1200).step_by(3) {
            beat.tick().await;
            sent.insert(u32::from(x), Instant::now());
            d.act(Act::Move(x, 500));
        }
        wait(1000).await;
        let s = eye.seen.lock().unwrap();
        let late = s.codes[n..]
            .iter()
            .filter_map(|c| Some((c.0 - *sent.get(&(c.1 - 1))?).as_millis() as u32));
        let late: Vec<_> = late.collect();
        println!(
            "suivi souris : {} positions vues, retard {}",
            late.len(),
            middle(late)
        );
        return;
    }
    let secs: u64 = a.get(4).map_or(8, |s| s.parse().unwrap());
    let (t, used) = (Instant::now(), cpu());
    wait(secs * 1000).await;
    let used = (cpu() - used) / t.elapsed().as_secs_f64() * 100.0;
    let s = eye.seen.lock().unwrap();
    let meter = s.desktop.as_ref().and_then(|d| d.meter());
    eprintln!("décodage {:?}", meter.map(|m| (m.codec, m.decode)));
    // Image reçue, pour comparer la qualité à l'œil.
    if let Ok(path) = std::env::var("IMAGE") {
        let p = s.desktop.as_ref().unwrap().picture().lock().unwrap();
        let mut ppm = format!("P6 {} {} 255\n", p.size[0], p.size[1]).into_bytes();
        ppm.extend(p.pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()));
        std::fs::write(path, ppm).unwrap();
    }
    let mut last = t;
    let mut hole = 0;
    let mut late = Vec::new();
    for (at, _, l) in s.codes.iter().filter(|c| c.0 > t) {
        hole = hole.max((*at - last).as_millis());
        last = *at;
        late.push(*l);
    }
    if late.is_empty() {
        println!("figé ; fin : {:?}", s.end);
        return;
    }
    let fps = late.len() as f64 / secs as f64;
    println!(
        "connecté {connected} ms, première image {first} ms | {fps:.1} img/s | retard {} | trou max {hole} ms | processeur {used:.0} %",
        middle(late)
    );
}
