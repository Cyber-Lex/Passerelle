"""Un onglet : terminal, bureau distant, fichiers ou page web, et la connexion qui va avec."""
import os, shlex, shutil, socket, time, uuid

import gi
from gi.repository import Gdk, GLib, Gtk

from . import art, askpass, ui
from .desktop import RDP, VNC, X
from .files import FTP, S3, CommandError, Mux
from .panel import Dual, FilePanel
from .session import KINDS, Invalid, Session
from .terminal import Terminal


def free_port(s):
    """Port local, le même à chaque fois pour une session : FreeRDP mémorise le certificat par hôte et port."""
    # shortcut: le port est choisi puis repris par ssh, qui refuse de continuer s'il a été pris entre-temps (ExitOnForwardFailure).
    preferred = 49152 + int(s.id.replace("-", "")[:4], 16) % 11000
    for p in (preferred, 0):
        try:
            with socket.socket() as k:
                k.bind(("127.0.0.1", p))
                return k.getsockname()[1]
        except OSError:
            pass
    raise CommandError("Aucun port local libre")


def webkit():
    """Moteur web en X11 et GTK 3 : 4.1, ou 4.0 sur les anciennes distributions."""
    for v in ("4.1", "4.0"):
        try:
            gi.require_version("WebKit2", v)
            from gi.repository import WebKit2
            return WebKit2
        except (ValueError, ImportError):
            pass
    return None


class WebPane(Gtk.Box):
    def __init__(self, kit, url):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.view = v = kit.WebView()
        bar, address = Gtk.Box(spacing=4, margin=4), Gtk.Entry(hexpand=True)
        address.get_accessible().set_name("Adresse")
        for tip, name, f in (("Page précédente", "go-previous-symbolic", v.go_back), ("Page suivante", "go-next-symbolic", v.go_forward), ("Recharger", "view-refresh-symbolic", v.reload)):
            bar.add(ui.button("", tip=tip, name=name, action=f))
        bar.add(address)

        def go(e):
            try:
                v.load_uri(Session(kind="web", host=e.get_text().strip()).web_url())
            except Invalid as x:
                ui.error(x)
        address.connect("activate", go)
        v.connect("notify::uri", lambda *_: address.set_text(v.get_uri() or ""))
        self.pack_start(bar, False, False, 0)
        self.pack_start(v, True, True, 0)
        self.show_all()
        v.load_uri(url)


class Tab(Gtk.EventBox):
    def __init__(self, app, session):
        super().__init__()
        self.app, self.session, self.title, self.color, self.icon = app, session, session.title, session.color, art.session_icon(session)
        self.id = uuid.uuid4().hex[:4]
        self.running, self.refused, self.polling, self.generation = False, False, False, 0
        self.mux = self.files = self.dual = self.desktop = self.web = self.stats = self.macro = self.gateway = self.directory = self.old_files = None
        self.tunnels, self.stats_time, self.polled = [], 0, 0
        self.box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.add(self.box)
        self.name_bar = ui.cls(Gtk.Label(ellipsize=3), "pane-title")
        self.end_bar = ui.cls(Gtk.Box(spacing=8), "monitor")
        self.end_bar.pack_start(Gtk.Label(label="Session terminée (Entrée pour reconnecter)", xalign=0), True, True, 6)
        self.end_bar.add(ui.button("Reconnecter", action=self.reconnect, flat=False))
        self.message = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, valign=Gtk.Align.CENTER)
        self.box.pack_end(self.end_bar, False, False, 0)
        self.box.pack_end(self.name_bar, False, False, 0)
        self.new_terminal()
        self.box.show_all()
        self.show()
        for w in (self.name_bar, self.end_bar):
            w.hide()
            w.set_no_show_all(True)

    def new_terminal(self):
        self.term = t = Terminal()
        t.on_input = lambda d: self.app.input(d, self)
        t.on_enter = self.reconnect
        t.on_focus = lambda: self.app.focused_by_click(self)
        t.on_folder = self.folder_changed
        t.on_exit = lambda code: self.exited(t, code)
        t.vte.connect("window-title-changed", self.title_changed)
        self.box.pack_start(t, True, True, 0)

    @property
    def is_terminal(self):
        """Seuls ces onglets reçoivent MultiExec et les macros."""
        return not (self.desktop or self.web or self.dual)

    @property
    def unsent(self):
        return (self.files.unsent if self.files else []) + (self.old_files.unsent if self.old_files else [])

    def rename(self, name):
        self.title = name
        self.app.refresh_tabs()

    def title_changed(self, v):
        t = "".join(c for c in v.get_window_title() or "" if c.isprintable())[:120]
        if not self.session.name and t:
            self.rename(t)

    def folder_changed(self, path):
        if path != self.directory:
            self.directory = path
            if self.files and not self.dual and self.files.follow:
                self.files.open(path)

    def show_only(self, widget):
        for w in self.box.get_children():
            if w not in (self.name_bar, self.end_bar):
                w.set_visible(w is widget)

    def focus(self):
        if not isinstance(self.desktop, RDP):
            X.keys_to_window(self.get_toplevel())
        if self.desktop:
            self.desktop.focus()
        elif self.web:
            self.web.view.grab_focus()
        elif self.dual:
            self.dual.remote.view.grab_focus()
        else:
            self.term.vte.grab_focus()

    # Connexion

    def environment(self):
        env = dict(os.environ, TERM="xterm-256color", COLORTERM="truecolor", TERM_PROGRAM="Passerelle")
        env.setdefault("LANG", "C.UTF-8")
        env.pop("GDK_BACKEND", None) if self.app.forced_x11 else None
        return env

    def reconnect(self):
        if not self.running:
            self.start()
            self.app.refresh_tabs()
            self.focus()

    def start(self):
        s, self.generation = self.session, self.generation + 1
        ui.log(f"onglet {self.id} : ouverture {s.kind}")
        if self.files:
            self.old_files = self.files
        for w in (self.dual, self.desktop, self.web):
            if w:
                w.destroy()
        if self.gateway:  # le terminal Telnet redevient celui du tunnel
            self.term.stop()
            self.term.destroy()
            self.term, self.gateway = self.gateway, None
        self.files = self.dual = self.desktop = self.web = self.mux = self.stats = None
        self.tunnels = list(s.tunnels)
        self.end_bar.hide()
        self.show_only(self.term)
        self.running = True
        try:
            s.validate()
            log = self.open_log() if s.log else None
            self.connect_session(s, self.environment(), os.path.join(self.app.run_folder, uuid.uuid4().hex[:8]))
            if log and self.term.running:
                self.term.log = log
        except (Invalid, CommandError, OSError) as e:
            self.term.say(f"\r\n{e}")
            self.end()

    def connect_session(self, s, env, control):
        k = s.kind
        if k == "shell":
            shell = env.get("SHELL") or "/bin/sh"
            self.term.start([shell, "-l"] if not s.command else ["/bin/sh", "-c", s.command + '; exec "${SHELL:-/bin/sh}" -l'], env)
        elif k == "serial" or k == "telnet" and not s.uses_gateway:
            self.term.start([self.app.launcher, "--console", *s.console_args()], env)
        elif k == "mosh":
            if not shutil.which("mosh"):
                raise CommandError("Mosh n'est pas installé sur cet ordinateur. Installez le paquet « mosh ».")
            self.term.start(["mosh", *s.mosh_args(env.get("LC_ALL") or env.get("LC_CTYPE") or env["LANG"])], env)
        elif k == "web":
            kit = webkit()
            if kit:
                self.web = WebPane(kit, s.web_url())
                self.box.pack_start(self.web, True, True, 0)
                self.show_only(self.web)
            else:
                Gtk.show_uri_on_window(self.app.window, s.web_url(), Gdk.CURRENT_TIME)
                self.term.say("Page ouverte dans votre navigateur. Pour l'avoir dans un onglet, installez WebKitGTK (gir1.2-webkit2-4.1 sur Debian et Ubuntu).")
                self.end()
        elif k in ("ftp", "s3"):
            secret = "" if k == "ftp" and not s.user else self.saved_password()
            if secret is None:
                secret = ui.ask_secret(f"Connexion {KINDS[k]}", f"{'Clé secrète' if k == 's3' else 'Mot de passe'} de {s.user} sur {s.title}")
            if secret is None:
                raise CommandError("Connexion annulée.")
            self.open_dual(S3(s, secret) if k == "s3" else FTP(s, secret))
        elif s.uses_ssh:
            if s.savedPassword:
                env.update(askpass.environment(s, self.app.launcher, self.app.run_folder))
            self.term.start(["ssh", *s.ssh_args(control)], env)
            self.mux = Mux(control)
        elif s.uses_gateway:
            self.port = free_port(s)
            self.term.say(f"Ouverture du tunnel SSH vers {s.host} par {s.jumpHosts}…")
            self.term.start(["ssh", *s.gateway_args(control, self.port)], env)
            self.mux = Mux(control)
        else:
            self.open_desktop(None)

    def saved_password(self):
        return ui.password(self.session.id) if self.session.savedPassword and not self.refused else None

    def open_log(self):
        name = "".join("-" if c in "/:\0" else c for c in self.session.title)[:80]
        os.makedirs(ui.STATE, mode=0o700, exist_ok=True)
        path = os.path.join(ui.STATE, f"{name} {time.strftime('%Y-%m-%d %H.%M.%S')} {self.id}.log")
        return os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb")

    def open_dual(self, fs):
        self.dual = Dual(fs, self)
        self.adopt(self.dual.remote)
        self.box.pack_start(self.dual, True, True, 0)
        self.show_only(self.dual)

    def adopt(self, panel):
        if self.old_files:
            panel.adopt(self.old_files)
            self.old_files.close()
        self.files, self.old_files = panel, None

    def open_desktop(self, local):
        generation = self.generation

        def state(what, why):
            if generation != self.generation:
                return
            if what == "connected":
                self.desktop_note(None)
                if self.app.current is self:
                    self.focus()
                return
            ui.log(f"onglet {self.id} : bureau terminé")
            self.refused = "refus" in why
            if self.mux:
                self.mux = None
                self.term.stop()
            self.running = False
            self.show_message(f"Session {KINDS[self.session.kind]} terminée", why)
            self.app.refresh_tabs()
        self.desktop = d = (VNC if self.session.kind == "vnc" else RDP)(self.session, state)
        self.box.pack_start(d, True, True, 0)
        self.show_only(d)
        self.desktop_note(f"Connexion à {self.session.host}…")

        def go():
            if generation == self.generation and self.running and not d.closed:
                try:
                    d.start(self.saved_password(), local)
                except (CommandError, Invalid, OSError) as e:
                    d.stop()
                    state("ended", str(e))
            return False
        # La taille de l'onglet fixe la résolution demandée : attendre qu'il soit placé.
        GLib.timeout_add(250, go)

    def desktop_note(self, text):
        self.name_bar.set_text(text or self.title)
        self.name_bar.set_visible(bool(text) or self.app.split)

    def show_message(self, title, why):
        for w in self.message.get_children():
            w.destroy()
        if not self.message.get_parent():
            self.box.pack_start(self.message, True, True, 0)
        l = Gtk.Label()
        l.set_markup(f"<b>{GLib.markup_escape_text(title)}</b>")
        self.message.add(l)
        self.message.add(Gtk.Label(label=why, wrap=True, selectable=True, max_width_chars=60, justify=Gtk.Justification.CENTER))
        self.message.add(ui.button("Reconnecter", action=self.reconnect, flat=False))
        self.message.get_children()[-1].set_halign(Gtk.Align.CENTER)
        self.message.show_all()
        self.show_only(self.message)
        self.name_bar.set_visible(self.app.split)
        self.name_bar.set_text(self.title)

    def poll(self):
        """Chaque seconde, si l'onglet est affiché : attend la connexion, puis relève l'état du serveur."""
        if not self.running or not self.mux or self.polling:
            return
        mux, generation = self.mux, self.generation
        same = lambda: generation == self.generation and self.mux is mux and self.running
        if not self.files and not self.desktop and not self.gateway:
            self.polling = True

            def ready(ok):
                self.polling = False
                if ok and same():
                    self.connected()
            ui.background(mux.ready, ready)
        elif self.session.kind == "ssh" and ui.settings["monitoring"] and time.monotonic() - self.polled >= 3:
            self.polling, now = True, time.monotonic()
            old, seconds = self.stats, now - self.polled
            self.polled = now

            def show(st):
                self.polling = False
                if same():
                    self.stats = st
                    self.app.refresh_monitor()

            def failed(e):
                self.polling = False
            ui.background(lambda: mux.stats(old, seconds), show, failed)

    def connected(self):
        s = self.session
        try:
            if s.kind == "sftp":
                self.open_dual(self.mux)
            elif s.kind == "ssh":
                p = FilePanel(self.mux, self)
                p.follow_box.set_active(s.followFolder)
                self.adopt(p)
                if s.browser:
                    p.open(self.directory or "")
                self.app.files_ready(self)
            elif s.kind == "telnet":
                # Le tunnel occupe déjà le terminal : Telnet s'ouvre dans un second, qui le remplace à l'écran.
                self.gateway = self.term
                self.new_terminal()
                self.term.log, self.gateway.log = None, None
                self.show_only(self.term)
                self.term.start([self.app.launcher, "--console", *s.console_args(self.port)], self.environment())
                if s.log:
                    self.term.log = self.open_log()
                if self.app.current is self:
                    self.focus()
            else:
                self.open_desktop(self.port)
        except (CommandError, Invalid, OSError) as e:
            self.show_only(self.term)
            self.term.say(f"\r\n{e}")
        self.app.refresh_tabs()

    def exited(self, term, code):
        ui.log(f"onglet {self.id} : programme terminé, code {code}")
        if term is self.gateway:
            return self.term.stop() or self.end()
        if term is not self.term:
            return
        if self.gateway:
            self.gateway.stop()
        if self.desktop and not self.desktop.closed:
            self.desktop.stop()
            self.show_message("Tunnel SSH fermé", "La connexion à la passerelle s'est arrêtée.")
        self.end()

    def end(self):
        self.running, self.mux, self.stats = False, None, None
        if self.is_terminal:
            self.end_bar.show_all()
            self.end_bar.show()
        self.app.refresh_tabs()

    def stop(self):
        self.running, self.generation = False, self.generation + 1
        if self.desktop:
            self.desktop.stop()
        if self.web:
            self.web.view.stop_loading()
        for f in (self.files, self.old_files, self.dual and self.dual.local):
            if f:
                f.close()
        for t in (self.gateway, self.term):
            if t:
                t.stop()
