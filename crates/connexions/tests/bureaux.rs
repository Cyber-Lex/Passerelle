//! Bureaux distants, X11, Telnet et port série contre de vrais serveurs jetables. Chaque essai demande sa variable :
//! `PASSERELLE_VNC=motdepasse@hôte:port`, `PASSERELLE_X11=utilisateur:motdepasse@hôte:port` avec
//! `PASSERELLE_X11_OUTILS=dossier`, `PASSERELLE_TELNET=utilisateur:motdepasse@hôte:port`,
//! `PASSERELLE_RDP=utilisateur:motdepasse@hôte:port`,
//! `PASSERELLE_XRDP=utilisateur:motdepasse@hôte:port` (écran animé de préférence). `PASSERELLE_IMAGES=dossier` garde les images reçues.
#![cfg(unix)]
mod commun;
use coeur::session::{Kind, Profile, Session};
use commun::Robot;
use connexions::{
    End, Input, Screen,
    bureau::{Act, Button, Desktop, special},
    console, rdp, ssh, vnc,
    x11::Screen11,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

struct Place {
    user: String,
    password: String,
    session: Session,
}

fn place(variable: &str, kind: Kind) -> Option<Place> {
    let Ok(text) = std::env::var(variable) else {
        println!("{variable} absente : essai sauté");
        return None;
    };
    let (login, address) = text.rsplit_once('@').unwrap();
    let (user, password) = login.split_once(':').unwrap_or(("", login));
    let (host, port) = address.rsplit_once(':').unwrap();
    Some(Place {
        user: user.into(),
        password: password.into(),
        session: Session {
            kind,
            host: host.into(),
            port: Some(port.parse().unwrap()),
            user: user.into(),
            agent: false,
            ..Default::default()
        },
    })
}

fn options(session: Session, folder: &tempfile::TempDir) -> ssh::Options {
    ssh::Options {
        session,
        password: None,
        ssh: folder.path().join("ssh"),
        known_hosts: folder.path().join("connus"),
        agent: None,
        local_user: "personne".into(),
        x11: None,
    }
}

async fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    for _ in 0..400 {
        if let Some(v) = ready() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("attente trop longue : {what}");
}

async fn desktop(r: &Robot) -> Arc<dyn Desktop> {
    let found = until("bureau", || {
        if let Some(End::Lost(why)) = &*r.end.lock().unwrap() {
            panic!("{why}");
        }
        r.services.lock().unwrap().as_ref()?.desktop.clone()
    });
    found.await
}

fn save(d: &dyn Desktop, name: &str) {
    let p = d.picture().lock().unwrap();
    println!("{name} : {:?}", p.size);
    if let Ok(folder) = std::env::var("PASSERELLE_IMAGES") {
        let mut out = format!("P6 {} {} 255\n", p.size[0], p.size[1]).into_bytes();
        out.extend(
            p.pixels
                .iter()
                .flat_map(|p| p.to_be_bytes().into_iter().skip(1)),
        );
        std::fs::write(PathBuf::from(folder).join(format!("{name}.ppm")), out).unwrap();
    }
}

fn colors(d: &dyn Desktop) -> usize {
    let p = d.picture().lock().unwrap();
    let all: std::collections::HashSet<_> = p.pixels.iter().collect();
    all.len()
}

fn text(d: &dyn Desktop, s: &str) {
    d.act(Act::Text(s.into()));
}
fn enter(d: &dyn Desktop) {
    for down in [true, false] {
        d.act(Act::Key(special(0x1c), down));
    }
}
async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

fn channel() -> (UnboundedSender<Input>, connexions::Inputs) {
    unbounded_channel()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn vnc_server() {
    let Some(p) = place("PASSERELLE_VNC", Kind::Vnc) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    // Un premier mot de passe faux doit être redemandé.
    let robot = Robot::new(&[("refusé", &p.password), ("Connexion VNC", "faux")]);
    let (tx, rx) = channel();
    let work = vnc::run(
        options(p.session.clone(), &tmp),
        vnc::Place::Remote,
        robot.clone(),
        rx,
    );
    let task = tokio::spawn(work);
    let d = desktop(&robot).await;
    assert_eq!(robot.asked.lock().unwrap().len(), 2);
    until("image", || (colors(&*d) > 5).then_some(())).await;
    d.act(Act::Move(200, 200));
    for down in [true, false] {
        d.act(Act::Button(Button::Left, down));
    }
    wait(500).await;
    text(
        &*d,
        "printf 'copie é €' | xclip -selection clipboard; echo été € Ÿ",
    );
    enter(&*d);
    let copied = until("presse-papiers", || {
        d.picture().lock().unwrap().copied.take()
    })
    .await;
    assert_eq!(copied, "copie é €");
    d.act(Act::Copied("collé ici é €".into()));
    wait(300).await;
    text(
        &*d,
        "xclip -o -selection clipboard > ~/colle.txt; clear; cat ~/colle.txt",
    );
    enter(&*d);
    wait(1000).await;
    save(&*d, "vnc");
    drop(tx);
    task.await.unwrap();
    assert_eq!(*robot.end.lock().unwrap(), Some(End::Exited));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn x11_program_and_vnc_through_ssh() {
    let Some(p) = place("PASSERELLE_X11", Kind::Ssh) else {
        return;
    };
    let tools = std::env::var("PASSERELLE_X11_OUTILS").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let display = Screen11::new(Some(tools.into()), || ());
    let robot = Robot::new(&[("Clé d'hôte", ""), ("Mot de passe", &p.password)]);
    let (tx, rx) = channel();
    let mut o = options(
        Session {
            x11: true,
            ..p.session.clone()
        },
        &tmp,
    );
    o.x11 = Some(display.clone());
    let _ = tx.send(Input::Bytes(
        b"xterm -e sh -c 'echo graphique; sleep 60' &\r".to_vec(),
    ));
    let ssh = tokio::spawn(ssh::run(o, robot.clone(), rx));
    let server = until("fenêtre X11", || {
        let d = display.started()?;
        (d.server.as_ref()?.windows() > 0).then(|| d.clone())
    });
    let server = server.await;
    let socket = server.server.as_ref().unwrap().socket.clone();
    let viewer = Robot::new(&[]);
    let (close, rx) = channel();
    let local = Session {
        kind: Kind::Vnc,
        host: "écran".into(),
        ..Default::default()
    };
    let view = vnc::run(
        options(local, &tmp),
        vnc::Place::Socket(socket),
        viewer.clone(),
        rx,
    );
    let view = tokio::spawn(view);
    let d = desktop(&viewer).await;
    d.act(Act::Size(900, 600, 100));
    until("taille", || {
        (d.picture().lock().unwrap().size == [900, 600]).then_some(())
    })
    .await;
    until("image", || (colors(&*d) > 5).then_some(())).await;
    wait(700).await;
    save(&*d, "x11");
    drop(close);
    view.await.unwrap();
    // Sans l'écran partagé, le jeton du serveur ne sert à rien d'autre : le programme se ferme avec la session.
    let _ = tx.send(Input::Bytes(b"kill %1; exit\r".to_vec()));
    ssh.await.unwrap();

    // Le même serveur sert de rebond vers son propre écran VNC, qui n'a pas besoin d'être joignable d'ici.
    let s = Session {
        kind: Kind::Vnc,
        host: "127.0.0.1".into(),
        port: Some(5901),
        jump_hosts: format!("{}@{}:{}", p.user, p.session.host, p.session.port.unwrap()),
        ..Default::default()
    };
    let robot = Robot::new(&[("Connexion VNC", "secret20"), ("Mot de passe", &p.password)]);
    let (tx, rx) = channel();
    let work = vnc::run(options(s, &tmp), vnc::Place::Remote, robot.clone(), rx);
    let task = tokio::spawn(work);
    let d = desktop(&robot).await;
    until("image par SSH", || (colors(&*d) > 5).then_some(())).await;
    drop(tx);
    task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn telnet_server() {
    let Some(p) = place("PASSERELLE_TELNET", Kind::Telnet) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let robot = Robot::new(&[]);
    let (tx, rx) = channel();
    let _ = tx.send(Input::Size(97, 31));
    let task = tokio::spawn(console::telnet(options(p.session, &tmp), robot.clone(), rx));
    let seen = |t: &str| {
        let all = String::from_utf8_lossy(&robot.text.lock().unwrap()).into_owned();
        all.contains(t).then_some(())
    };
    let send = |t: &str| drop(tx.send(Input::Bytes(t.as_bytes().to_vec())));
    until("identifiant", || seen("login:")).await;
    send(&format!("{}\r", p.user));
    until("mot de passe", || seen("assword:")).await;
    send(&format!("{}\r", p.password));
    until("invite", || seen("$ ")).await;
    send("stty size; echo $TERM fin-$((6*7))\r");
    until("réponse", || seen("fin-42")).await;
    let all = String::from_utf8_lossy(&robot.text.lock().unwrap()).into_owned();
    assert!(
        all.contains("31 97") && all.contains("xterm-256color fin-42"),
        "{all}"
    );
    assert!(!all.contains(&p.password), "mot de passe affiché");
    send("exit\r");
    task.await.unwrap();
}

/// Un pseudo-terminal tient lieu de port : même appel système, sans le matériel.
#[test]
#[ignore = "demande un pseudo-terminal"]
fn serial_port() {
    use portable_pty::{PtySize, native_pty_system};
    use std::io::{Read, Write};
    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let s = Session {
        kind: Kind::Serial,
        device: pair.master.tty_name().unwrap().to_string_lossy().into(),
        // Zéro : macOS refuse de régler la vitesse d'un pseudo-terminal.
        baud: 0,
        ..Default::default()
    };
    let robot = Robot::new(&[]);
    let (tx, rx) = channel();
    console::serial(&s, robot.clone() as Arc<dyn Screen>, rx);
    // Un port refusé finit aussitôt : sans ce contrôle, la lecture plus bas attendrait sans fin.
    assert_eq!(*robot.end.lock().unwrap(), None);
    let mut port = pair.master.take_writer().unwrap();
    let mut back = pair.master.try_clone_reader().unwrap();
    port.write_all("température 21\n".as_bytes()).unwrap();
    let _ = tx.send(Input::Bytes(b"AT\r".to_vec()));
    let mut got = [0; 3];
    back.read_exact(&mut got).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let text = String::from_utf8_lossy(&robot.text.lock().unwrap()).into_owned();
    assert!(text.contains("température 21"), "{text} {:?}", robot.end);
    assert_eq!(&got, b"AT\r");
    drop(tx);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(*robot.end.lock().unwrap(), Some(End::Exited));
}

/// Sur un Windows, dans une console ouverte par cet essai : jamais dans un programme qui pourrait
/// rouvrir les documents de l'utilisateur, comme le Bloc-notes. Fermer d'abord ceux qui sont ouverts. `PASSERELLE_REBOND` passe par un serveur SSH.
/// xrdp plantait, ou l'activation échouait, à un changement de taille après l'ouverture du bureau.
#[tokio::test]
#[ignore = "demande un serveur xrdp"]
async fn xrdp_survives_new_sizes() {
    let Some(p) = place("PASSERELLE_XRDP", Kind::Rdp) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let robot = Robot::new(&[("ertificat", ""), ("Bureau à distance", &p.password)]);
    let (_tx, rx) = channel();
    let o = rdp::Options {
        ssh: options(p.session.clone(), &tmp),
        certificates: tmp.path().join("certificats"),
        size: (1764, 1056, 200),
        keyboard: 0x040c,
        clipboard: None,
    };
    tokio::spawn(rdp::run(o, robot.clone(), rx));
    let d = desktop(&robot).await;
    // Une rafale, comme une fenêtre qu'on étire, puis des tailles posées.
    for w in (1500..1800).step_by(20) {
        d.act(Act::Size(w, 900, 200));
        wait(30).await;
    }
    for (w, h) in [(2400, 1500), (1764, 1056), (2400, 1500), (1500, 900)] {
        wait(1300).await;
        d.act(Act::Size(w, h, 200));
        let size = [usize::from(w), usize::from(h)];
        until("nouvelle taille", || {
            assert_eq!(*robot.end.lock().unwrap(), None);
            (d.picture().lock().unwrap().size == size).then_some(())
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un Windows, voir en tête"]
async fn rdp_server() {
    let Some(p) = place("PASSERELLE_RDP", Kind::Rdp) else {
        return;
    };
    let jump = place("PASSERELLE_REBOND", Kind::Ssh);
    let ssh_password = jump.as_ref().map_or("", |j| &j.password);
    let jump_hosts = jump.as_ref().map_or(String::new(), |j| {
        format!("{}@{}:{}", j.user, j.session.host, j.session.port.unwrap())
    });
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("depuis.txt"), "bonjour du partage").unwrap();
    let robot = Robot::new(&[
        ("ertificat", ""),
        ("Clé d'hôte", ""),
        ("refusés", &p.password),
        ("Bureau à distance", "faux-mot-de-passe"),
        ("Mot de passe", ssh_password),
    ]);
    let (tx, rx) = channel();
    let session = Session {
        // `PASSERELLE_SANS_H264=1` compare avec les autres codecs.
        profile: Profile::Custom,
        h264: std::env::var_os("PASSERELLE_SANS_H264").is_none(),
        clipboard: false,
        drive_folder: tmp.path().to_string_lossy().into(),
        jump_hosts,
        ..p.session.clone()
    };
    let o = rdp::Options {
        ssh: options(session, &tmp),
        certificates: tmp.path().join("certificats"),
        size: (2000, 1200, 200),
        keyboard: 0x040c,
        clipboard: None,
    };
    let task = tokio::spawn(rdp::run(o, robot.clone(), rx));
    let d = desktop(&robot).await;
    assert!(robot.asked.lock().unwrap().len() >= 3, "{:?}", robot.asked);
    until("bureau Windows", || (colors(&*d) > 200).then_some(())).await;
    wait(5000).await;
    let press = |codes: &[u16]| {
        let key = |c: &u16, down| d.act(Act::Key(special(*c), down));
        codes.iter().for_each(|c| key(c, true));
        codes.iter().rev().for_each(|c| key(c, false));
    };
    press(&[0xe05b, 0x13]); // Windows+R
    wait(1500).await;
    text(&*d, "cmd /k title essai-passerelle");
    wait(700).await; // Windows perd une touche envoyée juste après une rafale de texte
    enter(&*d);
    wait(5000).await;
    text(
        &*d,
        "type \\\\tsclient\\Passerelle\\depuis.txt > \\\\tsclient\\Passerelle\\retour.txt",
    );
    wait(700).await;
    enter(&*d);
    let back = tmp.path().join("retour.txt");
    wait(1500).await;
    save(&*d, "rdp-partage");
    until("dossier partagé", || {
        let t = std::fs::read_to_string(&back).ok()?;
        t.contains("bonjour du partage").then_some(())
    })
    .await;
    text(&*d, "echo Été, œuvre, 100 €, ça « marche » : @#{[~]} Ÿ");
    wait(700).await;
    enter(&*d);
    wait(800).await;
    save(&*d, "rdp-texte");
    let line = "defilement mesure ".repeat(6);
    text(
        &*d,
        &format!("for /l %i in (1,1,900000) do @echo %i {line}"),
    );
    wait(700).await;
    enter(&*d);
    wait(1500).await;
    let (mut images, start) = (0, std::time::Instant::now());
    while start.elapsed() < Duration::from_secs(5) {
        images += u32::from(d.picture().lock().unwrap().dirty.take().is_some());
        wait(2).await;
    }
    println!("défilement : {} img/s, {:?}", images / 5, d.meter());
    save(&*d, "rdp-defilement");
    press(&[0x1d, 0x2e]); // Ctrl+C
    wait(1500).await;
    d.act(Act::Size(1500, 900, 100));
    until("nouvelle taille", || {
        (d.picture().lock().unwrap().size == [1500, 900]).then_some(())
    })
    .await;
    wait(3000).await;
    save(&*d, "rdp-taille");
    text(&*d, "exit");
    wait(700).await;
    enter(&*d);
    wait(800).await;
    drop(tx);
    task.await.unwrap();
    assert_eq!(*robot.end.lock().unwrap(), Some(End::Exited));
}
