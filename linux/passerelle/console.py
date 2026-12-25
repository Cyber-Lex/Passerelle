"""Rôles lancés dans un pseudo-terminal : client Telnet, port série, petits serveurs HTTP et TFTP.
Telnet : RFC 854, 855, 857, 858, 1073, 1091. HTTP : RFC 9110 et 9112, lecture seule. TFTP : RFC 1350, 2347, 2348, 2349."""
import ctypes, errno, fcntl, functools, html, http.server, mimetypes, os, select, signal, socket, stat, struct, sys, termios, threading, time, tty, unicodedata, urllib.parse, uuid

from .files import natural

IAC, DONT, DO, WONT, WILL, SB, SE = 255, 254, 253, 252, 251, 250, 240
BINARY, ECHO, SGA, TYPE, NAWS = 0, 1, 3, 24, 31


class Telnet:
    def __init__(self, cols=80, rows=24, terminal="xterm-256color"):
        self.size, self.terminal, self.state, self.verb, self.sub = (cols, rows), terminal, "data", 0, bytearray()
        self.local, self.remote = set(), set()  # options actives de chaque côté

    def receive(self, data):
        """Sépare le texte à afficher des réponses à renvoyer."""
        text, reply = bytearray(), bytearray()
        for b in data:
            s = self.state
            if s in ("data", "cr"):
                if b == IAC:
                    self.state = "iac"
                elif s == "cr" and b == 0 and BINARY not in self.remote:  # « CR NUL » : retour chariot seul
                    self.state = "data"
                else:
                    self.state = "cr" if b == 13 else "data"
                    text.append(b)
            elif s == "iac":
                self.state = "data"
                if b == IAC:
                    text.append(b)
                elif b in (WILL, WONT, DO, DONT):
                    self.state, self.verb = "option", b
                elif b == SB:
                    self.state = "sub"
                    self.sub.clear()
            elif s == "option":
                reply += self.negotiate(self.verb, b)
                self.state = "data"
            elif s == "sub":
                if b == IAC:
                    self.state = "subiac"
                elif len(self.sub) < 1024:
                    self.sub.append(b)
            else:
                self.state = "data"
                if b == IAC:
                    self.sub.append(b)
                    self.state = "sub"
                elif b == SE and self.sub == bytes([TYPE, 1]):
                    reply += bytes([IAC, SB, TYPE, 0]) + self.terminal.encode() + bytes([IAC, SE])
        return bytes(text), bytes(reply)

    def negotiate(self, verb, o):
        """Ne répond qu'à un changement d'état, sinon deux machines pourraient se répondre sans fin."""
        if verb == WILL:
            if o not in (BINARY, ECHO, SGA):
                return bytes([IAC, DONT, o])
            if o in self.remote:
                return b""
            self.remote.add(o)
            return bytes([IAC, DO, o])
        if verb == DO:
            if o not in (BINARY, SGA, TYPE, NAWS):
                return bytes([IAC, WONT, o])
            if o in self.local:
                return b""
            self.local.add(o)
            return bytes([IAC, WILL, o]) + (self.resize(*self.size) if o == NAWS else b"")
        side, answer = (self.remote, DONT) if verb == WONT else (self.local, WONT)
        if o not in side:
            return b""
        side.discard(o)
        return bytes([IAC, answer, o])

    def resize(self, cols, rows):
        self.size = (cols, rows)
        if NAWS not in self.local:
            return b""
        return bytes([IAC, SB, NAWS]) + struct.pack(">HH", cols, rows).replace(b"\xff", b"\xff\xff") + bytes([IAC, SE])

    def send(self, data):
        data = data.replace(b"\xff", b"\xff\xff")
        return data if BINARY in self.local else data.replace(b"\r", b"\r\0")


def fail(message):
    sys.stderr.write(message + "\r\n")
    sys.exit(1)


def connect(host, port):
    try:
        s = socket.create_connection((host, int(port)))
    except OSError as e:
        fail(f"Connexion impossible : {e.strerror or e}")
    s.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
    return s.detach()


def open_serial(path, baud, bits, parity, stops, flow):
    speed = getattr(termios, f"B{baud}", None)
    if speed is None:
        fail(f"Vitesse {baud} non prise en charge")
    try:
        fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        tty.setraw(fd)
        t = termios.tcgetattr(fd)
        t[2] &= ~(termios.CSIZE | termios.PARENB | termios.PARODD | termios.CSTOPB | termios.CRTSCTS)
        t[2] |= (termios.CS7 if bits == "7" else termios.CS8) | termios.CLOCAL | termios.CREAD
        t[2] |= {"Paire": termios.PARENB, "Impaire": termios.PARENB | termios.PARODD}.get(parity, 0)
        t[2] |= (termios.CSTOPB if stops == "2" else 0) | (termios.CRTSCTS if flow == "RTS/CTS" else 0)
        t[0] |= termios.IXON | termios.IXOFF if flow == "XON/XOFF" else 0
        t[4] = t[5] = speed
        termios.tcsetattr(fd, termios.TCSANOW, t)
        os.set_blocking(fd, True)
        return fd
    except PermissionError:
        fail(f"{path} : accès refusé. Ajoutez votre compte au groupe du port (« dialout » ou « uucp »), puis rouvrez la session Linux :\r\n  sudo usermod -aG {group(path)} $USER")
    except (OSError, termios.error) as e:
        fail(f"{path} : {e.args[-1] if isinstance(e, termios.error) else e.strerror}")


def group(path):
    import grp
    try:
        return grp.getgrgid(os.stat(path).st_gid).gr_name
    except (OSError, KeyError):
        return "dialout"


def write_all(fd, data):
    while data:
        data = data[os.write(fd, data):]


def pump(fd, codec=None):
    """Relie le terminal de l'onglet à la connexion."""
    if os.isatty(0):
        tty.setraw(0)
    signal.signal(signal.SIGPIPE, signal.SIG_IGN)
    wake_r, wake_w = os.pipe()
    os.set_blocking(wake_w, False)
    signal.set_wakeup_fd(wake_w)
    signal.signal(signal.SIGWINCH, lambda *a: None)

    def resize():
        rows, cols = struct.unpack("HHHH", fcntl.ioctl(0, termios.TIOCGWINSZ, b"\0" * 8))[:2]
        if cols:
            write_all(fd, codec.resize(cols, rows))
    if codec and os.isatty(0):
        resize()
    try:
        while True:
            ready = select.select([0, fd, wake_r], [], [])[0]
            if wake_r in ready:
                os.read(wake_r, 64)
                if codec:
                    resize()
            if fd in ready:
                data = os.read(fd, 32768)
                if not data:
                    print("\r\nConnexion fermée par l'autre côté.\r")
                    return
                if codec:
                    data, reply = codec.receive(data)
                    write_all(fd, reply)
                write_all(1, data)
            if 0 in ready:
                data = os.read(0, 32768)
                if not data:
                    return
                if codec:
                    if ECHO not in codec.remote:
                        write_all(1, data.replace(b"\r", b"\r\n"))
                    data = codec.send(data)
                write_all(fd, data)
    except OSError as e:
        fail(f"\r\nConnexion interrompue : {e.strerror}")


# Petits serveurs. Aucun mot de passe : tout le réseau local y a accès.
# shortcut: IPv4 seulement et pas de reprise (Range) en HTTP, à ajouter si un client en a besoin.

def visible(s):
    """Un nom venu du réseau ne doit pas pouvoir commander le terminal."""
    return "".join("?" if unicodedata.category(c) in ("Cc", "Cf", "Cs") else c for c in s)


def log(who, text):
    print(f"{time.strftime('%H:%M:%S')}  {who}  {visible(text)}", flush=True)


def resolve(root, name):
    """Chemin réel d'un nom demandé, ou None s'il est caché, absent ou hors du dossier partagé, liens compris."""
    parts = [p for p in name.split("/") if p]
    if "\0" in name or any(p.startswith(".") for p in parts):
        return None
    real = os.path.realpath(os.path.join(root, *parts))
    inside = real == root or real.startswith(root.rstrip("/") + "/")
    if not inside or not os.path.exists(real) or any(p.startswith(".") for p in real[len(root):].split("/")):
        return None
    return real


def open_file(path):
    """Fichier ordinaire seulement ; O_NONBLOCK : un tube ne doit pas bloquer."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except OSError:
        return None, 0
    s = os.fstat(fd)
    if not stat.S_ISREG(s.st_mode):
        os.close(fd)
        return None, 0
    return os.fdopen(fd, "rb"), s.st_size


class Web(http.server.BaseHTTPRequestHandler):
    protocol_version, timeout, server_version, sys_version = "HTTP/1.1", 15, "Passerelle", ""

    def __init__(self, root, *a):
        self.root = root
        super().__init__(*a)

    def log_message(self, f, *a):
        pass

    def reply(self, code, body=b"", kind="text/plain; charset=utf-8", length=None, **headers):
        log(self.client_address[0], f"{self.command} {self.path} → {code}")
        self.close_connection = True
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(body) if length is None else length), "X-Content-Type-Options": "nosniff", "Connection": "close", **headers}.items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_GET(self):
        path = urllib.parse.unquote(self.path.split("?")[0], errors="surrogateescape")
        real = resolve(self.root, path) if path.startswith("/") else None
        if not real:
            return self.reply(404, "Introuvable\n".encode())
        if os.path.isdir(real):
            if not path.endswith("/"):  # reconstruit : « //site » ne doit pas renvoyer ailleurs
                return self.reply(301, Location="/" + "/".join(urllib.parse.quote(p, errors="surrogateescape") for p in path.split("/") if p) + "/")
            return self.reply(200, self.page(real, path), "text/html; charset=utf-8")
        f, size = open_file(real)
        if not f:
            return self.reply(403, "Lecture refusée\n".encode())
        with f:
            kind = mimetypes.guess_type(real)[0] or "application/octet-stream"
            self.reply(200, kind=kind + ("; charset=utf-8" if kind.startswith("text/") else ""), length=size)
            while size > 0 and self.command != "HEAD":  # un fichier qui grandit dépasserait la taille annoncée
                d = f.read(min(1 << 18, size))
                if not d:
                    break
                self.wfile.write(d)
                size -= len(d)

    do_HEAD = do_GET

    def do_POST(self):
        self.reply(405, "Lecture seule\n".encode(), Allow="GET, HEAD")

    do_PUT = do_DELETE = do_PATCH = do_POST

    def page(self, folder, path):
        rows = []
        try:
            names = sorted(os.listdir(folder), key=natural)
        except OSError:
            names = []
        for n in names:
            real = resolve(self.root, path + "/" + n)
            if real:
                d = os.path.isdir(real)
                rows.append(f'<li><a href="{urllib.parse.quote(n, errors="surrogateescape")}{"/" * d}">{html.escape(n)}{"/" * d}</a>{"" if d else f" — {os.path.getsize(real)} octets"}</li>')
        up = "" if path == "/" else '<li><a href="../">Dossier parent</a></li>'
        t = html.escape(path)
        return (f'<!DOCTYPE html><html lang="fr"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>{t}</title><style>:root{{color-scheme:light dark}}'
                f'body{{font:16px sans-serif;margin:2em}}li{{margin:.4em 0}}</style><h1>{t}</h1><ul>{up}{"".join(rows)}</ul></html>').encode("utf-8", "replace")


class HTTPServer(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, address):
        if not isinstance(sys.exc_info()[1], (ConnectionError, TimeoutError)):
            log(address[0], f"erreur : {sys.exc_info()[1]}")


MAX_UPLOAD = 1 << 30


def rename_new(a, b):
    """Renomme sans jamais remplacer un fichier apparu entre-temps."""
    os.link(a, b)
    os.unlink(a)


def tftp(root, writable, request, peer):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)  # chaque transfert a son propre port (RFC 1350, §4)
    s.connect(peer)
    fields = request[2:].split(b"\0")
    if len(request) < 5 or request[0] or request[1] not in (1, 2) or len(fields) < 3:
        return
    fields = [os.fsdecode(f) for f in fields]
    reading, name, verb = request[1] == 1, fields[0], "lecture" if request[1] == 1 else "envoi"
    word = functools.partial(struct.pack, ">H")

    def refuse(code, why):
        s.send(word(5) + word(code) + why.encode() + b"\0")
        log(peer[0], f"{verb} de {name} refusé : {why}")

    def exchange(packet, op, n):
        """Envoie jusqu'à recevoir le type et le numéro attendus ; None si l'autre côté a disparu ou renoncé."""
        for _ in range(6):
            limit = time.monotonic() + 1
            try:
                s.send(packet)
                while time.monotonic() < limit:
                    s.settimeout(max(0.01, limit - time.monotonic()))
                    d = s.recv(block + 4)
                    if len(d) >= 4 and d[1] == 5:
                        return None
                    if len(d) >= 4 and d[1] == op and d[2:4] == word(n & 0xFFFF):
                        return d[4:]
            except socket.timeout:
                continue
            except OSError:
                return None
        return None

    if fields[1].lower() != "octet":
        return refuse(4, "mode binaire (octet) seulement")
    block, options, size, f, part, total = 512, b"", 0, None, None, 0
    try:
        if reading:
            real = resolve(root, name)
            f, size = open_file(real) if real else (None, 0)
            if not f:
                return refuse(1, "fichier introuvable")
        else:
            if not writable:
                return refuse(2, "serveur en lecture seule")
            parts = [p for p in name.split("/") if p]
            folder = resolve(root, "/".join(parts[:-1])) if parts and not parts[-1].startswith(".") else None
            if not folder or "\0" in name:
                return refuse(2, "nom refusé")
            target = os.path.join(folder, parts[-1])
            if os.path.lexists(target):
                return refuse(6, "le fichier existe déjà")
            try:
                fd = os.open(os.path.join(folder, ".passerelle-" + uuid.uuid4().hex), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o644)
            except OSError:
                return refuse(2, "écriture refusée")
            part, f = os.readlink(f"/proc/self/fd/{fd}"), os.fdopen(fd, "wb")
        for k, v in zip(fields[2::2], fields[3::2]):
            if not v.isdigit():
                continue
            if k.lower() == "blksize" and int(v) >= 8:
                block = min(int(v), 1468)  # tient dans une trame Ethernet sans découpage
                options += b"blksize\0%d\0" % block
            elif k.lower() == "tsize":
                if not reading and int(v) > MAX_UPLOAD:
                    return refuse(3, "fichier trop gros")
                options += b"tsize\0%d\0" % (size if reading else int(v))
        oack, n = word(6) + options, 1
        if reading:
            ok = not options or exchange(oack, 4, 0) is not None
            while ok:
                d = f.read(block)
                ok = exchange(word(3) + word(n & 0xFFFF) + d, 4, n) is not None
                total, n = total + len(d) * ok, n + 1
                if len(d) < block:
                    break
        else:
            ack, ok = oack if options else word(4) + word(0), True
            while True:
                d = exchange(ack, 3, n)
                if d is None:
                    ok = False
                    break
                total += len(d)
                if total > MAX_UPLOAD:
                    return refuse(3, "fichier trop gros")
                try:
                    f.write(d)
                    if len(d) < block:
                        f.close()
                except OSError:
                    return refuse(3, "disque plein")
                ack = word(4) + word(n & 0xFFFF)
                if len(d) < block:
                    break
                n += 1
            if ok:  # le dernier accusé ne part qu'une fois le fichier en place
                try:
                    rename_new(part, target)
                except OSError:
                    return refuse(6, "le fichier existe déjà")
                part = None
                s.settimeout(1)
                try:
                    s.send(ack)
                    while s.recv(block + 4):  # accusé perdu : l'appareil renvoie son dernier bloc
                        s.send(ack)
                except OSError:
                    pass
        log(peer[0], f"{verb} de {name} : {total} octets" if ok else f"{verb} de {name} interrompu après {total} octets")
    finally:
        if f:
            f.close()
        if part:
            os.unlink(part)
        s.close()


def tftp_loop(sock, root, writable):
    slots = threading.BoundedSemaphore(64)

    def work(d, peer):
        try:
            tftp(root, writable, d, peer)
        finally:
            slots.release()
    while True:
        try:
            d, peer = sock.recvfrom(2048)
        except OSError:
            return
        slots.acquire()
        threading.Thread(target=work, args=(d, peer), daemon=True).start()


def addresses():
    """Adresses à taper depuis une autre machine."""
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("192.0.2.1", 9))  # aucun paquet n'est envoyé
        return [s.getsockname()[0]]
    except OSError:
        return ["127.0.0.1"]


def serve(kind, root, port, writable):
    root, first, last = os.path.realpath(root), int(port), None
    for p in [first, first + 1, first + 2, 0] if kind == "http" else [first, 6969, 0]:
        try:
            if kind == "http":
                server = HTTPServer(("", p), functools.partial(Web, root))
                sock = server.socket
            else:
                sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                sock.bind(("", p))
            break
        except OSError as e:
            last = e
    else:
        fail(f"Port {port} : {last.strerror}")
    bound = sock.getsockname()[1]
    if bound != first:
        print(f"Le port {first} est réservé ou déjà pris : port {bound} utilisé.")
    for a in addresses():
        print(f"{'http://' if kind == 'http' else 'tftp://'}{a}:{bound}/")
    print(f"Dossier partagé : {visible(root)}\nSans mot de passe : tout le réseau y a accès{' et peut y déposer des fichiers' if writable else ', en lecture seule'}. Ctrl+C pour arrêter.\n", flush=True)
    try:
        server.serve_forever() if kind == "http" else tftp_loop(sock, root, writable)
    except KeyboardInterrupt:
        pass


def main(a):
    if len(a) == 3 and a[0] == "telnet":
        print(f"Connexion à {a[1]}:{a[2]}… Telnet n'est pas chiffré.\r", flush=True)
        pump(connect(a[1], a[2]), Telnet())
    elif len(a) == 7 and a[0] == "serial":
        pump(open_serial(*a[1:]))
    elif len(a) == 4 and a[0] in ("http", "tftp"):
        serve(a[0], a[1], a[2], a[3] == "rw")
    else:
        fail("Arguments invalides")
