//! Contre un vrai serveur OpenSSH jetable, dont ce test complète `authorized_keys` :
//! `PASSERELLE_ESSAI=essai:motdepasse@127.0.0.1:2299 cargo test -p connexions -- --ignored`
#![cfg(unix)]
mod commun;
use coeur::session::{Proxy, Session};
use commun::Robot;
use connexions::{End, Input, ssh};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::mpsc::unbounded_channel,
};

struct Outcome {
    text: String,
    asked: Vec<String>,
    end: Option<End>,
}

struct Bench {
    folder: tempfile::TempDir,
    server: Session,
    password: String,
}

impl Bench {
    fn path(&self, name: &str) -> String {
        self.folder.path().join(name).to_string_lossy().into()
    }
    /// Tape `lines` une fois le shell prêt, puis attend la fin.
    async fn run(&self, s: Session, answers: &[(&'static str, &str)], lines: &str) -> Outcome {
        self.with(s, answers, lines, None, None).await
    }
    async fn with(
        &self,
        session: Session,
        answers: &[(&'static str, &str)],
        lines: &str,
        saved: Option<&str>,
        agent: Option<&str>,
    ) -> Outcome {
        let robot = Robot::new(answers);
        let (tx, rx) = unbounded_channel();
        let _ = tx.send(Input::Size(132, 43));
        let _ = tx.send(Input::Bytes(lines.as_bytes().to_vec()));
        let saved = saved.map(str::to_string);
        let options = ssh::Options {
            session,
            password: saved.map(|p| Box::new(move || Ok(Some(p))) as connexions::Secret),
            ssh: self.folder.path().join("ssh"),
            known_hosts: self.folder.path().join("connus"),
            agent: agent.map(|a| self.path(a).into()),
            local_user: "personne".into(),
            x11: None,
        };
        tokio::time::timeout(
            Duration::from_secs(40),
            ssh::run(options, robot.clone(), rx),
        )
        .await
        .expect("la session ne finit pas");
        let bytes = std::mem::take(&mut *robot.text.lock().unwrap());
        Outcome {
            text: String::from_utf8_lossy(&bytes).into(),
            asked: std::mem::take(&mut *robot.asked.lock().unwrap()),
            end: robot.end.lock().unwrap().take(),
        }
    }
    fn keygen(&self, args: &[&str]) {
        let ok = Command::new("ssh-keygen")
            .current_dir(self.folder.path())
            .args(["-q"])
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(ok.success(), "ssh-keygen {args:?}");
    }
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(Path::new(&self.path(name))).unwrap()
    }
}

/// Proxy minimal : HTTP CONNECT ou SOCKS5 selon le premier octet. Renvoie son port.
async fn proxy() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 512];
                let n = s.read(&mut b).await.unwrap();
                let (host, reply) = if b[0] == 5 {
                    s.write_all(&[5, 0]).await.unwrap();
                    let n = s.read(&mut b).await.unwrap();
                    let port = u16::from_be_bytes([b[n - 2], b[n - 1]]);
                    let host = match b[3] {
                        1 => format!("{}.{}.{}.{}", b[4], b[5], b[6], b[7]),
                        _ => String::from_utf8_lossy(&b[5..n - 2]).into(),
                    };
                    (format!("{host}:{port}"), vec![5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                } else {
                    let head = String::from_utf8_lossy(&b[..n]).into_owned();
                    let host = head.split(' ').nth(1).unwrap().to_string();
                    (host, b"HTTP/1.1 200 OK\r\n\r\n".to_vec())
                };
                let mut out = TcpStream::connect(host).await.unwrap();
                s.write_all(&reply).await.unwrap();
                let _ = copy_bidirectional(&mut s, &mut out).await;
            });
        }
    });
    port
}

const TRUST: (&str, &str) = ("Clé d'hôte inconnue", "");

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande un serveur jetable, voir en tête"]
async fn real_server() {
    let place = std::env::var("PASSERELLE_ESSAI").expect("PASSERELLE_ESSAI");
    let (login, address) = place.rsplit_once('@').unwrap();
    let (user, password) = login.split_once(':').unwrap();
    let (host, port) = address.rsplit_once(':').unwrap();
    let b = Bench {
        folder: tempfile::tempdir().unwrap(),
        server: Session {
            host: host.into(),
            port: Some(port.parse().unwrap()),
            user: user.into(),
            agent: false,
            ..Default::default()
        },
        password: password.into(),
    };
    std::fs::create_dir(b.path("ssh")).unwrap();
    for (name, kind, phrase) in [
        ("ed", "ed25519", ""),
        ("ec", "ecdsa", ""),
        ("rsa", "rsa", ""),
        ("chiffree", "ed25519", "phrase"),
        ("autre", "ed25519", ""),
        ("inconnue", "ed25519", "phrase"),
        ("ca", "ed25519", ""),
        ("signee", "ed25519", ""),
    ] {
        b.keygen(&["-t", kind, "-N", phrase, "-C", "essai", "-f", name]);
    }
    b.keygen(&["-s", "ca", "-I", "essai", "-n", user, "signee.pub"]);
    let s = || b.server.clone();
    let key = |name: &str| Session {
        key_path: b.path(name),
        ..s()
    };

    // Hôte inconnu : refusé, rien n'est retenu.
    let r = b.run(s(), &[], "").await;
    assert_eq!(r.asked.len(), 1, "{:?}", r.asked);
    assert!(matches!(r.end, Some(End::Lost(_))));
    assert!(!Path::new(&b.path("connus")).exists());

    // Accepté, puis mot de passe demandé, une première fois faux. Le serveur reçoit les clés du test.
    let keys: String = ["ed", "ec", "rsa", "chiffree"]
        .map(|k| b.read(&format!("{k}.pub")))
        .concat();
    let install = format!(
        "printf '%s\\n' '{}' 'cert-authority {}' >> ~/.ssh/authorized_keys; stty size; echo 'été œuf €'; exit\r",
        keys.trim(),
        b.read("ca.pub").trim()
    );
    let r = b
        .run(
            s(),
            &[
                TRUST,
                ("refusé", &b.password),
                ("Mot de passe de", "mauvais"),
            ],
            &install,
        )
        .await;
    assert_eq!(r.end, Some(End::Exited), "{}\n{:?}", r.text, r.asked);
    assert_eq!(r.asked.len(), 3, "{:?}", r.asked);
    assert!(r.text.contains("43 132"), "{}", r.text);
    assert!(r.text.contains("\nété œuf €"), "{}", r.text);

    // Mot de passe du trousseau : plus aucune question.
    let r = b.with(s(), &[], "exit\r", Some(&b.password), None).await;
    assert_eq!((r.end, r.asked.len()), (Some(End::Exited), 0), "{}", r.text);

    for name in ["ed", "ec", "rsa"] {
        let r = b.run(key(name), &[], "exit\r").await;
        assert_eq!(r.end, Some(End::Exited), "clé {name} : {}", r.text);
        assert!(r.asked.is_empty(), "clé {name} : {:?}", r.asked);
    }
    let r = b
        .run(
            key("chiffree"),
            &[("refusée", "phrase"), ("Phrase secrète", "non")],
            "exit\r",
        )
        .await;
    assert_eq!(r.end, Some(End::Exited), "{}", r.text);
    assert_eq!(r.asked.len(), 2, "{:?}", r.asked);
    // Clé inconnue du serveur : il reste le mot de passe, ici refusé par l'utilisateur.
    let r = b.run(key("autre"), &[], "").await;
    assert!(matches!(r.end, Some(End::Lost(_))));
    assert!(r.asked[0].contains("Mot de passe"), "{:?}", r.asked);

    // Clé protégée inconnue du serveur : sa phrase secrète n'est pas demandée.
    let r = b
        .run(key("inconnue"), &[("Mot de passe", &b.password)], "exit\r")
        .await;
    assert_eq!(r.end, Some(End::Exited), "{}", r.text);
    assert_eq!(r.asked.len(), 1, "{:?}", r.asked);

    let signed = Session {
        certificate_path: b.path("signee-cert.pub"),
        ..key("signee")
    };
    let r = b.run(signed, &[], "exit\r").await;
    assert_eq!(r.end, Some(End::Exited), "certificat : {}", r.text);
    assert!(r.asked.is_empty(), "certificat : {:?}", r.asked);

    // Agent, et transmission de l'agent au serveur.
    let mut agent = Command::new("ssh-agent")
        .args(["-D", "-a", &b.path("agent")])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let added = Command::new("ssh-add")
        .arg(b.path("ed"))
        .env("SSH_AUTH_SOCK", b.path("agent"))
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(added.success());
    let forward = Session {
        agent: true,
        agent_forwarding: true,
        ..s()
    };
    let r = b
        .with(forward, &[], "ssh-add -l; exit\r", None, Some("agent"))
        .await;
    agent.kill().unwrap();
    agent.wait().unwrap();
    assert_eq!(r.end, Some(End::Exited), "agent : {}", r.text);
    assert!(r.asked.is_empty(), "agent : {:?}", r.asked);
    assert!(r.text.contains("(ED25519)"), "{}", r.text);

    // Réglages de session : compression, algorithmes choisis, commande unique.
    let tuned = Session {
        compression: true,
        ciphers: "aes256-gcm@openssh.com".into(),
        kex: "curve25519-sha256".into(),
        command: "echo $((6*7)); exit 3".into(),
        keep_open: false,
        ..key("ed")
    };
    let r = b.run(tuned, &[], "").await;
    assert!(r.text.contains("42"), "{}", r.text);
    assert!(matches!(&r.end, Some(End::Lost(m)) if m == "Commande terminée."));

    // Rebond par le serveur vers lui-même : son port interne est un autre serveur, donc une autre question.
    let jump = Session {
        host: "127.0.0.1".into(),
        port: Some(22),
        jump_hosts: format!("{user}@{address}"),
        ..key("ed")
    };
    let r = b.run(jump, &[TRUST], "exit\r").await;
    assert_eq!(r.end, Some(End::Exited), "rebond : {}", r.text);
    assert_eq!(r.asked.len(), 1, "{:?}", r.asked);

    let through = proxy().await;
    for kind in [Proxy::Http, Proxy::Socks5] {
        let s = Session {
            proxy: kind,
            proxy_host: "127.0.0.1".into(),
            proxy_port: through.into(),
            ..key("ed")
        };
        let r = b.run(s, &[], "exit\r").await;
        assert_eq!(r.end, Some(End::Exited), "proxy : {}", r.text);
    }

    // Coupure par le serveur : à lire, donc pas une fin normale.
    let r = b.run(key("ed"), &[], "kill -9 $PPID\r").await;
    assert!(matches!(r.end, Some(End::Lost(_))), "{:?}", r.end);

    let start = Instant::now();
    let r = b
        .run(key("ed"), &[], "head -c 100000000 /dev/zero; exit\r")
        .await;
    assert_eq!(r.end, Some(End::Exited));
    assert!(r.text.len() > 100_000_000);
    println!(
        "terminal : 100 Mo en {:.2} s",
        start.elapsed().as_secs_f64()
    );

    // Clé du serveur remplacée : refus, même si l'utilisateur est prêt à l'accepter.
    let known = b.read("connus");
    let other = b.read("autre.pub");
    let other: Vec<_> = other.split(' ').take(2).collect();
    let forged: String = known
        .lines()
        .map(|l| format!("{} {}\n", l.split(' ').next().unwrap(), other.join(" ")))
        .collect();
    std::fs::write(b.path("connus"), &forged).unwrap();
    let r = b.run(key("ed"), &[TRUST], "exit\r").await;
    assert!(r.asked.is_empty(), "{:?}", r.asked);
    assert!(
        matches!(&r.end, Some(End::Lost(m)) if m.contains("a changé")),
        "{:?}",
        r.end
    );
    assert_eq!(b.read("connus"), forged);
}
