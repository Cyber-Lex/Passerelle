"""Bureaux distants dans un onglet : VNC par gtk-vnc, RDP par FreeRDP (xfreerdp) affiché dans une fenêtre fille."""
import ctypes, ctypes.util, os, re, select, shutil, signal, subprocess, threading

import gi
from gi.repository import Gdk, GLib, Gtk

from . import ui
from .files import CommandError
from .session import PORTS


class VNC(Gtk.Box):
    def __init__(self, s, on_state):
        try:
            gi.require_version("GtkVnc", "2.0")
            from gi.repository import GtkVnc
        except (ValueError, ImportError):
            raise CommandError("Le client VNC manque. Installez le paquet gir1.2-gtk-vnc-2.0 (Debian, Ubuntu), gtk-vnc2 (Fedora), typelib-1_0-GtkVnc-2_0 (openSUSE) ou gtk-vnc (Arch, Alpine).")
        super().__init__()
        self.api, self.s, self.on_state, self.closed, self.why, self.tried = GtkVnc, s, on_state, False, "", False
        self.vnc = v = GtkVnc.Display()
        v.set_scaling(True)
        v.set_pointer_local(True)
        v.set_read_only(s.viewOnly)
        v.set_keyboard_grab(False)
        v.set_pointer_grab(False)
        for m in ("set_allow_resize", "set_smoothing"):
            hasattr(v, m) and getattr(v, m)(True)
        self.pack_start(v, True, True, 0)
        v.connect("vnc-initialized", lambda *_: self.on_state("connected", ""))
        v.connect("vnc-auth-credential", self.credentials)
        v.connect("vnc-auth-failure", lambda _, why="": self.note(f"Mot de passe refusé. {why}"))
        v.connect("vnc-auth-unsupported", lambda *_: self.note("Authentification VNC non prise en charge par ce serveur."))
        v.connect("vnc-disconnected", lambda *_: self.finish())
        try:
            v.connect("vnc-error", lambda _, why: self.note(why))
        except TypeError:  # absent des anciennes versions
            pass
        if s.clipboard:
            v.connect("vnc-server-cut-text", self.received)
            v.connect("focus-in-event", lambda *_: self.push() and False)
        self.show_all()

    def start(self, password, local=None):
        self.password = password
        self.vnc.open_host("127.0.0.1" if local else self.s.host, str(local or self.s.port or PORTS["vnc"]))

    def note(self, why):
        self.why = self.why or why.strip()

    def finish(self):
        if not self.closed:
            self.closed = True
            self.on_state("ended", self.why or "Connexion fermée.")

    def credentials(self, v, wanted):
        C = self.api.DisplayCredential
        kinds = [wanted.get_nth(i) for i in range(wanted.n_values)]
        user, secret = self.s.user, self.password
        if C.PASSWORD in kinds and (secret is None or self.tried or (C.USERNAME in kinds and not user)):
            # Laisse finir le signal avant d'ouvrir une boîte de dialogue.
            GLib.idle_add(self.ask, kinds)
            return
        self.tried = True
        self.answer(kinds, user, secret or "")

    def ask(self, kinds):
        C = self.api.DisplayCredential
        r = ui.ask("Connexion VNC", [("Utilisateur", self.s.user, False)] * (C.USERNAME in kinds) + [("Mot de passe", "", True)], "Se connecter", f"Mot de passe de {self.s.title}")
        if self.closed:
            return
        if r is None:
            self.note("Connexion annulée.")
            self.vnc.close()
        else:
            self.answer(kinds, r[0] if C.USERNAME in kinds else "", r[-1])

    def answer(self, kinds, user, secret):
        C = self.api.DisplayCredential
        for k in kinds:
            v = {C.PASSWORD: secret, C.USERNAME: user, C.CLIENTNAME: "passerelle"}.get(k)
            if v is None or self.vnc.set_credential(k, v):
                self.note("Identifiants refusés.")
                self.vnc.close()
                return

    # shortcut: gtk-vnc ne transmet que le Latin-1 ; à revoir s'il publie le presse-papiers étendu.
    def push(self):
        t = None if self.closed else Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_text()
        if t and t != getattr(self, "last", None) and self.vnc.is_open():
            self.last = t
            self.vnc.client_cut_text(t.encode("latin-1", "replace").decode("latin-1"))

    def received(self, v, text):
        self.last = text
        Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).set_text(text, -1)

    def cad(self):
        self.vnc.send_keys([Gdk.KEY_Control_L, Gdk.KEY_Alt_L, Gdk.KEY_Delete])

    def focus(self):
        self.vnc.grab_focus()

    def stop(self):
        if not self.closed:
            self.closed = True
            self.vnc.close()


class X:
    """Le strict nécessaire de Xlib : trouver la fenêtre de FreeRDP, lui donner la taille de l'onglet et le clavier."""
    lib = display = None

    @classmethod
    def open(cls):
        if cls.display:
            return True
        name = ctypes.util.find_library("X11") or "libX11.so.6"
        try:
            l = ctypes.CDLL(name)
        except OSError:
            return False
        W, D, I, U = ctypes.c_ulong, ctypes.c_void_p, ctypes.c_int, ctypes.c_uint
        l.XOpenDisplay.restype, l.XOpenDisplay.argtypes = D, [ctypes.c_char_p]
        l.XQueryTree.argtypes = [D, W, ctypes.POINTER(W), ctypes.POINTER(W), ctypes.POINTER(ctypes.POINTER(W)), ctypes.POINTER(U)]
        l.XMoveResizeWindow.argtypes, l.XSetInputFocus.argtypes = [D, W, I, I, U, U], [D, W, I, W]
        l.XReparentWindow.argtypes, l.XMapWindow.argtypes, l.XUnmapWindow.argtypes = [D, W, W, I, I], [D, W], [D, W]
        P = ctypes.POINTER(W)
        l.XGetInputFocus.argtypes, l.XQueryPointer.argtypes = [D, P, ctypes.POINTER(I)], [D, W, P, P] + [ctypes.POINTER(I)] * 4 + [ctypes.POINTER(U)]
        l.XDefaultRootWindow.argtypes, l.XDefaultRootWindow.restype = [D], W
        l.XFlush.argtypes, l.XFree.argtypes, l.XSync.argtypes = [D], [D], [D, I]
        # Une fenêtre peut disparaître à tout moment : sans ce gestionnaire, Xlib arrêterait l'application.
        cls.handler = ctypes.CFUNCTYPE(I, D, D)(lambda *a: 0)
        l.XSetErrorHandler.argtypes = [ctypes.c_void_p]
        l.XPending.argtypes, l.XNextEvent.argtypes = [D], [D, D]
        l.XInternAtom.argtypes, l.XInternAtom.restype = [D, ctypes.c_char_p, I], W
        l.XSendEvent.argtypes = [D, W, I, ctypes.c_long, D]
        cls.lib, cls.display = l, l.XOpenDisplay(None)
        if cls.display:
            cls.listen()
        return bool(cls.display)

    @classmethod
    def listen(cls):
        """Écoute les clics de souris (XInput2, évènements bruts) : ceux faits dans FreeRDP n'arrivent jamais à GTK."""
        class Mask(ctypes.Structure):
            _fields_ = [("device", ctypes.c_int), ("size", ctypes.c_int), ("mask", ctypes.c_char_p)]
        try:
            xi = ctypes.CDLL(ctypes.util.find_library("Xi") or "libXi.so.6")
        except OSError:
            return
        a, b = ctypes.c_int(2), ctypes.c_int(2)
        xi.XIQueryVersion.argtypes = [ctypes.c_void_p] * 3
        xi.XISelectEvents.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_void_p, ctypes.c_int]
        if xi.XIQueryVersion(cls.display, ctypes.addressof(a), ctypes.addressof(b)) == 0:
            m = Mask(1, 2, bytes([0, 1 << 7]))      # tous les pointeurs ; XI_RawButtonPress = 15
            xi.XISelectEvents(cls.display, cls.lib.XDefaultRootWindow(cls.display), ctypes.addressof(m), 1)
            cls.lib.XFlush(cls.display)

    clicks = 0

    @classmethod
    def count_clicks(cls):
        event = ctypes.create_string_buffer(192)
        while cls.lib.XPending(cls.display):
            cls.lib.XNextEvent(cls.display, event)
            cls.clicks += ctypes.c_int.from_buffer(event).value == 35      # GenericEvent
        return cls.clicks

    @classmethod
    def keys_to_window(cls, top):
        """Reprend le clavier à FreeRDP pour une de nos fenêtres, si elle le contient. ICCCM, WM_TAKE_FOCUS : GTK le donne à son propre récepteur.
        Le donner à la fenêtre entière ne suffit pas : X enverrait alors les touches à ce qui est sous la souris."""
        if not cls.display or not isinstance(top, Gtk.Window) or not top.get_window():
            return
        xid, w = top.get_window().get_xid(), cls.focused()
        for _ in range(4):
            if w in (0, 1, xid):
                break
            w = cls.parent(w)
        if w != xid:
            return

        class Message(ctypes.Structure):
            _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("sent", ctypes.c_int), ("display", ctypes.c_void_p), ("window", ctypes.c_ulong),
                        ("kind", ctypes.c_ulong), ("format", ctypes.c_int), ("data", ctypes.c_long * 5), ("rest", ctypes.c_long * 12)]
        atom = lambda n: cls.lib.XInternAtom(cls.display, n, 0)
        m = Message(33, 0, 1, cls.display, xid, atom(b"WM_PROTOCOLS"), 32, (ctypes.c_long * 5)(atom(b"WM_TAKE_FOCUS"), 0))
        cls.call("XSendEvent", xid, 0, 0, ctypes.addressof(m))

    @classmethod
    def call(cls, name, *a):
        """Le gestionnaire d'erreurs est commun avec GDK : on ne le remplace que pendant l'appel."""
        cls.lib.XSetErrorHandler.restype = ctypes.c_void_p
        old = cls.lib.XSetErrorHandler(ctypes.cast(cls.handler, ctypes.c_void_p))
        try:
            return getattr(cls.lib, name)(cls.display, *a), cls.lib.XSync(cls.display, 0)
        finally:
            cls.lib.XSetErrorHandler(old)

    @classmethod
    def child(cls, parent):
        r, p, kids, n = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.POINTER(ctypes.c_ulong)(), ctypes.c_uint()
        cls.call("XQueryTree", parent, ctypes.byref(r), ctypes.byref(p), ctypes.byref(kids), ctypes.byref(n))
        out = kids[n.value - 1] if n.value else 0
        if kids:
            cls.lib.XFree(kids)
        return out

    @classmethod
    def focused(cls):
        w, r = ctypes.c_ulong(), ctypes.c_int()
        cls.call("XGetInputFocus", ctypes.byref(w), ctypes.byref(r))
        return w.value

    @classmethod
    def parent(cls, w):
        r, p, kids, n = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.POINTER(ctypes.c_ulong)(), ctypes.c_uint()
        cls.call("XQueryTree", w, ctypes.byref(r), ctypes.byref(p), ctypes.byref(kids), ctypes.byref(n))
        if kids:
            cls.lib.XFree(kids)
        return p.value

    @classmethod
    def under_pointer(cls, w):
        """Fenêtre enfant de w réellement sous la souris, ou 0."""
        a, b, m = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.c_uint()
        v = [ctypes.c_int() for _ in range(4)]
        cls.call("XQueryPointer", w, ctypes.byref(a), ctypes.byref(b), *map(ctypes.byref, v), ctypes.byref(m))
        return b.value


def freerdp():
    """(programme, version majeure)"""
    for name in ("xfreerdp3", "xfreerdp"):
        path = shutil.which(name)
        if path:
            out = subprocess.run([path, "/version"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.decode("utf-8", "replace")
            m = re.search(r"version (\d+)\.", out)
            return path, int(m[1]) if m else 2
    raise CommandError("Le client RDP manque. Installez le paquet freerdp3-x11 (ou freerdp2-x11) sur Debian et Ubuntu, freerdp ailleurs.")


REASONS = [("LOGON_FAILURE", "Identifiants refusés."), ("AUTHENTICATION_FAILED", "Identifiants refusés."), ("ACCOUNT_LOCKED", "Compte verrouillé."), ("PASSWORD_EXPIRED", "Mot de passe expiré."), ("PASSWORD_MUST_CHANGE", "Le mot de passe doit être changé."),
           ("DNS_NAME_NOT_FOUND", "Nom de serveur introuvable."), ("DNS_ERROR", "Nom de serveur introuvable."), ("CONNECT_FAILED", "Serveur injoignable."), ("CONNECT_TRANSPORT_FAILED", "Serveur injoignable, ou connexion refusée."),
           ("SECURITY_NEGO", "Le serveur exige un autre type de sécurité. Vérifiez l'option « Authentification réseau (NLA) »."), ("TLS_CONNECT_FAILED", "La connexion chiffrée a échoué."), ("ACTIVATION_TIMEOUT", "Le serveur ne répond plus."),
           ("INSUFFICIENT_PRIVILEGES", "Ce compte n'a pas le droit d'ouvrir une session à distance."), ("CONNECT_CANCELLED", "Connexion annulée.")]


class RDP(Gtk.Box):
    """FreeRDP pose ses questions (mot de passe, certificat) sur un pseudo-terminal, jamais montré : on y répond d'ici."""

    def __init__(self, s, on_state):
        super().__init__()
        self.exe, self.version = freerdp()
        if not hasattr(Gdk.Display.get_default(), "get_xdisplay") and "X11" not in type(Gdk.Display.get_default()).__name__ or not X.open():
            raise CommandError("RDP demande un affichage X11 ou XWayland, absent de cette session.")
        self.s, self.on_state, self.closed, self.process, self.output, self.refused = s, on_state, False, None, "", False
        self.connected = False
        self.area = a = Gtk.DrawingArea(can_focus=True)
        self.parked = 0
        a.connect("realize", self.realized)
        a.connect("unrealize", self.park)
        a.connect("size-allocate", lambda *_: self.fit())
        a.add_events(Gdk.EventMask.ENTER_NOTIFY_MASK)
        self.pack_start(a, True, True, 0)
        self.show_all()

    def park(self, *_):
        """L'onglet change de fenêtre : celle de FreeRDP attend à l'abri, sinon X la détruirait avec son parent."""
        self.parked, self.window_had_keys = X.child(self.xid) if self.process else 0, False
        if self.parked:
            X.call("XUnmapWindow", self.parked)
            X.call("XReparentWindow", self.parked, X.lib.XDefaultRootWindow(X.display), 0, 0)

    def realized(self, a):
        a.get_window().ensure_native()
        Gdk.Display.get_default().sync()     # X ne connaît la nouvelle zone qu'après cela, et nous lui parlons par une autre connexion
        self.xid = a.get_window().get_xid()
        if self.parked:
            X.call("XReparentWindow", self.parked, self.xid, 0, 0)
            X.call("XMapWindow", self.parked)
            self.parked = 0
            GLib.idle_add(self.fit)
            GLib.idle_add(self.focus)

    def start(self, password, local=None):
        self.password, self.secret_used = password, False
        if not self.s.user:
            r = ui.ask("Connexion RDP", [("Utilisateur", "", False), ("Mot de passe", "", True)], "Se connecter", f"Bureau de {self.s.title}")
            if not r or not r[0]:
                return self.finish("Connexion annulée.")
            self.s, self.password = self.s.copy(user=r[0]), r[1]
        self.area.get_window().ensure_native()
        a, k = self.area.get_allocation(), self.get_scale_factor()
        args = [self.exe, *self.s.rdp_args(a.width * k, a.height * k, k * 100, local, self.version), f"/parent-window:{self.xid}", "/log-level:WARN"]
        master, slave = os.openpty()
        self.process = p = subprocess.Popen(["setsid", "-c", *args], stdin=slave, stdout=slave, stderr=slave, env=dict(os.environ, LC_ALL="C.UTF-8", TERM="dumb"))
        os.close(slave)
        threading.Thread(target=self.converse, args=(p, master), daemon=True).start()
        GLib.timeout_add(300, self.fit)
        self.window_had_keys, self.clicks = False, X.count_clicks()
        GLib.timeout_add(100, self.follow_keys)

    def follow_keys(self):
        """Un clic dans le bureau lui donne le clavier. Le gestionnaire de fenêtres peut le reprendre aussitôt pour notre fenêtre : le rendre encore.
        Seulement au moment d'un clic ou d'un changement : déplacer la souris pendant une frappe ailleurs ne doit rien voler.
        shortcut: regarde dix fois par seconde, à remplacer par une attente d'évènements X si un délai se remarque."""
        if self.closed or not self.process:
            return False
        n = X.count_clicks()
        if self.connected and self.area.get_mapped():
            top, f = self.get_toplevel().get_window().get_xid(), X.focused()
            ours = f == top or f > 1 and f != self.xid and X.parent(f) == top
            if ours and (n != self.clicks or not self.window_had_keys) and X.under_pointer(self.xid):
                self.focus()
                ours = False
            self.window_had_keys = ours
        else:
            self.window_had_keys = False
        self.clicks = n
        return True

    def converse(self, p, fd):
        seen, text = 0, ""
        while True:
            try:
                d = os.read(fd, 8192)
            except OSError:
                break
            if not d:
                break
            text += d.decode("utf-8", "replace")
            ask = re.search(r"(?:\(Y/T/N\)|(?i:gatewaypassword|password|passwort|domain|username|user name)\s*:)\s*$", text[seen:])
            if ask:
                answer = ui.on_main(lambda q=text[seen:]: None if self.closed else self.answer(q))
                seen = len(text)
                if answer is None:
                    p.terminate()
                else:
                    os.write(fd, answer.encode() + b"\n")
            if len(text) > 100000:
                text, seen = text[-20000:], max(0, seen - len(text) + 20000)
        code = p.wait()
        os.close(fd)
        GLib.idle_add(self.exited, code, text)

    def answer(self, question):
        if "(Y/T/N)" in question:
            detail = "\n".join(l.strip() for l in question.splitlines() if re.search(r"(?i)common name|subject|issuer|thumbprint|fingerprint|valid", l))
            changed = "changed" in question.lower() or "mismatch" in question.lower() or "DOES NOT MATCH" in question.upper()
            title = "Le certificat du serveur a changé" if changed else "Certificat inconnu"
            r = ui.confirm(title, (f"Attention : ce n'est peut-être pas le même serveur.\n\n" if changed else "") + f"{self.s.host} présente ce certificat :\n\n{detail}", "Faire confiance", danger=changed)
            return "Y" if r else "N"
        last = question.strip().splitlines()[-1].lower()
        if "domain" in last:
            return ""
        if "user" in last:
            return self.s.user
        if "gateway" not in last and self.password is not None and not self.secret_used:
            self.secret_used = True
            return self.password
        r = ui.ask("Connexion RDP", [("Mot de passe", "", True)], "Se connecter", f"Mot de passe de la passerelle {self.s.gateway}" if "gateway" in last else f"Mot de passe de {self.s.user} sur {self.s.title}")
        return r[0] if r else None

    def fit(self):
        """La fenêtre de FreeRDP prend toute la place ; son écran suit (résolution dynamique)."""
        if self.closed or not self.process or not self.area.get_realized():
            return False
        w = X.child(self.xid)
        if not w:
            return True
        a, k = self.area.get_allocation(), self.get_scale_factor()
        if not self.connected:
            self.connected = True
            self.on_state("connected", "")
            self.focus()
        # Une résolution fixe garde sa taille, au centre.
        if self.s.resolution:
            rw, rh = map(int, self.s.resolution.split("x"))
            X.call("XMoveResizeWindow", w, max(0, (a.width * k - rw) // 2), max(0, (a.height * k - rh) // 2), rw, rh)
        else:
            X.call("XMoveResizeWindow", w, 0, 0, max(1, a.width * k), max(1, a.height * k))
        return False

    def focus(self):
        w = X.child(self.xid) if self.process and not self.closed else 0
        if w:
            X.call("XSetInputFocus", w, 2, 0)

    def exited(self, code, text):
        why = next((m for k, m in REASONS if k in text), "")
        self.refused = "refusés" in why
        if not why and not self.connected:
            tail = [l for l in text.splitlines() if "ERROR" in l]
            why = "La connexion a échoué. " + (re.sub(r"^\[.*?\]\s*", "", tail[-1])[:300] if tail else f"Code {code}.")
        self.finish(why or "Session terminée.")
        return False

    def finish(self, why):
        self.process = None
        if not self.closed:
            self.closed = True
            self.on_state("ended", why)

    def cad(self):
        ui.error("Dans la fenêtre du bureau distant, tapez Ctrl + Alt + Fin : Windows le lit comme Ctrl + Alt + Suppr.", "Ctrl + Alt + Suppr")

    def stop(self):
        self.closed = True
        p = self.process
        if p:
            self.process = None
            p.terminate()
            threading.Thread(target=lambda: _reap(p)).start()


def _reap(p):
    try:
        p.wait(4)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
