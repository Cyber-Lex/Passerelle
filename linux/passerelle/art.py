"""Icônes de Passerelle, dessinées ici ou composées à partir des emoji du système. Aucune image d'un autre logiciel.
Notation commune avec la version Mac : « 🖥️ » un emoji ; « 🖥️+🔑 » avec un second, plus petit ; « #symbole couleur » une pastille ; « écran couleur » ; « dossier »."""
import functools, math

import cairo
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("PangoCairo", "1.0")
from gi.repository import Gdk, Gtk, Pango, PangoCairo

COLORS = {"bleu": (0.13, 0.48, 0.98), "rouge": (0.93, 0.26, 0.24), "vert": (0.2, 0.7, 0.33), "orange": (0.98, 0.56, 0.1), "violet": (0.4, 0.36, 0.88), "gris": (0.55, 0.55, 0.58),
          "noir": (0.17, 0.17, 0.19), "cyan": (0.17, 0.66, 0.76), "jaune": (0.96, 0.78, 0.1)}
KIND = {"ssh": "écran noir+🔑", "shell": "#chevron.right noir", "serial": "🔌", "rdp": "écran bleu+#square.grid.2x2.fill cyan", "vnc": "écran violet+#eye.fill orange", "telnet": "écran vert+🌐",
        "mosh": "écran cyan+📡", "ftp": "dossier+🌐", "sftp": "dossier+🔑", "s3": "🪣", "web": "🌍"}
CHOICES = [("Écran noir", "écran noir"), ("Écran bleu", "écran bleu"), ("Écran vert", "écran vert"), ("Écran rouge", "écran rouge"), ("Écran orange", "écran orange"), ("Écran violet", "écran violet"), ("Écran cyan", "écran cyan"), ("Écran jaune", "écran jaune"),
           ("Terminal", "#chevron.right noir"), ("Serveur", "#server.rack bleu"), ("Base de données", "#cylinder.split.1x2.fill violet"), ("Processeur", "#cpu vert"), ("Réseau", "#network cyan"), ("Wi-Fi", "#wifi bleu"), ("Cloud", "#cloud.fill cyan"), ("Pare-feu", "#flame.fill rouge"),
           ("Bouclier", "#shield.fill vert"), ("Cadenas", "🔒"), ("Clé", "🔑"), ("Globe", "🌐"), ("Terre", "🌍"), ("Antenne", "📡"), ("Prise", "🔌"), ("Disque", "💽"), ("Dossier", "dossier"), ("Armoire", "🗄️"), ("Seau", "🪣"), ("Paquet", "📦"), ("Conteneur", "🐳"), ("Manchot", "🐧"),
           ("Fenêtres", "#square.grid.2x2.fill bleu"), ("Portable", "💻"), ("Imprimante", "🖨️"), ("Téléphone", "📱"), ("Caméra", "📷"), ("Télévision", "📺"), ("Courriel", "📧"), ("Graphique", "📊"), ("Outils", "🧰"), ("Engrenage", "⚙️"), ("Laboratoire", "🧪"), ("Fusée", "🚀"),
           ("Insecte", "🐞"), ("Robot", "🤖"), ("Maison", "🏠"), ("Bureau", "🏢"), ("Usine", "🏭"), ("École", "🎓"), ("Étoile", "⭐"), ("Cœur", "❤️"), ("Drapeau", "🚩"), ("Attention", "⚠️"), ("Interdit", "⛔"), ("Validé", "✅"), ("Éclair", "⚡"), ("Couronne", "👑")]
EXTENSIONS = [("png jpg jpeg gif webp svg heic bmp tiff ico", "🖼️"), ("mp3 wav flac ogg m4a aac", "🎵"), ("mp4 mkv avi mov webm", "🎬"), ("zip gz tgz xz bz2 zst 7z rar tar deb rpm dmg iso jar", "📦"),
              ("pdf doc docx odt rtf", "📕"), ("csv xls xlsx ods", "📊"), ("log", "📜"), ("conf cfg ini yml yaml toml json xml env service", "📄+⚙️"), ("sh bash zsh py rb pl js ts php c h cpp go rs swift java ps1 bat", "📄+⚡"),
              ("key pem crt cer pub p12 pfx", "🔐"), ("sql db sqlite", "🗃️")]
BY_EXTENSION = {e: icon for l, icon in EXTENSIONS for e in l.split()}


def session_icon(s):
    """Icône choisie, sinon celle du type. « type:rdp » : celle d'un autre type (import)."""
    return KIND.get(s.icon[5:], KIND[s.kind]) if s.icon.startswith("type:") else s.icon or KIND[s.kind]


def file_icon(f):
    if f.is_dir:
        return "dossier"
    if f.is_link:
        return "📄+🔗"
    return BY_EXTENSION.get(f.name.rpartition(".")[2].lower() if "." in f.name else "", "📄+⚡" if f.mode[3:4] == "x" else "📄")


def round_rect(c, x, y, w, h, r):
    c.new_sub_path()
    for cx, cy, a in ((x + w - r, y + r, -90), (x + w - r, y + h - r, 0), (x + r, y + h - r, 90), (x + r, y + r, 180)):
        c.arc(cx, cy, r, math.radians(a), math.radians(a + 90))
    c.close_path()


def paint(c, color, y, h):
    """Remplit le tracé courant d'un léger dégradé, avec un contour plus sombre."""
    g = cairo.LinearGradient(0, y, 0, y + h)
    g.add_color_stop_rgb(0, *[v + (1 - v) * 0.35 for v in color])
    g.add_color_stop_rgb(1, *[v * 0.88 for v in color])
    c.set_source(g)
    c.fill_preserve()
    c.set_source_rgb(*[v * 0.55 for v in color])
    c.set_line_width(2.5)
    c.stroke()


def box(c, color, x, y, w, h, r):
    round_rect(c, x, y, w, h, r)
    paint(c, color, y, h)


def screen(c, color):
    gray = (0.8, 0.8, 0.82)
    box(c, gray, 42, 70, 16, 16, 1)
    box(c, gray, 26, 83, 48, 9, 4)
    box(c, gray, 5, 8, 90, 66, 8)
    box(c, color, 13, 16, 74, 50, 3)


def folder(c):
    back = (0.93, 0.66, 0.13)
    box(c, back, 7, 14, 42, 36, 6)
    box(c, back, 7, 24, 86, 62, 6)
    box(c, (1, 0.8, 0.27), 7, 34, 86, 52, 6)


def symbol(c, name):
    """Dessins blancs sur la pastille, dans un carré de 100."""
    def path(*pts, close=False):
        c.move_to(*pts[0])
        for p in pts[1:]:
            c.line_to(*p)
        if close:
            c.close_path()

    def dot(x, y, r):
        c.new_sub_path()
        c.arc(x, y, r, 0, 7)
    c.set_line_width(8)
    c.set_line_cap(cairo.LINE_CAP_ROUND)
    c.set_line_join(cairo.LINE_JOIN_ROUND)
    if name == "chevron.right":
        path((30, 32), (48, 50), (30, 68))
        path((54, 68), (72, 68))
        c.stroke()
    elif name == "plus":
        path((50, 26), (50, 74))
        path((26, 50), (74, 50))
        c.stroke()
    elif name == "xmark":
        path((32, 32), (68, 68))
        path((68, 32), (32, 68))
        c.stroke()
    elif name in ("arrow.up", "arrow.down"):
        s = 1 if name == "arrow.up" else -1
        path((50, 50 + 24 * s), (50, 50 - 24 * s))
        path((32, 50 - 6 * s), (50, 50 - 24 * s), (68, 50 - 6 * s))
        c.stroke()
    elif name == "power":
        c.arc(50, 53, 23, math.radians(-50), math.radians(230))
        c.stroke()
        path((50, 24), (50, 48))
        c.stroke()
    elif name == "magnifyingglass":
        dot(45, 45, 17)
        c.stroke()
        path((58, 58), (72, 72))
        c.stroke()
    elif name == "wifi":
        for r in (16, 30, 44):
            c.arc(50, 74, r, math.radians(-135), math.radians(-45))
            c.stroke()
        dot(50, 73, 5)
        c.fill()
    elif name == "network":
        path((50, 32), (30, 68), (70, 68), close=True)
        c.set_line_width(5)
        c.stroke()
        for p in ((50, 30), (29, 69), (71, 69)):
            dot(*p, 11)
        c.fill()
    elif name in ("square.grid.2x2.fill", "square.split.2x2.fill"):
        gap = 4 if "grid" in name else 2
        for x in (26 - gap / 2, 50 + gap / 2):
            for y in (26 - gap / 2, 50 + gap / 2):
                round_rect(c, x, y, 24, 24, 4)
        c.fill()
    elif name == "server.rack":
        for y in (22, 42, 62):
            round_rect(c, 22, y, 56, 16, 4)
        c.fill()
        c.set_operator(cairo.OPERATOR_DEST_OUT)
        for y in (30, 50, 70):
            dot(32, y, 3.5)
        c.fill()
        c.set_operator(cairo.OPERATOR_OVER)
    elif name in ("cpu", "memorychip"):
        c.set_line_width(5)
        for v in (38, 50, 62):
            path((v, 20), (v, 80))
            path((20, v), (80, v))
        c.stroke()
        round_rect(c, 29, 29, 42, 42, 5)
        c.fill()
    elif name == "cylinder.split.1x2.fill":
        round_rect(c, 28, 20, 44, 60, 14)
        c.fill()
        c.set_operator(cairo.OPERATOR_DEST_OUT)
        c.set_line_width(4)
        for y in (32, 50):
            c.move_to(28, y)
            c.curve_to(36, y + 10, 64, y + 10, 72, y)
        c.stroke()
        c.set_operator(cairo.OPERATOR_OVER)
    elif name == "cloud.fill":
        for p in ((36, 56, 14), (52, 46, 18), (67, 57, 12)):
            dot(*p)
        round_rect(c, 30, 54, 44, 15, 7)
        c.fill()
    elif name == "flame.fill":
        c.move_to(52, 18)
        c.curve_to(58, 36, 76, 42, 74, 60)
        c.curve_to(73, 76, 60, 82, 50, 82)
        c.curve_to(36, 82, 26, 72, 27, 58)
        c.curve_to(28, 48, 34, 44, 37, 36)
        c.curve_to(41, 42, 43, 44, 44, 48)
        c.curve_to(50, 40, 53, 30, 52, 18)
        c.fill()
    elif name == "shield.fill":
        c.move_to(50, 18)
        c.curve_to(58, 25, 66, 28, 76, 29)
        c.curve_to(77, 55, 70, 73, 50, 83)
        c.curve_to(30, 73, 23, 55, 24, 29)
        c.curve_to(34, 28, 42, 25, 50, 18)
        c.fill()
    elif name == "eye.fill":
        c.move_to(18, 50)
        c.curve_to(34, 24, 66, 24, 82, 50)
        c.curve_to(66, 76, 34, 76, 18, 50)
        c.fill()
        c.set_operator(cairo.OPERATOR_DEST_OUT)
        dot(50, 50, 11)
        c.fill()
        c.set_operator(cairo.OPERATOR_OVER)
    else:
        round_rect(c, 24, 28, 52, 44, 6)
        c.stroke()


def draw(c, spec, x, y, size):
    c.save()
    c.translate(x, y)
    c.scale(size / 100, size / 100)
    if spec == "dossier":
        folder(c)
    elif spec.startswith("écran "):
        screen(c, COLORS.get(spec[6:], COLORS["bleu"]))
    elif spec.startswith("#"):
        name, _, color = spec[1:].partition(" ")
        box(c, COLORS.get(color, COLORS["gris"]), 6, 6, 88, 88, 22)
        c.push_group()  # les trous d'un symbole ne doivent pas percer la pastille
        c.set_source_rgb(1, 1, 1)
        symbol(c, name)
        c.pop_group_to_source()
        c.paint()
    else:
        l = PangoCairo.create_layout(c)
        d = Pango.FontDescription("Noto Color Emoji")
        d.set_absolute_size(76 * Pango.SCALE)
        l.set_font_description(d)
        l.set_text(spec, -1)
        _, r = l.get_pixel_extents()
        k = min(1, 98 / max(r.width, 1))
        c.translate(50 - r.width * k / 2 - r.x * k, 50 - r.height * k / 2 - r.y * k)
        c.scale(k, k)
        c.set_source_rgb(0.4, 0.4, 0.4)
        PangoCairo.show_layout(c, l)
    c.restore()


@functools.lru_cache(maxsize=2000)
def surface(spec, size, scale=1):
    s = cairo.ImageSurface(cairo.FORMAT_ARGB32, size * scale, size * scale)
    c = cairo.Context(s)
    c.scale(scale, scale)
    big, _, small = spec.partition("+")
    if small:
        draw(c, big, 0, 0, size * 0.88)
        draw(c, small, size * 0.44, size * 0.44, size * 0.56)
    else:
        draw(c, big, 0, 0, size)
    s.set_device_scale(scale, scale)
    return s


def scale():
    m = Gdk.Display.get_default().get_primary_monitor() or Gdk.Display.get_default().get_monitor(0)
    return m.get_scale_factor() if m else 1


def icon(spec, size=16):
    i = Gtk.Image.new_from_surface(surface(spec, size, scale()))
    i.show()
    return i
