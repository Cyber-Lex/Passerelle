"""Coloration des mots importants dans le flux d'un terminal, sans toucher aux couleurs choisies par le programme distant."""
import base64, codecs, re, urllib.parse

WORDS = [
    (9, "error errors erreur erreurs fail failed fails failure failures échec échoué fatal critical critique panic denied refuse refused refusé invalid unreachable segfault timeout"),
    (11, "warn warning warnings avertissement attention deprecated obsolète skipped pending retry retrying"),
    (10, "ok success successful successfully succès succeeded passed réussi done terminé active running enabled connected established listening"),
    (14, "info notice debug trace"),
]
# Teintes moyennes, lisibles sur fond clair et sombre.
TINTS = {9: "224;82;77", 10: "61;163;93", 11: "201;139;31", 12: "70;137;226", 13: "177;103;214", 14: "38;158;175"}
TABLE = {w: c for c, l in WORDS for w in l.split()}
MATCH = re.compile(r"(?<!\w)(?:(?P<url>(?:https?|ftps?|ssh)://[^\s\"'<>]+)|(?P<ip>\d{1,3}(?:\.\d{1,3}){3}(?:[:/]\d{1,5})?(?!\w))"
                   r"|(?P<phrase>(?:not found|no such file|timed? out)(?!\w))|(?P<word>(?:" + "|".join(sorted(TABLE, key=len, reverse=True)) + r")(?!\w)))", re.I)


def color(text):
    def one(m):
        c = 12 if m["url"] else 13 if m["ip"] else 9 if m["phrase"] else TABLE.get(m[0].lower(), 0)
        return f"\x1b[38;2;{TINTS[c]}m{m[0]}\x1b[39m" if c else m[0]
    return MATCH.sub(one, text)


# Séquences de commande : CSI, OSC (fini par BEL ou ST), DCS/APC/PM/SOS, deux caractères ; puis autres caractères de commande.
ESCAPE = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[PX^_][^\x1b]*\x1b\\|\x1b[ -/]*[0-OQ-WYZ\\`-~]|[\x00-\x1a\x1c-\x1f\x7f]+")
SGR = re.compile(r"\x1b\[([0-9;:]*)m")


class Stream:
    """Lit les octets d'un programme, rend le texte à afficher et signale dossier (OSC 7) et presse-papiers (OSC 52)."""
    # shortcut: un mot reçu en deux fois (écho de la frappe) n'est pas coloré ; à revoir si VTE permet un jour de recolorer une ligne.

    def __init__(self, on_folder=lambda p: None, on_copy=lambda t: None):
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.rest, self.plain, self.alternate, self.last = "", True, False, ""
        self.on_folder, self.on_copy, self.enabled = on_folder, on_copy, True

    def feed(self, data):
        s, out, i = self.rest + self.decoder.decode(data), [], 0
        self.rest = ""
        for m in ESCAPE.finditer(s):
            self.text(s[i:m.start()], out, True)
            i = m.end()
            if m[0][0] == "\x1b":
                self.escape(m[0])
            out.append(m[0])
            self.last = ""
        tail = s[i:]
        cut = tail.find("\x1b")
        # Séquence coupée entre deux lectures : on attend la suite, sauf si elle devient trop longue pour être vraie.
        if cut >= 0 and len(tail) - cut < (1 << 20 if tail[cut + 1:cut + 2] in tuple("]PX^_") else 64):
            self.rest, tail = tail[cut:], tail[:cut]
        self.text(tail, out, False)
        return "".join(out).encode("utf-8", "replace")

    def text(self, t, out, ended):
        if not t:
            return
        if self.enabled and self.plain and not self.alternate:
            # Un mot collé à ce qui précède ou suit dans une autre lecture n'est peut-être pas entier.
            a = 0
            if self.last[-1:].isalnum():
                while a < len(t) and not t[a].isspace():
                    a += 1
            b = len(t)
            if not ended:
                while b > a and not t[b - 1].isspace():
                    b -= 1
            out += [t[:a], color(t[a:b]), t[b:]]
        else:
            out.append(t)
        self.last = t

    def escape(self, e):
        m = SGR.fullmatch(e)
        if m:
            p = m[1].split(";")
            zero = max((i for i, v in enumerate(p) if v in ("", "0") and not (i >= 2 and p[0] in ("38", "48"))), default=-1)
            self.plain = zero == len(p) - 1 if zero >= 0 else False
        elif e[:3] == "\x1b[?" and e[-1] in "hl" and {"1049", "1047", "47"} & set(e[3:-1].split(";")):
            self.alternate = e[-1] == "h"
        elif e == "\x1bc":
            self.plain, self.alternate = True, False
        elif e.startswith("\x1b]7;"):
            path = urllib.parse.unquote(urllib.parse.urlsplit(e[4:].rstrip("\x07\x1b\\")).path)
            if path.startswith("/"):
                self.on_folder(path)
        elif e.startswith("\x1b]52;"):  # une machine distante peut écrire dans le presse-papiers, jamais le lire
            try:
                t = base64.b64decode(e.rstrip("\x07\x1b\\").split(";", 2)[2], validate=True).decode()
            except (ValueError, IndexError):
                return
            if t:
                self.on_copy(t)
