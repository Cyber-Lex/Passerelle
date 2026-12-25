"""Terminal d'un onglet : VTE pour l'affichage, pseudo-terminal géré ici pour la coloration, le journal, les macros et la saisie simultanée."""
import fcntl, os, re, shutil, signal, struct, subprocess, termios, threading, time

import gi

gi.require_version("Vte", "2.91")
from gi.repository import Gdk, GLib, Gtk, Pango, Vte

from . import art, ui
from .highlight import Stream

AUTO = "2B2B2B D0453F 3F9E4D B98A1C 3C7FD6 A658C4 2A9AA8 BFBFBF 7A7A7A EE6A62 5CC16B DDAE3A 64A2F0 C47FE0 4DBFCD F2F2F2"
SOLAR = "073642 DC322F 859900 B58900 268BD2 D33682 2AA198 EEE8D5 002B36 CB4B16 586E75 657B83 839496 6C71C4 93A1A1 FDF6E3"
# Fond, texte et 16 couleurs. Sans fond, le thème clair ou sombre décide.
SCHEMES = {
    "Automatique": ("", "", AUTO),
    "Solarized sombre": ("002B36", "839496", SOLAR),
    "Solarized clair": ("FDF6E3", "657B83", SOLAR),
    "Dracula": ("282A36", "F8F8F2", "21222C FF5555 50FA7B F1FA8C BD93F9 FF79C6 8BE9FD F8F8F2 6272A4 FF6E6E 69FF94 FFFFA5 D6ACFF FF92DF A4FFFF FFFFFF"),
    "Nord": ("2E3440", "D8DEE9", "3B4252 BF616A A3BE8C EBCB8B 81A1C1 B48EAD 88C0D0 E5E9F0 4C566A BF616A A3BE8C EBCB8B 81A1C1 B48EAD 8FBCBB ECEFF4"),
    "Gruvbox": ("282828", "EBDBB2", "282828 CC241D 98971A D79921 458588 B16286 689D6A A89984 928374 FB4934 B8BB26 FABD2F 83A598 D3869B 8EC07C EBDBB2"),
    "Noir et vert": ("000000", "33E05A", "000000 " + AUTO[7:]),
}


def rgba(h):
    c = Gdk.RGBA()
    c.parse("#" + h)
    return c


class Terminal(Gtk.Box):
    def __init__(self):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.vte = v = Vte.Terminal()
        v.set_mouse_autohide(True)
        v.set_audible_bell(False)
        v.set_allow_hyperlink(True)
        v.set_enable_sixel(True) if hasattr(v, "set_enable_sixel") else None
        self.stream = Stream(self.folder_changed, self.copy_remote)
        self.on_input = self.on_folder = self.on_exit = self.on_focus = self.on_enter = lambda *a: None
        self.process, self.master, self.log, self.typed = None, -1, None, False
        self.watch = self.out_watch = 0
        self.pending, self.size = bytearray(), (0, 0)
        row = Gtk.Box()
        row.pack_start(v, True, True, 0)
        row.pack_start(Gtk.Scrollbar(orientation=Gtk.Orientation.VERTICAL, adjustment=v.get_vadjustment()), False, False, 0)
        self.pack_start(row, True, True, 0)
        self.search_bar = None
        v.connect("commit", self.commit)
        v.connect_after("size-allocate", lambda *_: self.resize())
        v.connect("char-size-changed", lambda *_: self.resize())
        v.connect("button-press-event", self.clicked)
        v.connect("focus-in-event", lambda *_: self.on_focus() and False)
        self.style()
        self.show_all()

    def style(self):
        v, s = self.vte, ui.settings
        name = s["font"] or "Monospace"
        d = Pango.FontDescription(name)
        d.set_size(int(s["size"] * Pango.SCALE))
        v.set_font(d)
        v.set_scrollback_lines(s["scrollback"])
        v.set_cursor_shape({"bar": Vte.CursorShape.IBEAM, "underline": Vte.CursorShape.UNDERLINE}.get(s["cursor"], Vte.CursorShape.BLOCK))
        back, fore, ansi = SCHEMES.get(s["scheme"], SCHEMES["Automatique"])
        if not back:
            back, fore = ("1C1D20", "D6D7DB") if Gtk.Settings.get_default().props.gtk_application_prefer_dark_theme else ("FFFFFF", "26272B")
        v.set_colors(rgba(fore), rgba(back), [rgba(h) for h in ansi.split()])
        self.stream.enabled = s["highlight"]

    # Programme

    @property
    def running(self):
        return self.process is not None

    def start(self, args, env=None, cwd=None):
        self.stop()
        self.stream.__init__(self.folder_changed, self.copy_remote)
        self.stream.enabled = ui.settings["highlight"]
        master, slave = os.openpty()
        try:
            t = termios.tcgetattr(slave)
            t[0] |= termios.IUTF8 if hasattr(termios, "IUTF8") else 0x4000
            t[6][termios.VERASE] = b"\x7f"
            termios.tcsetattr(slave, termios.TCSANOW, t)
            os.set_blocking(master, False)
            cols, rows = self.vte.get_column_count(), self.vte.get_row_count()
            fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            self.size = (cols, rows)
            if not shutil.which(args[0], path=(env or os.environ).get("PATH")):
                raise FileNotFoundError(args[0])
            # « setsid -c » donne au programme son terminal, sans exécuter de code Python entre fork et exec.
            p = subprocess.Popen(["setsid", "-c", *args], stdin=slave, stdout=slave, stderr=slave, env=env, cwd=cwd or os.path.expanduser("~"))
        except OSError as e:
            os.close(master)
            self.say(f"Programme introuvable ou refusé : {e.filename or e}")
            self.on_exit(127)
            return
        finally:
            os.close(slave)
        self.process, self.master = p, master
        # Sous la priorité du dessin : un programme bavard ne fige pas la fenêtre.
        self.watch = GLib.unix_fd_add_full(GLib.PRIORITY_DEFAULT_IDLE, master, GLib.IOCondition.IN | GLib.IOCondition.HUP, self.readable)
        threading.Thread(target=lambda: GLib.idle_add(self.ended, p, p.wait()), daemon=True).start()

    def readable(self, fd, condition):
        if not self.read_once():
            self.watch = 0
            return False
        return True

    def read_once(self):
        try:
            d = os.read(self.master, 65536)
        except BlockingIOError:
            return True
        except OSError:
            return False
        if not d:
            return False
        if self.log:
            try:
                self.log.write(d)
                self.log.flush()
            except OSError as e:
                self.log = None
                self.say(f"\r\n[Journal interrompu : {e.strerror}]")
        self.vte.feed(self.stream.feed(d))
        return True

    def ended(self, p, code):
        if p is not self.process:
            return False
        for _ in range(64):  # ce qui reste dans le tube
            try:
                d = os.read(self.master, 65536)
            except OSError:
                break
            if not d:
                break
            if self.log:
                self.log.write(d)
            self.vte.feed(self.stream.feed(d))
        self.release()
        self.on_exit(code)
        return False

    def release(self):
        for w in (self.watch, self.out_watch):
            if w:
                GLib.source_remove(w)
        self.watch = self.out_watch = 0
        if self.master >= 0:
            os.close(self.master)
        self.process, self.master = None, -1
        self.pending.clear()
        if self.log:
            self.log.close()
            self.log = None

    def stop(self):
        p = self.process
        if not p:
            return
        self.release()

        def finish():  # d'abord poliment, puis de force
            for s in (signal.SIGHUP, signal.SIGTERM, signal.SIGKILL):
                try:
                    os.killpg(p.pid, s)
                except OSError:
                    pass
                try:
                    p.wait(2)
                    return
                except subprocess.TimeoutExpired:
                    pass
        threading.Thread(target=finish).start()

    # Saisie

    def commit(self, vte, text, size):
        """Frappes de l'utilisateur, et réponses automatiques du terminal, qui ne doivent partir qu'au programme de cet onglet."""
        d = text.encode("utf-8", "surrogateescape")
        e = Gtk.get_current_event()
        human = self.typed or (e and e.type in (Gdk.EventType.KEY_PRESS, Gdk.EventType.KEY_RELEASE))
        if not self.running:
            if human and "\r" in text:
                self.on_enter()
            return
        self.write(d)
        if human:
            self.on_input(d)

    def write(self, d):
        if self.master < 0:
            return
        self.pending += d
        if not self.out_watch:
            self.flush()

    def flush(self, *_):
        try:
            while self.pending:
                n = os.write(self.master, self.pending[:4096])
                del self.pending[:n]
        except BlockingIOError:
            if not self.out_watch:
                self.out_watch = GLib.unix_fd_add_full(GLib.PRIORITY_DEFAULT, self.master, GLib.IOCondition.OUT, self.flush)
            return True
        except OSError:
            self.pending.clear()
        self.out_watch = 0
        return False

    def resize(self):
        size = (self.vte.get_column_count(), self.vte.get_row_count())
        a = self.vte.get_allocation()
        if self.master >= 0 and size != self.size and a.width > 40 and a.height > 30:
            self.size = size
            fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", size[1], size[0], 0, 0))

    def say(self, text):
        self.vte.feed((text + "\r\n").encode())

    # Presse-papiers

    def copy_remote(self, text):
        Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).set_text(text, -1)

    def folder_changed(self, path):
        self.on_folder(path)

    def copy(self):
        if self.vte.get_has_selection():
            self.vte.copy_clipboard_format(Vte.Format.TEXT)

    def paste(self, selection=Gdk.SELECTION_CLIPBOARD):
        Gtk.Clipboard.get(selection).request_text(lambda c, t: self.paste_text(t) if t else None)

    def paste_text(self, t):
        n = len(t.strip("\r\n").splitlines())
        if n > 1 and not ui.confirm(f"Coller {n} lignes dans le terminal ?", t[:400], "Coller"):
            return
        self.typed = True
        try:
            if hasattr(self.vte, "paste_text"):
                self.vte.paste_text(t)
            else:
                self.commit(self.vte, t.replace("\r\n", "\r").replace("\n", "\r"), 0)
        finally:
            self.typed = False

    def clicked(self, w, e):
        if e.button == 2:
            self.paste(Gdk.SELECTION_PRIMARY)
            return True
        if e.button != 3:
            return False
        link = self.vte.hyperlink_check_event(e)
        return ui.popup(ui.menu(([("Ouvrir le lien", "🌍", lambda: open_link(link)), None] if link and link.startswith(("http://", "https://")) else []) + [
            ("Copier", "", self.copy if self.vte.get_has_selection() else None), ("Coller", "", self.paste), ("Tout sélectionner", "", self.vte.select_all), None,
            ("Rechercher…", "", self.find), ("Enregistrer la sortie…", "", self.save), ("Réinitialiser le terminal", "", lambda: self.vte.reset(True, False))]), e)

    def save(self, name="terminal"):
        path = ui.choose("Enregistrer la sortie", Gtk.FileChooserAction.SAVE, name=name.replace("/", "-") + ".txt")
        if path:
            from gi.repository import Gio
            try:
                f = Gio.File.new_for_path(path).replace(None, False, Gio.FileCreateFlags.PRIVATE, None)
                self.vte.write_contents_sync(f, Vte.WriteFlags.DEFAULT, None)
                f.close(None)
            except GLib.Error as e:
                ui.error(e.message)

    def find(self):
        if not self.search_bar:
            e = Gtk.SearchEntry(placeholder_text="Rechercher dans le terminal", hexpand=True)
            self.search_bar = b = Gtk.Box(spacing=4, margin=4)
            b.add(e)
            b.add(ui.button("", tip="Précédent", name="go-up-symbolic", action=self.vte.search_find_previous))
            b.add(ui.button("", tip="Suivant", name="go-down-symbolic", action=self.vte.search_find_next))
            b.add(ui.button("", tip="Fermer", name="window-close-symbolic", action=self.close_find))

            def changed(*_):
                t = e.get_text()
                # 0x400 : PCRE2_MULTILINE, exigé par VTE ; 8 : sans distinguer les majuscules.
                self.vte.search_set_regex(Vte.Regex.new_for_search(re.escape(t), -1, 0x400 | 8) if t else None, 0)
                self.vte.search_set_wrap_around(True)
                t and self.vte.search_find_previous()
            e.connect("search-changed", changed)
            e.connect("activate", lambda *_: self.vte.search_find_previous())
            e.connect("stop-search", lambda *_: self.close_find())
            self.pack_start(b, False, False, 0)
            self.search_bar.entry = e
        self.search_bar.show_all()
        self.search_bar.entry.grab_focus()

    def close_find(self):
        self.search_bar.hide()
        self.vte.grab_focus()


def open_link(uri):
    Gtk.show_uri_on_window(ui.window(), uri, Gdk.CURRENT_TIME)
