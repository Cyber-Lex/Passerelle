//! Contre de vrais serveurs jetables. Chaque variable absente saute son protocole :
//! `PASSERELLE_ESSAI=essai:motdepasse@127.0.0.1:2299` (SSH, avec sudo), `PASSERELLE_FTP=…` (FTP et FTPS),
//! `PASSERELLE_S3=…` et `PASSERELLE_S3S=…` (http et https).
//! `cargo test --release -p connexions --test fichiers -- --include-ignored --nocapture`
#![cfg(unix)]
mod commun;
use coeur::session::{Kind, Session, Tunnel, TunnelKind};
use commun::Robot;
use connexions::{
    End, Input, Services,
    edition::{Edit, Edits},
    fichiers::{Files, Type, join},
    ftp, s3,
    sftp::Sudo,
    ssh,
    transferts::{Queue, State, Transfer},
};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::mpsc::{UnboundedSender, unbounded_channel},
};

struct Open {
    robot: Arc<Robot>,
    input: UnboundedSender<Input>,
    services: Services,
}

fn session(variable: &str, kind: Kind) -> Option<(Session, String)> {
    let place = std::env::var(variable).ok()?;
    let (login, address) = place.rsplit_once('@').unwrap();
    let (user, password) = login.split_once(':').unwrap();
    let (host, port) = address.rsplit_once(':').unwrap();
    let s = Session {
        kind,
        host: host.into(),
        port: Some(port.parse().unwrap()),
        user: user.into(),
        agent: false,
        tls: false,
        ..Default::default()
    };
    Some((s, password.into()))
}

async fn open(s: Session, answers: &[(&'static str, &str)], folder: &Path) -> Open {
    let robot = Robot::new(answers);
    let (input, rx) = unbounded_channel();
    let certificates = folder.join("certificats");
    match s.kind {
        Kind::Ftp => {
            let o = ftp::Options {
                session: s,
                password: None,
                certificates,
            };
            tokio::spawn(ftp::run(o, robot.clone(), rx));
        }
        Kind::S3 => {
            let o = s3::Options {
                session: s,
                secret: None,
                certificates,
            };
            tokio::spawn(s3::run(o, robot.clone(), rx));
        }
        _ => {
            let o = ssh::Options {
                session: s,
                password: None,
                ssh: folder.join("ssh"),
                known_hosts: folder.join("connus"),
                agent: None,
                local_user: "personne".into(),
                x11: None,
            };
            tokio::spawn(ssh::run(o, robot.clone(), rx));
        }
    }
    let services = wait("connexion", || {
        assert_eq!(*robot.end.lock().unwrap(), None);
        robot.services.lock().unwrap().take()
    })
    .await;
    Open {
        robot,
        input,
        services,
    }
}

async fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = ready() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "trop long : {what}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Contenu d'un dossier de cet ordinateur : chemin relatif et octets.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                out.insert(name + "/", vec![]);
                todo.push(path);
            } else {
                out.insert(name, std::fs::read(path).unwrap());
            }
        }
    }
    out
}

fn noise(size: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut out = Vec::with_capacity(size + 8);
    while out.len() < size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend(x.to_le_bytes());
    }
    out.truncate(size);
    out
}

/// Lance un transfert, le met en pause plusieurs fois en route, le reprend, et rend le nombre de pauses réussies.
async fn with_pauses(queue: &Arc<Queue>, t: Transfer, pauses: usize) -> usize {
    queue.add([t]);
    let t = queue.items().last().unwrap().clone();
    let mut held = 0;
    for i in 0..pauses {
        let state = wait("moitié", || {
            let v = t.view();
            let mark = v.total.unwrap_or(u64::MAX) / (pauses as u64 + 1) * (i as u64 + 1);
            (v.done >= mark || v.state != State::Running && v.state != State::Waiting)
                .then_some(v.state)
        })
        .await;
        if state == State::Done {
            break;
        }
        t.pause();
        let v = wait("pause", || {
            let v = t.view();
            (v.state != State::Running).then_some(v)
        })
        .await;
        if v.state != State::Paused {
            break;
        }
        held += 1;
        queue.resume(&t);
    }
    let v = wait("fin", || {
        let v = t.view();
        (!matches!(v.state, State::Running | State::Waiting)).then_some(v)
    })
    .await;
    assert_eq!(v.state, State::Done, "{}", t.name);
    assert_eq!(Some(v.done), v.total);
    held
}

async fn names(fs: &Arc<dyn Files>, dir: &str) -> Vec<String> {
    let mut n: Vec<_> = fs
        .list(dir)
        .await
        .unwrap()
        .1
        .into_iter()
        .map(|f| f.name)
        .collect();
    n.sort();
    n
}

/// Le même parcours pour tous les protocoles, dans un dossier vide du serveur.
async fn exercise(name: &str, fs: Arc<dyn Files>, base: &str, big: usize) {
    let local = tempfile::tempdir().unwrap();
    let source = local.path().join("été & l'envoi");
    std::fs::create_dir_all(source.join("sous dossier/vide")).unwrap();
    for i in 0..60 {
        std::fs::write(
            source.join(format!("petit {i}.txt")),
            format!("contenu {i}"),
        )
        .unwrap();
    }
    std::fs::write(source.join("sous dossier/rien"), b"").unwrap();
    std::fs::write(source.join("sous dossier/gros.bin"), noise(big)).unwrap();
    std::fs::write(source.join("script.sh"), b"#!/bin/sh\n").unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(source.join("script.sh"), executable).unwrap();
    std::os::unix::fs::symlink(".", source.join("boucle")).unwrap();

    let queue = Queue::new(Handle::current());
    let start = Instant::now();
    let held = with_pauses(
        &queue,
        Transfer::upload(source.clone(), base, &fs).unwrap(),
        3,
    )
    .await;
    let sent = start.elapsed();
    let there = join(base, "été & l'envoi");
    let listed = fs.list(&there).await.unwrap().1;
    assert_eq!(listed.len(), 62, "{name}");
    let one = listed.iter().find(|f| f.name == "petit 7.txt").unwrap();
    assert_eq!((one.kind, one.size), (Type::File, 9));
    let age = chrono::Local::now().timestamp() - one.modified.unwrap();
    assert!((-86_400..86_400).contains(&age), "{name} : âge {age}");

    let back = local.path().join("retour");
    std::fs::create_dir(&back).unwrap();
    let folder = fs.stat(&there).await.unwrap().unwrap();
    assert!(folder.is_folder());
    let start = Instant::now();
    let held_back = with_pauses(&queue, Transfer::download(folder, base, &back, &fs), 3).await;
    assert!(
        tree(&back.join("été & l'envoi")) == tree(&source),
        "{name} : contenu différent"
    );
    println!(
        "{name} : {} Mo, envoi {:.2} s ({held} pauses), retour {:.2} s ({held_back} pauses)",
        big >> 20,
        sent.as_secs_f64(),
        start.elapsed().as_secs_f64()
    );
    assert!(
        held > 0 && held_back > 0,
        "{name} : aucune pause n'a eu lieu en route"
    );

    // Annulation : rien ne reste, ni ici ni sur le serveur.
    let gros = source.join("sous dossier/gros.bin");
    queue.add([Transfer::upload(gros, base, &fs).unwrap()]);
    let t = queue.items().last().unwrap().clone();
    wait("début", || (t.view().done > 0).then_some(())).await;
    queue.cancel(&t);
    wait("annulation", || (!queue.is_working()).then_some(())).await;
    if t.view().state == State::Cancelled {
        assert_eq!(t.view().note, "");
        assert_eq!(
            fs.stat(&join(base, "gros.bin")).await.unwrap(),
            None,
            "{name}"
        );
    }

    // Renommer, droits, effacer.
    let (a, b) = (join(&there, "petit 1.txt"), join(&there, "renommé ’1’.txt"));
    fs.rename(&a, &b).await.unwrap();
    assert_eq!(fs.stat(&a).await.unwrap(), None);
    if fs.has_modes() {
        fs.chmod(&b, 0o600).await.unwrap();
        assert_eq!(
            fs.stat(&b).await.unwrap().unwrap().mode,
            Some(0o600),
            "{name}"
        );
    }
    editing(name, &fs, &b).await;
    fs.remove(&there, true).await.unwrap();
    assert_eq!(fs.stat(&there).await.unwrap(), None, "{name}");
    assert!(
        names(&fs, base).await.is_empty(),
        "{name} : {:?}",
        names(&fs, base).await
    );
}

async fn settled(edits: &Arc<Edits>, e: &Arc<Edit>) {
    wait("renvoi", || {
        (edits.saved().is_some() || e.failure().is_some()).then_some(())
    })
    .await;
}
async fn content(fs: &Arc<dyn Files>, path: &str) -> String {
    let f = tempfile::NamedTempFile::new().unwrap();
    let mut out = tokio::fs::File::from_std(f.reopen().unwrap());
    fs.read(path, 0, &mut out, &Default::default())
        .await
        .unwrap();
    std::fs::read_to_string(f.path()).unwrap()
}

async fn editing(name: &str, fs: &Arc<dyn Files>, path: &str) {
    let edits = Edits::new(Handle::current(), || {});
    let e = edits.open(fs.clone(), path.into(), false).await.unwrap();
    assert!(edits.open(fs.clone(), path.into(), false).await.is_err());
    let before = fs.stat(path).await.unwrap().unwrap();
    std::fs::write(&e.local, "modifié : été\n").unwrap();
    settled(&edits, &e).await;
    assert!(
        e.failure().is_none(),
        "{name} : {}",
        e.failure().unwrap().text
    );
    assert_eq!(content(fs, path).await, "modifié : été\n", "{name}");
    let after = fs.stat(path).await.unwrap().unwrap();
    assert_eq!(
        (after.mode, after.owner),
        (before.mode, before.owner),
        "{name}"
    );

    // Modifié entre-temps sur le serveur : rien n'est écrasé sans accord.
    let other = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(other.path(), "autre version").unwrap();
    fs.write(other.path(), path, 0, &Default::default())
        .await
        .unwrap();
    std::fs::write(&e.local, "ma version\n").unwrap();
    settled(&edits, &e).await;
    assert!(e.failure().unwrap().conflict, "{name}");
    assert_eq!(content(fs, path).await, "autre version", "{name}");
    edits.send(&e, true);
    wait("écrasement", || edits.saved()).await;
    assert_eq!(content(fs, path).await, "ma version\n", "{name}");
    assert!(!e.is_dirty() && e.failure().is_none());
    edits.close(&e);
    edits.finish();
    assert!(!e.local.exists());
}

async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move { s.write_all(b"bonjour du poste").await });
        }
    });
    port
}
async fn first_bytes(s: &mut TcpStream, n: usize) -> String {
    let mut b = vec![0; n];
    let read = tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut b)).await;
    read.unwrap().unwrap();
    String::from_utf8(b).unwrap()
}

async fn tunnels(o: &Open) {
    let t = o.services.tunnels.clone().unwrap();
    let tunnel = |kind, listen_port, port| Tunnel {
        kind,
        listen_port,
        host: "127.0.0.1".into(),
        port,
        ..Default::default()
    };
    // Local : le port 22 du serveur, vu d'ici.
    let local = tunnel(TunnelKind::Local, 42_811, 22);
    t.start(local.clone()).await.unwrap();
    assert!(t.start(local.clone()).await.is_err(), "port déjà pris");
    let mut s = TcpStream::connect("127.0.0.1:42811").await.unwrap();
    assert_eq!(first_bytes(&mut s, 7).await, "SSH-2.0");
    // SOCKS : le même, par un client du commerce.
    t.start(tunnel(TunnelKind::Dynamic, 42_812, 0))
        .await
        .unwrap();
    for proxy in ["socks5h", "socks4a", "socks5", "socks4"] {
        let out = tokio::process::Command::new("curl")
            .args(["-s", "-m", "10", "--http0.9", "--output", "-", "-x"])
            .arg(format!("{proxy}://127.0.0.1:42812"))
            .arg("http://127.0.0.1:22/")
            .output()
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).starts_with("SSH-2.0"),
            "{proxy} {out:?}"
        );
    }
    // Distant : un port du serveur mène à cet ordinateur.
    let here = echo_server().await;
    let remote = tunnel(TunnelKind::Remote, 42_813, here.into());
    t.start(remote.clone()).await.unwrap();
    assert!(t.start(remote.clone()).await.is_err());
    let ask = "exec 3<>/dev/tcp/127.0.0.1/42813; head -c 16 <&3; echo\r";
    o.input.send(Input::Bytes(ask.into())).unwrap();
    let seen = |text: &str| {
        let t = o.robot.text.lock().unwrap();
        String::from_utf8_lossy(&t).contains(text).then_some(())
    };
    wait("tunnel distant", || seen("bonjour du poste")).await;
    assert_eq!(t.list().len(), 3);
    for t2 in t.list() {
        t.stop(&t2.id).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(TcpStream::connect("127.0.0.1:42811").await.is_err());
    let ask = "bash -c 'exec 3<>/dev/tcp/127.0.0.1/42813' || echo fer''me\r";
    o.input.send(Input::Bytes(ask.into())).unwrap();
    wait("tunnel fermé", || seen("ferme")).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn ssh_server() {
    let Some((s, password)) = session("PASSERELLE_ESSAI", Kind::Ssh) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let answers = [("Clé d'hôte", ""), ("Mot de passe", password.as_str())];
    let o = open(s.clone(), &answers, folder.path()).await;
    tunnels(&o).await;
    let fs = o.services.files.clone().unwrap();
    let home = fs.list("").await.unwrap().0;
    let base = join(&home, "essai étape 4");
    let _ = fs.remove(&base, true).await;
    fs.make_folder(&base).await.unwrap();
    assert!(fs.make_folder(&base).await.is_err());
    exercise("SFTP", fs.clone(), &base, 60 << 20).await;

    // Débit d'un seul gros fichier, sans pause.
    let big = folder.path().join("grand");
    std::fs::write(&big, noise(300 << 20)).unwrap();
    let start = Instant::now();
    fs.write(&big, &join(&base, "grand"), 0, &Default::default())
        .await
        .unwrap();
    let sent = start.elapsed().as_secs_f64();
    let mut out = tokio::fs::File::create(folder.path().join("g2"))
        .await
        .unwrap();
    let start = Instant::now();
    fs.read(&join(&base, "grand"), 0, &mut out, &Default::default())
        .await
        .unwrap();
    println!(
        "SFTP : 300 Mo, envoi {sent:.2} s, retour {:.2} s",
        start.elapsed().as_secs_f64()
    );
    // Fichier sans taille annoncée.
    assert!(content(&fs, "/proc/version").await.starts_with("Linux"));
    assert!(
        fs.list("/root")
            .await
            .unwrap_err()
            .to_string()
            .contains("refusé")
    );

    // Administrateur.
    let ssh = o.services.ssh.clone().unwrap();
    assert!(Sudo::needs_password(&ssh).await);
    let bad = Sudo::new(ssh.clone(), Some("faux".into())).await;
    assert!(bad.err().unwrap().to_string().contains("sudo a refusé"));
    let sudo: Arc<dyn Files> = Arc::new(Sudo::new(ssh, Some(password.clone())).await.unwrap());
    let _ = sudo.remove("/root/essai", true).await;
    sudo.make_folder("/root/essai").await.unwrap();
    exercise("sudo", sudo.clone(), "/root/essai", 30 << 20).await;
    assert_eq!(
        sudo.stat("/etc/shadow").await.unwrap().unwrap().owner,
        "root"
    );
    assert!(content(&sudo, "/etc/shadow").await.starts_with("root:"));
    sudo.remove("/root/essai", true).await.unwrap();

    // `exit` pendant un transfert : il va au bout, puis la connexion se ferme.
    let queue = Queue::new(Handle::current());
    queue.add([Transfer::upload(big, &base, &fs).unwrap()]);
    let t = queue.items()[0].clone();
    wait("début", || (t.view().done > 0).then_some(())).await;
    o.input.send(Input::Bytes(b"exit\r".to_vec())).unwrap();
    wait("fin du shell", || o.robot.end.lock().unwrap().clone()).await;
    assert_eq!(*o.robot.end.lock().unwrap(), Some(End::Exited));
    wait("transfert", || (!queue.is_working()).then_some(())).await;
    assert_eq!(t.view().state, State::Done);

    // Session SFTP seule, coupée pendant un envoi : l'échec est dit, et l'envoi reprend sur une nouvelle connexion.
    let s = Session {
        kind: Kind::Sftp,
        ..s
    };
    let o = open(s.clone(), &answers, folder.path()).await;
    let fs = o.services.files.clone().unwrap();
    let source = folder.path().join("coupé");
    std::fs::write(&source, noise(200 << 20)).unwrap();
    queue.add([Transfer::upload(source.clone(), &base, &fs).unwrap()]);
    let t = queue.items().last().unwrap().clone();
    wait("début", || (t.view().done > 40 << 20).then_some(())).await;
    let other = open(
        Session {
            kind: Kind::Ssh,
            ..s.clone()
        },
        &answers,
        folder.path(),
    )
    .await;
    let kill = "pkill -9 -x sftp-server; pkill -9 -f 'sshd.*essai@notty'\r";
    other.input.send(Input::Bytes(kill.into())).unwrap();
    let state = wait("coupure", || {
        let v = t.view().state;
        (!matches!(v, State::Running | State::Waiting)).then_some(v)
    })
    .await;
    assert!(matches!(state, State::Failed(_)), "{state:?}");
    let end = wait("fin de session", || o.robot.end.lock().unwrap().clone()).await;
    assert!(matches!(end, End::Lost(_)));
    let again = open(s, &answers, folder.path()).await;
    let fs = again.services.files.clone().unwrap();
    let kept = fs.stat(&join(&base, "coupé")).await.unwrap().unwrap().size;
    assert!(kept > 0);
    queue.reconnect(&fs);
    queue.resume(&t);
    wait("reprise", || (!queue.is_working()).then_some(())).await;
    assert_eq!(t.view().state, State::Done);
    let mut out = tokio::fs::File::create(folder.path().join("coupé 2"))
        .await
        .unwrap();
    fs.read(&join(&base, "coupé"), 0, &mut out, &Default::default())
        .await
        .unwrap();
    assert!(
        std::fs::read(&source).unwrap() == std::fs::read(folder.path().join("coupé 2")).unwrap()
    );
    println!("coupure à {} Mo, repris et identique", kept >> 20);
    fs.remove(&base, true).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn ftp_server() {
    let Some((s, password)) = session("PASSERELLE_FTP", Kind::Ftp) else {
        return;
    };
    for tls in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let answers = [
            ("Certificat non reconnu", ""),
            ("refusé", password.as_str()),
            ("Mot de passe", "mauvais"),
        ];
        let s = Session { tls, ..s.clone() };
        let o = open(s.clone(), &answers, folder.path()).await;
        assert_eq!(o.robot.asked.lock().unwrap().len(), if tls { 3 } else { 2 });
        let fs = o.services.files.clone().unwrap();
        let base = join(&fs.list("").await.unwrap().0, "essai ftp");
        let _ = fs.remove(&base, true).await;
        fs.make_folder(&base).await.unwrap();
        let big = if tls { 60 << 20 } else { 200 << 20 };
        exercise(fs.label(), fs.clone(), &base, big).await;
        fs.remove(&base, true).await.unwrap();
        if tls {
            // Le certificat accepté n'est plus demandé.
            let o = open(s, &[("Mot de passe", &password)], folder.path()).await;
            assert_eq!(o.robot.asked.lock().unwrap().len(), 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn s3_server() {
    for (variable, tls) in [("PASSERELLE_S3", false), ("PASSERELLE_S3S", true)] {
        let Some((s, secret)) = session(variable, Kind::S3) else {
            continue;
        };
        let folder = tempfile::tempdir().unwrap();
        let answers = [
            ("Certificat non reconnu", ""),
            ("refusée", secret.as_str()),
            ("Clé secrète", "mauvaise"),
        ];
        let o = open(Session { tls, ..s }, &answers, folder.path()).await;
        assert_eq!(o.robot.asked.lock().unwrap().len(), if tls { 3 } else { 2 });
        let fs = o.services.files.clone().unwrap();
        let _ = fs.remove("/seau-essai", true).await;
        fs.make_folder("/seau-essai").await.unwrap();
        let zero = Default::default();
        assert!(
            fs.write(Path::new("/etc/hosts"), "/hosts", 0, &zero)
                .await
                .is_err()
        );
        assert!(names(&fs, "/").await.contains(&"seau-essai".to_string()));
        exercise(
            if tls { "S3 https" } else { "S3" },
            fs.clone(),
            "/seau-essai",
            100 << 20,
        )
        .await;
        // Une liste de plus de 1 000 objets arrive en plusieurs pages.
        let many = folder.path().join("beaucoup");
        std::fs::create_dir(&many).unwrap();
        for i in 0..1100 {
            std::fs::write(many.join(format!("{i:04}")), b"x").unwrap();
        }
        let queue = Queue::new(Handle::current());
        with_pauses(
            &queue,
            Transfer::upload(many, "/seau-essai", &fs).unwrap(),
            0,
        )
        .await;
        assert_eq!(names(&fs, "/seau-essai/beaucoup").await.len(), 1100);
        fs.remove("/seau-essai", true).await.unwrap();
        assert!(!names(&fs, "/").await.contains(&"seau-essai".to_string()));
    }
}
