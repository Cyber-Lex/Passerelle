"""Fichiers distants : SFTP et sudo sur la connexion SSH ouverte, FTP et S3 par curl, dossiers locaux. Les chemins sont absolus."""
import contextlib, datetime, filecmp, hashlib, hmac, os, posixpath, re, shlex, shutil, subprocess, tempfile, threading, uuid
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from urllib.parse import quote as pct

from .session import bracket, escape

join = posixpath.join


class CommandError(Exception):
    pass


class Cancelled(Exception):
    pass


class Conflict(CommandError):
    def __init__(self):
        super().__init__("Le fichier a été modifié ou supprimé sur le serveur depuis son ouverture.")


class Job:
    """Programme en cours d'un travail, pour l'arrêter ou suivre son avancement depuis un autre fil."""

    def __init__(self):
        self.lock, self.process, self.cancelled = threading.Lock(), None, False

    def cancel(self):
        with self.lock:
            self.cancelled = True
            if self.process and self.process.poll() is None:
                self.process.terminate()


current = threading.local()  # .job : travail du fil


@contextlib.contextmanager
def uncancelled():
    """Mène une étape à son terme même si le travail est annulé : nettoyage, ou écriture déjà commencée."""
    job, current.job = getattr(current, "job", None), None
    try:
        yield
    finally:
        current.job = job


def run(args, input="", fail_if=None):
    """Rend la sortie. `fail_if` : échec aussi quand ce texte apparaît parmi les erreurs, malgré un code nul."""
    job = getattr(current, "job", None)
    env = dict(os.environ, LC_ALL=UTF8)  # sftp échappe les noms accentués si la langue n'est pas en UTF-8
    env.pop("SSH_ASKPASS_REQUIRE", None)
    with job.lock if job else contextlib.nullcontext():
        if job and job.cancelled:
            raise Cancelled()
        try:
            p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, start_new_session=True)
        except FileNotFoundError:
            raise CommandError(f"Programme absent : {args[0]}")
        if job:
            job.process = p
    out, err = p.communicate(input.encode("utf-8", "surrogateescape"))
    if job and job.cancelled:
        raise Cancelled()
    err = err.decode("utf-8", "replace").strip()
    if p.returncode or (fail_if and fail_if in err):
        raise CommandError(err or f"Échec (code {p.returncode})")
    return out.decode("utf-8", "surrogateescape")


def _utf8():
    names = subprocess.run(["locale", "-a"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout.decode().split() if shutil.which("locale") else []
    return next((n for n in names if re.fullmatch(r"(?i)c\.utf-?8", n)), next((n for n in names if re.search(r"(?i)utf-?8$", n)), "C.UTF-8"))


UTF8 = _utf8()


@dataclass
class File:
    name: str
    mode: str = "-"
    owner: str = ""
    group: str = ""
    size: int = 0
    date: str = ""

    @property
    def is_dir(self):
        return self.mode.startswith("d")

    @property
    def is_link(self):
        return self.mode.startswith("l")

    @property
    def octal(self):
        """« rw-r--r-- » en octal ; None si le serveur ne donne pas de droits Unix."""
        m = self.mode[1:10]
        if len(m) != 9:
            return None
        bits = sum(0o400 >> i for i, c in enumerate(m) if c not in "-ST")
        return "%o" % (bits | sum(b for i, b in ((2, 0o4000), (5, 0o2000), (8, 0o1000)) if m[i] in "sStT"))


def safe(f):
    """Le nom vient du serveur et sert aussi de nom local : aucun séparateur de chemin accepté."""
    return f if f and f.name not in ("", ".", "..") and "/" not in f.name and "\0" not in f.name else None


LS = re.compile(r"^([-dlbcps]\S{9,})\s+\S+\s+(\S+)\s+(\S+)\s+(\d+)\s+(\S+)\s+(\S+)\s+(\S+) (.+)$")
DOS = re.compile(r"^(\d\d-\d\d-\d{2,4})\s+(\S+)\s+(<DIR>|\d+)\s+(.+)$")


def parse(line):
    m = LS.match(line)
    if m:
        name = m[8].split(" -> ")[0] if m[1][0] == "l" else m[8]  # « ls » ajoute la cible d'un lien, sftp non
        return safe(File(name, m[1], m[2], m[3], int(m[4]), " ".join(m.group(5, 6, 7))))
    m = DOS.match(line)  # serveurs FTP Windows
    return safe(File(m[4].strip(), "d" if m[3] == "<DIR>" else "-", size=0 if m[3] == "<DIR>" else int(m[3]), date=f"{m[1]} {m[2]}")) if m else None


def natural(s):
    return [(0, int(p), "") if p.isdigit() and p.isascii() else (1, 0, p.casefold()) for p in re.split(r"(\d+)", s) if p]


def ordered(files):
    return sorted((f for f in files if f), key=lambda f: (not f.is_dir, natural(f.name)))


def lines(out):
    return [l.rstrip("\r") for l in out.split("\n") if l]


def normalize(path):
    return "/" + posixpath.normpath("/" + path).lstrip("/")


def plain(s):
    """Refuse ce qui casserait une commande FTP, sftp ou une configuration curl."""
    if any(ord(c) < 32 or ord(c) == 127 for c in s):
        raise CommandError("Nom de fichier non pris en charge")
    return s


def local_size(path):
    try:
        return os.stat(path).st_size
    except OSError:
        return None


class FileSystem:
    name, modes, queued, partial = "", True, True, True  # partial : un envoi interrompu laisse un fichier incomplet
    resume_get = resume_put = None
    overlap = 0  # octets à relire avant la fin d'un téléchargement interrompu
    open = True

    def get_all(self, pairs):
        for a, b in pairs:
            self.get(a, b)

    def put_all(self, pairs):
        for a, b in pairs:
            self.put(a, b)

    def stat(self, path):
        return next((f for f in self.list(posixpath.dirname(path))[1] if f.name == posixpath.basename(path)), None)

    # Enregistrement sans shell : envoi sous un nom provisoire, puis renommage.

    def check(self, local, remote, original, force):
        """Vrai si le serveur a déjà le contenu voulu ; Conflict s'il a une autre version que `original`."""
        fd, now = tempfile.mkstemp(prefix="passerelle-")
        os.close(fd)
        try:
            try:
                self.get(remote, now)
            except CommandError:
                if force:
                    return False
                if self.stat(remote):  # distingue un fichier disparu d'une panne
                    raise
                raise Conflict()
            if filecmp.cmp(now, local, shallow=False):
                return True
            if not force and not filecmp.cmp(now, original, shallow=False):
                raise Conflict()
            return False
        finally:
            os.unlink(now)

    def save(self, local, remote, original, force=False):
        if self.check(local, remote, original, force):
            return
        folder, name = posixpath.split(remote)
        temp = f"{name[:40]}.passerelle-{uuid.uuid4().hex[:8]}"  # sans point en tête : des serveurs FTP cachent ces fichiers
        before = self.stat(remote)

        def drop():
            with uncancelled(), contextlib.suppress(CommandError):
                self.delete([File(temp)], folder)

        if not before or not before.is_link:  # renommer remplacerait un lien par un fichier
            try:
                self.put(local, join(folder, temp))
                if before and before.octal:
                    with contextlib.suppress(CommandError):
                        self.chmod(join(folder, temp), before.octal)
                sent = self.stat(join(folder, temp))
                if not sent or sent.size != local_size(local):
                    raise CommandError("Transfert incomplet : le fichier du serveur n'a pas été modifié.")
                if not before or (sent.owner, sent.group, sent.octal) == (before.owner, before.group, before.octal):
                    with uncancelled(), contextlib.suppress(CommandError):
                        self.rename(join(folder, temp), remote)
                        return
            except BaseException:
                drop()
                raise
            drop()
        # Le renommage changerait le propriétaire ou les droits, ou il est refusé : écriture directe, annulée en cas d'échec.
        with uncancelled():
            try:
                self.put(local, remote)
                if not self.check(local, remote, local, True):
                    raise CommandError("Le contenu relu sur le serveur est différent.")
            except CommandError as e:
                try:
                    self.put(original, remote)
                except CommandError:
                    raise CommandError(f"{e}\nLe fichier du serveur est peut-être incomplet. Copie d'origine : {original}")
                raise CommandError(f"{e}\nL'ancien contenu a été rétabli.")


# SFTP

STATS = r"""LC_ALL=C; export LC_ALL; echo "host $(hostname)"; echo "users $(who | wc -l)"; echo "disk $(df -Pk / | tail -1)"; uptime
if [ -r /proc/stat ]; then head -1 /proc/stat; grep -E '^Mem(Total|Available):' /proc/meminfo; echo "up $(cat /proc/uptime)"
echo "procs $(ls -d /proc/[0-9]* | wc -l)"; echo "fds $(cat /proc/sys/fs/file-nr)"; grep : /proc/net/dev | sed 's/:/ /; s/^ */net /'; else echo "procs $(ps ax | wc -l)"; fi"""


def read_stats(text, previous=None, seconds=0):
    """Relevé de la machine distante. Processeur et réseau se lisent par différence avec le précédent."""
    s = {"_busy": 0.0, "_total": 0.0, "_in": 0.0, "_out": 0.0}
    for line in text.splitlines():
        m = re.search(r"load averages?: *([\d.]+)", line)
        if m:
            s["load"] = m[1]
            continue
        w = line.split()
        if len(w) < 2:
            continue
        n = [float(v) for v in w[1:] if re.fullmatch(r"\d+(\.\d+)?", v)]
        k = w[0]
        if k in ("host", "users", "procs", "fds"):
            s[k] = w[1]
        elif k == "disk" and len(w) > 5:
            s[k] = w[5]
        elif k == "up" and n:
            s[k] = f"{int(n[0] // 86400)} j" if n[0] >= 86400 else f"{int(n[0] // 3600)} h {int(n[0] // 60 % 60)} min"
        elif k == "MemTotal:" and n:
            s["total"] = n[0] * 1024
        elif k == "MemAvailable:" and n and "total" in s:
            s["used"] = s["total"] - n[0] * 1024
        elif k == "cpu" and len(n) > 4:
            s["_total"] = sum(n[:8])
            s["_busy"] = s["_total"] - n[3] - n[4]
        elif k == "net" and w[1] != "lo" and len(w) > 10:
            s["_in"] += float(w[2])
            s["_out"] += float(w[10])
    if "host" not in s:
        return None
    if previous and seconds > 0:
        if s["_total"] > previous["_total"]:
            s["cpu"] = max(0, (s["_busy"] - previous["_busy"]) / (s["_total"] - previous["_total"]))
        if s["_in"]:
            s["down"], s["up_rate"] = max(0, s["_in"] - previous["_in"]) / seconds, max(0, s["_out"] - previous["_out"]) / seconds
    return s


COMMIT = r"""trap '' HUP INT TERM PIPE; umask 077
n=%s; t=%s; b=%s; new='%s'; old='%s'
say() { echo "$1" >&2; exit 1; }
[ "$(cksum < "$n")" = "$new" ] || say "Transfert incomplet : le fichier du serveur n'a pas été modifié."
if [ -e "$t" ]; then
  [ -f "$t" ] || say "Ce n'est pas un fichier ordinaire."
  now=$(cksum < "$t") || exit 1
  [ "$now" = "$new" ] && exit 0
  [ -z "$old" ] || [ "$now" = "$old" ] || say PASSERELLE_CONFLIT
  cat "$t" > "$b" || exit 1
  [ "$(cksum < "$b")" = "$now" ] || say "Sauvegarde impossible : le fichier du serveur n'a pas été modifié."
else [ -z "$old" ] || say PASSERELLE_CONFLIT; umask 022
fi
cat "$n" > "$t" && [ "$(cksum < "$t")" = "$new" ] && exit 0
[ -f "$b" ] || { rm -f "$t"; exit 1; }
[ "$(cksum < "$t")" = "$now" ] && exit 1
cat "$b" > "$t" && [ "$(cksum < "$t")" = "$now" ] && say "Écriture impossible : l'ancien contenu a été rétabli."
say "Écriture interrompue. Copie de secours sur le serveur : $b"
"""


def cksum(path):
    return " ".join(run(["cksum", path]).split(" ")[:2])


class Mux(FileSystem):
    """Connexion SSH déjà authentifiée par le terminal. ProxyCommand=false : aucune nouvelle connexion si le terminal est fermé."""
    name, overlap = "SFTP", 16 << 20  # 64 blocs de 256 Kio peuvent être en route à la fois

    def __init__(self, control):
        self.control = control
        self.options = ["-F", "/dev/null", "-o", f"ControlPath={escape(control)}", "-o", "ControlMaster=no", "-o", "BatchMode=yes", "-o", "ProxyCommand=false"]

    @property
    def open(self):
        return os.path.exists(self.control)

    def ready(self):
        try:
            return self.open and run(["ssh", *self.options, "-O", "check", "mux"]) is not None
        except CommandError:
            return False

    def shell(self, command, input=""):
        return run(["ssh", *self.options, "mux", "sh -c " + shlex.quote(command)], input)

    def stats(self, previous=None, seconds=0):
        return read_stats(self.shell(STATS), previous, seconds)

    def forward(self, tunnel, cancel=False):
        tunnel.validate()
        run(["ssh", *self.options, "-O", "cancel" if cancel else "forward", f"-{tunnel.kind}", tunnel.argument, "mux"])

    @staticmethod
    def q(path):
        return '"' + plain(path).replace("\\", "\\\\").replace('"', '\\"') + '"'

    def sftp(self, *commands):
        return run(["sftp", "-q", *self.options, "-b", "-", "mux"], "\n".join(commands) + "\n", fail_if="remote readdir(")

    def list(self, path=""):
        out = lines(self.sftp(*([f"cd {self.q(path)}"] if path else []), "pwd", "ls -la"))
        mark = "Remote working directory: "
        cwd = next((l[len(mark):] for l in out if l.startswith(mark)), None)
        if cwd is None:
            raise CommandError("Réponse SFTP inattendue")
        return cwd, ordered(map(parse, out))

    def get(self, remote, local):
        self.sftp(f"get {self.q(remote)} {self.q(local)}")

    def put(self, local, remote):
        self.sftp(f"put {self.q(local)} {self.q(remote)}")

    def resume_get(self, remote, local):
        self.sftp(f"get -a {self.q(remote)} {self.q(local)}")

    def resume_put(self, local, remote):
        self.sftp(f"put -a {self.q(local)} {self.q(remote)}")

    def get_all(self, pairs):
        self.sftp(*[f"get {self.q(a)} {self.q(b)}" for a, b in pairs])

    def put_all(self, pairs):
        self.sftp(*[f"put {self.q(a)} {self.q(b)}" for a, b in pairs])

    def mkdir(self, path):
        self.sftp(f"mkdir {self.q(path)}")

    def rename(self, a, b):
        self.sftp(f"rename {self.q(a)} {self.q(b)}")

    def chmod(self, path, mode):
        self.sftp(f"chmod {mode} {self.q(path)}")

    def delete(self, files, folder):
        files, dirs = [f for f in files if not f.is_dir], [f for f in files if f.is_dir]
        if files:
            self.sftp(*[f"rm {self.q(join(folder, f.name))}" for f in files])
        if dirs:  # sftp ne sait pas vider un dossier : le shell distant s'en charge
            self.shell("rm -rf -- " + " ".join(shlex.quote(join(folder, f.name)) for f in dirs))

    def save(self, local, remote, original, force=False):
        try:
            shell = "passerelle" in self.shell("echo passerelle")
        except CommandError:  # certains comptes n'ont que SFTP, sans shell
            if not self.open:
                raise CommandError("La connexion est fermée.")
            shell = False
        if shell:
            self.commit(local, remote, original, force, self.shell)
        else:
            super().save(local, remote, original, force)

    def commit(self, local, remote, original, force, execute):
        """Le fichier arrive entier dans un dossier privé, puis le serveur le vérifie et le recopie dans l'original :
        propriétaire, groupe, droits, ACL et liens sont conservés, et une coupure du réseau ne touche pas l'original."""
        new, old = cksum(local), "" if force else cksum(original)
        with self.staged(execute) as tmp:
            self.put(local, tmp + "/f")
            try:
                with uncancelled():
                    execute(COMMIT % (shlex.quote(tmp + "/f"), shlex.quote(remote), shlex.quote(tmp + "/ancien"), new, old))
            except CommandError as e:
                if "PASSERELLE_CONFLIT" in str(e):
                    raise Conflict()
                raise

    @contextlib.contextmanager
    def staged(self, execute):
        """Dossier privé sur le serveur ; `execute` l'efface, car il peut contenir des fichiers de root."""
        tmp = self.shell("umask 077; mktemp -d").strip()
        if not tmp.startswith("/") or len(tmp) < 6:
            raise CommandError("Dossier temporaire introuvable")
        keep = False
        try:
            yield tmp
        except CommandError as e:
            keep = "Copie de secours" in str(e)  # seule version saine : ne pas l'effacer
            raise
        finally:
            if not keep:
                with uncancelled(), contextlib.suppress(CommandError):
                    execute("rm -rf -- " + shlex.quote(tmp))


class Sudo(FileSystem):
    """Mêmes opérations avec les droits d'administration, par `sudo` sur la connexion ouverte."""
    name, queued = "sudo", False

    def __init__(self, mux, ask):
        """`ask` n'est appelé que si sudo demande un mot de passe ; None pour abandonner."""
        self.mux, self.password = mux, None
        try:
            mux.shell("sudo -k -n true")
        except CommandError:
            self.password = ask()
            if self.password is None:
                raise Cancelled()
            try:
                self.run("true")
            except CommandError as e:
                raise CommandError(f"sudo a refusé : {e}")

    @property
    def open(self):
        return self.mux.open

    def run(self, command):
        # Le mot de passe passe par l'entrée standard, jamais dans les arguments ; « -k » : sudo le consomme à chaque fois.
        sudo = "sudo -k -n" if self.password is None else "sudo -k -S -p ''"
        return self.mux.shell(f"{sudo} sh -c {shlex.quote(command)}", "" if self.password is None else self.password + "\n")

    def list(self, path=""):
        out = lines(self.run(f"unset LC_ALL; LC_TIME=C; export LC_TIME; cd {shlex.quote(path or '/')} && pwd && ls -la"))
        if not out or not out[0].startswith("/"):
            raise CommandError("Réponse inattendue")
        return out[0], ordered(map(parse, out[1:]))

    def get(self, remote, local):
        uid = self.mux.shell("id -u").strip()
        if not uid.isdigit():
            raise CommandError("Réponse inattendue")
        with self.mux.staged(self.run) as tmp:
            r, t = shlex.quote(remote), shlex.quote(tmp + "/f")
            self.run(f"[ -f {r} ] || {{ echo 'Fichier absent ou spécial' >&2; exit 1; }}; cp -- {r} {t} && chown {uid} {t}")
            self.mux.get(tmp + "/f", local)

    def put(self, local, remote):
        with self.mux.staged(self.run) as tmp:
            self.mux.put(local, tmp + "/f")
            self.run(f"cat {shlex.quote(tmp + '/f')} > {shlex.quote(remote)}")  # garde le propriétaire et les droits

    def save(self, local, remote, original, force=False):
        self.mux.commit(local, remote, original, force, self.run)

    def mkdir(self, path):
        self.run("mkdir -- " + shlex.quote(path))

    def rename(self, a, b):
        self.run(f"mv -- {shlex.quote(a)} {shlex.quote(b)}")

    def chmod(self, path, mode):
        self.run(f"chmod {shlex.quote(mode)} {shlex.quote(path)}")

    def delete(self, files, folder):
        self.run("rm -rf -- " + " ".join(shlex.quote(join(folder, f.name)) for f in files))


class Local(FileSystem):
    name, queued = "Cet ordinateur", False

    def list(self, path=""):
        import pwd, stat
        folder, out = normalize(os.path.expanduser(path or "~")), []
        try:
            entries = list(os.scandir(folder))
        except OSError as e:
            raise CommandError(f"{folder} : {e.strerror}")
        for e in entries:
            try:
                s = e.stat(follow_symlinks=False)
            except OSError:
                continue
            try:
                owner = pwd.getpwuid(s.st_uid).pw_name
            except KeyError:
                owner = str(s.st_uid)
            out.append(safe(File(e.name, stat.filemode(s.st_mode), owner, "", s.st_size, datetime.datetime.fromtimestamp(s.st_mtime).strftime("%d/%m/%Y %H:%M"))))
        return folder, ordered(out)

    @staticmethod
    def _try(f, *a):
        try:
            f(*a)
        except OSError as e:
            raise CommandError(f"{e.filename or a[0]} : {e.strerror}")

    def mkdir(self, path):
        self._try(os.mkdir, path)

    def rename(self, a, b):
        if os.path.lexists(b):
            raise CommandError(f"« {b} » existe déjà")
        self._try(os.rename, a, b)

    def chmod(self, path, mode):
        self._try(os.chmod, path, int(mode, 8))

    def delete(self, files, folder):
        """Vers la corbeille : une erreur reste réparable."""
        from gi.repository import Gio, GLib
        for f in files:
            try:
                Gio.File.new_for_path(join(folder, f.name)).trash(None)
            except GLib.Error as e:
                raise CommandError(f"Corbeille indisponible pour « {f.name} » : {e.message}")


# curl

def curl(options):
    """Adresse et identifiants passent par l'entrée standard, donc invisibles dans la liste des processus."""
    config = ["silent", "show-error", "connect-timeout = 20"]
    for k, v in options:
        config.append(k if v is None else f'{k} = "' + plain(v).replace("\\", "\\\\").replace('"', '\\"') + '"')
    return run(["curl", "-q", "-K", "-"], "\n".join(config) + "\n")


class ByFile(FileSystem):
    """Protocoles qui ne savent supprimer que des fichiers ou des dossiers vides."""

    def delete(self, files, folder):
        for f in files:
            path = join(folder, f.name)
            if f.is_dir:
                self.delete(self.list(path)[1], path)
                self.delete_dir(path)
            else:
                self.delete_file(path)

    def get(self, remote, local):
        self.run(("url", self.url(remote)), ("output", local))

    def put(self, local, remote):
        self.run(("url", self.url(remote)), ("upload-file", local))

    def resume_get(self, remote, local):
        self.run(("url", self.url(remote)), ("output", local), ("continue-at", "-"))


class FTP(ByFile):
    name = "FTP"

    def __init__(self, s, password):
        s.validate()
        self.base, self.tls, self.tls12 = f"ftp://{bracket(s.host)}:{s.port or 21}/", s.tls, False
        self.common = [("user", f"{s.user or 'anonymous'}:{password}"), ("ftp-skip-pasv-ip", None)] + ([("ssl-reqd", None)] if s.tls else [])

    def url(self, path, folder=False):
        """« %2F » en tête : chemin absolu, et non relatif au dossier de départ (RFC 1738)."""
        p = "/".join(pct(x, safe="-._~", errors="surrogateescape") for x in path.split("/") if x)
        return self.base + "%2F" + p + ("/" if folder and p else "")

    def run(self, *o):
        limit = [("tls-max", "1.2")]
        if self.tls12:
            return curl(self.common + limit + list(o))
        try:
            return curl(self.common + list(o))
        except CommandError as e:
            # Beaucoup de serveurs exigent que le canal de données reprenne la session TLS (réponse 425) : curl ne le fait qu'en TLS 1.2.
            if not self.tls or "425" not in str(e):
                raise
            r = curl(self.common + limit + list(o))
            self.tls12 = True
            return r

    def quote(self, *commands):
        self.run(("url", self.base), ("head", None), ("output", "/dev/null"), *[("quote", c) for c in commands])

    def list(self, path=""):
        folder = path or self.run(("url", self.base), ("head", None), ("output", "/dev/null"), ("write-out", "%{ftp_entry_path}"))
        folder = normalize(folder)
        return folder, ordered(map(parse, lines(self.run(("url", self.url(folder, True))))))

    def resume_put(self, local, remote):
        self.run(("url", self.url(remote)), ("upload-file", local), ("continue-at", "-"))

    def mkdir(self, path):
        self.quote("MKD " + path)

    def rename(self, a, b):
        self.quote("RNFR " + a, "RNTO " + b)

    def chmod(self, path, mode):
        self.quote(f"SITE CHMOD {mode} {path}")

    def delete_file(self, path):
        self.quote("DELE " + path)

    def delete_dir(self, path):
        self.quote("RMD " + path)


def sigv4(method, url, headers, key, secret, region, now):
    """Signature AWS version 4 (documentation publique « Signing AWS API requests »). Faite ici : curl ne la connaît que depuis la version 7.75."""
    scheme, _, rest = url.partition("://")
    host, _, rest = rest.partition("/")
    path, _, query = rest.partition("?")
    stamp, scope = now.strftime("%Y%m%dT%H%M%SZ"), f"{now:%Y%m%d}/{region}/s3/aws4_request"
    h = {"host": host, "x-amz-content-sha256": "UNSIGNED-PAYLOAD", "x-amz-date": stamp, **headers}
    names = ";".join(sorted(h))
    request = "\n".join([method, "/" + path, "&".join(sorted(query.split("&"))) if query else "", *(f"{k}:{h[k]}" for k in sorted(h)), "", names, h["x-amz-content-sha256"]])
    mac = lambda k, v: hmac.new(k, v.encode(), hashlib.sha256).digest()
    k = ("AWS4" + secret).encode()
    for part in scope.split("/"):
        k = mac(k, part)
    signature = mac(k, f"AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{hashlib.sha256(request.encode()).hexdigest()}").hex()
    del h["host"]  # curl l'envoie lui-même
    return {**h, "Authorization": f"AWS4-HMAC-SHA256 Credential={key}/{scope}, SignedHeaders={names}, Signature={signature}"}


class S3(ByFile):
    """La racine liste les compartiments ; le premier dossier d'un chemin est un compartiment."""
    name, modes, partial = "S3", False, False
    # shortcut: un envoi S3 repart du début, passer à l'envoi en plusieurs parties pour des fichiers de plusieurs Go.

    def __init__(self, s, secret):
        s.validate()
        region = s.region or "us-east-1"
        self.base = f"{'https' if s.tls else 'http'}://{s.host or f's3.{region}.amazonaws.com'}{f':{s.port}' if s.port else ''}/"
        plain(s.user), plain(secret)
        self.keys = s.user, secret, region

    def url(self, path, folder=False):
        p = "/".join(pct(x, safe="-._~", errors="surrogateescape") for x in path.split("/") if x)
        return self.base + p + ("/" if folder and "/" in p else "")  # un compartiment n'a pas de « / » final

    def run(self, *o):
        d = dict(o)
        extra = {k.strip(): v.strip() for k, _, v in [d["header"].partition(":")]} if "header" in d else {}
        method = d.get("request") or ("PUT" if "upload-file" in d else "GET")
        signed = sigv4(method, d["url"], extra, *self.keys, datetime.datetime.now(datetime.timezone.utc))
        return curl([("fail", None)] + [x for x in o if x[0] != "header"] + [("header", f"{k}: {v}") for k, v in signed.items()])

    @staticmethod
    def xml(text):
        if "<!DOCTYPE" in text[:1000]:
            raise CommandError("Réponse S3 inattendue")
        try:
            return ET.fromstring(text)
        except ET.ParseError:
            raise CommandError("Réponse S3 inattendue")

    def list(self, path=""):
        folder = normalize(path)
        bucket, _, rest = folder[1:].partition("/")
        tag = lambda e: e.tag.rpartition("}")[2]
        if not bucket:
            names = [next((c.text for c in b if tag(c) == "Name"), "") for b in self.xml(self.run(("url", self.base))).iter() if tag(b) == "Bucket"]
            return "/", ordered(safe(File(n or "", "d")) for n in names)
        prefix, files, following = rest + "/" if rest else "", [], ""
        while True:
            q = (f"continuation-token={pct(following, safe='-._~')}&" if following else "") + f"delimiter=%2F&list-type=2&prefix={pct(prefix, safe='-._~')}"
            following = ""
            for e in self.xml(self.run(("url", self.url(bucket) + "?" + q))):
                v = {tag(c): c.text or "" for c in e}
                if tag(e) == "CommonPrefixes":
                    files.append(safe(File(v["Prefix"][len(prefix):-1], "d")))
                elif tag(e) == "Contents":  # l'objet « dossier/ » vide a un nom vide : écarté par safe()
                    files.append(safe(File(v["Key"][len(prefix):], size=int(v.get("Size") or 0), date=v.get("LastModified", "")[:16].replace("T", " "))))
                elif tag(e) == "NextContinuationToken":
                    following = e.text or ""
            if not following:
                return folder, ordered(files)

    def save(self, local, remote, original, force=False):
        """Un envoi S3 est atomique : l'ancien objet reste en place jusqu'à la fin."""
        if not self.check(local, remote, original, force):
            self.put(local, remote)

    def mkdir(self, path):
        self.run(("url", self.url(path, True)), ("request", "PUT"), ("data", ""))

    def rename(self, a, b):
        # shortcut: S3 n'a pas de renommage, la copie côté serveur ne traite ici qu'un fichier de 5 Go au plus.
        f = self.stat(a)
        if f and f.is_dir:
            raise CommandError("S3 ne permet pas de renommer un dossier")
        self.run(("url", self.url(b)), ("request", "PUT"), ("header", "x-amz-copy-source: /" + self.url(a)[len(self.base):]))
        self.delete_file(a)

    def chmod(self, path, mode):
        raise CommandError("S3 n'a pas de permissions Unix")

    def delete_file(self, path):
        self.run(("url", self.url(path)), ("request", "DELETE"))

    def delete_dir(self, path):
        self.run(("url", self.url(path, True)), ("request", "DELETE"))
