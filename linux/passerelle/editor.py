"""Fenêtres de réglages : session, plusieurs sessions, tunnels, application."""
import glob

from gi.repository import Gdk, Gtk, Pango

from . import art, ui
from .files import CommandError
from .session import AUDIO, FLOWS, KINDS, PARITIES, PORTS, PROXIES, Invalid, Session, Tunnel
from .terminal import SCHEMES

TAB_COLORS = {"Rouge": "#e5484d", "Orange": "#f76b15", "Jaune": "#e2b203", "Vert": "#30a46c", "Bleu": "#0b74e5", "Violet": "#8e4ec6"}
PASSWORDS = ("ssh", "sftp", "rdp", "vnc", "ftp", "s3")


class Form(Gtk.Grid):
    """Champs liés aux attributs d'un objet."""

    def __init__(self, target):
        super().__init__(row_spacing=8, column_spacing=10, margin=12)
        self.target, self.n = target, 0

    def row(self, label, widget, wide=False):
        l = Gtk.Label(label=label, xalign=0)
        l.set_mnemonic_widget(widget if not isinstance(widget, Gtk.Box) else widget.get_children()[0])
        self.attach(l, 0, self.n, 1, 1)
        widget.set_hexpand(True)
        self.attach(widget, 1, self.n, 1, 1)
        self.n += 1
        return widget

    def full(self, widget):
        self.attach(widget, 0, self.n, 2, 1)
        self.n += 1
        return widget

    def title(self, text):
        l = Gtk.Label(xalign=0, margin_top=6)
        l.set_markup(f"<b>{text}</b>")
        self.full(l)

    def note(self, text, kind="subtle"):
        self.full(ui.cls(Gtk.Label(label=text, xalign=0, wrap=True, max_width_chars=80), kind))

    def entry(self, label, attr, prompt="", width=-1):
        e = entry(self.target, attr, prompt)
        if width > 0:
            e.set_width_chars(width)
        return self.row(label, e) if label else e

    def check(self, label, attr, tip=""):
        c = Gtk.CheckButton(label=label, active=getattr(self.target, attr), tooltip_text=tip or None)
        c.connect("toggled", lambda c: setattr(self.target, attr, c.get_active()))
        return self.full(c)

    def choice(self, label, attr, options):
        """`options` : {valeur: libellé}"""
        return self.row(label, choice(self.target, attr, options))

    def file(self, label, attr, prompt, folder=False):
        b = Gtk.Box(spacing=6)
        e = entry(self.target, attr, prompt)
        b.pack_start(e, True, True, 0)

        def pick():
            p = ui.choose(label, Gtk.FileChooserAction.SELECT_FOLDER if folder else Gtk.FileChooserAction.OPEN, "~" if folder else "~/.ssh", hidden=True)
            p and e.set_text(p)
        b.add(ui.button("Choisir…", action=pick, flat=False))
        return self.row(label, b)


def entry(target, attr, prompt=""):
    v = getattr(target, attr)
    number = attr in ("port", "listenPort", "proxyPort", "keepAlive")
    e = Gtk.Entry(text="" if v is None else str(v), placeholder_text=prompt)
    if number:
        e.set_width_chars(6)
        e.set_input_purpose(Gtk.InputPurpose.DIGITS)

    def changed(e):
        t = e.get_text().strip()
        setattr(target, attr, (None if not t and v_none else int(t) if t.isdigit() and t.isascii() else 0) if number else e.get_text())
    v_none = attr == "port" and isinstance(target, Session)
    e.connect("changed", changed)
    return e


def choice(target, attr, options):
    c, keys, now = Gtk.ComboBoxText(), list(options), getattr(target, attr)
    if now not in keys:
        keys.append(now)
    for k in keys:
        c.append_text(str(options.get(k, k)))
    c.set_active(keys.index(now))
    c.connect("changed", lambda c: setattr(target, attr, keys[c.get_active()]))
    return c


def icon_button(target, default):
    """Bouton montrant l'icône choisie ; ouvre la grille des icônes. `default()` : icône si rien n'est choisi."""
    b = Gtk.MenuButton(halign=Gtk.Align.START)
    row = Gtk.Box(spacing=8)
    b.add(row)
    names = {s: n for n, s in art.CHOICES}

    def show():
        for w in row.get_children():
            w.destroy()
        row.add(art.icon(target.icon if target.icon and not target.icon.startswith("type:") else default(), 24))
        row.add(Gtk.Label(label=names.get(target.icon, "Icône du type" if not target.icon else "Personnalisée")))
        row.show_all()
    p = Gtk.Popover()
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin=8, spacing=6)
    flow = Gtk.FlowBox(max_children_per_line=9, min_children_per_line=9, selection_mode=Gtk.SelectionMode.NONE, homogeneous=True)

    def pick(spec):
        target.icon = spec
        show()
        p.popdown()
    for n, s in art.CHOICES:
        flow.add(ui.button("", s, n, lambda s=s: pick(s), 26))
    sw = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, min_content_height=210, min_content_width=420)
    sw.add(flow)
    box.add(ui.button("Icône du type de session", action=lambda: pick(""), flat=False))
    box.pack_start(sw, True, True, 0)
    p.add(box)
    box.show_all()
    b.set_popover(p)
    b.get_accessible().set_name("Icône")
    show()
    return b


def colors():
    return {"": "Aucune", **{c: c for c in TAB_COLORS}}


def tunnel_fields(t):
    row = Gtk.Box(spacing=6)
    kind = choice(t, "kind", {"L": "Local", "R": "Distant", "D": "Dynamique (SOCKS)"})
    listen, host, port = entry(t, "listenPort"), entry(t, "host", "Hôte de destination"), entry(t, "port")
    for w, n in ((kind, "Type de tunnel"), (listen, "Port d'écoute"), (host, "Hôte de destination"), (port, "Port de destination")):
        w.get_accessible().set_name(n)
        w.set_tooltip_text(n)
    arrow = Gtk.Label(label="→")
    for w in (kind, listen, arrow):
        row.pack_start(w, False, False, 0)
    row.pack_start(host, True, True, 0)
    row.pack_start(port, False, False, 0)

    def adapt(*_):
        for w in (arrow, host, port):
            w.set_visible(t.kind != "D")
    kind.connect("changed", adapt)
    row.connect("map", adapt)
    return row


class SessionEditor(Gtk.Dialog):
    """Types en haut, réglages de base, puis onglets détaillés."""

    def __init__(self, app, session, is_new):
        super().__init__(title="Réglages de session", transient_for=app.window, modal=True)
        self.app, self.s, self.is_new, self.secret = app, session.copy(), is_new, ""
        self.set_default_size(780, 620)
        area = self.get_content_area()
        kinds, first = ui.cls(Gtk.Box(spacing=3, margin=8), "kinds"), None
        for k, label in KINDS.items():
            b = Gtk.RadioButton.new_from_widget(first)
            first = first or b
            b.set_mode(False)
            b.set_relief(Gtk.ReliefStyle.NONE)
            col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3)
            col.add(art.icon(art.KIND[k], 32))
            col.add(ui.cls(Gtk.Label(label=label), "small"))
            b.add(col)
            b.get_accessible().set_name(label)
            b.set_active(k == self.s.kind)
            b.connect("toggled", self.set_kind, k)
            kinds.pack_start(ui.cls(b, "kind"), True, True, 0)
        area.add(kinds)
        area.add(Gtk.Separator())
        self.body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin=10, spacing=10)
        area.pack_start(self.body, True, True, 0)
        self.problem = ui.cls(Gtk.Label(xalign=0, wrap=True, margin=8, max_width_chars=80), "failure")
        area.add(self.problem)
        self.add_button("Annuler", Gtk.ResponseType.CANCEL)
        self.add_button("Enregistrer", Gtk.ResponseType.APPLY)
        ok = self.add_button("OK", Gtk.ResponseType.OK)
        ok.set_tooltip_text("Enregistrer et ouvrir" if is_new else "Enregistrer")
        ok.get_style_context().add_class("suggested-action")
        self.set_default_response(Gtk.ResponseType.OK)
        self.connect("response", self.respond)
        self.fill()
        self.show_all()

    def set_kind(self, b, k):
        if b.get_active():
            self.s.kind = k
            self.fill()

    def respond(self, _, r):
        if r not in (Gtk.ResponseType.OK, Gtk.ResponseType.APPLY):
            return self.destroy()
        s = self.s
        try:
            s.validate()
            if s.kind not in PASSWORDS:
                self.secret, s.savedPassword = "", False
            if self.secret:
                if s.uses_ssh and not s.user:
                    raise Invalid("Indiquez l'utilisateur pour enregistrer son mot de passe.")
                ui.set_password(s.id, self.secret)
                s.savedPassword = True
            if not s.savedPassword and not self.is_new:
                ui.forget_password(s.id)
        except (Invalid, CommandError) as e:
            return self.problem.set_text(str(e))
        if self.app.save(s):
            self.destroy()
            if r == Gtk.ResponseType.OK and self.is_new:
                self.app.open(s)

    def fill(self):
        for w in self.body.get_children():
            w.destroy()
        k = self.s.kind
        frame = Gtk.Frame(label=f"Réglages {KINDS[k]} de base")
        frame.add(self.basic())
        self.body.add(frame)
        book = Gtk.Notebook()
        pages = [(f"Réglages {KINDS[k]} avancés", self.main)] + [("Réseau", self.network)] * (k in ("ssh", "sftp", "telnet", "rdp", "vnc")) + [("Signet", self.bookmark)]
        for title, make in pages:
            s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
            f = Form(self.s)
            make(f)
            s.add(f)
            book.append_page(s, Gtk.Label(label=title))
        self.body.pack_start(book, True, True, 0)
        self.body.show_all()

    def basic(self):
        s, k = self.s, self.s.kind
        f = Form(s)
        if k == "shell":
            f.entry("Commande au démarrage", "command", "Shell de connexion")
        elif k == "serial":
            ports = sorted(p for g in ("ttyUSB*", "ttyACM*", "ttyS*", "ttyAMA*", "rfcomm*", "serial/by-id/*") for p in glob.glob("/dev/" + g))
            f.choice("Port série *", "device", {"": "Choisir…", **{p: p for p in ports}})
            f.choice("Vitesse *", "baud", {b: b for b in (1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600)})
        elif k == "web":
            f.entry("Adresse *", "host", "https://exemple.fr")
        else:
            row = Gtk.Box(spacing=8)
            prompt = "Amazon S3" if k == "s3" else "serveur.exemple.fr"
            user = {"rdp": "DOMAINE\\nom", "ftp": "anonyme", "vnc": "pour un Mac"}.get(k, "")
            row.pack_start(f.entry("", "host", prompt), True, True, 0)
            row.add(Gtk.Label(label="Clé d'accès *" if k == "s3" else "Utilisateur"))
            row.add(f.entry("", "user", user, 14))
            row.add(Gtk.Label(label="Port"))
            row.add(f.entry("", "port", str(PORTS.get(k, "auto"))))
            for w, n in zip(row.get_children()[::2], ("Hôte", "Utilisateur", "Port")):
                w.get_accessible().set_name(n)
                w.set_activates_default(True)
            f.row("Point d'accès" if k == "s3" else "Hôte distant *", row)
            if k in PASSWORDS:
                row = Gtk.Box(spacing=8)
                e = Gtk.Entry(visibility=False, text=self.secret, input_purpose=Gtk.InputPurpose.PASSWORD, activates_default=True,
                              placeholder_text="Enregistré dans le trousseau" if s.savedPassword else "Facultatif, gardé dans le trousseau du bureau")
                e.connect("changed", lambda e: setattr(self, "secret", e.get_text()))
                row.pack_start(e, True, True, 0)
                if s.savedPassword:
                    def forget():
                        s.savedPassword = False
                        e.set_text("")
                        e.set_placeholder_text("Sera oublié à l'enregistrement")
                    row.add(ui.button("Oublier", action=forget, flat=False))
                f.row("Clé secrète" if k == "s3" else "Mot de passe", row)
        return f

    def log(self, f):
        f.check("Enregistrer la sortie dans " + ui.STATE.replace(ui.os.path.expanduser("~"), "~"), "log")

    def main(self, f):
        k, s = self.s.kind, self.s
        key = lambda: f.file("Clé privée", "keyPath", "Agent ou clés par défaut")
        expert = lambda: f.full(ui.button("Réglages SSH experts…", action=self.expert, flat=False))
        if k == "ssh":
            f.check("Affichage X11 (programmes graphiques)", "x11")
            f.check("Compression", "compression")
            f.entry("Exécuter la commande", "command", "Shell de connexion")
            f.check("Ne pas quitter après la commande", "keepOpen")
            key()
            f.check("Navigateur de fichiers SFTP", "browser")
            f.check("Suivre le dossier du terminal", "followFolder")
            expert()
            self.log(f)
        elif k == "rdp":
            f.title("Session")
            f.check("Console d'administration", "admin")
            f.entry("Programme à lancer", "program", "Bureau complet")
            f.check("Partager le presse-papiers", "clipboard")
            f.check("Reconnexion automatique", "reconnect")
            f.title("Ressources locales")
            f.file("Dossier partagé", "driveFolder", "Aucun", True)
            f.choice("Son", "audio", AUDIO)
            f.title("Affichage")
            f.choice("Résolution", "resolution", {"": "Adapter à l'onglet", **{r: r for r in "1024x768 1280x720 1280x1024 1440x900 1600x900 1680x1050 1920x1080 1920x1200 2560x1440 3840x2160".split()}})
            f.choice("Zoom", "zoom", {0: "Automatique", **{z: f"{z} %" for z in (100, 125, 150, 175, 200, 250, 300)}})
            f.check("Fond d'écran", "wallpaper")
            f.check("Lissage des polices", "smoothFonts")
            f.title("Sécurité et passerelle RDP")
            f.check("Authentification réseau (NLA)", "nla", "À laisser active, sauf pour un serveur ancien")
            f.entry("Passerelle RDP", "gateway", "passerelle.exemple.fr")
            f.entry("Utilisateur de la passerelle", "gatewayUser", "Le même que pour le serveur")
        elif k == "vnc":
            f.check("Regarder sans agir", "viewOnly")
            f.check("Partager le presse-papiers (texte)", "clipboard")
            f.note("VNC ne chiffre pas l'image ni la saisie. Hors d'un réseau de confiance, indiquez une passerelle SSH dans l'onglet Réseau.", "warning")
        elif k == "telnet":
            f.note("Telnet n'est pas chiffré : mots de passe compris, tout peut être lu en chemin. Préférez SSH, ou une passerelle SSH dans l'onglet Réseau.", "warning")
            self.log(f)
        elif k == "mosh":
            key()
            f.entry("Exécuter la commande", "command", "Shell de connexion")
            f.note("Mosh doit être installé sur cet ordinateur et sur le serveur.")
            self.log(f)
        elif k == "sftp":
            key()
            f.check("Compression", "compression")
            expert()
        elif k == "ftp":
            f.check("Exiger le chiffrement (FTPS explicite)", "tls")
            f.note("Sans chiffrement, le mot de passe circule en clair.", "warning")
        elif k == "s3":
            f.entry("Région", "region", "us-east-1")
            f.check("Connexion chiffrée (HTTPS)", "tls")
        elif k == "web":
            f.note("La page s'ouvre dans un onglet si WebKitGTK est installé, sinon dans votre navigateur.")
        elif k == "serial":
            f.choice("Bits de données", "dataBits", {8: "8", 7: "7"})
            f.choice("Bits d'arrêt", "stopBits", {1: "1", 2: "2"})
            f.choice("Parité", "parity", {p: p for p in PARITIES})
            f.choice("Contrôle de flux", "flow", {p: p for p in FLOWS})
            self.log(f)
        else:
            self.log(f)

    def network(self, f):
        s = self.s
        f.title("Passerelle SSH")
        f.entry("Rebonds", "jumpHosts", "utilisateur@passerelle:22,autre@passerelle2")
        if not s.uses_ssh:
            f.note("Si ce champ est rempli, Passerelle ouvre d'abord un tunnel SSH, puis s'y connecte.")
            f.file("Clé privée", "keyPath", "Agent ou clés par défaut")
        f.title("Proxy")
        f.choice("Type", "proxy", {p: p for p in PROXIES})
        f.entry("Hôte du proxy", "proxyHost")
        f.entry("Port du proxy", "proxyPort")
        if s.kind == "ssh":
            f.title("Tunnels ouverts à la connexion")
            box = f.full(Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6))

            def add(t):
                row = Gtk.Box(spacing=6)
                row.pack_start(tunnel_fields(t), True, True, 0)
                row.add(ui.button("", tip="Retirer le tunnel", name="list-remove-symbolic", action=lambda: (s.tunnels.remove(t), row.destroy())))
                box.add(row)
                row.show_all()
            for t in s.tunnels:
                add(t)

            def new():
                s.tunnels.append(Tunnel())
                add(s.tunnels[-1])
            f.full(ui.button("Ajouter un tunnel", action=new, flat=False))

    def bookmark(self, f):
        f.entry("Nom de la session", "name", self.s.title)
        f.entry("Dossier", "folder", "Production/Web")
        f.row("Icône", icon_button(self.s, lambda: art.session_icon(self.s)))
        f.choice("Couleur de l'onglet", "color", colors())
        t = Gtk.TextView(wrap_mode=Gtk.WrapMode.WORD, accepts_tab=False)
        t.get_buffer().set_text(self.s.comment)
        t.get_buffer().connect("changed", lambda b: setattr(self.s, "comment", b.props.text))
        s = Gtk.ScrolledWindow(min_content_height=80, shadow_type=Gtk.ShadowType.IN)
        s.add(t)
        f.row("Commentaires", s)

    def expert(self):
        d = Gtk.Dialog(title="Réglages SSH experts", transient_for=self, modal=True)
        f = Form(self.s)
        f.title("Authentification")
        f.check("Utiliser l'agent SSH", "agent")
        f.check("Transmettre l'agent au serveur", "agentForwarding")
        f.file("Certificat", "certificatePath", "Aucun")
        f.title("Protocole (vide = choix d'OpenSSH, séparer par des virgules)")
        f.entry("Échange de clés", "kex", "curve25519-sha256")
        f.entry("Clés d'hôte", "hostKeys", "ssh-ed25519")
        f.entry("Chiffrements", "ciphers", "aes256-gcm@openssh.com")
        f.entry("Maintien de la connexion (secondes, 0 = non)", "keepAlive")
        d.get_content_area().add(f)
        d.add_button("OK", Gtk.ResponseType.OK)
        d.show_all()
        d.run()
        d.destroy()


class GroupEditor(Gtk.Dialog):
    """Change un réglage commun à plusieurs sessions. Seules les lignes cochées sont appliquées."""

    def __init__(self, app, sessions):
        super().__init__(title=f"Modifier {len(sessions)} sessions", transient_for=app.window, modal=True)
        self.add_button("Annuler", Gtk.ResponseType.CANCEL)
        self.add_button("Appliquer", Gtk.ResponseType.OK).get_style_context().add_class("suggested-action")
        draft, checks = Session(), {}
        g = Gtk.Grid(row_spacing=8, column_spacing=10, margin=14)
        self.get_content_area().add(g)
        g.attach(Gtk.Label(label=", ".join(s.title for s in sessions[:6]) + ("…" if len(sessions) > 6 else ""), xalign=0, wrap=True, max_width_chars=60), 0, 0, 2, 1)
        has_user = lambda s: s.kind not in ("shell", "serial", "web")
        has_key = lambda s: s.uses_ssh or s.kind == "mosh" or s.uses_gateway
        rows = [("Utilisateur", "user", has_user, entry(draft, "user", "Vide : aucun")), ("Clé privée", "keyPath", has_key, entry(draft, "keyPath", "Vide : celles de l'agent")),
                ("Dossier", "folder", lambda s: True, entry(draft, "folder", "Production/Web")), ("Icône", "icon", lambda s: True, icon_button(draft, lambda: "écran bleu")),
                ("Couleur", "color", lambda s: True, choice(draft, "color", colors()))]
        for i, (label, attr, fits, w) in enumerate(rows):
            n = sum(map(fits, sessions))
            c = Gtk.CheckButton(label=label + (f" ({n} sur {len(sessions)})" if n < len(sessions) else ""), sensitive=n > 0)
            w.set_sensitive(False)
            w.set_hexpand(True)
            c.connect("toggled", lambda c, w=w: w.set_sensitive(c.get_active()))
            checks[attr] = (c, fits)
            g.attach(c, 0, i + 1, 1, 1)
            g.attach(w, 1, i + 1, 1, 1)
        g.attach(ui.cls(Gtk.Label(label="Les mots de passe enregistrés ne changent pas. Une copie des sessions est faite avant.", xalign=0), "small", "subtle"), 0, 9, 2, 1)

        def respond(_, r):
            on = {a: fits for a, (c, fits) in checks.items() if c.get_active()}
            self.destroy()

            def change(s):
                for a, fits in on.items():
                    if fits(s):
                        setattr(s, a, app.tidy(draft.folder) if a == "folder" else getattr(draft, a))
            if r == Gtk.ResponseType.OK and on:
                app.update({s.id for s in sessions}, change)
        self.connect("response", respond)
        self.show_all()


class Tunnels(Gtk.Dialog):
    """Tunnels de la connexion SSH active, modifiables sans se reconnecter."""

    def __init__(self, app):
        super().__init__(title="Tunnels SSH", transient_for=app.window, modal=True)
        self.set_default_size(620, 320)
        self.tab = t = app.current if app.current and app.current.session.kind == "ssh" and app.current.files else None
        self.box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin=14)
        self.get_content_area().pack_start(self.box, True, True, 0)
        self.status = ui.cls(Gtk.Label(xalign=0, wrap=True, max_width_chars=70), "failure")
        self.new = Tunnel()
        self.fill()
        self.add_button("Fermer", Gtk.ResponseType.CLOSE)
        self.connect("response", lambda *_: self.destroy())
        self.show_all()

    def fill(self):
        for w in self.box.get_children():
            self.box.remove(w)
        if not self.tab:
            self.box.add(Gtk.Label(label="Ouvrez une session SSH et placez-vous sur son onglet. Les tunnels permanents se définissent dans la session, onglet Réseau.", wrap=True, max_width_chars=60, margin=20))
            return
        self.box.add(ui.cls(Gtk.Label(label=f"Connexion : {self.tab.title}", xalign=0), "subtle"))
        for t in self.tab.tunnels:
            row = Gtk.Box(spacing=8)
            row.pack_start(Gtk.Label(label="● " + t.summary, xalign=0, ellipsize=3), True, True, 0)
            row.add(ui.button("Arrêter", action=lambda t=t: self.change(t, True), flat=False))
            self.box.add(row)
        if not self.tab.tunnels:
            self.box.add(ui.cls(Gtk.Label(label="Aucun tunnel"), "subtle"))
        row = Gtk.Box(spacing=8)
        row.pack_start(tunnel_fields(self.new), True, True, 0)
        row.add(ui.button("Démarrer", action=lambda: self.change(self.new, False), flat=False))
        self.box.pack_end(self.status, False, False, 0)
        self.box.pack_end(row, False, False, 0)
        self.box.show_all()

    def change(self, t, cancel):
        def done(_):
            if cancel:
                self.tab.tunnels.remove(t)
            else:
                self.tab.tunnels.append(t)
                self.new = Tunnel()
            self.status.set_text("")
            self.fill()

        def failed(e):
            self.status.set_text(str(e))
        try:
            t.validate()
        except Invalid as e:
            return failed(e)
        ui.background(lambda: self.tab.mux.forward(t, cancel), done, failed)


class SettingsDialog(Gtk.Dialog):
    def __init__(self, app):
        super().__init__(title="Réglages", transient_for=app.window, modal=True)
        g = Gtk.Grid(row_spacing=10, column_spacing=12, margin=16)
        self.get_content_area().add(g)
        self.add_button("Fermer", Gtk.ResponseType.CLOSE)
        self.connect("response", lambda *_: self.destroy())
        s = ui.settings

        def put(key, value):
            s.put(**{key: value})
            app.apply_settings()

        def pick(key, options):
            c, keys = Gtk.ComboBoxText(), list(options)
            for k in keys:
                c.append_text(options[k])
            c.set_active(keys.index(s[key]) if s[key] in keys else 0)
            c.connect("changed", lambda c: put(key, keys[c.get_active()]))
            return c

        def number(key, low, high, step):
            b = Gtk.SpinButton.new_with_range(low, high, step)
            b.set_value(s[key])
            b.connect("value-changed", lambda b: put(key, b.get_value_as_int()))
            return b

        def check(key, label):
            c = Gtk.CheckButton(label=label, active=s[key])
            c.connect("toggled", lambda c: put(key, c.get_active()))
            return c
        fonts = sorted(f.get_name() for f in self.get_pango_context().list_families() if f.is_monospace())
        rows = [("Thème", pick("theme", {"system": "Comme le bureau", "light": "Clair", "dark": "Sombre"})), ("Couleurs du terminal", pick("scheme", {n: n for n in SCHEMES})),
                ("Police", pick("font", {"": "Monospace du système", **{f: f for f in fonts}})), ("Taille", number("size", 6, 32, 1)),
                ("Curseur", pick("cursor", {"block": "Bloc", "underline": "Souligné", "bar": "Barre"})), ("Lignes d'historique", number("scrollback", 500, 1000000, 1000)),
                ("", check("highlight", "Colorer les mots importants (erreurs, avertissements, adresses…)")), ("", check("monitoring", "Surveillance distante des sessions SSH"))]
        for i, (label, w) in enumerate(rows):
            l = Gtk.Label(label=label, xalign=1)
            l.set_mnemonic_widget(w)
            g.attach(l, 0, i, 1, 1)
            g.attach(w, 1, i, 1, 1)
        self.show_all()


def macro_editor(app, macro):
    d = Gtk.Dialog(title="Modifier la macro", transient_for=app.window, modal=True)
    d.set_default_size(480, 320)
    name, text = Gtk.Entry(text=macro["name"]), Gtk.TextView(monospace=True)
    # Le terminal attend un retour chariot, l'éditeur affiche des lignes.
    text.get_buffer().set_text(macro["text"].replace("\r", "\n"))
    text.get_accessible().set_name("Texte envoyé")
    s = Gtk.ScrolledWindow(shadow_type=Gtk.ShadowType.IN)
    s.add(text)
    box = d.get_content_area()
    box.set_spacing(8)
    box.set_border_width(10)
    box.add(name)
    box.pack_start(s, True, True, 0)
    d.add_button("Annuler", Gtk.ResponseType.CANCEL)
    d.add_button("OK", Gtk.ResponseType.OK)
    d.show_all()
    out = dict(macro, name=name.get_text(), text=text.get_buffer().props.text.replace("\n", "\r")) if d.run() == Gtk.ResponseType.OK else None
    d.destroy()
    return out
