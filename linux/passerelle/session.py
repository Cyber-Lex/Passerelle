"""Sessions : même format JSON que Passerelle pour Mac, validation et arguments des programmes."""
import datetime, json, os, re, shlex, tempfile, unicodedata, uuid
from dataclasses import dataclass, field, fields, asdict
from urllib.parse import urlsplit

KINDS = {"ssh": "SSH", "telnet": "Telnet", "mosh": "Mosh", "rdp": "RDP", "vnc": "VNC", "ftp": "FTP", "sftp": "SFTP", "s3": "S3", "serial": "Série", "shell": "Shell", "web": "Web"}
PORTS = {"ssh": 22, "rdp": 3389, "vnc": 5900, "telnet": 23, "mosh": 22, "sftp": 22, "ftp": 21}
PROXIES = ["Aucun", "HTTP", "SOCKS4", "SOCKS5"]
PARITIES = ["Aucune", "Paire", "Impaire"]
FLOWS = ["Aucun", "XON/XOFF", "RTS/CTS"]
AUDIO = {"Aucun son": "Aucun son", "Jouer sur ce Mac": "Jouer sur cet ordinateur", "Laisser sur le serveur": "Laisser sur le serveur"}  # valeurs du format, libellés affichés


class Invalid(Exception):
    pass


def has_control(s):
    return any(unicodedata.category(c) in ("Cc", "Cf") for c in s)


def token(v, label):
    """Refuse tout ce que ssh ou FreeRDP pourrait lire comme une option ou plusieurs arguments."""
    if v.startswith("-") or has_control(v) or any(c.isspace() for c in v):
        raise Invalid(f"{label} invalide : « {v} »")


def check_port(p):
    if not isinstance(p, int) or not 1 <= p <= 65535:
        raise Invalid(f"Port invalide : {p}")


def bracket(h):
    return f"[{h}]" if ":" in h else h


def new_id():
    return str(uuid.uuid4()).upper()


def escape(path):
    """Un « % » est un code dans les options de chemin d'OpenSSH."""
    return path.replace("%", "%%")


@dataclass
class Tunnel:
    kind: str = "L"
    listenPort: int = 8080
    host: str = "localhost"
    port: int = 80
    id: str = field(default_factory=new_id)

    @property
    def argument(self):
        return str(self.listenPort) if self.kind == "D" else f"{self.listenPort}:{bracket(self.host)}:{self.port}"

    @property
    def summary(self):
        if self.kind == "D":
            return f"SOCKS : port {self.listenPort} de cet ordinateur"
        where = "de cet ordinateur" if self.kind == "L" else "du serveur"
        return f"{'Local' if self.kind == 'L' else 'Distant'} : port {self.listenPort} {where} → {self.host}:{self.port}"

    def validate(self):
        if self.kind not in "LRD" or len(self.kind) != 1:
            raise Invalid("Type de tunnel inconnu")
        check_port(self.listenPort)
        if self.kind != "D":
            if not self.host:
                raise Invalid("Destination de tunnel manquante")
            token(self.host, "Destination de tunnel")
            check_port(self.port)


@dataclass
class Session:
    id: str = field(default_factory=new_id)
    name: str = ""
    folder: str = ""
    comment: str = ""
    color: str = ""
    icon: str = ""
    kind: str = "ssh"
    host: str = ""
    port: "int | None" = None
    user: str = ""
    savedPassword: bool = False
    log: bool = False
    jumpHosts: str = ""
    proxy: str = "Aucun"
    proxyHost: str = ""
    proxyPort: int = 1080
    tunnels: list = field(default_factory=list)
    keyPath: str = ""
    certificatePath: str = ""
    command: str = ""
    keepOpen: bool = False
    x11: bool = False
    compression: bool = False
    agent: bool = True
    agentForwarding: bool = False
    browser: bool = True
    followFolder: bool = True
    keepAlive: int = 60
    ciphers: str = ""
    kex: str = ""
    hostKeys: str = ""
    device: str = ""
    baud: int = 115200
    dataBits: int = 8
    stopBits: int = 1
    parity: str = "Aucune"
    flow: str = "Aucun"
    tls: bool = True
    region: str = ""
    viewOnly: bool = False
    resolution: str = ""
    zoom: int = 0
    admin: bool = False
    clipboard: bool = True
    driveFolder: str = ""
    audio: str = "Aucun son"
    reconnect: bool = True
    nla: bool = True
    wallpaper: bool = True
    smoothFonts: bool = True
    program: str = ""
    gateway: str = ""
    gatewayUser: str = ""

    @classmethod
    def read(cls, d):
        """Champs absents = valeur par défaut ; un type inattendu rend le fichier illisible plutôt que de le déformer."""
        if not isinstance(d, dict):
            raise ValueError("session attendue")
        s = cls()
        for f in fields(cls):
            if d.get(f.name) is None:
                continue
            v, default = d[f.name], getattr(s, f.name)
            if f.name == "tunnels":
                v = [Tunnel(**{k: t[k] for k in ("kind", "listenPort", "host", "port", "id") if k in t}) for t in v]
            elif f.name == "port":
                if type(v) is not int:
                    raise ValueError("port")
            elif type(v) is not type(default):
                raise ValueError(f"champ « {f.name} »")
            setattr(s, f.name, v)
        for name, known in (("kind", KINDS), ("proxy", PROXIES), ("parity", PARITIES), ("flow", FLOWS), ("audio", AUDIO)):
            if getattr(s, name) not in known:
                raise ValueError(f"{name} : {getattr(s, name)}")
        return s

    def data(self):
        d = asdict(self)
        if d["port"] is None:
            del d["port"]
        return d

    def copy(self, **changes):
        s = Session.read(self.data())
        for k, v in changes.items():
            setattr(s, k, v)
        return s

    @property
    def title(self):
        return self.name or self.host or KINDS[self.kind]

    @property
    def uses_ssh(self):
        return self.kind in ("ssh", "sftp")

    @property
    def uses_gateway(self):
        return self.kind in ("rdp", "vnc", "telnet") and bool(self.jumpHosts)

    def validate(self):
        k = self.kind
        if k == "shell":
            return
        if k == "serial":
            if not re.match(r"/dev/(tty|serial/|pts/|rfcomm)", self.device) or ".." in self.device:
                raise Invalid("Choisissez un port série")
            return token(self.device, "Port série")
        if k == "web":
            self.web_url()
            return
        if k == "s3":
            if not self.user:
                raise Invalid("La clé d'accès est obligatoire")
            for v, l in ((self.host, "Point d'accès"), (self.user, "Clé d'accès"), (self.region, "Région")):
                token(v, l)
            if self.port is not None:
                check_port(self.port)
            return
        if not self.host:
            raise Invalid("L'hôte est obligatoire")
        token(self.host, "Hôte")
        if self.port is not None:
            check_port(self.port)
        if k == "ftp":
            token(self.user, "Utilisateur")
            if ":" in self.user:  # curl sépare l'utilisateur du mot de passe au premier « : »
                raise Invalid("Le nom d'utilisateur ne peut pas contenir « : »")
            return
        token(self.jumpHosts, "Rebond")
        if k == "rdp":  # un nom Windows peut contenir des espaces, jamais de saut de ligne
            if any(has_control(v) for v in (self.user, self.gatewayUser, self.program)):
                raise Invalid("Caractère interdit dans les réglages RDP")
            token(self.gateway, "Passerelle RDP")
            if self.resolution and not re.fullmatch(r"[1-9][0-9]{2,3}x[1-9][0-9]{2,3}", self.resolution):
                raise Invalid("Résolution invalide")
            if "," in self.driveFolder or has_control(self.driveFolder):
                raise Invalid("Le dossier partagé ne peut pas contenir de virgule")
        else:
            token(self.user, "Utilisateur")
        for v, l in ((self.ciphers, "Chiffrements"), (self.kex, "Échange de clés"), (self.hostKeys, "Clés d'hôte")):
            token(v, l)
        if self.proxy != "Aucun":
            # Cette valeur passe par un shell (ProxyCommand) : liste blanche stricte.
            if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", self.proxyHost):
                raise Invalid("Hôte du proxy invalide")
            check_port(self.proxyPort)
            if self.uses_ssh and self.jumpHosts:
                raise Invalid("Choisissez un proxy ou des rebonds, pas les deux")
        for t in self.tunnels:
            t.validate()

    # Arguments des programmes

    def _common(self, control):
        a = ["-o", "ControlMaster=yes", "-o", "ControlPersist=no", "-o", f"ControlPath={escape(control)}", "-o", f"ServerAliveInterval={max(0, self.keepAlive)}"]
        if self.keyPath:
            a += ["-i", os.path.expanduser(self.keyPath)]
        if self.certificatePath:
            a += ["-o", f'CertificateFile="{escape(os.path.expanduser(self.certificatePath))}"']
        if not self.agent:
            a += ["-o", "IdentityAgent=none"]
        for v, o in ((self.ciphers, "Ciphers"), (self.kex, "KexAlgorithms"), (self.hostKeys, "HostKeyAlgorithms")):
            if v:
                a += ["-o", f"{o}={v}"]
        if self.proxy != "Aucun":
            v = {"HTTP": "connect", "SOCKS4": "4", "SOCKS5": "5"}[self.proxy]
            a += ["-o", f"ProxyCommand=nc -X {v} -x {self.proxyHost}:{self.proxyPort} %h %p"]
        return a

    @property
    def target(self):
        return f"{self.user}@{self.host}" if self.user else self.host

    def ssh_args(self, control):
        self.validate()
        a = self._common(control)
        if self.port:
            a += ["-p", str(self.port)]
        if self.jumpHosts:
            a += ["-J", self.jumpHosts]
        a += ["-Y"] * self.x11 + ["-C"] * self.compression + ["-A"] * self.agentForwarding
        if self.kind == "sftp":
            return a + ["-N", "--", self.target]
        for t in self.tunnels:
            a += [f"-{t.kind}", t.argument]
        if self.command:
            a.append("-t")
        a += ["--", self.target]
        if self.command:
            a.append(self.command + '; exec "$SHELL" -l' if self.keepOpen else self.command)
        return a

    def gateway_args(self, control, local):
        """Tunnel vers l'hôte RDP, VNC ou Telnet : le dernier rebond est la machine SSH à joindre."""
        self.validate()
        hops = [h for h in self.jumpHosts.split(",") if h]
        if not hops or hops[-1].startswith("-"):
            raise Invalid("Rebond invalide")
        last = hops.pop()
        a = self._common(control) + ["-N", "-o", "ExitOnForwardFailure=yes", "-L", f"127.0.0.1:{local}:{bracket(self.host)}:{self.port or PORTS[self.kind]}"]
        if hops:
            a += ["-J", ",".join(hops)]
        return a + ["--", last if "://" in last else f"ssh://{last}"]

    def rdp_args(self, width, height, scale=100, local=None, version=3):
        """Options FreeRDP. Le mot de passe n'y figure jamais."""
        self.validate()
        fixed = [int(v) for v in self.resolution.split("x")] if self.resolution else None
        w, h = fixed or (min(max(width, 640), 8192) & ~1, min(max(height, 480), 8192))
        a = [f"/v:127.0.0.1:{local}" if local else f"/v:{bracket(self.host)}:{self.port or 3389}", f"/size:{w}x{h}", "/bpp:32", "/gfx"]
        if local:  # sans ce nom, celui du certificat serait comparé à 127.0.0.1
            a.append(f"/cert:name:{self.host}" if version >= 3 else f"/cert-name:{self.host}")
        if not fixed:
            z = min(max(self.zoom or scale, 100), 500)
            a.append("/dynamic-resolution")
            a += [f"/scale-desktop:{z}"] if version >= 3 and z != 100 else []
        if self.user:
            a.append(f"/u:{self.user}")
        a += ["+clipboard" if self.clipboard else "-clipboard"] + ["/admin"] * self.admin
        if self.driveFolder:
            a.append(f"/drive:Linux,{os.path.expanduser(self.driveFolder)}")
        a.append({"Jouer sur ce Mac": "/sound", "Laisser sur le serveur": "/audio-mode:1"}.get(self.audio, "/audio-mode:2"))
        if self.reconnect:
            a += ["+auto-reconnect", "/auto-reconnect-max-retries:5"]
        if not self.nla:
            a += ["/sec:nla:off,ext:off"] if version >= 3 else ["-sec-nla", "-sec-ext"]
        a += ["+wallpaper" if self.wallpaper else "-wallpaper", "+fonts" if self.smoothFonts else "-fonts"]
        if self.program:
            a.append(f"/shell:{self.program}")
        if self.gateway:
            a += [f"/gateway:g:{self.gateway}" + (f",u:{self.gatewayUser}" if self.gatewayUser else "")] if version >= 3 else [f"/g:{self.gateway}"] + ([f"/gu:{self.gatewayUser}"] if self.gatewayUser else [])
        return a

    def console_args(self, local=None):
        self.validate()
        if self.kind == "serial":
            return ["serial", self.device, str(self.baud), str(self.dataBits), self.parity, str(self.stopBits), self.flow]
        return ["telnet", "127.0.0.1" if local else self.host, str(local or self.port or 23)]

    def mosh_args(self, locale="en_US.UTF-8"):
        self.validate()
        # mosh-server refuse de démarrer sans UTF-8 : notre langue si le serveur la connaît, sinon C.UTF-8.
        script = ('u() { [ "$(locale charmap 2>/dev/null)" = UTF-8 ]; }; u || (export LC_ALL=%s; u) || { locale -a 2>/dev/null | grep -qi \'^c[.]utf-*8$\' '
                  '&& export LC_ALL=C.UTF-8; }; exec mosh-server "$@"') % shlex.quote(locale)
        ssh = ["ssh", "-p", str(self.port or 22)] + (["-i", os.path.expanduser(self.keyPath)] if self.keyPath else [])
        a = ["--ssh=" + " ".join(map(shlex.quote, ssh)), f"--server=sh -c {shlex.quote(script)} mosh", "--", self.target]
        return a + (["sh", "-c", self.command] if self.command else [])

    def web_url(self):
        u = self.host if "://" in self.host else "https://" + self.host
        try:
            p = urlsplit(u)
            ok = p.scheme.lower() in ("http", "https") and p.hostname and (p.port or 1) and not has_control(u) and " " not in u
        except ValueError:
            ok = False
        if not self.host or not ok:
            raise Invalid("Adresse web invalide")
        return u


def is_password_prompt(prompt, user, host):
    """Vrai seulement pour le mot de passe de cette machine, pas celui d'un rebond ou d'une clé."""
    p, t = prompt.strip(), f"{user}@{host}"
    return bool(user and host) and p in (f"{t}'s password:", f"({t}) Password:", f"({t}) Password for {t}:")


# Enregistrement

def write_private(path, data):
    """Écrit à côté puis remplace : le fichier n'est jamais à moitié écrit, et n'est lisible que par son propriétaire."""
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".passerelle-")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except BaseException:
        os.unlink(tmp)
        raise


def expired(names, prefix):
    """À effacer : tout sauf les 30 dernières copies et la première de chacun des 30 derniers jours."""
    names, days = sorted(names), {}
    for n in names:
        days.setdefault(n[:prefix], n)
    keep = set(names[-30:]) | {days[d] for d in sorted(days)[-30:]}
    return [n for n in names if n not in keep]


class Store:
    """Liste JSON. L'ancien fichier est copié avant chaque modification ; une copie impossible arrête l'enregistrement."""

    def __init__(self, path, backups=None):
        self.path, self.backups = path, backups

    def load(self):
        if not os.path.exists(self.path):
            return []
        with open(self.path, encoding="utf-8") as f:
            d = json.load(f)
        if not isinstance(d, list):
            raise ValueError("liste attendue")
        return d

    def save(self, items):
        new = (json.dumps(items, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()
        if self.backups and os.path.exists(self.path):
            with open(self.path, "rb") as f:
                old = f.read()
            if old == new:
                return
            stem = os.path.splitext(os.path.basename(self.path))[0]
            write_private(os.path.join(self.backups, f"{stem} {datetime.datetime.now().strftime('%Y-%m-%d %H.%M.%S.%f')[:-3]}.json"), old)
            for n in expired([n for n in os.listdir(self.backups) if re.fullmatch(re.escape(stem) + r" \d{4}-\d\d-\d\d [\d.]{12}\.json", n)], len(stem) + 11):
                os.unlink(os.path.join(self.backups, n))
        write_private(self.path, new)


def export(sessions):
    return json.dumps({"format": "passerelle-sessions", "version": 1, "sessions": [s.copy(savedPassword=False).data() for s in sessions]}, ensure_ascii=False, indent=2, sort_keys=True).encode()


def read_export(data, known):
    """Export de Passerelle (Mac ou Linux) ou copie automatique. Les sessions invalides sont écartées, sauf un port série d'un autre système, à rechoisir."""
    try:
        d = json.loads(data)
    except ValueError:
        d = None
    if isinstance(d, dict) and d.get("format") == "passerelle-sessions":
        if d.get("version", 0) > 1:
            raise Invalid("Ce fichier vient d'une version plus récente de Passerelle.")
        d = d.get("sessions")
    if not isinstance(d, list):
        raise Invalid("Ce fichier n'est pas un export de sessions Passerelle.")
    out, ids = [], {s.id for s in known}
    for raw in d:
        try:
            s = Session.read(raw)
            if s.kind == "serial" and s.device.startswith("/dev/cu."):
                s.device = ""
            else:
                s.validate()
        except (Invalid, ValueError, TypeError):
            continue
        s.savedPassword = False
        if s.id in ids:
            s.id = new_id()
        ids.add(s.id)
        out.append(s)
    return out


def fuzzy(query, text):
    """Recherche de la palette : les lettres tapées se suivent dans le texte, pas forcément côte à côte. None : aucune correspondance."""
    fold = lambda s: "".join(c for c in unicodedata.normalize("NFD", s) if not unicodedata.combining(c)).casefold()
    q, t, best = "".join(fold(query).split()), fold(text), None
    if not q:
        return 0
    for start in (i for i, c in enumerate(t) if c == q[0]):
        score, i, last = 0, 0, start - 1
        for j in range(start, len(t)):
            if i < len(q) and t[j] == q[i]:
                score += (8 if j == last + 1 else 1) + (6 if j == 0 or not t[j - 1].isalnum() else 0)
                last, i = j, i + 1
        if i == len(q):
            best = max(best if best is not None else -10**9, score * 4 - (last - start) - min(start, 20))
    return best
