//! Tunnels d'une connexion SSH, ajoutés et retirés sans se reconnecter.
use crate::{Error, ssh::Connection};
use coeur::session::{Tunnel, TunnelKind};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    task::AbortHandle,
};

/// Destination des tunnels distants, par port d'écoute du serveur.
pub(crate) type Remote = Arc<Mutex<HashMap<u32, (String, u16)>>>;

/// Boucle locale vue du serveur : « localhost » couvre IPv4 et IPv6.
const LOOPBACK: &str = "localhost";

pub struct Tunnels {
    ssh: Arc<Connection>,
    running: Mutex<Vec<(Tunnel, Option<AbortHandle>)>>,
}

impl Tunnels {
    pub fn new(ssh: Arc<Connection>) -> Self {
        Self {
            ssh,
            running: Mutex::default(),
        }
    }
    pub fn list(&self) -> Vec<Tunnel> {
        let running = self.running.lock().unwrap();
        running.iter().map(|(t, _)| t.clone()).collect()
    }

    pub async fn start(&self, t: Tunnel) -> Result<(), Error> {
        t.validate()?;
        let port = u16::try_from(t.listen_port)?;
        let target = (t.host.clone(), u16::try_from(t.port).unwrap_or_default());
        let task = match t.kind {
            TunnelKind::Remote => {
                {
                    let mut map = self.ssh.remote.lock().unwrap();
                    if map.contains_key(&port.into()) {
                        return Err(format!("Le port {port} du serveur a déjà un tunnel.").into());
                    }
                    map.insert(port.into(), target);
                }
                let asked = self.ssh.handle.tcpip_forward(LOOPBACK, port.into()).await;
                if asked.is_err() {
                    self.ssh.remote.lock().unwrap().remove(&port.into());
                    return Err(format!(
                        "Le serveur refuse d'écouter sur le port {port} : occupé ou interdit."
                    )
                    .into());
                }
                None
            }
            kind => {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                    .await
                    .map_err(|e| match e.kind() {
                        std::io::ErrorKind::AddrInUse => {
                            format!("Le port {port} de cet ordinateur est déjà occupé.")
                        }
                        _ => format!("Port {port} de cet ordinateur : {e}"),
                    })?;
                let ssh = self.ssh.clone();
                let task = tokio::spawn(async move {
                    // Un échec d'acceptation est passager : client déjà parti, trop de fichiers ouverts.
                    loop {
                        let Ok((stream, _)) = listener.accept().await else {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            continue;
                        };
                        let (ssh, target) = (ssh.clone(), target.clone());
                        tokio::spawn(async move {
                            let _ = if kind == TunnelKind::Dynamic {
                                socks(&ssh, stream).await
                            } else {
                                relay(&ssh, stream, &target.0, target.1).await
                            };
                        });
                    }
                });
                Some(task.abort_handle())
            }
        };
        self.running.lock().unwrap().push((t, task));
        Ok(())
    }

    /// N'accepte plus rien ; les échanges déjà ouverts se terminent seuls.
    pub async fn stop(&self, id: &str) -> Result<(), Error> {
        let found = {
            let mut running = self.running.lock().unwrap();
            let at = running.iter().position(|(t, _)| t.id == id);
            at.map(|i| running.remove(i))
        };
        match found {
            Some((_, Some(task))) => task.abort(),
            Some((t, None)) => {
                let port = u32::try_from(t.listen_port)?;
                self.ssh.remote.lock().unwrap().remove(&port);
                self.ssh.handle.cancel_tcpip_forward(LOOPBACK, port).await?;
            }
            None => {}
        }
        Ok(())
    }
}

impl Drop for Tunnels {
    fn drop(&mut self) {
        for (_, task) in self.running.get_mut().unwrap() {
            if let Some(task) = task {
                task.abort();
            }
        }
    }
}

async fn relay(
    ssh: &Connection,
    mut stream: TcpStream,
    host: &str,
    port: u16,
) -> Result<(), Error> {
    stream.set_nodelay(true)?;
    let channel = ssh
        .handle
        .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
        .await?;
    copy_bidirectional(&mut stream, &mut channel.into_stream()).await?;
    Ok(())
}

async fn socks(ssh: &Connection, mut stream: TcpStream) -> Result<(), Error> {
    stream.set_nodelay(true)?;
    let ask = socks_request(&mut stream);
    let (version, host, port) =
        tokio::time::timeout(std::time::Duration::from_secs(20), ask).await??;
    let opened = ssh
        .handle
        .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
        .await;
    let ok = opened.is_ok();
    let reply = match version {
        4 => vec![0, if ok { 90 } else { 91 }, 0, 0, 0, 0, 0, 0],
        _ => vec![5, if ok { 0 } else { 5 }, 0, 1, 0, 0, 0, 0, 0, 0],
    };
    stream.write_all(&reply).await?;
    copy_bidirectional(&mut stream, &mut opened?.into_stream()).await?;
    Ok(())
}

/// Demande d'un client SOCKS 4, 4a ou 5 : version, hôte, port.
async fn socks_request(
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<(u8, String, u16), Error> {
    let version = s.read_u8().await?;
    match version {
        4 => {
            let command = s.read_u8().await?;
            let port = s.read_u16().await?;
            let mut ip = [0; 4];
            s.read_exact(&mut ip).await?;
            text_until_zero(s).await?;
            // 0.0.0.x : le nom suit (SOCKS 4a).
            let host = if ip[..3] == [0; 3] && ip[3] != 0 {
                text_until_zero(s).await?
            } else {
                Ipv4Addr::from(ip).to_string()
            };
            if command != 1 {
                s.write_all(&[0, 91, 0, 0, 0, 0, 0, 0]).await?;
                return Err("commande SOCKS non prise en charge".into());
            }
            Ok((4, host, port))
        }
        5 => {
            let mut methods = vec![0; s.read_u8().await?.into()];
            s.read_exact(&mut methods).await?;
            if !methods.contains(&0) {
                s.write_all(&[5, 0xFF]).await?;
                return Err("SOCKS avec authentification non pris en charge".into());
            }
            s.write_all(&[5, 0]).await?;
            let mut head = [0; 4];
            s.read_exact(&mut head).await?;
            let host = match head[3] {
                1 => Ipv4Addr::from(s.read_u32().await?).to_string(),
                4 => Ipv6Addr::from(s.read_u128().await?).to_string(),
                3 => {
                    let mut name = vec![0; s.read_u8().await?.into()];
                    s.read_exact(&mut name).await?;
                    String::from_utf8(name)?
                }
                _ => return Err("adresse SOCKS inconnue".into()),
            };
            let port = s.read_u16().await?;
            if head[1] != 1 {
                s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                return Err("commande SOCKS non prise en charge".into());
            }
            Ok((5, host, port))
        }
        _ => Err("ce n'est pas un client SOCKS".into()),
    }
}
async fn text_until_zero(s: &mut (impl AsyncRead + Unpin)) -> Result<String, Error> {
    let mut out = Vec::new();
    while out.len() < 256 {
        match s.read_u8().await? {
            0 => return Ok(String::from_utf8(out)?),
            b => out.push(b),
        }
    }
    Err("demande SOCKS trop longue".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn parse(request: &[u8]) -> Result<(u8, String, u16), Error> {
        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(request).await?;
        client.shutdown().await?;
        socks_request(&mut server).await
    }

    #[tokio::test]
    async fn socks_clients() {
        let r = parse(b"\x05\x01\x00\x05\x01\x00\x03\x04srv1\x01\xbb").await;
        assert_eq!(r.unwrap(), (5, "srv1".into(), 443));
        let r = parse(b"\x05\x01\x00\x05\x01\x00\x01\x0a\x00\x00\x01\x00\x50").await;
        assert_eq!(r.unwrap(), (5, "10.0.0.1".into(), 80));
        let r = parse(b"\x04\x01\x00\x50\x0a\x00\x00\x01moi\x00").await;
        assert_eq!(r.unwrap(), (4, "10.0.0.1".into(), 80));
        let r = parse(b"\x04\x01\x00\x50\x00\x00\x00\x01\x00srv\x00").await;
        assert_eq!(r.unwrap(), (4, "srv".into(), 80));
        // Authentification exigée, commande BIND, requête HTTP, demande coupée.
        for bad in [
            &b"\x05\x01\x02"[..],
            b"\x05\x01\x00\x05\x02\x00\x01\x0a\x00\x00\x01\x00\x50",
            b"GET / HTTP/1.1",
            b"\x05\x02\x00",
        ] {
            assert!(parse(bad).await.is_err(), "{bad:?}");
        }
    }
}
