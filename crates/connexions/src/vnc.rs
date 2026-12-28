//! Client VNC écrit d'après la RFC 6143 (RFB 3.3 à 3.8), sur un fil dédié.
use crate::{
    End, Error, Field, Inputs, Screen, Services, ask,
    bureau::{Act, Button, Desktop, Follow, Picture, Pointer},
    relais, ssh,
};
use aes::Aes128;
use des::{
    Des,
    cipher::{Block, BlockCipherEncrypt, KeyInit},
};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use std::{
    io::{BufReader, Read, Write},
    net::{Shutdown, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub enum Place {
    /// Adresse de la session, par ses rebonds ou son proxy.
    Remote,
    /// Prise locale de l'écran X11 intégré, qui suit la taille de l'onglet.
    Socket(PathBuf),
}

/// Écriture à part : un réseau lent ne doit pas figer l'interface.
type Writer = mpsc::Sender<Vec<u8>>;

struct State {
    buttons: u8,
    at: (u16, u16),
    wheel: i32,
    clipboard: String,
    /// Presse-papiers UTF-8 accepté par le serveur.
    extended: bool,
    /// Identifiant de l'écran, connu après la première réponse.
    screen: Option<[u8; 4]>,
    wanted: Option<(u16, u16)>,
}

pub struct Vnc {
    picture: Mutex<Picture>,
    out: Writer,
    state: Mutex<State>,
    view_only: bool,
    clipboard: bool,
    follow: Follow,
}

const CLIP_TEXT: u32 = 1;
const CLIP_CAPS: u32 = 1 << 24;
const CLIP_REQUEST: u32 = 1 << 25;
const CLIP_PEEK: u32 = 1 << 26;
const CLIP_NOTIFY: u32 = 1 << 27;
const CLIP_PROVIDE: u32 = 1 << 28;
const CLIP_LIMIT: usize = 16 << 20;

/// Code X11 d'un caractère : Latin-1 tel quel, le reste décalé (RFC 6143, 7.5.4).
fn keysym(c: char) -> u32 {
    match u32::from(c) {
        n @ 0..=255 => n,
        n => 0x0100_0000 | n,
    }
}

/// Code X11 d'une touche sans caractère.
fn special(code: u16) -> Option<u32> {
    Some(match code {
        0x01 => 0xff1b,
        0x0e => 0xff08,
        0x0f => 0xff09,
        0x1c => 0xff0d,
        0x1d => 0xffe3,
        0x2a => 0xffe1,
        0x38 => 0xffe9,
        0x39 => 0x20,
        0x3b..=0x44 => 0xffbe + u32::from(code - 0x3b),
        0x57 => 0xffc8,
        0x58 => 0xffc9,
        0xe047 => 0xff50,
        0xe048 => 0xff52,
        0xe049 => 0xff55,
        0xe04b => 0xff51,
        0xe04d => 0xff53,
        0xe04f => 0xff57,
        0xe050 => 0xff54,
        0xe051 => 0xff56,
        0xe052 => 0xff63,
        0xe053 => 0xffff,
        0xe05b => 0xffeb,
        _ => return None,
    })
}

fn clip(flags: u32, data: &[u8]) -> Vec<u8> {
    let length = -(4 + data.len() as i32);
    let mut out = vec![6, 0, 0, 0];
    out.extend(length.to_be_bytes());
    out.extend(flags.to_be_bytes());
    out.extend(data);
    out
}

/// Texte UTF-8 en fins de ligne CRLF, terminé par NUL, précédé de sa taille, puis compressé.
fn pack(text: &str) -> Result<Vec<u8>, Error> {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n") + "\0";
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&(text.len() as u32).to_be_bytes())?;
    z.write_all(text.as_bytes())?;
    Ok(z.finish()?)
}

fn unpack(data: &[u8]) -> Result<String, Error> {
    let raw = inflate(&mut Decompress::new(true), data, CLIP_LIMIT)?;
    let Some((size, rest)) = raw.split_first_chunk::<4>() else {
        return Ok(String::new());
    };
    let size = u32::from_be_bytes(*size) as usize;
    let text = rest.get(..size).ok_or("Presse-papiers VNC tronqué")?;
    let end = text.iter().position(|b| *b == 0).unwrap_or(size);
    Ok(String::from_utf8_lossy(&text[..end]).replace("\r\n", "\n"))
}

/// Le flux compressé continue d'un appel à l'autre ; `limit` protège la mémoire.
fn inflate(z: &mut Decompress, mut data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(limit.min(1 << 18));
    loop {
        if out.capacity() == out.len() {
            out.reserve(1 << 16);
        }
        let (read, written) = (z.total_in(), z.total_out());
        let status = z
            .decompress_vec(data, &mut out, FlushDecompress::Sync)
            .map_err(|_| "Données VNC corrompues")?;
        data = &data[(z.total_in() - read) as usize..];
        if out.len() > limit {
            return Err("Données VNC démesurées".into());
        }
        // Le tampon non rempli : plus rien à produire.
        if status == Status::StreamEnd
            || out.len() < out.capacity() && data.is_empty()
            || z.total_out() == written && z.total_in() == read
        {
            return Ok(out);
        }
    }
}

impl Vnc {
    fn post(&self, bytes: Vec<u8>) {
        let _ = self.out.send(bytes);
    }
    fn key(&self, sym: u32, down: bool) {
        let mut m = vec![4, u8::from(down), 0, 0];
        m.extend(sym.to_be_bytes());
        self.post(m);
    }
    fn pointer(&self, buttons: u8, (x, y): (u16, u16)) {
        let mut m = vec![5, buttons];
        m.extend(x.to_be_bytes());
        m.extend(y.to_be_bytes());
        self.post(m);
    }
    /// Message SetDesktopSize, extension publique du protocole RFB.
    fn set_size(&self, w: u16, h: u16) {
        let mut state = self.state.lock().unwrap();
        let Some(id) = state.screen else {
            state.wanted = Some((w, h));
            return;
        };
        drop(state);
        let (w, h) = (w.to_be_bytes(), h.to_be_bytes());
        let parts: [&[u8]; 9] = [&[251, 0], &w, &h, &[1, 0], &id, &[0; 4], &w, &h, &[0; 4]];
        self.post(parts.concat());
    }
    fn copied(&self, text: String) {
        let mut state = self.state.lock().unwrap();
        if state.clipboard == text {
            return;
        }
        state.clipboard.clone_from(&text);
        if state.extended {
            let what = if text.is_empty() { 0 } else { CLIP_TEXT };
            return self.post(clip(CLIP_NOTIFY | what, &[]));
        }
        let latin: Vec<u8> = text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect();
        let mut m = vec![6, 0, 0, 0];
        m.extend((latin.len() as u32).to_be_bytes());
        m.extend(latin);
        self.post(m);
    }
}

impl Desktop for Vnc {
    fn picture(&self) -> &Mutex<Picture> {
        &self.picture
    }
    fn follows(&self) -> Follow {
        self.follow
    }
    fn wants_copies(&self) -> bool {
        self.clipboard && !self.view_only
    }
    fn act(&self, act: Act) {
        if let Act::Size(w, h, _) = act {
            return self.set_size(w, h);
        }
        if self.view_only {
            return;
        }
        match act {
            Act::Text(text) => {
                for c in text.chars() {
                    self.key(keysym(c), true);
                    self.key(keysym(c), false);
                }
            }
            Act::Key(key, down) => {
                if let Some(sym) = key.letter.map(keysym).or(special(key.code)) {
                    self.key(sym, down);
                }
            }
            Act::Move(x, y) => {
                let mut s = self.state.lock().unwrap();
                s.at = (x, y);
                self.pointer(s.buttons, s.at);
            }
            Act::Button(b, down) => {
                let bit = match b {
                    Button::Left => 1,
                    Button::Middle => 2,
                    Button::Right => 4,
                };
                let mut s = self.state.lock().unwrap();
                s.buttons = if down {
                    s.buttons | bit
                } else {
                    s.buttons & !bit
                };
                self.pointer(s.buttons, s.at);
            }
            Act::Wheel { vertical, units } => {
                // Chaque cran est un appui bref : bouton 4 vers le haut, 5 vers le bas, 6 et 7 de côté.
                if !vertical {
                    return;
                }
                let mut s = self.state.lock().unwrap();
                s.wheel += i32::from(units);
                let steps = s.wheel / 120;
                s.wheel %= 120;
                let bit = if steps > 0 { 8 } else { 16 };
                for _ in 0..steps.abs().min(10) {
                    self.pointer(s.buttons | bit, s.at);
                    self.pointer(s.buttons, s.at);
                }
            }
            Act::Copied(text) if self.clipboard => self.copied(text),
            Act::Copied(_) | Act::Size(..) => {}
        }
    }
}

/// Réponse au défi de l'authentification VNC : DES, chaque octet de la clé étant lu bits inversés.
fn vnc_response(challenge: [u8; 16], password: &str) -> [u8; 16] {
    let mut key = [0u8; 8];
    for (k, c) in key.iter_mut().zip(password.chars()) {
        *k = u8::try_from(u32::from(c)).unwrap_or(b'?').reverse_bits();
    }
    let des = Des::new(&key.into());
    let mut out = challenge;
    for part in out.as_chunks_mut::<8>().0 {
        let mut block = Block::<Des>::from(*part);
        des.encrypt_block(&mut block);
        part.copy_from_slice(&block);
    }
    out
}

/// Partage d'écran d'un Mac (type 30) : échange Diffie-Hellman, puis identifiants chiffrés en AES-128.
/// MD5 et ECB sont imposés par le protocole d'Apple.
fn mac_response(generator: u16, prime: &[u8], peer: &[u8], user: &str, password: &str) -> Vec<u8> {
    let size = prime.len();
    let number = BigUint::from_bytes_be;
    let fit = |n: BigUint| {
        let b = n.to_bytes_be();
        let mut out = vec![0; size.saturating_sub(b.len())];
        out.extend(b);
        out
    };
    let secret: Vec<u8> = (0..size).map(|_| rand::random()).collect();
    let (secret, prime) = (number(&secret), number(prime));
    let mine = fit(BigUint::from(generator).modpow(&secret, &prime));
    let shared = fit(number(peer).modpow(&secret, &prime));
    let aes = Aes128::new(&Md5::digest(shared));
    let mut out = Vec::new();
    for text in [user, password] {
        let mut field: [u8; 64] = rand::random();
        let mut n = text.len().min(63);
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        field[..n].copy_from_slice(&text.as_bytes()[..n]);
        field[n] = 0;
        for part in field.as_chunks::<16>().0 {
            let mut block = Block::<Aes128>::from(*part);
            aes.encrypt_block(&mut block);
            out.extend_from_slice(&block);
        }
    }
    out.extend(mine);
    out
}

/// Demande d'identifiants ; vrai s'il faut aussi un nom d'utilisateur.
type Credentials<'a> = dyn FnMut(bool) -> Result<(String, String), Error> + 'a;

struct Reader<'a> {
    from: Box<dyn Read + Send>,
    vnc: &'a Vnc,
    image: Decompress,
}

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> Result<Vec<u8>, Error> {
        let mut out = vec![0; n];
        self.from.read_exact(&mut out).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                "Le serveur a fermé la connexion.".into()
            } else {
                Error::from(e)
            }
        })?;
        Ok(out)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.bytes(N)?.try_into().unwrap())
    }
    fn u8(&mut self) -> Result<usize, Error> {
        Ok(self.array::<1>()?[0].into())
    }
    fn u16(&mut self) -> Result<usize, Error> {
        Ok(u16::from_be_bytes(self.array()?).into())
    }
    fn i32(&mut self) -> Result<i32, Error> {
        Ok(i32::from_be_bytes(self.array()?))
    }
    /// Longueur annoncée par le serveur, bornée pour qu'il ne puisse pas épuiser la mémoire.
    fn length(&mut self, limit: usize) -> Result<usize, Error> {
        let n = u32::from_be_bytes(self.array()?) as usize;
        if n > limit {
            return Err("Réponse VNC démesurée".into());
        }
        Ok(n)
    }
    fn text(&mut self) -> Result<String, Error> {
        let n = self.length(1 << 20)?;
        Ok(String::from_utf8_lossy(&self.bytes(n)?).into())
    }
    fn pixels(&mut self, n: usize) -> Result<Vec<u32>, Error> {
        let raw = self.bytes(n * 4)?;
        let (all, _) = raw.as_chunks::<4>();
        Ok(all
            .iter()
            .map(|p| u32::from_le_bytes(*p) & 0xff_ffff)
            .collect())
    }

    /// Ouverture : version, authentification, format des pixels. Rend le nom du bureau.
    fn open(&mut self, credentials: &mut Credentials, local: bool) -> Result<String, Error> {
        let banner = String::from_utf8_lossy(&self.bytes(12)?).into_owned();
        let part = |r| banner.get(r).and_then(|p: &str| p.parse::<u32>().ok());
        let (true, Some(major), Some(minor)) =
            (banner.starts_with("RFB "), part(4..7), part(8..11))
        else {
            return Err("Ce serveur ne parle pas VNC.".into());
        };
        // Les Mac annoncent 3.889 ; tout ce qui dépasse 3.8 se traite comme 3.8.
        let version = match (major, minor) {
            (4.., _) | (_, 8..) => 8,
            (_, 7) => 7,
            _ => 3,
        };
        let vnc = self.vnc;
        vnc.post(format!("RFB 003.00{version}\n").into());
        let kind = if version == 3 {
            match self.i32()? {
                0 => return Err(self.text()?.into()),
                k => k,
            }
        } else {
            let n = self.u8()?;
            if n == 0 {
                return Err(self.text()?.into());
            }
            let offered = self.bytes(n)?;
            // Du plus sûr au moins sûr.
            let best = [30, 2, 1].into_iter().find(|k| offered.contains(k));
            let best = best.ok_or_else(|| {
                let all: Vec<_> = offered.iter().map(ToString::to_string).collect();
                format!(
                    "Aucune authentification commune (types proposés : {}).",
                    all.join(", ")
                )
            })?;
            vnc.post(vec![best]);
            best.into()
        };
        match kind {
            1 => {}
            2 => {
                let challenge = self.array()?;
                let (_, password) = credentials(false)?;
                vnc.post(vnc_response(challenge, &password).into());
            }
            30 => {
                let (generator, n) = (self.u16()? as u16, self.u16()?);
                if !(64..=512).contains(&n) {
                    return Err("Paramètres d'authentification inattendus".into());
                }
                let (prime, peer) = (self.bytes(n)?, self.bytes(n)?);
                if prime.iter().all(|b| *b == 0) {
                    return Err("Paramètres d'authentification inattendus".into());
                }
                let (user, password) = credentials(true)?;
                vnc.post(mac_response(generator, &prime, &peer, &user, &password));
            }
            k => return Err(format!("Authentification VNC non prise en charge ({k}).").into()),
        }
        if (kind != 1 || version == 8) && self.i32()? != 0 {
            let why = if version == 8 {
                self.text()?
            } else {
                String::new()
            };
            return Err(Refused(why).into());
        }
        vnc.post(vec![1]); // session partagée
        let (w, h) = (self.u16()?, self.u16()?);
        self.bytes(16)?;
        self.resize(w, h)?;
        let name = self.text()?;
        // 32 bits, petit-boutiste, rouge décalé de 16 : un `u32` 0x00RRGGBB.
        vnc.post(vec![
            0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
        ]);
        // ZRLE, Hextile, CopyRect, Raw, pointeur, taille, dernier rectangle, presse-papiers étendu, écrans
        let mut encodings = vec![16, 5, 1, 0, -239, -223, -224, 0xc0a1_e5ce_u32 as i32];
        if local {
            encodings.push(-308);
        }
        let mut m = vec![2, 0];
        m.extend((encodings.len() as u16).to_be_bytes());
        m.extend(encodings.iter().flat_map(|e| e.to_be_bytes()));
        vnc.post(m);
        self.request(false);
        Ok(name)
    }

    fn request(&self, incremental: bool) {
        let [w, h] = self.vnc.picture.lock().unwrap().size;
        let mut m = vec![3, u8::from(incremental), 0, 0, 0, 0];
        m.extend((w as u16).to_be_bytes());
        m.extend((h as u16).to_be_bytes());
        self.vnc.post(m);
    }
    fn resize(&self, w: usize, h: usize) -> Result<(), Error> {
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err(format!("Taille d'écran invalide : {w} × {h}").into());
        }
        self.vnc.picture.lock().unwrap().resize(w, h);
        Ok(())
    }
    fn blit(&self, x: usize, y: usize, w: usize, pixels: &[u32]) -> Result<(), Error> {
        if self.vnc.picture.lock().unwrap().blit(x, y, w, pixels) {
            Ok(())
        } else {
            Err("Rectangle hors de l'écran".into())
        }
    }

    /// Vrai si l'image ou le pointeur a changé.
    fn message(&mut self) -> Result<bool, Error> {
        match self.u8()? {
            0 => {
                self.u8()?;
                let count = self.u16()?;
                let mut resized = false;
                for _ in 0..count {
                    let (x, y, w, h) = (self.u16()?, self.u16()?, self.u16()?, self.u16()?);
                    match self.i32()? {
                        -224 => break,
                        -223 => {
                            self.resize(w, h)?;
                            resized = true;
                        }
                        -308 => {
                            // Taille et liste des écrans ; y ≠ 0 : notre demande a été refusée.
                            let n = self.u8()?;
                            self.bytes(3)?;
                            let screens = self.bytes(n * 16)?;
                            if y == 0 && self.vnc.picture.lock().unwrap().size != [w, h] {
                                self.resize(w, h)?;
                                resized = true;
                            }
                            let mut state = self.vnc.state.lock().unwrap();
                            state.screen = screens.first_chunk().copied().or(state.screen);
                            let wanted = state.wanted.take();
                            drop(state);
                            if let Some((w, h)) = wanted {
                                self.vnc.set_size(w, h);
                            }
                        }
                        -239 => self.cursor(w, h, x, y)?,
                        encoding => self.rectangle(encoding, x, y, w, h)?,
                    }
                }
                self.request(!resized);
                Ok(true)
            }
            1 => {
                self.bytes(3)?;
                let n = self.u16()?;
                self.bytes(n * 6)?;
                Ok(false)
            }
            2 => Ok(false), // cloche
            3 => {
                self.bytes(3)?;
                let n = self.i32()?;
                let size = n.unsigned_abs() as usize;
                if size > 64 << 20 {
                    return Err("Réponse VNC démesurée".into());
                }
                let data = self.bytes(size)?;
                // Longueur négative : message étendu.
                if n < 0 {
                    self.clipboard(&data)?;
                } else {
                    self.received(data.iter().map(|b| char::from(*b)).collect());
                }
                Ok(true)
            }
            t => Err(format!("Message VNC inconnu ({t})").into()),
        }
    }

    fn received(&self, text: String) {
        if self.vnc.clipboard {
            // Retenu : ce texte, relu dans le presse-papiers, ne doit pas repartir vers le serveur.
            self.vnc.state.lock().unwrap().clipboard.clone_from(&text);
            self.vnc.picture.lock().unwrap().copied = Some(text);
        }
    }

    /// Presse-papiers étendu (extension publique, « Extended Clipboard Pseudo-Encoding »).
    fn clipboard(&self, m: &[u8]) -> Result<(), Error> {
        let Some((flags, data)) = m.split_first_chunk::<4>() else {
            return Ok(());
        };
        let (vnc, flags) = (self.vnc, u32::from_be_bytes(*flags));
        if !vnc.clipboard {
            return Ok(());
        }
        let has = |f| flags & f != 0;
        let empty = || vnc.state.lock().unwrap().clipboard.is_empty();
        if has(CLIP_CAPS) {
            if has(CLIP_TEXT) {
                // Taille 0 : le serveur annonce un changement, et n'envoie le texte que sur demande.
                let all =
                    CLIP_CAPS | CLIP_TEXT | CLIP_REQUEST | CLIP_PEEK | CLIP_NOTIFY | CLIP_PROVIDE;
                vnc.post(clip(all, &[0; 4]));
                vnc.state.lock().unwrap().extended = true;
                if !empty() {
                    vnc.post(clip(CLIP_NOTIFY | CLIP_TEXT, &[]));
                }
            }
        } else if has(CLIP_NOTIFY) {
            if has(CLIP_TEXT) {
                vnc.post(clip(CLIP_REQUEST | CLIP_TEXT, &[]));
            }
        } else if has(CLIP_PEEK) {
            let what = if empty() { 0 } else { CLIP_TEXT };
            vnc.post(clip(CLIP_NOTIFY | what, &[]));
        } else if has(CLIP_REQUEST) && has(CLIP_TEXT) {
            let text = vnc.state.lock().unwrap().clipboard.clone();
            vnc.post(clip(CLIP_PROVIDE | CLIP_TEXT, &pack(&text)?));
        } else if has(CLIP_PROVIDE) && has(CLIP_TEXT) {
            self.received(unpack(data)?);
        }
        Ok(())
    }

    fn cursor(&mut self, w: usize, h: usize, x: usize, y: usize) -> Result<(), Error> {
        if w > 512 || h > 512 {
            return Err("Pointeur démesuré".into());
        }
        let pixels = self.pixels(w * h)?;
        let stride = w.div_ceil(8);
        let mask = self.bytes(stride * h)?;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for (i, p) in pixels.iter().enumerate() {
            let (cx, cy) = (i % w, i / w);
            if mask[cy * stride + cx / 8] >> (7 - cx % 8) & 1 == 1 {
                let [_, r, g, b] = p.to_be_bytes();
                rgba.extend([r, g, b, 255]);
            } else {
                rgba.extend([0; 4]);
            }
        }
        let pointer = if pixels.is_empty() {
            Pointer::Hidden
        } else {
            Pointer::Image {
                size: [w, h],
                hot: [x, y],
                rgba,
            }
        };
        self.vnc.picture.lock().unwrap().pointer = pointer;
        Ok(())
    }

    fn rectangle(
        &mut self,
        encoding: i32,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
    ) -> Result<(), Error> {
        let [width, height] = self.vnc.picture.lock().unwrap().size;
        if x + w > width || y + h > height {
            return Err("Rectangle hors de l'écran".into());
        }
        match encoding {
            0 => {
                for row in 0..h {
                    let line = self.pixels(w)?;
                    self.blit(x, y + row, w, &line)?;
                }
            }
            1 => {
                let (sx, sy) = (self.u16()?, self.u16()?);
                if sx + w > width || sy + h > height {
                    return Err("Rectangle hors de l'écran".into());
                }
                let mut p = self.vnc.picture.lock().unwrap();
                for r in 0..h {
                    // De bas en haut si la zone descend, pour ne pas écraser la source.
                    let r = if sy < y { h - 1 - r } else { r };
                    let from = (sy + r) * width + sx;
                    p.pixels.copy_within(from..from + w, (y + r) * width + x);
                }
                p.touch([x, y, x + w, y + h]);
            }
            5 => self.hextile(x, y, w, h)?,
            16 => self.zrle(x, y, w, h)?,
            e => return Err(format!("Encodage VNC inattendu ({e})").into()),
        }
        Ok(())
    }

    fn hextile(&mut self, x: usize, y: usize, w: usize, h: usize) -> Result<(), Error> {
        let (mut back, mut front) = (0, 0);
        for ty in (0..h).step_by(16) {
            for tx in (0..w).step_by(16) {
                let (tw, th) = (16.min(w - tx), 16.min(h - ty));
                let flags = self.u8()?;
                if flags & 1 != 0 {
                    let tile = self.pixels(tw * th)?;
                    self.blit(x + tx, y + ty, tw, &tile)?;
                    continue;
                }
                if flags & 2 != 0 {
                    back = self.pixels(1)?[0];
                }
                if flags & 4 != 0 {
                    front = self.pixels(1)?[0];
                }
                let mut tile = vec![back; tw * th];
                if flags & 8 != 0 {
                    for _ in 0..self.u8()? {
                        let color = if flags & 16 != 0 {
                            self.pixels(1)?[0]
                        } else {
                            front
                        };
                        let (xy, wh) = (self.u8()?, self.u8()?);
                        let (sx, sy) = (xy >> 4, xy & 15);
                        let (sw, sh) = ((wh >> 4) + 1, (wh & 15) + 1);
                        if sx + sw > tw || sy + sh > th {
                            return Err("Tuile VNC invalide".into());
                        }
                        for row in sy..sy + sh {
                            tile[row * tw + sx..][..sw].fill(color);
                        }
                    }
                }
                self.blit(x + tx, y + ty, tw, &tile)?;
            }
        }
        Ok(())
    }

    fn zrle(&mut self, x: usize, y: usize, w: usize, h: usize) -> Result<(), Error> {
        let n = self.length(64 << 20)?;
        let packed = self.bytes(n)?;
        let limit = w * h * 5 + (w * h / 4096 + w + h) * 512 + 4096;
        let raw = inflate(&mut self.image, &packed, limit)?;
        let mut data = Tiles(&raw);
        for ty in (0..h).step_by(64) {
            for tx in (0..w).step_by(64) {
                let (tw, th) = (64.min(w - tx), 64.min(h - ty));
                let tile = data.tile(tw, th)?;
                self.blit(x + tx, y + ty, tw, &tile)?;
            }
        }
        Ok(())
    }
}

/// Tuiles ZRLE décompressées.
struct Tiles<'a>(&'a [u8]);

impl Tiles<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let (out, rest) = self.0.split_at_checked(n).ok_or("Image VNC tronquée")?;
        self.0 = rest;
        Ok(out)
    }
    fn byte(&mut self) -> Result<usize, Error> {
        Ok(self.take(1)?[0].into())
    }
    /// Couleur compacte : l'octet de poids fort, inutilisé, n'est pas transmis.
    fn color(&mut self) -> Result<u32, Error> {
        let c = self.take(3)?;
        Ok(u32::from_le_bytes([c[0], c[1], c[2], 0]))
    }
    fn run(&mut self) -> Result<usize, Error> {
        let mut n = 1;
        loop {
            let b = self.byte()?;
            n += b;
            if b != 255 {
                return Ok(n);
            }
        }
    }
    fn tile(&mut self, w: usize, h: usize) -> Result<Vec<u32>, Error> {
        let (kind, total) = (self.byte()?, w * h);
        let palette = match kind {
            2..=16 => kind,
            130..=255 => kind - 128,
            _ => 0,
        };
        let palette = (0..palette)
            .map(|_| self.color())
            .collect::<Result<Vec<_>, _>>()?;
        let pick = |i: usize| palette.get(i).copied().ok_or("Palette VNC invalide");
        let mut out = Vec::with_capacity(total);
        match kind {
            0 => {
                for _ in 0..total {
                    out.push(self.color()?);
                }
            }
            1 => out = vec![self.color()?; total],
            2..=16 => {
                let bits = match kind {
                    2 => 1,
                    3..=4 => 2,
                    _ => 4,
                };
                for _ in 0..h {
                    let row = self.take((w * bits).div_ceil(8))?;
                    for c in 0..w {
                        let v = row[c * bits / 8] >> (8 - bits - c * bits % 8);
                        out.push(pick(usize::from(v) & ((1 << bits) - 1))?);
                    }
                }
            }
            128 | 130..=255 => {
                while out.len() < total {
                    let (color, n) = if kind == 128 {
                        (self.color()?, self.run()?)
                    } else {
                        let v = self.byte()?;
                        let n = if v > 127 { self.run()? } else { 1 };
                        (pick(v & 127)?, n)
                    };
                    if out.len() + n > total {
                        return Err("Tuile VNC invalide".into());
                    }
                    out.resize(out.len() + n, color);
                }
            }
            k => return Err(format!("Tuile VNC inconnue ({k})").into()),
        }
        Ok(out)
    }
}

/// Mot de passe refusé, avec l'explication du serveur.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Mot de passe refusé. {}", self.0)
    }
}
impl std::error::Error for Refused {}

type Halves = (Box<dyn Read + Send>, Box<dyn Write + Send>, Close);
/// Coupe la connexion en disparaissant : sinon le fil de lecture attendrait le serveur, même après l'onglet.
struct Close(Box<dyn Fn() + Send + Sync>);
impl Drop for Close {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn tcp(host: &str, port: u16) -> Result<Halves, Error> {
    let s = TcpStream::connect((host, port))
        .map_err(|e| format!("Connexion à {host}:{port} impossible : {e}"))?;
    s.set_nodelay(true)?;
    let (r, w) = (s.try_clone()?, s.try_clone()?);
    let close = move || drop(s.shutdown(Shutdown::Both));
    Ok((Box::new(r), Box::new(w), Close(Box::new(close))))
}

#[cfg(unix)]
fn unix(path: &std::path::Path) -> Result<Halves, Error> {
    let s = std::os::unix::net::UnixStream::connect(path)?;
    let (r, w) = (s.try_clone()?, s.try_clone()?);
    let close = move || drop(s.shutdown(Shutdown::Both));
    Ok((Box::new(r), Box::new(w), Close(Box::new(close))))
}
#[cfg(not(unix))]
fn unix(_: &std::path::Path) -> Result<Halves, Error> {
    Err("Écran X11 intégré absent sur ce système.".into())
}

pub async fn run(mut o: ssh::Options, place: Place, screen: Arc<dyn Screen>, mut input: Inputs) {
    let saved = o.password.take();
    let end = async {
        let (host, port, _relay) = match &place {
            Place::Remote => relais::reach(&mut o, &screen).await?,
            Place::Socket(_) => (String::new(), 0, None),
        };
        let mut saved = match saved {
            Some(read) => tokio::task::spawn_blocking(read).await??,
            None => None,
        };
        let mut why = String::new();
        loop {
            let session = o.session.clone();
            let halves = match &place {
                Place::Remote => {
                    let host = host.clone();
                    tokio::task::spawn_blocking(move || tcp(&host, port)).await??
                }
                Place::Socket(path) => unix(path)?,
            };
            let (from, mut to, close) = halves;
            let (out, posts) = mpsc::channel::<Vec<u8>>();
            std::thread::spawn(move || {
                while let Ok(m) = posts.recv() {
                    if to.write_all(&m).and_then(|()| to.flush()).is_err() {
                        break;
                    }
                }
            });
            let local = matches!(place, Place::Socket(_));
            let vnc = Arc::new(Vnc {
                picture: Mutex::default(),
                out,
                state: Mutex::new(State {
                    buttons: 0,
                    at: (0, 0),
                    wheel: 0,
                    clipboard: String::new(),
                    extended: false,
                    screen: None,
                    wanted: None,
                }),
                view_only: session.view_only,
                clipboard: session.clipboard,
                follow: if local { Follow::Points } else { Follow::No },
            });
            let password = saved.take();
            let closing = Arc::new(AtomicBool::new(false));
            let (runtime, screen, stopped) = (
                tokio::runtime::Handle::current(),
                screen.clone(),
                closing.clone(),
            );
            let previous = std::mem::take(&mut why);
            let mut task = tokio::task::spawn_blocking(move || {
                let mut credentials = |needs_user: bool| {
                    if let Some(p) = password.clone()
                        && (!needs_user || !session.user.is_empty())
                    {
                        return Ok((session.user.clone(), p));
                    }
                    let mut fields = Vec::new();
                    if needs_user && session.user.is_empty() {
                        fields.push(Field {
                            label: "Utilisateur".into(),
                            secret: false,
                        });
                    }
                    fields.push(Field {
                        label: "Mot de passe".into(),
                        secret: true,
                    });
                    let detail = format!("{previous}Connexion VNC à {}", session.host);
                    let q = ask(&*screen, "Mot de passe", detail, "Se connecter", fields);
                    let mut answers = runtime.block_on(q).ok_or("Connexion annulée.")?;
                    let password = answers.pop().unwrap_or_default();
                    let user = answers.pop().unwrap_or_else(|| session.user.clone());
                    Ok((user, password))
                };
                let mut reader = Reader {
                    from: Box::new(BufReader::with_capacity(1 << 16, from)),
                    vnc: &vnc,
                    image: Decompress::new(true),
                };
                let result = reader.open(&mut credentials, local).and_then(|_| {
                    screen.connected(Services {
                        desktop: Some(vnc.clone()),
                        ..Default::default()
                    });
                    loop {
                        if reader.message()? {
                            screen.refresh();
                        }
                    }
                });
                if stopped.load(Ordering::Relaxed) {
                    return Ok(End::Exited);
                }
                result
            });
            let ended = loop {
                tokio::select! {
                    r = &mut task => break r?,
                    message = input.recv() => if message.is_none() {
                        closing.store(true, Ordering::Relaxed);
                        break Ok(End::Exited);
                    },
                }
            };
            drop(close);
            match ended {
                Err(e) if e.is::<Refused>() => why = format!("{e}\n"),
                other => return other,
            }
        }
    }
    .await;
    screen.ended(end.unwrap_or_else(|e: Error| End::Lost(e.to_string())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_answer_matches_a_known_des_vector() {
        // DES : clé 01 23 45 67 89 AB CD EF, bloc « Now is t » → 3FA40E8A984D4815.
        let key: String = [0x01u8, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]
            .iter()
            .map(|b| char::from(b.reverse_bits()))
            .collect();
        let out = vnc_response(*b"Now is tNow is t", &key);
        let want = [0x3f, 0xa4, 0x0e, 0x8a, 0x98, 0x4d, 0x48, 0x15];
        assert_eq!(out[..8], want);
        assert_eq!(out[8..], want);
    }

    #[test]
    fn clipboard_survives_a_round_trip() {
        let text = "é à €\nligne 2";
        assert_eq!(unpack(&pack(text).unwrap()).unwrap(), text);
        assert!(unpack(b"rien").is_err());
    }

    #[test]
    fn tiles() {
        let red = [0, 0, 255];
        // Plein, palette de deux couleurs, puis répétition.
        let mut raw = vec![1];
        raw.extend(red);
        raw.extend([2, 0, 0, 255, 1, 0, 0, 0b0100_0000]);
        raw.push(128);
        raw.extend(red);
        raw.push(1);
        let mut t = Tiles(&raw);
        assert_eq!(t.tile(2, 1).unwrap(), [0xff_0000; 2]);
        assert_eq!(t.tile(2, 1).unwrap(), [0xff_0000, 1]);
        assert_eq!(t.tile(2, 1).unwrap(), [0xff_0000; 2]);
        assert!(t.tile(1, 1).is_err());
        // Une répétition plus longue que la tuile est refusée.
        assert!(Tiles(&[128, 0, 0, 0, 9]).tile(2, 2).is_err());
    }

    #[test]
    fn inflate_refuses_a_bomb() {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::best());
        z.write_all(&vec![0; 1 << 20]).unwrap();
        let data = z.finish().unwrap();
        assert!(inflate(&mut Decompress::new(true), &data, 1 << 16).is_err());
        let all = inflate(&mut Decompress::new(true), &data, 1 << 20).unwrap();
        assert_eq!(all.len(), 1 << 20);
    }

    #[test]
    fn keys() {
        assert_eq!(special(crate::bureau::SHIFT.code), Some(0xffe1));
        assert_eq!(special(0x44), Some(0xffc7)); // F10
        assert_eq!(keysym('é'), 0xe9);
        assert_eq!(keysym('€'), 0x0100_20ac);
    }
}
