//! Chemin vers un serveur qui ne parle pas SSH : direct, par un proxy, ou par des rebonds SSH.
use crate::{
    Error, Screen,
    ssh::{self, Connection, Hop, Stream},
};
use coeur::session::{Kind, Proxy, Session};
use std::{
    collections::HashMap,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::{
    io::{
        AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, copy_bidirectional_with_sizes,
    },
    net::{TcpListener, TcpStream},
    task::AbortHandle,
};

/// Rebonds SSH déjà ouverts : deux bureaux derrière la même machine partagent une seule connexion.
static JUMPS: Mutex<Option<HashMap<String, Weak<Connection>>>> = Mutex::new(None);

pub struct Route {
    session: Session,
    pub host: String,
    pub port: u16,
    jump: Option<Arc<Connection>>,
}

impl Route {
    pub async fn new(o: &mut ssh::Options, screen: &Arc<dyn Screen>) -> Result<Self, Error> {
        let session = o.session.clone();
        let port = match session.port {
            Some(p) => p.try_into()?,
            None => session.kind.default_port().ok_or("port manquant")?,
        };
        // Tout ce qui décide du chemin et de l'identité employée.
        let key = format!(
            "{}|{}|{}|{}|{}|{:?}|{}|{}",
            session.jump_hosts,
            session.key_path,
            session.certificate_path,
            session.agent,
            session.compression,
            session.proxy,
            session.proxy_host,
            session.proxy_port
        );
        let open = JUMPS
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|all| all.get(&key)?.upgrade())
            .filter(|c| !c.handle.is_closed());
        let jump = if session.jump_hosts.is_empty() {
            None
        } else if open.is_some() {
            open
        } else {
            // Le dernier rebond joue le rôle du serveur SSH ; les autres y mènent.
            let (before, last) = session
                .jump_hosts
                .rsplit_once(',')
                .unwrap_or(("", &session.jump_hosts));
            let (user, host, port) = ssh::address(last)?;
            o.session = Session {
                kind: Kind::Ssh,
                user: user.unwrap_or_default().into(),
                host: host.into(),
                port: port.map(Into::into),
                jump_hosts: before.into(),
                ..session.clone()
            };
            screen.output(format!("Passage par {host}…\r\n").as_bytes());
            let c = ssh::connect(o, screen).await;
            o.session = session.clone();
            let c = Arc::new(c?);
            let mut all = JUMPS.lock().unwrap();
            let all = all.get_or_insert_default();
            all.retain(|_, c| c.strong_count() > 0);
            all.insert(key, Arc::downgrade(&c));
            Some(c)
        };
        Ok(Self {
            host: session.host.clone(),
            session,
            port,
            jump,
        })
    }

    pub async fn dial(&self) -> Result<Box<dyn Stream>, Error> {
        match &self.jump {
            Some(c) => c.dial(&self.host, self.port).await,
            None => {
                let hop = Hop::to(&self.host, self.port);
                ssh::transport(&self.session, &hop).await
            }
        }
    }
}

/// Relais local, ouvert tant que cette valeur existe.
pub struct Relay(AbortHandle);

impl Drop for Relay {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Adresse à joindre : celle du serveur, ou celle d'un relais sur cet ordinateur.
pub async fn reach(
    o: &mut ssh::Options,
    screen: &Arc<dyn Screen>,
) -> Result<(String, u16, Option<Relay>), Error> {
    let route = Route::new(o, screen).await?;
    if route.jump.is_none() && route.session.proxy == Proxy::None {
        return Ok((route.host, route.port, None));
    }
    // Ouverte d'avance : un serveur injoignable donne ici une erreur claire.
    let first = route.dial().await?;
    let (port, relay) = serve(Arc::new(route), first, None, Arc::default()).await?;
    Ok(("127.0.0.1".into(), port, Some(relay)))
}

/// Premier échange RDP, fait d'avance sur la connexion qui servira ensuite à la session.
pub(crate) struct Opening {
    pub port: u16,
    pub answer: Vec<u8>,
    pub trip: Duration,
    pub _relay: Relay,
}

/// Envoie `request`, lit la réponse, puis rejoue l'échange au client local : un seul aller-retour sert deux fois.
/// `received` compte les octets venus du serveur.
pub(crate) async fn open(
    route: Arc<Route>,
    request: Vec<u8>,
    received: Arc<AtomicU64>,
) -> Result<Opening, Error> {
    let exchange = async {
        let mut remote = route.dial().await?;
        let sent = Instant::now();
        remote.write_all(&request).await?;
        remote.flush().await?;
        let answer = packet(&mut remote).await?;
        Ok::<_, Error>((remote, answer, sent.elapsed()))
    };
    let (remote, answer, trip) = tokio::time::timeout(Duration::from_secs(25), exchange)
        .await
        .map_err(|_| format!("{} ne répond pas comme un bureau à distance.", route.host))??;
    let known = Some((request, answer.clone()));
    let (port, relay) = serve(route, remote, known, received).await?;
    Ok(Opening {
        port,
        answer,
        trip,
        _relay: relay,
    })
}

/// Un paquet TPKT entier (RFC 1006) : version, réserve, longueur sur deux octets.
async fn packet(s: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
    let mut all = vec![0; 4];
    s.read_exact(&mut all).await?;
    let len = usize::from(u16::from_be_bytes([all[2], all[3]]));
    if all[0] != 3 || len < 4 {
        return Err(std::io::Error::other("réponse étrangère au protocole RDP"));
    }
    all.resize(len, 0);
    s.read_exact(&mut all[4..]).await?;
    Ok(all)
}

type Known = Option<(Vec<u8>, Vec<u8>)>;

async fn serve(
    route: Arc<Route>,
    first: Box<dyn Stream>,
    known: Known,
    received: Arc<AtomicU64>,
) -> Result<(u16, Relay), Error> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let opened = Instant::now();
    let mut first = Some((first, known));
    let task = tokio::spawn(async move {
        while let Ok((local, _)) = listener.accept().await {
            let _ = local.set_nodelay(true);
            // Restée muette trop longtemps, le serveur l'a peut-être déjà abandonnée.
            let ready = first
                .take()
                .filter(|_| opened.elapsed() < Duration::from_secs(10));
            tokio::spawn(carry(route.clone(), local, ready, received.clone()));
        }
    });
    Ok((port, Relay(task.abort_handle())))
}

async fn carry(
    route: Arc<Route>,
    mut local: TcpStream,
    ready: Option<(Box<dyn Stream>, Known)>,
    received: Arc<AtomicU64>,
) -> Result<(), Error> {
    let remote = match ready {
        Some((remote, None)) => remote,
        Some((remote, Some((request, answer)))) => {
            let asked = packet(&mut local).await?;
            if asked == request {
                local.write_all(&answer).await?;
                remote
            } else {
                // Le client demande autre chose que prévu : sa propre négociation, sur une connexion neuve.
                drop(remote);
                let mut remote = route.dial().await?;
                remote.write_all(&asked).await?;
                remote
            }
        }
        None => route.dial().await?,
    };
    let mut remote = Counted(remote, received);
    copy_bidirectional_with_sizes(&mut local, &mut remote, 16 << 10, 256 << 10).await?;
    Ok(())
}

struct Counted(Box<dyn Stream>, Arc<AtomicU64>);

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        buf: &mut ReadBuf,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let done = Pin::new(&mut self.0).poll_read(cx, buf);
        self.1
            .fetch_add((buf.filled().len() - before) as u64, Relaxed);
        done
    }
}
impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
