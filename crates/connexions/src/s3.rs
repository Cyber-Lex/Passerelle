//! Stockage S3 et compatible : la racine liste les compartiments, le premier dossier d'un chemin est un compartiment.
//! Signature écrite d'après la documentation publique « AWS Signature Version 4 ».
use crate::{
    End, Error, Inputs, Screen, Secret, Services, ask_secret,
    fichiers::{File, Files, Type, normalize},
    tls::Trust,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use coeur::Session;
use futures_util::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use reqwest::{Client, Method, Response, header::HeaderMap};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

/// Un fichier plus gros part en morceaux de cette taille au moins ; S3 en accepte 10 000.
const PART: u64 = 8 << 20;

pub struct Options {
    pub session: Session,
    pub secret: Option<Secret>,
    /// Certificats acceptés par l'utilisateur.
    pub certificates: PathBuf,
}

struct S3 {
    /// « https://hôte:port », sans barre finale.
    base: String,
    host: String,
    region: String,
    aws: bool,
    key: String,
    secret: String,
    client: Client,
    /// Envois commencés, par chemin. Perdus avec l'onglet : ils repartent alors du début.
    started: Mutex<HashMap<String, Upload>>,
}

#[derive(Clone)]
struct Upload {
    id: String,
    part: u64,
    tags: Vec<String>,
}

#[derive(Debug)]
struct Refused {
    code: String,
    message: String,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}
impl std::error::Error for Refused {}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b.into());
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}
fn encode_path(path: &str) -> String {
    let parts: Vec<_> = path.split('/').map(encode).collect();
    parts.join("/")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn hmac(key: &[u8], text: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepte toute longueur de clé");
    m.update(text.as_bytes());
    m.finalize().into_bytes().to_vec()
}

struct Signer<'a> {
    key: &'a str,
    secret: &'a str,
    region: &'a str,
}
impl Signer<'_> {
    /// Valeur de l'en-tête Authorization. `headers` : noms en minuscules, triés ; `query` : déjà encodée et triée.
    fn sign(
        &self,
        method: &str,
        path: &str,
        query: &str,
        headers: &[(String, String)],
        payload: &str,
        stamp: &str,
    ) -> String {
        let lines: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let names: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
        let names = names.join(";");
        let request = format!("{method}\n{path}\n{query}\n{lines}\n{names}\n{payload}");
        let day = &stamp[..8];
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let text = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            hex(&Sha256::digest(request))
        );
        let mut key = format!("AWS4{}", self.secret).into_bytes();
        for part in [day, self.region, "s3", "aws4_request"] {
            key = hmac(&key, part);
        }
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={names},Signature={}",
            self.key,
            hex(&hmac(&key, &text))
        )
    }
}

#[derive(Deserialize)]
struct Failure {
    #[serde(rename = "Code", default)]
    code: String,
    #[serde(rename = "Message", default)]
    message: String,
}
#[derive(Deserialize)]
struct AllBuckets {
    #[serde(rename = "Buckets", default)]
    buckets: Buckets,
}
#[derive(Deserialize, Default)]
struct Buckets {
    #[serde(rename = "Bucket", default)]
    list: Vec<Bucket>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Bucket {
    name: String,
    creation_date: Option<String>,
}
#[derive(Deserialize)]
struct Page {
    #[serde(rename = "Contents", default)]
    files: Vec<Object>,
    #[serde(rename = "CommonPrefixes", default)]
    folders: Vec<Prefix>,
    #[serde(rename = "NextContinuationToken")]
    next: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Object {
    key: String,
    size: u64,
    last_modified: Option<String>,
}
#[derive(Deserialize)]
struct Prefix {
    #[serde(rename = "Prefix")]
    prefix: String,
}
#[derive(Deserialize)]
struct Started {
    #[serde(rename = "UploadId")]
    id: String,
}

fn date(text: Option<String>) -> Option<i64> {
    let date = DateTime::parse_from_rfc3339(&text?).ok()?;
    Some(date.timestamp())
}

impl S3 {
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        extra: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Response, Error> {
        let path = encode_path(path);
        let mut query: Vec<_> = query
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect();
        query.sort();
        let query = query.join("&");
        let payload = hex(&Sha256::digest(&body));
        let mut wait = Duration::from_millis(500);
        for attempt in 0.. {
            let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
            let mut headers = vec![
                ("host".to_string(), self.host.clone()),
                ("x-amz-content-sha256".into(), payload.clone()),
                ("x-amz-date".into(), stamp.clone()),
            ];
            headers.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
            headers.sort();
            let signer = Signer {
                key: &self.key,
                secret: &self.secret,
                region: &self.region,
            };
            let signed = signer.sign(method.as_str(), &path, &query, &headers, &payload, &stamp);
            let mut map = HeaderMap::new();
            for (k, v) in &headers {
                map.insert(k.parse::<reqwest::header::HeaderName>()?, v.parse()?);
            }
            map.insert("authorization", signed.parse()?);
            let mut url = format!("{}{path}", self.base);
            if !query.is_empty() {
                url = format!("{url}?{query}");
            }
            let sent = self
                .client
                .request(method.clone(), url)
                .headers(map)
                .body(body.clone())
                .send()
                .await;
            // Surcharge ou panne passagère : S3 demande de réessayer.
            let passing = match &sent {
                Ok(r) => r.status().is_server_error(),
                Err(e) => e.is_request() && !e.is_connect(),
            };
            if passing && attempt < 3 {
                tokio::time::sleep(wait).await;
                wait *= 2;
                continue;
            }
            let r = sent.map_err(|e| {
                // Le détail utile est au fond : « certificat », « connexion refusée »…
                let mut cause: &dyn std::error::Error = &e;
                while let Some(next) = cause.source() {
                    cause = next;
                }
                let mut cause = cause.to_string();
                if cause.contains("InvalidContentType") {
                    cause = "ce serveur ne répond pas en HTTPS. Décochez « Connexion chiffrée (HTTPS) » si c'est voulu.".into();
                }
                Error::from(format!("Connexion à {} : {cause}", self.host))
            })?;
            if r.status().is_success() {
                return Ok(r);
            }
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            let f = quick_xml::de::from_str::<Failure>(&text).unwrap_or(Failure {
                code: String::new(),
                message: String::new(),
            });
            return Err(Refused {
                code: if f.code.is_empty() {
                    status.as_str().into()
                } else {
                    f.code
                },
                message: if f.message.is_empty() {
                    status.canonical_reason().unwrap_or("Refus").into()
                } else {
                    f.message
                },
            }
            .into());
        }
        unreachable!()
    }
    async fn xml<T: for<'a> Deserialize<'a>>(&self, r: Response) -> Result<T, Error> {
        let text = r.text().await?;
        quick_xml::de::from_str(&text).map_err(|e| format!("Réponse S3 inattendue : {e}").into())
    }

    async fn upload_parts(
        &self,
        source: &mut fs::File,
        path: &str,
        from: u64,
        size: u64,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let known = self.started.lock().unwrap().get(path).cloned();
        let mut u = match known {
            Some(u) if from > 0 && from == u.part * u.tags.len() as u64 => u,
            _ => {
                self.give_up(path, true).await;
                let r = self
                    .send(Method::POST, path, &[("uploads", "")], &[], vec![])
                    .await?;
                let u = Upload {
                    id: self.xml::<Started>(r).await?.id,
                    part: PART.max(size.div_ceil(9_000)),
                    tags: Vec::new(),
                };
                self.started.lock().unwrap().insert(path.into(), u.clone());
                u
            }
        };
        let mut at = u.part * u.tags.len() as u64;
        source.seek(SeekFrom::Start(at)).await?;
        // shortcut: les morceaux partent un par un ; en envoyer plusieurs à la fois si une liaison rapide reste sous-employée.
        while at < size {
            let mut block = Vec::new();
            let n = source.take(u.part).read_to_end(&mut block).await? as u64;
            if n == 0 {
                return Err("Le fichier a raccourci pendant l'envoi.".into());
            }
            let number = (u.tags.len() + 1).to_string();
            let query = [("partNumber", number.as_str()), ("uploadId", &u.id)];
            let r = self.send(Method::PUT, path, &query, &[], block).await?;
            let tag = r.headers().get("etag").and_then(|t| t.to_str().ok());
            u.tags.push(tag.ok_or("Réponse S3 sans empreinte")?.into());
            at += n;
            done.fetch_add(n, Relaxed);
            self.started.lock().unwrap().insert(path.into(), u.clone());
        }
        let parts: String = u
            .tags
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let t = quick_xml::escape::escape(t.as_str());
                format!(
                    "<Part><PartNumber>{}</PartNumber><ETag>{t}</ETag></Part>",
                    i + 1
                )
            })
            .collect();
        let body = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
        let r = self
            .send(
                Method::POST,
                path,
                &[("uploadId", &u.id)],
                &[],
                body.into_bytes(),
            )
            .await?;
        // S3 peut annoncer un échec dans une réponse « 200 ».
        let text = r.text().await?;
        if text.contains("<Error>") {
            let f: Failure = quick_xml::de::from_str(&text)?;
            return Err(f.message.into());
        }
        self.started.lock().unwrap().remove(path);
        Ok(())
    }
}

fn is_bucket(path: &str) -> bool {
    !path.trim_matches('/').contains('/')
}

#[async_trait]
impl Files for S3 {
    fn label(&self) -> &'static str {
        "S3"
    }
    fn has_modes(&self) -> bool {
        false
    }
    async fn list(&self, path: &str) -> Result<(String, Vec<File>), Error> {
        let dir = normalize(path);
        let mut out = Vec::new();
        if dir == "/" {
            let r = self.send(Method::GET, "/", &[], &[], vec![]).await?;
            for b in self.xml::<AllBuckets>(r).await?.buckets.list {
                out.extend(File::new(b.name, Type::Folder).map(|f| File {
                    modified: date(b.creation_date),
                    ..f
                }));
            }
            return Ok((dir, out));
        }
        let (bucket, prefix) = dir[1..].split_once('/').unwrap_or((&dir[1..], ""));
        let prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        let mut token = String::new();
        loop {
            let mut query = vec![
                ("list-type", "2"),
                ("delimiter", "/"),
                ("prefix", prefix.as_str()),
            ];
            if !token.is_empty() {
                query.push(("continuation-token", &token));
            }
            let r = self
                .send(Method::GET, &format!("/{bucket}"), &query, &[], vec![])
                .await?;
            let page: Page = self.xml(r).await?;
            for p in page.folders {
                let name = p.prefix.strip_prefix(&prefix).unwrap_or(&p.prefix);
                out.extend(File::new(name.trim_end_matches('/'), Type::Folder));
            }
            for o in page.files {
                // L'objet « dossier/ » vide qui matérialise le dossier lui-même a un nom vide : ignoré.
                let name = o.key.strip_prefix(&prefix).unwrap_or(&o.key);
                out.extend(File::new(name, Type::File).map(|f| File {
                    size: o.size,
                    modified: date(o.last_modified),
                    ..f
                }));
            }
            match page.next {
                Some(next) if !next.is_empty() => token = next,
                _ => return Ok((dir, out)),
            }
        }
    }
    async fn read(
        &self,
        path: &str,
        from: u64,
        out: &mut fs::File,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        let range = [("range", format!("bytes={from}-"))];
        let extra = if from > 0 { &range[..] } else { &[] };
        let r = self.send(Method::GET, path, &[], extra, vec![]).await?;
        if from > 0 && r.status() != 206 {
            return Err("Ce serveur ne sait pas reprendre un téléchargement.".into());
        }
        let mut body = r.bytes_stream();
        while let Some(block) = body.next().await {
            let block = block?;
            out.write_all(&block).await?;
            done.fetch_add(block.len() as u64, Relaxed);
        }
        out.flush().await?;
        Ok(())
    }
    async fn write(
        &self,
        local: &Path,
        path: &str,
        from: u64,
        done: &AtomicU64,
    ) -> Result<(), Error> {
        if is_bucket(path) {
            return Err(
                "Ouvrez d'abord un compartiment : la racine ne contient pas de fichiers.".into(),
            );
        }
        let mut source = fs::File::open(local).await?;
        let size = source.metadata().await?.len();
        if size > PART {
            return self.upload_parts(&mut source, path, from, size, done).await;
        }
        let mut body = Vec::new();
        source.read_to_end(&mut body).await?;
        let n = body.len() as u64;
        self.send(Method::PUT, path, &[], &[], body).await?;
        done.fetch_add(n, Relaxed);
        Ok(())
    }
    /// Un envoi n'apparaît qu'une fois complet : l'ancien objet reste en place jusque-là.
    async fn sent(&self, path: &str) -> Result<u64, Error> {
        let started = self.started.lock().unwrap();
        Ok(started
            .get(path)
            .map_or(0, |u| u.part * u.tags.len() as u64))
    }
    /// Les morceaux déjà arrivés seraient facturés sans être visibles.
    async fn give_up(&self, path: &str, _: bool) -> bool {
        let started = self.started.lock().unwrap().remove(path);
        if let Some(u) = started {
            let query = [("uploadId", u.id.as_str())];
            let r = self.send(Method::DELETE, path, &query, &[], vec![]).await;
            return r.is_ok();
        }
        true
    }
    async fn make_folder(&self, path: &str) -> Result<(), Error> {
        let (path, body) = if !is_bucket(path) {
            (format!("{path}/"), String::new())
        } else if self.aws && self.region != "us-east-1" {
            let place = format!(
                "<CreateBucketConfiguration><LocationConstraint>{}</LocationConstraint></CreateBucketConfiguration>",
                self.region
            );
            (path.into(), place)
        } else {
            (path.into(), String::new())
        };
        self.send(Method::PUT, &path, &[], &[], body.into_bytes())
            .await?;
        Ok(())
    }
    async fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
        // shortcut: S3 n'a pas de renommage, et la copie côté serveur ne traite ici qu'un fichier de 5 Go au plus.
        let file = self.stat(from).await?;
        if is_bucket(from) || file.is_none_or(|f| f.is_folder()) {
            return Err("S3 ne permet pas de renommer un dossier.".into());
        }
        let source = [("x-amz-copy-source", encode_path(from))];
        let r = self.send(Method::PUT, to, &[], &source, vec![]).await?;
        // Comme pour un envoi en morceaux, un « 200 » peut contenir une erreur : ne pas effacer l'original.
        if !r.text().await?.contains("<ETag>") {
            return Err("La copie a échoué ; le fichier garde son nom.".into());
        }
        self.remove_file(from).await
    }
    async fn chmod(&self, _: &str, _: u32) -> Result<(), Error> {
        Err("S3 n'a pas de permissions Unix.".into())
    }
    async fn remove_file(&self, path: &str) -> Result<(), Error> {
        self.send(Method::DELETE, path, &[], &[], vec![]).await?;
        Ok(())
    }
    async fn remove_folder(&self, path: &str) -> Result<(), Error> {
        if is_bucket(path) {
            self.remove_file(path).await
        } else {
            self.remove_file(&format!("{path}/")).await
        }
    }
    /// L'envoi est atomique : pas besoin de nom provisoire.
    async fn save(
        &self,
        local: &Path,
        path: &str,
        original: &Path,
        force: bool,
    ) -> Result<(), Error> {
        let old = (!force).then_some(original);
        if crate::fichiers::check(self, local, path, old).await? {
            return Ok(());
        }
        self.write(local, path, 0, &AtomicU64::new(0)).await
    }
}

async fn open(o: Options, screen: &dyn Screen) -> Result<S3, Error> {
    let s = o.session;
    s.validate()?;
    let region = if s.region.is_empty() {
        "us-east-1".to_string()
    } else {
        s.region
    };
    let aws = s.host.is_empty();
    let name = if aws {
        format!("s3.{region}.amazonaws.com")
    } else {
        s.host
    };
    let name = if name.contains(':') {
        format!("[{name}]")
    } else {
        name
    };
    // Le port habituel ne figure pas dans l'en-tête Host, donc pas non plus dans la signature.
    let usual = if s.tls { 443 } else { 80 };
    let host = match s.port {
        Some(p) if p != usual => format!("{name}:{p}"),
        _ => name.clone(),
    };
    let trust = Trust::new(
        format!("{name}:{}", s.port.unwrap_or(usual)),
        o.certificates,
    )?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        // Suivre une redirection renverrait une signature faite pour un autre hôte.
        .redirect(reqwest::redirect::Policy::none())
        .tls_backend_preconfigured(trust.config(rustls::ALL_VERSIONS)?)
        .build()?;
    let ask = |detail: String| ask_secret(screen, "Clé secrète", detail);
    let first = format!("Clé secrète de {}", s.user);
    let saved = match o.secret {
        Some(read) => tokio::task::spawn_blocking(read).await??,
        None => None,
    };
    let mut s3 = S3 {
        base: format!("{}://{host}", if s.tls { "https" } else { "http" }),
        host,
        region,
        aws,
        key: s.user,
        secret: match saved {
            Some(p) => p,
            None => ask(first.clone()).await?,
        },
        client,
        started: Mutex::default(),
    };
    loop {
        let Err(e) = s3.list("/").await else {
            return Ok(s3);
        };
        match e.downcast_ref::<Refused>().map(|r| r.code.as_str()) {
            // Clé limitée à un compartiment : elle est bonne, il reste à taper son chemin.
            Some("AccessDenied") => return Ok(s3),
            Some("SignatureDoesNotMatch") => {
                s3.secret = ask(format!("Clé refusée. {first}")).await?;
            }
            Some(_) => return Err(e),
            None if trust.ask(screen).await? => {}
            None => return Err(e),
        }
    }
}

/// Toute la vie d'une session S3 : aucune connexion permanente, seule la fermeture de l'onglet y met fin.
pub async fn run(o: Options, screen: Arc<dyn Screen>, mut input: Inputs) {
    let end = match open(o, &*screen).await {
        Ok(s3) => {
            screen.connected(Services {
                files: Some(Arc::new(s3)),
                ..Default::default()
            });
            while input.recv().await.is_some() {}
            End::Exited
        }
        Err(e) => End::Lost(e.to_string()),
    };
    screen.ended(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exemples publiés par AWS (« Signature Calculations for the Authorization Header »).
    #[test]
    fn published_signatures() {
        let signer = Signer {
            key: "AKIAIOSFODNN7EXAMPLE",
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            region: "us-east-1",
        };
        let empty = hex(&Sha256::digest(b""));
        let stamp = "20130524T000000Z";
        let headers = |range: Option<&str>| {
            let mut h = vec![(
                "host".to_string(),
                "examplebucket.s3.amazonaws.com".to_string(),
            )];
            h.extend(range.map(|r| ("range".to_string(), r.to_string())));
            h.push(("x-amz-content-sha256".into(), empty.clone()));
            h.push(("x-amz-date".into(), stamp.into()));
            h
        };
        let get = signer.sign(
            "GET",
            "/test.txt",
            "",
            &headers(Some("bytes=0-9")),
            &empty,
            stamp,
        );
        assert!(get.ends_with("f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"));
        let list = signer.sign(
            "GET",
            "/",
            "max-keys=2&prefix=J",
            &headers(None),
            &empty,
            stamp,
        );
        assert!(list.ends_with("34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"));
    }

    #[test]
    fn names() {
        assert_eq!(
            encode_path("/seau/été 1+2.txt"),
            "/seau/%C3%A9t%C3%A9%201%2B2.txt"
        );
        assert!(is_bucket("/seau") && is_bucket("/seau/") && !is_bucket("/seau/a"));
    }
}
