"""Outils réseau : programmes du système lus ligne à ligne, et test de ports par simple connexion."""
import ipaddress, os, re, shutil, socket, subprocess

from .files import CommandError, run


def host(text):
    """Le nom part en argument d'un programme : ni option, ni espace, ni caractère de commande."""
    h = text.strip()
    if h.startswith("[") and h.endswith("]"):
        h = h[1:-1]
    if not re.fullmatch(r"[\w:][\w.:%-]*", h) or len(h) > 253:
        raise CommandError("Nom ou adresse invalide")
    return h


def need(*names):
    path = os.environ.get("PATH", "") + ":/usr/sbin:/sbin"
    for n in names:
        if shutil.which(n, path=path):
            return shutil.which(n, path=path)
    raise CommandError(f"« {names[0]} » n'est pas installé. Installez le paquet du même nom avec votre gestionnaire de paquets.")


def lines(job, args):
    """Sortie au fil de l'eau ; job.cancel() arrête le programme."""
    p = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=dict(os.environ, LC_ALL="C"), start_new_session=True)
    with job.lock:
        job.process = p
        if job.cancelled:
            p.terminate()
    with p.stdout as f:
        for l in f:
            yield l.decode("utf-8", "replace").rstrip()
    p.wait()


def ping_args(h, count):
    return [need("ping"), "-c", str(count), h]


def ping_time(line):
    s, t = re.search(r"(?:icmp_seq|seq)=(\d+)", line), re.search(r"time=([\d.]+) ?ms", line)
    return (int(s[1]), float(t[1])) if s and t else None


def route_args(h):
    try:
        return [need("traceroute"), "-q", "1", "-w", "2", "-m", "30", h]
    except CommandError:
        return [need("tracepath", "traceroute"), "-m", "30", h]


def hop(line):
    m = re.match(r"^\s*(\d+)[:?]*\s+(.+)$", line)
    if not m:
        return None
    t = re.match(r"^(.*?)\s+([\d.]+) ?ms", m[2])
    return (int(m[1]), t[1], float(t[2])) if t else (int(m[1]), "aucune réponse", None)


def dns(h):
    try:
        ipaddress.ip_address(h)
        query = ["-x", h]
    except ValueError:
        query = [x for t in ("A", "AAAA", "CNAME", "MX", "NS", "TXT") for x in (h, t)]
    try:
        out = run([need("dig"), "+noall", "+answer", "+time=3", "+tries=1", *query])
    except CommandError as e:
        if "installé" not in str(e):
            raise
        # Sans « dig » : au moins les adresses, par le système.
        try:
            found = sorted({(i[0], i[4][0]) for i in socket.getaddrinfo(h, None)})
        except OSError as x:
            raise CommandError(f"{h} : {x.strerror}")
        return [("A" if f == socket.AF_INET else "AAAA", a, "") for f, a in found]
    seen, rows = set(), []
    for l in out.splitlines():
        f = l.split(None, 4)
        if len(f) == 5 and not l.startswith(";") and (f[0], f[3], f[4]) not in seen:
            seen.add((f[0], f[3], f[4]))
            rows.append((f[3], f[4], f[1]))
    return rows


def ports(text):
    """« 22, 80, 8000-8010 »"""
    out = set()
    for p in re.split(r"[,;\s]+", text.strip(" ,;")):
        m = re.fullmatch(r"(\d{1,5})(?:-(\d{1,5}))?", p)
        a, z = (int(m[1]), int(m[2] or m[1])) if m else (0, 0)
        if not 1 <= a <= z <= 65535:
            raise CommandError("Ports attendus : 22, 80, 8000-8010")
        out |= set(range(a, z + 1))
        if len(out) > 1024:
            raise CommandError("1024 ports au plus à la fois")
    return sorted(out)


def test(h, port, seconds=2):
    """Une connexion TCP ordinaire, aussitôt refermée."""
    try:
        found = socket.getaddrinfo(h, port, type=socket.SOCK_STREAM)
    except OSError:
        raise CommandError(f"Nom introuvable : {h}")
    result = "Sans réponse"
    for family, kind, proto, _, address in found:  # IPv6 peut être annoncé sans être joignable
        try:
            with socket.socket(family, kind, proto) as s:
                s.settimeout(seconds)
                s.connect(address)
                return "Ouvert"
        except ConnectionRefusedError:
            result = "Fermé"
        except OSError:
            pass
    return result
