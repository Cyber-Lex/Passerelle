"""Fenêtre principale : ruban, barre latérale, onglets, volets, accueil et palette."""
import json, os, re, shlex, shutil, sys, tempfile, uuid

from gi.repository import Gdk, GdkPixbuf, Gio, GLib, GObject, Gtk

from . import VERSION, art, editor, imports, ui
from .files import CommandError, natural
from .netwindow import NetworkWindow
from .session import KINDS, Invalid, Session, Store, export, fuzzy, new_id, read_export
from .tab import Tab

HERE = os.path.dirname(os.path.abspath(__file__))
TOOLS = [("Générateur de clés SSH", "🔑", "ssh-keygen -t ed25519"), ("Clés de l'agent SSH", "🗝️", "ssh-add -l"), ("Ports réseau ouverts", "🚪", "ss -tlnp || netstat -tlnp"), ("Processus", "📈", "top"),
         ("Interfaces réseau", "🌐", "ip address || ifconfig -a"), ("Matériel et système", "💻", "uname -a; cat /etc/os-release; lscpu 2>/dev/null; free -h; lsblk 2>/dev/null; df -h"),
         ("Table ASCII", "🔤", "man ascii || python3 -c \"[print(*(f'{i:3} {i:02x} {chr(i) if 32<=i<127 else chr(183)}' for i in range(r,128,16)),sep='   ') for r in range(16)]\"")]
LAYOUTS = [("Un volet", 1), ("Deux colonnes", 2), ("Deux lignes", 2), ("Quatre volets", 4)]


class App(Gtk.Application):
    def __init__(self, launcher, forced_x11):
        super().__init__(application_id=ui.APP_ID, flags=Gio.ApplicationFlags.FLAGS_NONE)
        self.launcher, self.forced_x11, self.window = launcher, forced_x11, None
        self.tabs, self.panes, self.detached, self.current, self.layout, self.broadcast = [], [], {}, None, 0, False
        self.ratio, self.section, self.search = [0.5, 0.5], "sessions", ""
        self.sessions, self.macros, self.read_only, self.macros_read_only = [], [], False, False
        self.collapsed, self.desktop_focus = set(), False

    @property
    def split(self):
        return len(self.panes) > 1

    def do_activate(self):
        if self.window:
            return self.window.present()
        self.run_folder = tempfile.mkdtemp(prefix="psl-", dir="/tmp")  # chemin court : un socket Unix est limité à 108 octets
        self.store = Store(os.path.join(ui.CONFIG, "sessions.json"), os.path.join(ui.DATA, "copies"))
        self.macro_store = Store(os.path.join(ui.CONFIG, "macros.json"))
        ui.load_style()
        problems = []
        try:
            self.sessions = [Session.read(d) for d in self.store.load()]
        except (OSError, ValueError, TypeError, KeyError) as e:
            self.read_only = True  # ne jamais écraser un fichier qu'on n'a pas su relire
            problems.append(f"Sessions illisibles, enregistrement désactivé : {self.store.path}\n{e}")
        try:
            self.macros = [{"id": str(m["id"]), "name": str(m["name"]), "text": str(m["text"])} for m in self.macro_store.load()]
        except (OSError, ValueError, TypeError, KeyError) as e:
            self.macros_read_only = True
            problems.append(f"Macros illisibles : {e}")
        self.crashed = self.mark_running()
        self.previous = list(ui.settings["open"])
        ui.log(f"Passerelle {VERSION}, GTK {Gtk.get_major_version()}.{Gtk.get_minor_version()}")
        self.build()
        self.window.present()
        GLib.timeout_add(1000, self.tick)
        GObject.add_emission_hook(Gtk.Widget, "button-press-event", self.any_click)
        for p in problems:
            ui.error(p)

    def mark_running(self):
        """Vrai si la dernière exécution ne s'est pas terminée normalement."""
        self.mark = os.path.join(ui.STATE, "en-cours")
        os.makedirs(ui.STATE, mode=0o700, exist_ok=True)
        try:
            with open(self.mark) as f:
                old = int(f.read() or 0)
            crashed = not os.path.exists(f"/proc/{old}")
        except (OSError, ValueError):
            crashed = False
        with open(self.mark, "w") as f:
            f.write(str(os.getpid()))
        return crashed

    def tick(self):
        for t in self.tabs:
            if t in self.panes or t in self.detached:
                t.poll()
        return True

    # Vue

    def build(self):
        w = self.window = Gtk.ApplicationWindow(application=self, title="Passerelle")
        icon = os.path.join(HERE, "passerelle.png")
        if os.path.exists(icon):
            Gtk.Window.set_default_icon_from_file(icon)
        size = ui.settings["window"]
        w.set_default_size(*(size if len(size) == 2 and all(type(v) is int and 400 <= v < 10000 for v in size) else (1180, 768)))
        w.connect("delete-event", lambda *_: not self.quit_all())
        w.connect("key-press-event", self.key)
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        w.add(root)
        root.pack_start(self.ribbon(), False, False, 0)
        middle = Gtk.Box()
        root.pack_start(middle, True, True, 0)
        middle.pack_start(self.rail(), False, False, 0)
        self.paned = Gtk.Paned(wide_handle=True)
        middle.pack_start(self.paned, True, True, 0)
        self.side = ui.cls(Gtk.Box(orientation=Gtk.Orientation.VERTICAL), "card")
        self.paned.pack1(self.side, False, False)
        self.paned.set_position(max(180, min(ui.settings["width"], 600)))
        quick = Gtk.Entry(placeholder_text="Connexion rapide…", margin=7, primary_icon_name="network-server-symbolic", tooltip_text="utilisateur@hôte:port")
        quick.get_accessible().set_name("Connexion rapide SSH")
        quick.connect("activate", lambda e: e.get_text().strip() and (self.quick_connect(e.get_text()), e.set_text("")))
        self.side.pack_start(quick, False, False, 0)
        self.side_body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.side.pack_start(self.side_body, True, True, 0)
        right = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.paned.pack2(right, True, False)
        strip = Gtk.ScrolledWindow(vscrollbar_policy=Gtk.PolicyType.NEVER, hscrollbar_policy=Gtk.PolicyType.EXTERNAL)
        self.strip = ui.cls(Gtk.Box(spacing=4, margin_start=2), "tabs")
        strip.add(self.strip)
        strip.add_events(Gdk.EventMask.SCROLL_MASK)
        strip.connect("scroll-event", self.scroll_tabs)
        self.strip_view = strip
        right.pack_start(strip, False, False, 0)
        card = ui.cls(Gtk.Box(orientation=Gtk.Orientation.VERTICAL), "card")
        right.pack_start(card, True, True, 0)
        self.multi_bar = ui.cls(Gtk.Box(spacing=8), "on", "monitor")
        card.pack_start(self.multi_bar, False, False, 0)
        # Les onglets ne changent jamais de parent : un bureau distant ne survivrait pas à la perte de sa fenêtre.
        self.board = Gtk.Overlay()
        self.board.add(Gtk.Box())
        self.home = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
        self.board.add_overlay(self.home)
        self.board.connect("get-child-position", self.place)
        self.handles = [self.handle(0), self.handle(1)]
        card.pack_start(self.board, True, True, 0)
        self.monitor = ui.cls(Gtk.Box(spacing=0), "monitor")
        card.pack_start(self.monitor, False, False, 0)
        root.show_all()
        self.side.set_visible(ui.settings["sidebar"])
        self.show_section(self.section)
        self.refresh_tabs()

    def ribbon(self):
        r = ui.cls(Gtk.Box(spacing=1), "ribbon")

        def add(label, spec, action, tip="", end=False):
            b = Gtk.Button(relief=Gtk.ReliefStyle.NONE, tooltip_text=tip or label)
            col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
            col.add(art.icon(spec, 32))
            col.add(Gtk.Label(label=label))
            b.add(col)
            b.get_accessible().set_name(label)
            b.connect("clicked", lambda b: action(b))
            (r.pack_end if end else r.pack_start)(b, False, False, 0)
            return b

        def drop(items):
            return lambda b: ui.popup(ui.menu(items()), widget=b)
        sep = lambda: r.pack_start(Gtk.Separator(orientation=Gtk.Orientation.VERTICAL, margin=6), False, False, 0)
        add("Session", "écran bleu+#plus vert", lambda b: self.edit(Session()), "Nouvelle session distante (Ctrl+Maj+N)")
        add("Serveurs", "🗄️", drop(self.server_items))
        add("Outils", "🧰", drop(self.tool_items))
        add("Sessions", "⭐", drop(self.session_items))
        sep()
        add("Affichage", "🔎", drop(lambda: [("Barre latérale", "", self.toggle_side), ("Agrandir le texte", "", lambda: self.zoom(1)), ("Réduire le texte", "", lambda: self.zoom(-1)),
                                            ("Basculer thème clair / sombre", "", self.flip_theme), ("Plein écran (F11)", "", self.full_screen)]))
        add("Diviser", "#square.split.2x2.fill violet", drop(lambda: [(n, "", lambda i=i: self.set_layout(i)) for i, (n, _) in enumerate(LAYOUTS)]))
        self.multi = add("MultiExec", "🔱", lambda b: self.set_broadcast(not self.broadcast), "Envoyer la saisie à tous les terminaux visibles")
        add("Rechercher", "#magnifyingglass bleu", lambda b: self.palette(), "Palette de commandes (Ctrl+Maj+P)")
        add("Tunnels", "🚇", lambda b: editor.Tunnels(self), "Tunnels SSH")
        sep()
        add("Réglages", "⚙️", lambda b: editor.SettingsDialog(self))
        add("Quitter", "#power rouge", lambda b: self.quit_all() and self.window.destroy(), "Quitter Passerelle", True)
        # Le ruban défile si la fenêtre est étroite.
        s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.EXTERNAL, vscrollbar_policy=Gtk.PolicyType.NEVER)
        s.add(r)
        return s

    def rail(self):
        r = ui.cls(Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3), "rail")
        self.rail_buttons = {}
        for key, label, spec in (("sessions", "Sessions", "⭐"), ("tools", "Outils", "🧰"), ("macros", "Macros", "🎬"), ("files", "Sftp", "dossier+🌐")):
            b = Gtk.ToggleButton(relief=Gtk.ReliefStyle.NONE)
            col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=5)
            col.add(art.icon(spec, 18))
            col.add(ui.cls(Gtk.Label(label=label, angle=90), "small"))
            b.add(col)
            b.get_accessible().set_name(label)
            b.connect("clicked", lambda b, key=key: self.rail_clicked(key))
            r.add(b)
            self.rail_buttons[key] = b
        return r

    def rail_clicked(self, key):
        if getattr(self, "setting_rail", False):
            return
        if key == self.section and self.side.get_visible():
            self.toggle_side()
        else:
            self.side.show()
            self.show_section(key)

    def toggle_side(self):
        self.side.set_visible(not self.side.get_visible())
        ui.settings.put(sidebar=self.side.get_visible())
        self.mark_rail()

    def mark_rail(self):
        self.setting_rail = True
        for k, b in self.rail_buttons.items():
            b.set_active(k == self.section and self.side.get_visible())
        self.setting_rail = False

    def show_section(self, key):
        self.section = key
        for w in self.side_body.get_children():
            self.side_body.remove(w)
        self.mark_rail()
        {"sessions": self.show_tree, "tools": self.show_tools, "macros": self.show_macros, "files": self.show_files}[key]()

    def row_button(self, box, label, spec, action, menu=None):
        b = ui.button(label, spec, action=action)
        b.set_halign(Gtk.Align.FILL)
        if menu:
            b.connect("button-press-event", lambda w, e: e.button == 3 and ui.popup(ui.menu(menu()), e))
        box.add(b)

    def scrolled(self, w):
        s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
        s.add(w)
        self.side_body.pack_start(s, True, True, 0)

    def show_tools(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin=4)
        for it in self.tool_items() + [None] + self.server_items():
            box.add(Gtk.Separator(margin=4)) if it is None else self.row_button(box, *it)
        self.scrolled(box)
        self.side_body.show_all()

    def show_macros(self):
        t, box = self.current, Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin=4)
        on = bool(t and t.macro is not None)
        b = ui.button("Terminer l'enregistrement" if on else "Enregistrer une macro", name="media-playback-stop-symbolic" if on else "media-record-symbolic", action=self.toggle_recording, flat=False)
        b.set_sensitive(bool(t and t.is_terminal))
        box.add(b)
        if on:
            box.add(ui.cls(Gtk.Label(label="Tout ce que vous tapez est enregistré, mots de passe compris.", wrap=True, xalign=0, max_width_chars=28, margin=6), "small", "failure"))
        for m in self.macros:
            self.row_button(box, m["name"], "▶️", lambda m=m: self.play(m), lambda m=m: [
                ("Exécuter", "", lambda: self.play(m)), ("Modifier…", "", lambda: self.edit_macro(m)), ("Supprimer", "", lambda: self.save_macros([x for x in self.macros if x is not m]))])
        self.scrolled(box)
        self.side_body.show_all()

    def show_files(self):
        t = self.current
        if t and t.files and not t.dual:
            self.side_body.pack_start(t.files, True, True, 0)
            return self.side_body.show()
        self.side_body.add(ui.cls(Gtk.Label(label="Les fichiers distants apparaissent dès que la session SSH de l'onglet actif est connectée.", wrap=True, max_width_chars=26, margin=20), "subtle"))
        self.side_body.show_all()

    def files_ready(self, tab):
        """Comme dans l'original, le panneau de fichiers s'ouvre dès la connexion SSH."""
        if tab is self.current and tab.session.browser:
            self.show_section("files")

    # Arbre des sessions

    def show_tree(self):
        self.tree_store = Gtk.TreeStore(str, object, str)  # texte, session, dossier
        self.tree = v = Gtk.TreeView(model=self.tree_store, headers_visible=False, enable_search=False, enable_tree_lines=True)
        v.get_accessible().set_name("Sessions")
        c, p, t, d = Gtk.TreeViewColumn(), Gtk.CellRendererPixbuf(), Gtk.CellRendererText(ellipsize=3), Gtk.CellRendererText()
        c.pack_start(p, False)
        c.pack_start(t, True)
        c.pack_start(d, False)
        scale = art.scale()

        def spec(c, r, m, it, _):
            s = m[it][1]
            r.set_property("surface", art.surface(art.session_icon(s) if s else "dossier" if m[it][2] else "dossier+⭐", 18, scale))

        def dot(c, r, m, it, _):
            s = m[it][1]
            color = editor.TAB_COLORS.get(s.color) if s else None
            r.set_property("markup", f'<span foreground="{color}">●</span>' if color else "")
        c.set_cell_data_func(p, spec)
        c.set_cell_data_func(d, dot)
        c.add_attribute(t, "text", 0)
        v.append_column(c)
        sel = v.get_selection()
        sel.set_mode(Gtk.SelectionMode.MULTIPLE)
        v.connect("row-activated", self.tree_activated)
        v.connect("button-press-event", self.tree_clicked)
        v.connect("button-release-event", self.tree_released)
        v.connect("popup-menu", lambda *_: ui.popup(self.tree_menu(), None, v))
        v.connect("key-press-event", lambda v, e: e.keyval == Gdk.KEY_Delete and (self.delete(self.picked()), True)[1])
        v.connect("row-collapsed", lambda v, it, p: self.collapsed.add(self.tree_store[it][2]))
        v.connect("row-expanded", lambda v, it, p: self.collapsed.discard(self.tree_store[it][2]))
        v.set_has_tooltip(True)
        v.connect("query-tooltip", self.tree_tooltip)
        target = [Gtk.TargetEntry.new("application/x-passerelle-sessions", Gtk.TargetFlags.SAME_WIDGET, 0)]
        v.enable_model_drag_source(Gdk.ModifierType.BUTTON1_MASK, target, Gdk.DragAction.MOVE)
        v.enable_model_drag_dest(target, Gdk.DragAction.MOVE)
        v.connect("drag-data-get", lambda w, c, data, i, t: data.set(data.get_target(), 8, " ".join(s.id for s in self.picked()).encode()))
        v.connect("drag-data-received", self.tree_drop)
        s = Gtk.ScrolledWindow()
        s.add(v)
        self.side_body.pack_start(s, True, True, 0)
        f = Gtk.SearchEntry(placeholder_text="Filtrer les sessions", margin=7, text=self.search)
        f.connect("search-changed", lambda e: (setattr(self, "search", e.get_text()), self.fill_tree()))
        self.side_body.pack_start(f, False, False, 0)
        self.fill_tree()
        self.side_body.show_all()

    def fill_tree(self):
        if self.section != "sessions":
            return
        m, q = self.tree_store, self.search.casefold()
        m.clear()
        nodes = {"": m.append(None, ["Sessions utilisateur", None, ""])}
        shown = [s for s in self.sessions if matches(s, q)]
        for folder in sorted({"/".join(s.folder.split("/")[:i + 1]) for s in shown if s.folder for i in range(len(s.folder.split("/")))}, key=natural):
            nodes[folder] = m.append(nodes[folder.rpartition("/")[0]], [folder.rpartition("/")[2], None, folder])
        for s in sorted(shown, key=lambda s: natural(s.title)):
            m.append(nodes[s.folder], [s.title, s, s.folder])
        closed = set(self.collapsed)
        self.tree.expand_all()
        for f in sorted(closed - {""}, reverse=True):
            if f in nodes and not q:
                self.tree.collapse_row(m.get_path(nodes[f]))

    def picked(self):
        m, paths = self.tree.get_selection().get_selected_rows()
        return [m[p][1] for p in paths if m[p][1]]

    def tree_activated(self, v, path, c):
        s = self.tree_store[path][1]
        if s:
            self.open(s)
        elif v.row_expanded(path):
            v.collapse_row(path)
        else:
            v.expand_row(path, False)

    def tree_clicked(self, v, e):
        hit, sel = v.get_path_at_pos(int(e.x), int(e.y)), v.get_selection()
        inside = hit and sel.path_is_selected(hit[0])
        if e.button == 3:
            if not inside:
                sel.unselect_all()
                hit and sel.select_path(hit[0])
            return ui.popup(self.tree_menu(), e)
        # Prendre une ligne d'une sélection multiple emmène toute la sélection : elle n'est réduite qu'au relâchement.
        self.held = hit[0] if inside and e.type == Gdk.EventType.BUTTON_PRESS and not e.state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.SHIFT_MASK) and sel.count_selected_rows() > 1 else None
        if self.held:
            sel.set_select_function(lambda *a: False)
        return False

    def tree_released(self, v, e):
        held, self.held = getattr(self, "held", None), None
        v.get_selection().set_select_function(lambda *a: True)
        if held:
            v.get_selection().unselect_all()
            v.get_selection().select_path(held)
        return False

    def tree_drop(self, v, c, x, y, data, info, time):
        v.get_selection().set_select_function(lambda *a: True)
        self.held = None
        hit = v.get_dest_row_at_pos(x, y)
        ids = set((data.get_data() or b"").decode().split())
        c.finish(bool(hit and ids), False, time)
        v.stop_emission_by_name("drag-data-received")
        if hit and ids:
            folder = self.tree_store[hit[0]][2]
            GLib.idle_add(lambda: self.move_to(ids, folder) and False)

    def tree_tooltip(self, v, x, y, keyboard, tip):
        hit = None if keyboard else v.get_path_at_pos(*v.convert_widget_to_bin_window_coords(x, y))
        s = hit and self.tree_store[hit[0]][1]
        text = s and "\n".join(t for t in (s.host, s.comment) if t)
        tip.set_text(text or "")
        return bool(text)

    def tree_menu(self):
        l = self.picked()
        if not l:
            return ui.menu([("Nouvelle session…", "", lambda: self.edit(Session()))])
        ids, many = {s.id for s in l}, len(l) > 1
        folders = [("Sessions utilisateur", "", lambda: self.move_to(ids, ""))] + [(f, "dossier", lambda f=f: self.move_to(ids, f)) for f in sorted({s.folder for s in self.sessions if s.folder}, key=natural)]
        folders += [None, ("Nouveau dossier…", "", lambda: self.new_folder(ids))]
        if many:
            return ui.menu([(f"Ouvrir les {len(l)} sessions", "", lambda: [self.open(s) for s in l]), (f"Modifier les {len(l)} sessions…", "", lambda: editor.GroupEditor(self, l)), ("Déplacer vers", "", folders),
                            ("Exporter ces sessions…", "", lambda: self.export(l)), None, (f"Supprimer les {len(l)} sessions…", "", lambda: self.delete(l))])
        s = l[0]
        return ui.menu([("Exécuter", "", lambda: self.open(s)), ("Modifier la session…", "", lambda: self.edit(s)),
                        ("Dupliquer la session", "", lambda: self.save(s.copy(id=new_id(), name=s.title + " (copie)", savedPassword=False))), ("Déplacer vers", "", folders)]
                       + [("Tester le réseau…", "", lambda: self.network(s.host))] * bool(s.host and s.kind != "web") + [None, ("Supprimer la session…", "", lambda: self.delete([s]))])

    # Menus

    def session_items(self):
        named = sorted(self.sessions, key=lambda s: natural(f"{s.folder}/{s.title}"))
        return ([("Nouvelle session…", "", lambda: self.edit(Session())), None] + [((s.folder + "/" if s.folder else "") + s.title, art.session_icon(s), lambda s=s: self.open(s)) for s in named]
                + [None, ("Exporter les sessions…", "", (lambda: self.export(self.sessions)) if self.sessions else None), ("Importer des sessions Passerelle…", "", self.import_sessions),
                   ("Revenir à une copie automatique…", "", self.restore), None, ("Importer ~/.ssh/config", "", self.import_ssh), ("Importer des sessions MobaXterm…", "", self.import_moba)])

    def tool_items(self):
        return [("Tunnels SSH…", "🚇", lambda: editor.Tunnels(self)), ("Outils réseau…", "📶", self.network)] + [(n, i, lambda n=n, c=c: self.open_shell(c, n)) for n, i, c in TOOLS]

    def server_items(self):
        return [("Serveur web (HTTP)…", "🌍", lambda: self.serve("http")), ("Serveur TFTP…", "📡", lambda: self.serve("tftp"))]

    def network(self, host=""):
        NetworkWindow(self, host)

    # Onglets

    def refresh_tabs(self):
        if not self.window:
            return
        for w in self.strip.get_children():
            w.destroy()
        home = ui.button("", "🏠", "Accueil", lambda: self.select(None))
        self.strip.add(ui.cls(home, "tab", *["active"] * (not self.current)))
        for i, t in enumerate(t for t in self.tabs if t not in self.detached):
            self.strip.add(self.tab_button(i + 1, t))
        self.strip.add(ui.button("", tip="Nouveau terminal (Ctrl+Maj+T)", name="list-add-symbolic", action=self.open_shell))
        self.strip.show_all()
        self.window.set_title(f"{self.current.title} — Passerelle" if self.current else "Passerelle")
        self.arrange()
        self.refresh_monitor()

    def tab_button(self, n, t):
        e = Gtk.EventBox()
        row = ui.cls(Gtk.Box(spacing=5), "tab", *["active"] * (t is self.current), *["ended"] * (not t.running))
        if t.color in editor.TAB_COLORS:
            p = Gtk.CssProvider()
            p.load_from_data(f".tab {{ background: alpha({editor.TAB_COLORS[t.color]}, {0.45 if t is self.current else 0.25}); }}".encode())
            row.get_style_context().add_provider(p, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 1)
        row.add(art.icon(t.icon, 16))
        row.add(Gtk.Label(label=f"{n}. {t.title}", ellipsize=3, max_width_chars=24, width_chars=min(24, len(t.title) + 3)))
        row.add(ui.button("", tip=f"Fermer {t.title}", name="window-close-symbolic", action=lambda: self.close(t)))
        e.add(row)
        e.set_can_focus(True)
        e.get_accessible().set_name(f"{t.title}, {'actif' if t.running else 'terminé'}")
        e.connect("button-press-event", self.tab_clicked, t)
        e.connect("key-press-event", lambda w, k: k.keyval in (Gdk.KEY_Return, Gdk.KEY_space) and (self.select(t), True)[1])
        target = [Gtk.TargetEntry.new("application/x-passerelle-tab", Gtk.TargetFlags.SAME_APP, 0)]
        e.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, target, Gdk.DragAction.MOVE)
        e.drag_dest_set(Gtk.DestDefaults.ALL, target, Gdk.DragAction.MOVE)
        e.connect("drag-data-get", lambda w, c, d, i, s: d.set(d.get_target(), 8, t.id.encode()))
        e.connect("drag-data-received", lambda w, c, x, y, d, i, s: GLib.idle_add(self.drop_tab, d.get_data().decode(), t))
        return e

    def drop_tab(self, id, target):
        t = next((t for t in self.tabs if t.id == id), None)
        if t and t is not target:
            i = self.tabs.index(target)
            self.tabs.remove(t)
            self.tabs.insert(i, t)
            self.refresh_tabs()
        return False

    def tab_clicked(self, w, e, t):
        if e.button == 2:
            self.close(t)
            return True
        if e.button == 3:
            return ui.popup(ui.menu([("Déplacer à gauche", "", lambda: self.shift(t, -1)), ("Déplacer à droite", "", lambda: self.shift(t, 1)), None, ("Renommer l'onglet…", "", lambda: self.rename(t)),
                                     ("Couleur de l'onglet", "", [("Aucune", "", lambda: self.paint_tab(t, ""))] + [(c, "", lambda c=c: self.paint_tab(t, c)) for c in editor.TAB_COLORS]),
                                     ("Dupliquer l'onglet", "", lambda: self.open(t.session)), ("Détacher l'onglet", "", lambda: self.detach(t)),
                                     ("Envoyer Ctrl + Alt + Suppr", "", t.desktop.cad) if t.desktop else ("Enregistrer la sortie…", "", (lambda: t.term.save(t.title)) if t.is_terminal else None),
                                     None, ("Fermer l'onglet", "", lambda: self.close(t)), ("Fermer les autres onglets", "", lambda: [self.close(o) for o in list(self.tabs) if o is not t and o not in self.detached])]), e)
        # Après l'événement : reconstruire la barre détruirait le bouton cliqué et empêcherait de le glisser.
        if t is not self.current:
            self.select(t, rebuild=False)
        return False

    def scroll_tabs(self, w, e):
        a = w.get_hadjustment()
        a.set_value(a.get_value() + (60 if e.direction == Gdk.ScrollDirection.DOWN else -60 if e.direction == Gdk.ScrollDirection.UP else 0))
        return True

    def shift(self, t, by):
        l = [x for x in self.tabs if x not in self.detached]
        i = l.index(t) + by
        if 0 <= i < len(l):
            self.drop_tab(t.id, l[i])

    def paint_tab(self, t, c):
        t.color = c
        self.refresh_tabs()

    def rename(self, t):
        r = ui.ask("Renommer l'onglet", [("Nom", t.title, False)], "Valider")
        if r and r[0]:
            t.rename(r[0])

    def open(self, s):
        try:
            s.validate()
        except Invalid as e:
            return ui.error(e)
        t = Tab(self, s)
        self.tabs.append(t)
        self.board.add_overlay(t)
        self.select(t)
        t.start()
        if any(x.id == s.id for x in self.sessions):
            ui.settings.put(recent=([s.id] + [i for i in ui.settings["recent"] if i != s.id])[:9])
        self.refresh_tabs()
        GLib.idle_add(lambda: t is self.current and t.focus() and False)
        return t

    def open_shell(self, command="", name=""):
        return self.open(Session(kind="shell", command=command, name=name))

    def select(self, t, rebuild=True):
        """Montre un onglet dans le volet actif ; None : l'accueil."""
        if t in self.detached:
            return self.detached[t].present()
        if t and t not in self.panes:
            if len(self.panes) < LAYOUTS[self.layout][1]:
                self.panes.append(t)
            else:
                self.panes[self.panes.index(self.current) if self.current in self.panes else 0] = t
        self.set_current(t)
        self.refresh_tabs() if rebuild else (self.arrange(), self.refresh_monitor(), self.mark_active())
        if t:
            GLib.idle_add(lambda: t is self.current and t.focus() and False)

    def mark_active(self):
        shown = [t for t in self.tabs if t not in self.detached]
        kids = self.strip.get_children()
        for w, t in zip([kids[0]] + [e.get_child() for e in kids[1:-1]], [None] + shown):
            c = w.get_style_context()
            c.add_class("active") if t is self.current else c.remove_class("active")

    def set_current(self, t):
        if t is self.current:
            return
        self.current = t
        if self.section == "files" or t and t.files and not t.dual and t.session.browser:
            side = bool(t and t.files and not t.dual)
            self.show_section("files" if side else "sessions")
        elif self.section == "macros":
            self.show_section("macros")

    def focused_by_click(self, t):
        """Le clavier est entré dans un volet."""
        if t is not self.current and t in self.panes:
            self.set_current(t)
            self.mark_active()
            self.arrange()
            self.refresh_monitor()

    # Volets

    def rects(self, w, h):
        n, (a, b), g = len(self.panes), self.ratio, 5
        x, y = int(w * a), int(h * b)
        left, right, top, low = (0, x), (x + g, w - x - g), (0, y), (y + g, h - y - g)
        if n <= 1:
            return [(0, 0, w, h)]
        if n == 2:
            return [(0, top[0], w, top[1]), (0, low[0], w, low[1])] if self.layout == 2 else [(left[0], 0, left[1], h), (right[0], 0, right[1], h)]
        out = [(left[0], top[0], left[1], top[1]), (right[0], top[0], right[1], top[1]), (left[0], low[0], left[1], low[1]), (right[0], low[0], right[1], low[1])]
        return out if n == 4 else out[:2] + [(0, low[0], w, low[1])]

    def place(self, board, child, r):
        w, h = board.get_allocated_width(), board.get_allocated_height()
        if child in self.panes:
            x, y, cw, ch = self.rects(w, h)[self.panes.index(child)]
        elif child in self.handles:
            x, y, cw, ch = (int(w * self.ratio[0]), 0, 5, h if len(self.panes) != 3 else int(h * self.ratio[1])) if child is self.handles[0] else (0, int(h * self.ratio[1]), w, 5)
        else:
            x, y, cw, ch = 0, 0, w, h
        r.x, r.y, r.width, r.height = x, y, max(1, cw), max(1, ch)
        return True

    def handle(self, axis):
        e = Gtk.EventBox()
        e.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON1_MOTION_MASK)
        e.connect("realize", lambda w: w.get_window().set_cursor(Gdk.Cursor.new_from_name(w.get_display(), "row-resize" if axis else "col-resize")))

        def drag(w, ev):
            x, y = w.translate_coordinates(self.board, int(ev.x), int(ev.y))
            full = self.board.get_allocated_height() if axis else self.board.get_allocated_width()
            self.ratio[axis] = min(0.85, max(0.15, (y if axis else x) / max(full, 1)))
            self.board.queue_resize()
        e.connect("motion-notify-event", drag)
        self.board.add_overlay(e)
        return e

    def arrange(self):
        on = bool(self.current and self.panes)
        self.home.set_visible(not on)
        if not on:
            self.fill_home()
        for t in self.tabs:
            if t in self.detached:
                continue
            t.set_visible(on and t in self.panes)
            if not (t.desktop and t.name_bar.get_text().startswith("Connexion à")):
                t.name_bar.set_text(t.title)
                t.name_bar.set_visible(self.split)
            c = t.name_bar.get_style_context()
            c.add_class("active") if t is self.current else c.remove_class("active")
            c.add_class("on") if self.broadcast and t.is_terminal else c.remove_class("on")
        n = len(self.panes) if on else 0
        self.handles[0].set_visible(n == 2 and self.layout != 2 or n > 2)
        self.handles[1].set_visible(n == 2 and self.layout == 2 or n > 2)
        self.board.queue_resize()
        c = self.multi.get_style_context()
        c.add_class("on") if self.broadcast else c.remove_class("on")
        for w in self.multi_bar.get_children():
            w.destroy()
        if self.broadcast and on:
            self.multi_bar.add(art.icon("🔱", 16))
            self.multi_bar.pack_start(Gtk.Label(label=f"Mode MultiExec : la saisie part vers {len(self.receivers())} terminaux", xalign=0), True, True, 0)
            self.multi_bar.add(ui.button("Collage multiple", action=self.paste_everywhere, flat=False))
            self.multi_bar.add(ui.button("Quitter le mode MultiExec", action=lambda: self.set_broadcast(False), flat=False))
            self.multi_bar.show_all()
        else:
            self.multi_bar.hide()

    def set_layout(self, i):
        self.layout, n = i, LAYOUTS[i][1]
        ids = [self.current] * bool(self.current) + self.panes + self.tabs
        ids = [t for k, t in enumerate(ids) if t not in ids[:k] and t not in self.detached and (not self.broadcast or t.is_terminal)][:n]
        self.panes, self.ratio = [t for t in self.tabs if t in ids], [0.5, 0.5]
        if n == 1:
            self.broadcast = False
        self.select(self.current if self.current in self.panes else self.panes[0] if self.panes else None)

    def set_broadcast(self, on):
        self.broadcast = on
        n = sum(t.is_terminal for t in self.tabs if t not in self.detached)
        # Comme l'original, MultiExec montre plusieurs terminaux à la fois.
        if on and self.layout == 0 and n > 1:
            return self.set_layout(3 if n > 2 else 1)
        self.arrange()

    def receivers(self):
        return [t for t in self.panes if t.is_terminal and t.running]

    def input(self, d, tab):
        """Saisie de l'utilisateur dans un onglet, déjà partie vers celui-ci."""
        if tab.macro is not None:
            tab.macro += d
        if self.broadcast and tab in self.panes:
            for t in self.receivers():
                if t is not tab:
                    t.term.write(d)

    def paste_everywhere(self):
        text, l = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_text(), self.receivers()
        if text and l and ui.confirm(f"Coller dans {len(l)} terminaux ?", text[:400], "Coller"):
            for t in l:
                t.term.write(text.replace("\r\n", "\r").replace("\n", "\r").encode())

    def close(self, t):
        unsent = t.unsent
        if unsent:
            if not ui.confirm("Fermer sans renvoyer les modifications ?", f"Pas encore sur le serveur : {', '.join(e.name for e in unsent)}.\nVos copies restent sur cet ordinateur, dans un dossier temporaire.", "Fermer", True):
                return
            for e in unsent:
                ui.open_path(os.path.dirname(e.local))
        elif t.running and t.session.kind != "shell":
            more = " Les transferts en cours seront abandonnés." if t.files and t.files.queue.active else ""
            if not ui.confirm(f"Fermer « {t.title} » ?", "La connexion et ses tunnels seront coupés." + more, "Fermer"):
                return
        if t not in self.tabs:  # fermé pendant la question
            return
        t.stop()
        self.tabs.remove(t)
        w = self.detached.pop(t, None)
        self.drop(t)
        t.destroy()
        w and w.destroy()
        self.refresh_tabs()

    def drop(self, t):
        """Retire l'onglet des volets et choisit le suivant."""
        i = self.panes.index(t) if t in self.panes else -1
        if i >= 0:
            self.panes.remove(t)
            following = next((o for o in reversed(self.tabs) if o is not t and o not in self.panes and o not in self.detached), None)
            if following:
                self.panes.insert(i, following)
        if self.current is t:
            self.select(self.panes[-1] if self.panes else None)

    def detach(self, t):
        w = Gtk.Window(title=t.title)
        w.set_default_size(900, 600)
        self.add_window(w)
        self.detached[t] = w
        self.drop(t)
        self.board.remove(t)
        w.add(t)
        t.show()
        t.name_bar.hide()
        w.connect("delete-event", lambda *_: self.reattach(t))
        w.show()
        t.focus()
        self.refresh_tabs()

    def reattach(self, t):
        w = self.detached.pop(t)
        w.remove(t)
        self.board.add_overlay(t)
        w.destroy()
        self.select(t)
        return True

    # Clavier

    def any_click(self, w, *a):
        """FreeRDP prend le clavier directement auprès de X : le rendre à la fenêtre dès qu'on clique ailleurs."""
        from .desktop import RDP, X
        top = w.get_toplevel() if isinstance(w, Gtk.Widget) else None
        if X.display and isinstance(top, Gtk.Window) and top.get_window() and any(isinstance(t.desktop, RDP) and t.desktop.process for t in self.tabs) and not isinstance(w.get_parent(), RDP):
            X.keys_to_window(top)
        return True

    def key(self, w, e):
        C, S, A = Gdk.ModifierType.CONTROL_MASK, Gdk.ModifierType.SHIFT_MASK, Gdk.ModifierType.MOD1_MASK
        m, k, t = e.state & (C | S | A), Gdk.keyval_to_lower(e.keyval), self.current
        if m == C and k in (Gdk.KEY_Tab, Gdk.KEY_Page_Down):
            self.step(1)
        elif m & C and k in (Gdk.KEY_ISO_Left_Tab, Gdk.KEY_Page_Up) and not m & A:
            self.step(-1)
        elif t and t.desktop and not t.desktop.closed and isinstance(w.get_focus(), Gtk.DrawingArea):
            return False  # tout le reste va au bureau distant
        elif k == Gdk.KEY_F11:
            self.full_screen()
        elif m == C | S and k in (Gdk.KEY_p, Gdk.KEY_k):
            self.palette()
        elif m == C | S and k == Gdk.KEY_t:
            self.open_shell()
        elif m == C | S and k == Gdk.KEY_n:
            self.edit(Session())
        elif m == C | S and k == Gdk.KEY_d and t:
            self.open(t.session)
        elif m == C | S and k == Gdk.KEY_w and t:
            self.close(t)
        elif m == C | S and k == Gdk.KEY_c and t and t.is_terminal:
            t.term.copy()
        elif m == C | S and k == Gdk.KEY_v and t and t.is_terminal:
            t.term.paste()
        elif m == C | S and k == Gdk.KEY_f and t and t.is_terminal:
            t.term.find()
        elif m == C | S and k == Gdk.KEY_s and t and t.is_terminal:
            t.term.save(t.title)
        elif m == C | S and k == Gdk.KEY_b:
            self.toggle_side()
        elif m & C and not m & A and k in (Gdk.KEY_plus, Gdk.KEY_equal, Gdk.KEY_KP_Add):
            self.zoom(1)
        elif m == C and k in (Gdk.KEY_minus, Gdk.KEY_KP_Subtract):
            self.zoom(-1)
        elif m == C | A and Gdk.KEY_1 <= k <= Gdk.KEY_4:
            self.set_layout(k - Gdk.KEY_1)
        else:
            return False
        return True

    def step(self, by):
        l = [t for t in self.tabs if t not in self.detached]
        if l:
            self.select(l[((l.index(self.current) if self.current in l else -1 if by > 0 else 0) + by) % len(l)])

    def full_screen(self):
        w = self.window
        w.unfullscreen() if w.get_window().get_state() & Gdk.WindowState.FULLSCREEN else w.fullscreen()

    def zoom(self, by):
        ui.settings.put(size=min(32, max(6, ui.settings["size"] + by)))
        self.apply_settings()

    def flip_theme(self):
        ui.settings.put(theme="light" if Gtk.Settings.get_default().props.gtk_application_prefer_dark_theme else "dark")
        self.apply_settings()

    def apply_settings(self):
        ui.apply_theme()
        for t in self.tabs:
            t.term.style()
        self.refresh_monitor()

    # Accueil et surveillance

    def fill_home(self):
        old = self.home.get_child()
        if old:
            old.destroy()
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18, margin=24, halign=Gtk.Align.CENTER)
        head = Gtk.Box(spacing=14, halign=Gtk.Align.CENTER)
        icon = os.path.join(HERE, "passerelle.png")
        if os.path.exists(icon):
            k = art.scale()
            head.add(Gtk.Image.new_from_surface(Gdk.cairo_surface_create_from_pixbuf(GdkPixbuf.Pixbuf.new_from_file_at_size(icon, 88 * k, 88 * k), k, None)))
        head.add(ui.cls(Gtk.Label(label="Passerelle"), "title"))
        page.add(head)
        if self.crashed:
            row = Gtk.Box(spacing=8, halign=Gtk.Align.CENTER)

            def dismiss():
                self.crashed = False
                row.destroy()
            row.add(ui.cls(Gtk.Label(label="La dernière fois, Passerelle ne s'est pas fermée normalement."), "warning"))
            row.add(ui.button("Voir le journal", action=lambda: ui.open_path(ui.STATE), flat=False))
            row.add(ui.button("Ignorer", action=dismiss, flat=False))
            page.add(row)
        row = Gtk.Box(spacing=10, halign=Gtk.Align.CENTER)
        row.add(ui.button("Démarrer un terminal local", "#chevron.right noir", action=self.open_shell, flat=False, size=18))
        back = [s for i in self.previous for s in self.sessions if s.id == i]
        if back and not self.tabs:
            row.add(ui.button("Rouvrir les sessions précédentes", "♻️", action=lambda: [self.open(s) for s in back], flat=False, size=18))
        page.add(row)
        find = Gtk.SearchEntry(placeholder_text="Rechercher une session ou saisir un serveur…", width_chars=52, halign=Gtk.Align.CENTER)
        page.add(find)
        kinds = Gtk.Box(spacing=6, halign=Gtk.Align.CENTER)
        for k in ("ssh", "rdp", "vnc", "sftp", "ftp", "telnet", "mosh", "serial", "s3"):
            b = ui.cls(Gtk.Button(tooltip_text=f"Nouvelle session {KINDS[k]}", relief=Gtk.ReliefStyle.NONE), "kind", "card")
            col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, margin=4)
            col.add(art.icon(art.KIND[k], 38))
            col.add(Gtk.Label(label=KINDS[k]))
            b.add(col)
            b.connect("clicked", lambda _, k=k: self.edit(Session(kind=k)))
            kinds.add(b)
        page.add(kinds)
        grid = Gtk.FlowBox(max_children_per_line=3, min_children_per_line=3, selection_mode=Gtk.SelectionMode.NONE, column_spacing=6, row_spacing=6, homogeneous=True)
        page.add(grid)

        def shown():
            q = find.get_text().casefold()
            return [s for s in self.sessions if matches(s, q)][:9] if q else [s for i in ui.settings["recent"] for s in self.sessions if s.id == i]

        def fill(*_):
            for w in grid.get_children():
                w.destroy()
            for s in shown():
                b = ui.cls(ui.button("", tip=s.host or s.title, action=lambda s=s: self.open(s)), "card")
                r = b.get_child()
                r.set_spacing(8)
                r.add(art.icon(art.session_icon(s), 20))
                r.add(Gtk.Label(label=s.title, ellipsize=3, width_chars=18, xalign=0))
                grid.add(b)
            grid.show_all()

        def go(*_):
            q, l = find.get_text(), shown()
            if q.strip():
                self.open(l[0]) if l else self.quick_connect(q)
        find.connect("search-changed", fill)
        find.connect("activate", go)
        fill()
        self.home.add(page)
        page.show_all()

    def refresh_monitor(self):
        t = self.current
        for w in self.monitor.get_children():
            w.destroy()
        on = bool(t and t.session.kind == "ssh" and t in self.panes)
        self.monitor.set_visible(on)
        if not on:
            return
        s, wanted = t.stats, ui.settings["monitoring"]
        if s and wanted:
            pair = lambda a, b: f"{ui.size(a)} / {ui.size(b)}" if a is not None and b else None
            rate = lambda v: ui.size(v) + "/s" if v is not None else None
            box = Gtk.Box(spacing=14)
            for spec, text, label in (("écran bleu", s.get("host"), "Machine"), ("#cpu vert", f"{s['cpu'] * 100:.0f} %" if "cpu" in s else f"charge {s['load']}" if "load" in s else None, "Processeur"),
                                      ("#memorychip violet", pair(s.get("used"), s.get("total")), "Mémoire"), ("#arrow.up orange", rate(s.get("up_rate")), "Réseau, envoi"), ("#arrow.down cyan", rate(s.get("down")), "Réseau, réception"),
                                      ("⚙️", s.get("procs"), "Processus"), ("📄", s.get("fds"), "Fichiers ouverts"), ("⏱️", s.get("up"), "Durée de fonctionnement"), ("👥", s.get("users"), "Utilisateurs connectés"),
                                      ("💽", s.get("disk") and "/ : " + s["disk"], "Disque")):
                if text:
                    i = Gtk.Box(spacing=4, tooltip_text=label)
                    i.add(art.icon(spec, 15))
                    i.add(Gtk.Label(label=text))
                    i.get_accessible().set_name(f"{label} : {text}")
                    box.add(i)
            v = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.EXTERNAL, vscrollbar_policy=Gtk.PolicyType.NEVER)
            v.add(box)
            self.monitor.pack_start(v, True, True, 4)
        else:
            text = "Surveillance distante désactivée" if not wanted else "Surveillance distante : en attente de la connexion…" if t.running else "Session terminée"
            self.monitor.pack_start(ui.cls(Gtk.Label(label=text, xalign=0), "subtle"), True, True, 4)

        def flip():
            ui.settings.put(monitoring=not wanted)
            t.stats = None
            self.refresh_monitor()
        self.monitor.add(ui.button("", "📈", "Surveillance distante", flip))
        self.monitor.show_all()

    # Palette

    def palette(self):
        items = [(t.icon, t.title, "Onglet ouvert", lambda t=t: self.select(t)) for t in self.tabs]
        rank = {i: n for n, i in enumerate(ui.settings["recent"])}
        items += [(art.session_icon(s), s.title, " · ".join(x for x in (KINDS[s.kind], s.host, s.folder) if x), lambda s=s: self.open(s)) for s in sorted(self.sessions, key=lambda s: (rank.get(s.id, 99), natural(s.title)))]
        if self.current and self.current.is_terminal:
            items += [("▶️", m["name"], "Macro", lambda m=m: self.play(m)) for m in self.macros]
        items += [("écran bleu+#plus vert", "Nouvelle session", "Commande", lambda: self.edit(Session())), ("#chevron.right noir", "Nouveau terminal", "Commande", self.open_shell),
                  ("📶", "Outils réseau : ping, traceroute, DNS, ports", "Commande", self.network), ("🚇", "Tunnels SSH", "Commande", lambda: editor.Tunnels(self)),
                  ("📦", "Exporter les sessions", "Commande", lambda: self.export(self.sessions)), ("⚙️", "Réglages", "Commande", lambda: editor.SettingsDialog(self))]
        items += [(i, n.rstrip("…"), "Commande", f) for n, i, f in self.server_items()] + [(i, n, "Outil", lambda n=n, c=c: self.open_shell(c, n)) for n, i, c in TOOLS]
        w = Gtk.Window(transient_for=self.window, modal=True, decorated=False, window_position=Gtk.WindowPosition.CENTER_ON_PARENT, title="Palette", type_hint=Gdk.WindowTypeHint.DIALOG)
        w.set_default_size(580, 400)
        box, e, l = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin=8, spacing=6), Gtk.SearchEntry(placeholder_text="Session, onglet, outil ou macro…"), Gtk.ListBox()
        s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
        s.add(l)
        box.add(e)
        box.pack_start(s, True, True, 0)
        w.add(box)
        shown = []

        def fill(*_):
            q = e.get_text()
            # À note égale, l'ordre de départ est gardé : les onglets et les sessions récentes d'abord.
            scored = [(-n, i, x) for i, x in enumerate(items) for n in [fuzzy(q, x[1] + " " + x[2])] if n is not None]
            shown[:] = [x for *_, x in sorted(scored, key=lambda v: v[:2])][:50]
            for r in l.get_children():
                r.destroy()
            for spec, title, detail, _ in shown:
                r = Gtk.Box(spacing=10, margin=5)
                r.add(art.icon(spec, 22))
                r.pack_start(Gtk.Label(label=title, xalign=0, ellipsize=3), True, True, 0)
                r.add(ui.cls(Gtk.Label(label=detail, ellipsize=3, max_width_chars=34), "small", "subtle"))
                l.add(r)
            l.show_all()
            l.select_row(l.get_row_at_index(0))

        def run(i):
            if 0 <= i < len(shown):
                action = shown[i][3]
                w.destroy()
                GLib.idle_add(lambda: action() and False)

        def key(_, k):
            r = l.get_selected_row()
            i = r.get_index() if r else 0
            if k.keyval == Gdk.KEY_Escape:
                w.destroy()
            elif k.keyval in (Gdk.KEY_Down, Gdk.KEY_Up):
                r = l.get_row_at_index(max(0, i + (1 if k.keyval == Gdk.KEY_Down else -1)))
                if r:
                    l.select_row(r)
                    a = r.get_allocation()
                    s.get_vadjustment().clamp_page(a.y, a.y + a.height)
            elif k.keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
                run(i)
            else:
                return False
            return True
        w.connect("key-press-event", key)
        e.connect("changed", fill)
        l.connect("row-activated", lambda _, r: run(r.get_index()))
        fill()
        w.show_all()
        e.grab_focus()

    # Sessions

    def commit(self, new):
        if self.read_only:
            ui.error("Enregistrement désactivé : le fichier de sessions est illisible.")
            return False
        try:
            self.store.save([s.data() for s in new])
        except OSError as e:
            ui.error(e)
            return False
        self.sessions = new
        icons = {s.id: art.session_icon(s) for s in new}
        for t in self.tabs:  # l'onglet déjà ouvert suit
            t.icon = icons.get(t.session.id, t.icon)
        self.fill_tree()
        self.refresh_tabs()
        return True

    def edit(self, s):
        editor.SessionEditor(self, s, all(x.id != s.id for x in self.sessions))

    def save(self, s):
        s.folder = self.tidy(s.folder)
        known = any(x.id == s.id for x in self.sessions)
        return self.commit([s if x.id == s.id else x for x in self.sessions] + [s] * (not known))

    def delete(self, l):
        if not l:
            return
        title = f"Supprimer la session « {l[0].title} » ?" if len(l) == 1 else f"Supprimer {len(l)} sessions ?"
        names = "" if len(l) == 1 else "\n".join(s.title for s in l[:12]) + ("\n…" if len(l) > 12 else "") + "\n\n"
        if ui.confirm(title, names + "Leurs mots de passe enregistrés seront effacés du trousseau. Une copie des sessions, sans mots de passe, reste dans les copies automatiques.", "Supprimer", True):
            ids = {s.id for s in l}
            if self.commit([s for s in self.sessions if s.id not in ids]):
                for s in l:
                    s.savedPassword and ui.forget_password(s.id)

    def update(self, ids, change):
        """Le même changement pour plusieurs sessions, en une seule écriture : toutes ou aucune."""
        new = [s.copy() for s in self.sessions]
        for s in new:
            if s.id in ids:
                change(s)
                try:
                    s.validate()
                except Invalid as e:
                    ui.error(f"« {s.title} » : {e}\nAucune session n'a été modifiée.")
                    return False
        return new == self.sessions or self.commit(new)

    @staticmethod
    def tidy(folder):
        return "/".join(p.strip() for p in folder.split("/") if p.strip())

    def move_to(self, ids, folder):
        self.update(ids, lambda s: setattr(s, "folder", self.tidy(folder)))

    def new_folder(self, ids):
        r = ui.ask("Nouveau dossier", [("Nom", "", False)], "Déplacer", "« Production/Web » crée un dossier dans un autre.")
        if r and r[0]:
            self.move_to(ids, r[0])

    def export(self, l):
        p = ui.choose(f"Exporter {len(l)} session(s), sans aucun mot de passe", Gtk.FileChooserAction.SAVE, name="Sessions Passerelle.json")
        if p:
            try:
                from .session import write_private
                write_private(p, export(l))
            except OSError as e:
                ui.error(e)

    def add_sessions(self, found):
        new = [f for f in found if not any((s.name, s.folder, s.host) == (f.name, f.folder, f.host) for s in self.sessions)]
        if not new:
            return ui.error("Aucune nouvelle session trouvée.")
        self.commit(self.sessions + new)

    def read_file(self, title, folder=""):
        p = ui.choose(title, folder=folder)
        try:
            return open(p, "rb").read() if p else None
        except OSError as e:
            ui.error(e)

    def import_sessions(self):
        d = self.read_file("Fichier exporté par Passerelle (Linux ou Mac)")
        try:
            d is None or self.add_sessions(read_export(d, self.sessions))
        except Invalid as e:
            ui.error(e)

    def restore(self):
        """Revient à une copie automatique. L'état actuel est lui-même copié avant."""
        if not os.path.isdir(self.store.backups):
            return ui.error("Aucune copie automatique pour l'instant : la première est faite à la prochaine modification d'une session.")
        d = self.read_file("Copies faites avant chaque modification", self.store.backups)
        if d is None:
            return
        try:
            old = [Session.read(x) for x in json.loads(d)]
        except (ValueError, TypeError, KeyError) as e:
            return ui.error(f"Copie illisible : {e}")
        if ui.confirm(f"Remplacer vos {len(self.sessions)} sessions par cette copie ?", f"Elle contient {len(old)} session(s). L'état actuel sera copié avant.", "Remplacer"):
            locked, self.read_only = self.read_only, False
            if not self.commit(old):
                self.read_only = locked

    def import_ssh(self):
        try:
            with open(os.path.expanduser("~/.ssh/config"), encoding="utf-8", errors="replace") as f:
                self.add_sessions(imports.ssh_config(f.read()))
        except OSError as e:
            ui.error(f"~/.ssh/config : {e.strerror}")

    def import_moba(self):
        d = self.read_file("Fichier .mxtsessions ou MobaXterm.ini")
        if d is not None:
            try:
                text = d.decode("utf-8")
            except UnicodeDecodeError:
                text = d.decode("cp1252", "replace")
            self.add_sessions(imports.mobaxterm(text))

    def quick_connect(self, text):
        """« utilisateur@hôte:port »"""
        user, _, rest = text.strip().rpartition("@")
        m = re.fullmatch(r"([^:]*):(.*)", rest)
        port = None
        if m and ":" not in m[2]:
            if not (m[2].isdigit() and m[2].isascii()):
                return ui.error("Port invalide")
            rest, port = m[1], int(m[2])
        self.open(Session(user=user, host=rest, port=port))

    def serve(self, kind):
        """Partage un dossier dans un onglet, par la même relance que Telnet."""
        folder = ui.choose("Dossier à partager", Gtk.FileChooserAction.SELECT_FOLDER, "~")
        if not folder or not ui.confirm(f"Partager « {os.path.basename(folder) or folder} » ?", "Tout le réseau local pourra lire ce dossier, sans mot de passe, tant que l'onglet reste ouvert. Les fichiers cachés ne sont pas partagés.", "Partager"):
            return
        write = kind == "tftp" and ui.confirm("Accepter aussi les envois ?", "Les appareils du réseau pourront déposer de nouveaux fichiers dans ce dossier. Un fichier existant n'est jamais remplacé.", "Accepter les envois")
        self.open_shell(" ".join(map(shlex.quote, [self.launcher, "--console", kind, folder, "8080" if kind == "http" else "69", "rw" if write else "ro"])), f"Serveur {kind.upper()}")

    # Macros

    def save_macros(self, new):
        if self.macros_read_only:
            return ui.error("Enregistrement désactivé : le fichier de macros est illisible.")
        try:
            self.macro_store.save(new)
            self.macros = new
        except OSError as e:
            ui.error(e)
        if self.section == "macros":
            self.show_section("macros")

    def toggle_recording(self):
        t = self.current
        if not t or not t.is_terminal:
            return
        if t.macro is None:
            t.macro = bytearray()
            t.focus()
        else:
            text, t.macro = t.macro.decode("utf-8", "replace"), None
            if text:
                self.save_macros(self.macros + [{"id": new_id(), "name": f"Macro {len(self.macros) + 1}", "text": text}])
        self.show_section("macros")

    def edit_macro(self, m):
        new = editor.macro_editor(self, m)
        if new:
            self.save_macros([new if x is m else x for x in self.macros])

    def play(self, m):
        t = self.current
        if t and t.is_terminal:
            d = m["text"].encode()
            t.term.write(d)
            self.input(d, t)

    # Fin

    def quit_all(self):
        """Rend vrai si l'application peut se fermer."""
        n = sum(t.running and t.session.kind != "shell" for t in self.tabs)
        unsent = [e for t in self.tabs for e in t.unsent]
        moving = sum(len(t.files.queue.active) for t in self.tabs if t.files)
        detail = f"{n} connexion(s) active(s) seront coupées." + (f"\n{moving} transfert(s) en cours ou en pause seront abandonnés." if moving else "")
        if unsent:
            detail += f"\nModifications pas encore sur le serveur : {', '.join(e.name for e in unsent)}. Vos copies seront montrées."
        if (n or unsent) and not ui.confirm("Quitter Passerelle ?", detail, "Quitter"):
            return False
        for e in unsent:
            ui.open_path(os.path.dirname(e.local))
        known = {s.id for s in self.sessions}
        w, h = self.window.get_size()
        ui.settings.put(open=[t.session.id for t in self.tabs if t.session.id in known], window=[w, h], width=self.paned.get_position())
        for t in self.tabs:
            t.stop()
        for w in list(self.detached.values()):
            w.destroy()
        return True

    def do_shutdown(self):
        if self.window:
            shutil.rmtree(self.run_folder, ignore_errors=True)
            try:
                os.unlink(self.mark)
            except OSError:
                pass
            ui.log("fermeture normale")
        Gtk.Application.do_shutdown(self)


def matches(s, q):
    return any(q in v.casefold() for v in (s.title, s.host, s.folder, s.user, s.comment))
