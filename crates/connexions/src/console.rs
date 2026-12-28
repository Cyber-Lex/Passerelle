//! Telnet et port série.
use crate::{End, Error, Input, Inputs, Screen, Services, relais::Route, ssh};
use coeur::{
    Session,
    session::{Flow, Parity},
};
use serialport::{DataBits, FlowControl, SerialPort, StopBits};
use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read, Write},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TYPE: u8 = 24;
const NAWS: u8 = 31;

#[derive(Default, Clone, Copy)]
enum Step {
    #[default]
    Data,
    Return,
    Command,
    Option(u8),
    Sub,
    SubCommand,
}

/// Protocole Telnet côté client : RFC 854 (commandes), 855 (options), 857 (écho), 858 (SGA), 1073 (taille), 1091 (type).
#[derive(Default)]
struct Telnet {
    step: Step,
    sub: Vec<u8>,
    /// Options actives de chaque côté.
    local: BTreeSet<u8>,
    remote: BTreeSet<u8>,
    size: (u16, u16),
}

impl Telnet {
    /// Sépare le texte à afficher des réponses à renvoyer.
    fn receive(&mut self, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut reply) = (Vec::new(), Vec::new());
        for &b in bytes {
            self.step = match self.step {
                Step::Data | Step::Return if b == IAC => Step::Command,
                // « CR NUL » représente un retour chariot seul.
                Step::Return if b == 0 && !self.remote.contains(&BINARY) => Step::Data,
                Step::Data | Step::Return => {
                    text.push(b);
                    if b == b'\r' { Step::Return } else { Step::Data }
                }
                Step::Command => match b {
                    IAC => {
                        text.push(b);
                        Step::Data
                    }
                    WILL | WONT | DO | DONT => Step::Option(b),
                    SB => {
                        self.sub.clear();
                        Step::Sub
                    }
                    _ => Step::Data,
                },
                Step::Option(verb) => {
                    reply.extend(self.negotiate(verb, b));
                    Step::Data
                }
                Step::Sub if b == IAC => Step::SubCommand,
                Step::Sub => {
                    if self.sub.len() < 1024 {
                        self.sub.push(b);
                    }
                    Step::Sub
                }
                Step::SubCommand if b == IAC => {
                    self.sub.push(b);
                    Step::Sub
                }
                Step::SubCommand => {
                    // « SEND » du type de terminal.
                    if b == SE && self.sub == [TYPE, 1] {
                        reply.extend([IAC, SB, TYPE, 0]);
                        reply.extend(b"xterm-256color");
                        reply.extend([IAC, SE]);
                    }
                    Step::Data
                }
            };
        }
        (text, reply)
    }

    /// Ne répond qu'à un changement d'état, sinon deux machines pourraient se répondre sans fin.
    fn negotiate(&mut self, verb: u8, option: u8) -> Vec<u8> {
        let known: &[u8] = if verb == WILL {
            &[BINARY, ECHO, SGA]
        } else {
            &[BINARY, SGA, TYPE, NAWS]
        };
        match verb {
            WILL if !known.contains(&option) => vec![IAC, DONT, option],
            DO if !known.contains(&option) => vec![IAC, WONT, option],
            WILL if self.remote.insert(option) => vec![IAC, DO, option],
            WONT if self.remote.remove(&option) => vec![IAC, DONT, option],
            DO if self.local.insert(option) => {
                let mut out = vec![IAC, WILL, option];
                if option == NAWS {
                    out.extend(self.resize(self.size));
                }
                out
            }
            DONT if self.local.remove(&option) => vec![IAC, WONT, option],
            _ => Vec::new(),
        }
    }

    fn resize(&mut self, size: (u16, u16)) -> Vec<u8> {
        self.size = size;
        if !self.local.contains(&NAWS) {
            return Vec::new();
        }
        let mut out = vec![IAC, SB, NAWS];
        for b in size.0.to_be_bytes().into_iter().chain(size.1.to_be_bytes()) {
            out.push(b);
            if b == IAC {
                out.push(b);
            }
        }
        out.extend([IAC, SE]);
        out
    }

    fn send(&self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &b in bytes {
            out.push(b);
            if b == IAC {
                out.push(b);
            } else if b == b'\r' && !self.local.contains(&BINARY) {
                out.push(0);
            }
        }
        out
    }
}

pub async fn telnet(mut o: ssh::Options, screen: Arc<dyn Screen>, mut input: Inputs) {
    let end = async {
        let route = Route::new(&mut o, &screen).await?;
        let (mut read, mut write) = tokio::io::split(route.dial().await?);
        screen.output("Telnet n'est pas chiffré.\r\n".as_bytes());
        screen.connected(Services::default());
        let mut codec = Telnet {
            size: (80, 24),
            ..Default::default()
        };
        let mut buffer = vec![0; 1 << 15];
        loop {
            tokio::select! {
                n = read.read(&mut buffer) => match n? {
                    0 => return Ok(End::Lost("Connexion fermée par le serveur.".into())),
                    n => {
                        let (text, reply) = codec.receive(&buffer[..n]);
                        screen.output(&text);
                        write.write_all(&reply).await?;
                    }
                },
                message = input.recv() => match message {
                    None => return Ok(End::Exited),
                    Some(Input::Size(cols, rows)) => {
                        write.write_all(&codec.resize((cols, rows))).await?;
                    }
                    Some(Input::Bytes(data)) => {
                        // Sans écho du serveur, c'est à nous d'afficher la frappe.
                        if !codec.remote.contains(&ECHO) {
                            let shown = String::from_utf8_lossy(&data).replace('\r', "\r\n");
                            screen.output(shown.as_bytes());
                        }
                        write.write_all(&codec.send(&data)).await?;
                    }
                },
            }
        }
    }
    .await;
    screen.ended(end.unwrap_or_else(|e: Error| End::Lost(e.to_string())));
}

fn open_serial(s: &Session) -> Result<Box<dyn SerialPort>, Error> {
    serialport::new(&s.device, s.baud.try_into()?)
        .data_bits(if s.data_bits == 7 {
            DataBits::Seven
        } else {
            DataBits::Eight
        })
        .stop_bits(if s.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        })
        .parity(match s.parity {
            Parity::None => serialport::Parity::None,
            Parity::Even => serialport::Parity::Even,
            Parity::Odd => serialport::Parity::Odd,
        })
        .flow_control(match s.flow {
            Flow::None => FlowControl::None,
            Flow::Software => FlowControl::Software,
            Flow::Hardware => FlowControl::Hardware,
        })
        .timeout(Duration::from_millis(200))
        .open()
        .map_err(|e| format!("{} : {e}", s.device).into())
}

/// Ports série de cet ordinateur, sous Windows.
#[cfg(windows)]
pub fn ports() -> Vec<String> {
    let all = serialport::available_ports().unwrap_or_default();
    let mut all: Vec<_> = all.into_iter().map(|p| p.port_name).collect();
    all.sort_by_key(|n| (n.len(), n.clone()));
    all
}

/// Port série, sur ses propres fils : ses lectures et écritures bloquent.
pub fn serial(s: &Session, screen: Arc<dyn Screen>, mut input: Inputs) {
    let opened = open_serial(s).and_then(|p| Ok((p.try_clone()?, p)));
    let (mut reader, mut writer) = match opened {
        Ok(both) => both,
        Err(e) => return screen.ended(End::Lost(e.to_string())),
    };
    screen.connected(Services::default());
    let alive = Arc::new(());
    let watch = Arc::downgrade(&alive);
    std::thread::spawn(move || {
        let _alive = alive;
        while let Some(message) = input.blocking_recv() {
            if let Input::Bytes(data) = message
                && let Err(e) = writer.write_all(&data)
                && e.kind() != ErrorKind::TimedOut
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut buffer = vec![0; 4096];
        let end = loop {
            match reader.read(&mut buffer) {
                Ok(0) => break End::Lost("Le port série a été débranché.".into()),
                Ok(n) => screen.output(&buffer[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => break End::Lost(format!("Port série : {e}")),
            }
            if watch.strong_count() == 0 {
                break End::Exited;
            }
        };
        screen.ended(end);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_negotiation() {
        let mut t = Telnet {
            size: (300, 24),
            ..Default::default()
        };
        // Coupé au milieu d'une commande, comme sur un vrai réseau.
        assert_eq!(t.receive(&[b'a', IAC]), (vec![b'a'], vec![]));
        let (text, reply) = t.receive(&[WILL, ECHO, b'b', IAC, DO, NAWS]);
        assert_eq!(text, b"b");
        assert_eq!(
            reply,
            [
                IAC, DO, ECHO, IAC, WILL, NAWS, IAC, SB, NAWS, 1, 44, 0, 24, IAC, SE
            ]
        );
        // Déjà accepté : pas de réponse, donc pas de boucle.
        assert!(t.receive(&[IAC, WILL, ECHO]).1.is_empty());
        assert_eq!(t.receive(&[IAC, DO, 99]).1, [IAC, WONT, 99]);
        let ask = [IAC, SB, TYPE, 1, IAC, SE];
        assert!(t.receive(&ask).1.starts_with(&[IAC, SB, TYPE, 0, b'x']));
        assert_eq!(t.receive(b"x\r\0y\r\n").0, b"x\ry\r\n");
        assert_eq!(t.receive(&[IAC, IAC]).0, [IAC]);
        assert_eq!(t.send(&[b'\r', IAC]), [b'\r', 0, IAC, IAC]);
        // 255 colonnes : l'octet est doublé.
        assert_eq!(t.resize((255, 1))[3..8], [0, IAC, IAC, 0, 1]);
    }
}
