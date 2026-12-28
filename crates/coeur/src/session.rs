//! Modèle de session, au format JSON de Passerelle 0.10.
use regex::Regex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{fmt, sync::LazyLock};

/// Réglage refusé ; le message est destiné à l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Invalid {}

fn refuse<T>(message: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid(message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Ssh,
    Telnet,
    Mosh,
    Rdp,
    Vnc,
    Ftp,
    Sftp,
    S3,
    Serial,
    Shell,
    Web,
}

impl Kind {
    pub const ALL: [Kind; 11] = [
        Kind::Ssh,
        Kind::Telnet,
        Kind::Mosh,
        Kind::Rdp,
        Kind::Vnc,
        Kind::Ftp,
        Kind::Sftp,
        Kind::S3,
        Kind::Serial,
        Kind::Shell,
        Kind::Web,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ssh => "SSH",
            Kind::Telnet => "Telnet",
            Kind::Mosh => "Mosh",
            Kind::Rdp => "RDP",
            Kind::Vnc => "VNC",
            Kind::Ftp => "FTP",
            Kind::Sftp => "SFTP",
            Kind::S3 => "S3",
            Kind::Serial => "Série",
            Kind::Shell => "Shell",
            Kind::Web => "Web",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Kind::Ssh | Kind::Mosh | Kind::Sftp => Some(22),
            Kind::Telnet => Some(23),
            Kind::Ftp => Some(21),
            Kind::Rdp => Some(3389),
            Kind::Vnc => Some(5900),
            Kind::S3 | Kind::Serial | Kind::Shell | Kind::Web => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Proxy {
    #[default]
    #[serde(rename = "Aucun")]
    None,
    #[serde(rename = "HTTP")]
    Http,
    #[serde(rename = "SOCKS4")]
    Socks4,
    #[serde(rename = "SOCKS5")]
    Socks5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Parity {
    #[default]
    #[serde(rename = "Aucune")]
    None,
    #[serde(rename = "Paire")]
    Even,
    #[serde(rename = "Impaire")]
    Odd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Flow {
    #[default]
    #[serde(rename = "Aucun")]
    None,
    #[serde(rename = "XON/XOFF")]
    Software,
    #[serde(rename = "RTS/CTS")]
    Hardware,
}

/// Compromis entre netteté et vitesse d'un bureau RDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    #[serde(rename = "Automatique")]
    Auto,
    #[serde(rename = "Fluidité maximale")]
    Fluid,
    #[serde(rename = "Équilibré")]
    Balanced,
    #[serde(rename = "Haute qualité")]
    Quality,
    Retina,
    #[serde(rename = "Connexion lente")]
    Slow,
    #[serde(rename = "Personnalisé")]
    Custom,
}

/// Finesse des couleurs demandée au serveur, choisie à la main par le profil « Personnalisé ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Colors {
    #[default]
    #[serde(rename = "Fidèles")]
    Full,
    #[serde(rename = "Allégées")]
    Light,
    #[serde(rename = "Minimales")]
    Least,
}

/// Les valeurs sont celles du format 0.10 ; « ce Mac » y désigne cet ordinateur, quel qu'il soit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Audio {
    #[default]
    #[serde(rename = "Aucun son")]
    None,
    #[serde(rename = "Jouer sur ce Mac")]
    Local,
    #[serde(rename = "Laisser sur le serveur")]
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TunnelKind {
    #[default]
    #[serde(rename = "L")]
    Local,
    #[serde(rename = "R")]
    Remote,
    #[serde(rename = "D")]
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tunnel {
    pub id: String,
    pub kind: TunnelKind,
    pub listen_port: i64,
    pub host: String,
    pub port: i64,
}

impl Default for Tunnel {
    fn default() -> Self {
        Self {
            id: new_id(),
            kind: TunnelKind::Local,
            listen_port: 8080,
            host: "localhost".into(),
            port: 80,
        }
    }
}

impl Tunnel {
    pub fn validate(&self) -> Result<(), Invalid> {
        check_port(self.listen_port)?;
        if self.kind == TunnelKind::Dynamic {
            return Ok(());
        }
        if self.host.is_empty() {
            return refuse("Destination de tunnel manquante");
        }
        token(&self.host, "Destination de tunnel")?;
        check_port(self.port)
    }
}

/// Champs absents = valeur par défaut. Les nombres restent larges : un port hors limites se corrige
/// dans l'éditeur, il ne doit pas rendre tout le fichier illisible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub comment: String,
    /// Adresse MAC, pour réveiller la machine.
    pub mac: String,
    pub color: String,
    /// Vide : icône du type de session.
    pub icon: String,
    pub kind: Kind,
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<i64>,
    pub user: String,
    /// Le mot de passe lui-même est dans le trousseau du système.
    pub saved_password: bool,
    pub log: bool,
    // Réseau
    pub jump_hosts: String,
    pub proxy: Proxy,
    pub proxy_host: String,
    pub proxy_port: i64,
    pub tunnels: Vec<Tunnel>,
    // SSH
    pub key_path: String,
    pub certificate_path: String,
    pub command: String,
    pub keep_open: bool,
    pub x11: bool,
    pub compression: bool,
    pub agent: bool,
    pub agent_forwarding: bool,
    pub browser: bool,
    pub follow_folder: bool,
    pub keep_alive: i64,
    pub ciphers: String,
    pub kex: String,
    pub host_keys: String,
    // Série
    pub device: String,
    pub baud: i64,
    pub data_bits: i64,
    pub stop_bits: i64,
    pub parity: Parity,
    pub flow: Flow,
    // FTP et S3
    pub tls: bool,
    pub region: String,
    // VNC
    pub view_only: bool,
    // RDP
    /// Vide : suivre la taille de l'onglet.
    pub resolution: String,
    /// 0 : comme l'écran.
    pub zoom: i64,
    pub admin: bool,
    pub clipboard: bool,
    pub drive_folder: String,
    pub audio: Audio,
    pub reconnect: bool,
    pub nla: bool,
    pub wallpaper: bool,
    pub smooth_fonts: bool,
    pub profile: Profile,
    // Les quatre suivants ne servent qu'au profil « Personnalisé ».
    pub colors: Colors,
    pub retina: bool,
    pub h264: bool,
    pub effects: bool,
    pub program: String,
    pub gateway: String,
    pub gateway_user: String,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            folder: String::new(),
            comment: String::new(),
            mac: String::new(),
            color: String::new(),
            icon: String::new(),
            kind: Kind::Ssh,
            host: String::new(),
            port: None,
            user: String::new(),
            saved_password: false,
            log: false,
            jump_hosts: String::new(),
            proxy: Proxy::None,
            proxy_host: String::new(),
            proxy_port: 1080,
            tunnels: Vec::new(),
            key_path: String::new(),
            certificate_path: String::new(),
            command: String::new(),
            keep_open: false,
            x11: false,
            compression: false,
            agent: true,
            agent_forwarding: false,
            browser: true,
            follow_folder: true,
            keep_alive: 60,
            ciphers: String::new(),
            kex: String::new(),
            host_keys: String::new(),
            device: String::new(),
            baud: 115_200,
            data_bits: 8,
            stop_bits: 1,
            parity: Parity::None,
            flow: Flow::None,
            tls: true,
            region: String::new(),
            view_only: false,
            resolution: String::new(),
            zoom: 0,
            admin: false,
            clipboard: true,
            drive_folder: String::new(),
            audio: Audio::None,
            reconnect: true,
            nla: true,
            wallpaper: true,
            smooth_fonts: true,
            profile: Profile::Auto,
            colors: Colors::Full,
            retina: true,
            h264: true,
            effects: true,
            program: String::new(),
            gateway: String::new(),
            gateway_user: String::new(),
        }
    }
}

/// Majuscules, comme la 0.10 pour Mac.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string().to_uppercase()
}

/// Un champ `null` vaut un champ absent, comme dans la 0.10.
pub(crate) fn from_json<T: DeserializeOwned>(mut v: Value) -> serde_json::Result<T> {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|_, v| !v.is_null());
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    serde_json::from_value(v)
}

fn has_control(s: &str) -> bool {
    // Cf : caractères invisibles, qui peuvent inverser ou masquer une partie du texte affiché.
    static CONTROL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").unwrap());
    CONTROL.is_match(s)
}

/// Refuse tout ce qu'un programme pourrait lire comme une option ou plusieurs arguments.
fn token(v: &str, label: &str) -> Result<(), Invalid> {
    if v.starts_with('-') || has_control(v) || v.contains(char::is_whitespace) {
        return refuse(format!("{label} invalide : « {v} »"));
    }
    Ok(())
}

fn check_port(p: i64) -> Result<(), Invalid> {
    if !(1..=65535).contains(&p) {
        return refuse(format!("Port invalide : {p}"));
    }
    Ok(())
}

fn is_serial_port(device: &str) -> bool {
    static COM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^COM[1-9][0-9]{0,2}$").unwrap());
    if cfg!(target_os = "windows") {
        return COM.is_match(device);
    }
    let prefixes: &[&str] = if cfg!(target_os = "macos") {
        &["/dev/cu."]
    } else {
        &["/dev/tty", "/dev/serial/", "/dev/pts/", "/dev/rfcomm"]
    };
    prefixes.iter().any(|p| device.starts_with(p)) && !device.contains("..")
}

impl Session {
    pub fn title(&self) -> &str {
        [&self.name, &self.host]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or(self.kind.label(), |s| s)
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        static PROXY_HOST: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());
        static RESOLUTION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[1-9][0-9]{2,3}x[1-9][0-9]{2,3}$").unwrap());

        match self.kind {
            Kind::Shell => return Ok(()),
            Kind::Web => return self.web_url().map(drop),
            Kind::Serial => {
                if !is_serial_port(&self.device) {
                    return refuse("Choisissez un port série");
                }
                return token(&self.device, "Port série");
            }
            Kind::S3 if self.user.is_empty() => {
                return refuse("La clé d'accès est obligatoire");
            }
            Kind::S3 => {
                token(&self.host, "Point d'accès")?;
                token(&self.user, "Clé d'accès")?;
                token(&self.region, "Région")?;
                return self.port.map_or(Ok(()), check_port);
            }
            _ => {}
        }
        if self.host.is_empty() {
            return refuse("L'hôte est obligatoire");
        }
        token(&self.host, "Hôte")?;
        self.port.map_or(Ok(()), check_port)?;
        if self.kind == Kind::Rdp {
            // Un nom Windows peut contenir des espaces, jamais de saut de ligne.
            if [&self.user, &self.gateway_user, &self.program]
                .into_iter()
                .any(|v| has_control(v))
            {
                return refuse("Caractère interdit dans les réglages RDP");
            }
            token(&self.gateway, "Passerelle RDP")?;
            if !self.resolution.is_empty() && !RESOLUTION.is_match(&self.resolution) {
                return refuse("Résolution invalide");
            }
            if self.drive_folder.contains(',') || has_control(&self.drive_folder) {
                return refuse("Le dossier partagé ne peut pas contenir de virgule");
            }
        } else {
            token(&self.user, "Utilisateur")?;
        }
        if self.kind == Kind::Ftp {
            if self.user.contains(':') {
                return refuse("Le nom d'utilisateur ne peut pas contenir « : »");
            }
            return Ok(());
        }
        token(&self.jump_hosts, "Rebond")?;
        token(&self.ciphers, "Chiffrements")?;
        token(&self.kex, "Échange de clés")?;
        token(&self.host_keys, "Clés d'hôte")?;
        if self.proxy != Proxy::None {
            if !PROXY_HOST.is_match(&self.proxy_host) {
                return refuse("Hôte du proxy invalide");
            }
            check_port(self.proxy_port)?;
            if matches!(self.kind, Kind::Ssh | Kind::Sftp) && !self.jump_hosts.is_empty() {
                return refuse("Choisissez un proxy ou des rebonds, pas les deux");
            }
        }
        self.tunnels.iter().try_for_each(Tunnel::validate)
    }

    /// Adresse d'une session Web ; seuls http et https sont admis.
    pub fn web_url(&self) -> Result<String, Invalid> {
        let u = if self.host.contains("://") {
            self.host.clone()
        } else {
            format!("https://{}", self.host)
        };
        let ok = !self.host.is_empty()
            && !has_control(&u)
            && !u.contains(' ')
            && url::Url::parse(&u).is_ok_and(|p| {
                matches!(p.scheme(), "http" | "https") && p.has_host() && p.port() != Some(0)
            });
        if ok {
            Ok(u)
        } else {
            refuse("Adresse web invalide")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(change: impl FnOnce(&mut Session)) -> Session {
        let mut s = Session {
            host: "h".into(),
            ..Default::default()
        };
        change(&mut s);
        s
    }

    #[test]
    fn refuses_injection() {
        let bad: [fn(&mut Session); 17] = [
            |s| s.host = "-oProxyCommand=x".into(),
            |s| s.host = "a b".into(),
            |s| s.host = "a\nb".into(),
            |s| s.host = "a\u{202e}b".into(),
            |s| s.host.clear(),
            |s| s.user = "-l".into(),
            |s| s.jump_hosts = "-x".into(),
            |s| s.port = Some(0),
            |s| s.port = Some(70_000),
            |s| s.ciphers = "a b".into(),
            |s| (s.proxy, s.proxy_host) = (Proxy::Http, "a;b".into()),
            |s| (s.proxy, s.proxy_host, s.jump_hosts) = (Proxy::Http, "p".into(), "j".into()),
            |s| {
                s.tunnels = vec![Tunnel {
                    host: "-x".into(),
                    ..Default::default()
                }]
            },
            |s| (s.kind, s.user) = (Kind::Ftp, "a:b".into()),
            |s| (s.kind, s.resolution) = (Kind::Rdp, "10x10".into()),
            |s| (s.kind, s.drive_folder) = (Kind::Rdp, "/a,b".into()),
            |s| s.kind = Kind::S3,
        ];
        for (i, change) in bad.into_iter().enumerate() {
            assert!(with(change).validate().is_err(), "cas {i}");
        }
        assert_eq!(with(|_| ()).validate(), Ok(()));
        assert_eq!(
            with(|s| (s.kind, s.user) = (Kind::Rdp, "Jean Dupont".into())).validate(),
            Ok(())
        );
    }

    #[test]
    fn serial_port_of_this_system() {
        let here = if cfg!(target_os = "windows") {
            "COM3"
        } else if cfg!(target_os = "macos") {
            "/dev/cu.usbserial-1"
        } else {
            "/dev/ttyUSB0"
        };
        let port = |d: &str| with(|s| (s.kind, s.device) = (Kind::Serial, d.into())).validate();
        assert_eq!(port(here), Ok(()));
        for bad in ["", "COM0", "/etc/passwd", "/dev/cu.../x", "/dev/tty/../x"] {
            assert!(port(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn web_addresses() {
        let web = |h: &str| with(|s| (s.kind, s.host) = (Kind::Web, h.into())).web_url();
        assert_eq!(web("exemple.fr/a"), Ok("https://exemple.fr/a".into()));
        assert_eq!(web("http://[::1]:8080"), Ok("http://[::1]:8080".into()));
        for bad in [
            "",
            "file:///etc/passwd",
            "javascript://x",
            "a b",
            "h:0",
            "h:99999",
            "https://",
        ] {
            assert!(web(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn titles() {
        assert_eq!(with(|_| ()).title(), "h");
        assert_eq!(with(|s| s.name = "n".into()).title(), "n");
        assert_eq!(
            with(|s| (s.kind, s.host) = (Kind::Serial, "".into())).title(),
            "Série"
        );
    }
}
