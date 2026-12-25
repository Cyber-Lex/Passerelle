"""Panneau de fichiers : barre latérale des sessions SSH, et vue à deux panneaux pour SFTP, FTP et S3."""
import os, posixpath, re, shlex, shutil, tempfile, time

from gi.repository import Gdk, Gio, GLib, Gtk

from . import art, ui
from .files import Cancelled, CommandError, Local, Mux, Sudo, join, natural, normalize
from .session import KINDS
from .transfers import Queue, RemoteEdit, Transfer

COLUMNS = [("Nom", lambda f: natural(f.name)), ("Taille", lambda f: f.size), ("Modifié", lambda f: f.date), ("Propriétaire", lambda f: f.owner), ("Droits", lambda f: f.mode)]


class FilePanel(Gtk.Box):
    def __init__(self, fs, tab, title=""):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.fs, self.tab, self.ssh, self.path, self.all = fs, tab, fs if isinstance(fs, Mux) else None, "", []
        self.jobs, self.edits, self.closed, self.watching, self.hidden, self.sort = [], [], False, False, False, (0, False)
        self.follow, self.arrived, self.temp = True, lambda d: None, None
        self.queue = Queue(self.transferred)
        self.build(title)
        self.show_all()
        self.refresh_state()

    @property
    def is_local(self):
        return isinstance(self.fs, Local)

    @property
    def is_sudo(self):
        return isinstance(self.fs, Sudo)

    @property
    def unsent(self):
        return [e for e in self.edits if e.dirty]

    # Vue

    def build(self, title):
        if title:
            self.pack_start(ui.cls(Gtk.Label(label=title, ellipsize=3), "pane-title"), False, False, 2)
        bar = ui.cls(Gtk.Box(margin_start=4, margin_end=4), "tools")

        def b(tip, spec, action):
            x = ui.button("", spec, tip, action, 18)
            bar.pack_start(x, False, False, 0)
            return x
        b("Dossier parent", "#arrow.up vert", self.up)
        self.needs = []
        if not self.is_local:
            self.needs.append(b("Télécharger la sélection", "#arrow.down bleu", self.ask_download))
            b("Envoyer dans ce dossier", "#arrow.up orange", self.ask_upload)
        x = ui.button("", "", "Actualiser", lambda: self.open(self.path), name="view-refresh-symbolic")
        bar.pack_start(x, False, False, 0)
        b("Nouveau dossier", "dossier+#plus vert", self.make_folder)
        b("Nouveau fichier", "📄+#plus vert", self.make_file)
        self.needs.append(b("Supprimer la sélection", "#xmark rouge", lambda: self.delete(self.selected)))
        if self.ssh:
            self.lock = b("Mode administrateur (sudo)", "🔒", self.toggle_sudo)
        eye = Gtk.ToggleButton(relief=Gtk.ReliefStyle.NONE, tooltip_text="Afficher les fichiers cachés")
        eye.add(Gtk.Image.new_from_icon_name("view-more-symbolic", Gtk.IconSize.BUTTON))
        eye.get_accessible().set_name("Afficher les fichiers cachés")
        eye.connect("toggled", lambda t: (setattr(self, "hidden", t.get_active()), self.fill()))
        bar.pack_start(eye, False, False, 0)
        self.spinner = Gtk.Spinner()
        self.stop_button = ui.button("", "", "Annuler l'opération", self.cancel, name="process-stop-symbolic")
        bar.pack_end(self.stop_button, False, False, 0)
        bar.pack_end(self.spinner, False, False, 0)
        # La barre défile si le panneau est étroit, au lieu d'imposer sa largeur.
        s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.EXTERNAL, vscrollbar_policy=Gtk.PolicyType.NEVER)
        s.add(bar)
        self.pack_start(s, False, False, 2)
        self.entry = Gtk.Entry(margin_start=6, margin_end=6, placeholder_text="Dossier de cet ordinateur" if self.is_local else "Dossier distant")
        self.entry.get_accessible().set_name("Dossier")
        self.entry.connect("activate", lambda e: self.open(e.get_text()))
        self.pack_start(self.entry, False, False, 2)
        self.banner = ui.cls(Gtk.Label(label="⚠ Mode administrateur : les modifications se font avec les droits de root.", xalign=0, wrap=True), "sudo", "small")
        self.banner.set_no_show_all(True)
        self.pack_start(self.banner, False, False, 2)

        self.store = Gtk.ListStore(object)
        self.view = v = Gtk.TreeView(model=self.store, enable_search=False)
        v.get_selection().set_mode(Gtk.SelectionMode.MULTIPLE)
        v.get_selection().connect("changed", lambda *_: self.refresh_state())
        scale = art.scale()
        for i, (name, _) in enumerate(COLUMNS):
            c = Gtk.TreeViewColumn(name)
            c.set_resizable(True)
            c.set_clickable(True)
            if i == 0:
                p = Gtk.CellRendererPixbuf()
                c.pack_start(p, False)
                c.set_cell_data_func(p, lambda c, r, m, it, _: r.set_property("surface", art.surface(art.file_icon(m[it][0]), 16, scale)))
                c.set_min_width(130)
                c.set_expand(True)
            t = Gtk.CellRendererText(ellipsize=2 if i == 0 else 0, xalign=1 if i == 1 else 0)
            c.pack_start(t, True)
            c.set_cell_data_func(t, self.cell, i)
            c.connect("clicked", self.sort_by, i)
            v.append_column(c)
        v.connect("row-activated", lambda v, p, c: self.activate(self.store[p][0]))
        v.connect("button-press-event", self.clicked)
        v.connect("popup-menu", lambda *_: ui.popup(self.menu(), None, v))
        v.connect("key-press-event", self.key)
        v.set_has_tooltip(True)
        v.connect("query-tooltip", self.tooltip)
        v.drag_dest_set(Gtk.DestDefaults.ALL, [], Gdk.DragAction.COPY)
        v.drag_dest_add_uri_targets()
        v.connect("drag-data-received", lambda w, c, x, y, d, i, t: self.upload([p for p in (Gio.File.new_for_uri(u).get_path() for u in d.get_uris()) if p]))
        s = Gtk.ScrolledWindow()
        s.add(v)
        self.pack_start(s, True, True, 0)
        self.lists = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.pack_start(self.lists, False, False, 0)
        if not title:
            self.follow_box = f = Gtk.CheckButton(label="Suivre le dossier du terminal", active=True, margin_start=6, tooltip_text="Fonctionne si le shell distant annonce son dossier (OSC 7)")
            f.connect("toggled", lambda f: setattr(self, "follow", f.get_active()))
            self.pack_start(ui.cls(f, "small"), False, False, 0)
        self.status = ui.cls(Gtk.Label(xalign=0, wrap=True, wrap_mode=2, selectable=True, margin=6, lines=5, ellipsize=3, max_width_chars=30), "small", "subtle")
        self.pack_start(self.status, False, False, 0)

    def cell(self, c, r, m, it, i):
        f = m[it][0]
        # Un nom qui n'est pas en UTF-8 garde ses octets en mémoire ; seul l'affichage est corrigé.
        r.set_property("text", f.name.encode("utf-8", "replace").decode() if i == 0 else ("" if f.is_dir else ui.size(f.size)) if i == 1 else f.date if i == 2 else f.owner if i == 3 else f.mode)

    def tooltip(self, v, x, y, keyboard, tip):
        ok, *r = v.get_tooltip_context(x, y, keyboard)
        path = v.get_path_at_pos(*v.convert_widget_to_bin_window_coords(x, y)) if not keyboard else None
        if not path:
            return False
        f = self.store[path[0]][0]
        tip.set_text(f"{f.name}\n{f.mode}  {f.owner}  {f.date}".encode("utf-8", "replace").decode())
        return True

    def sort_by(self, c, i):
        self.sort = (i, not self.sort[1] if self.sort[0] == i else False)
        for j, x in enumerate(self.view.get_columns()):
            x.set_sort_indicator(j == i)
        c.set_sort_order(Gtk.SortType.DESCENDING if self.sort[1] else Gtk.SortType.ASCENDING)
        self.fill()

    def fill(self):
        keep = {f.name for f in self.selected}
        files = sorted((f for f in self.all if self.hidden or not f.name.startswith(".")), key=COLUMNS[self.sort[0]][1], reverse=self.sort[1])
        self.view.set_model(None)
        self.store.clear()
        for f in sorted(files, key=lambda f: not f.is_dir):
            self.store.append([f])
        self.view.set_model(self.store)
        for r in self.store:
            if r[0].name in keep:
                self.view.get_selection().select_iter(r.iter)

    @property
    def selected(self):
        m, paths = self.view.get_selection().get_selected_rows()
        return [m[p][0] for p in paths] if m else []

    def refresh_state(self):
        busy = bool(self.jobs)
        self.spinner.start() if busy else self.spinner.stop()
        self.stop_button.set_visible(busy)
        for b in self.needs:
            b.set_sensitive(bool(self.selected))
        self.banner.set_visible(self.is_sudo)
        self.status.set_visible(bool(self.status.get_text()))

    def say(self, text):
        self.status.set_text(text)
        self.refresh_state()

    def full(self, f):
        return join(self.path, f.name)

    # Opérations

    def attempt(self, label, work, done=None, failed=None):
        def finish(f, r=None):
            if job in self.jobs:
                self.jobs.remove(job)
            if self.status.get_text() == label:
                self.say("")
            if not self.closed and f:
                f(r)
            self.refresh_state()
        self.say(label)
        job = ui.background(work, lambda r: finish(done, r), lambda e: finish(failed or (lambda e: self.say(str(e))), e))
        self.jobs.append(job)
        self.refresh_state()

    def cancel(self):
        for j in self.jobs:
            j.cancel()
        self.jobs.clear()
        self.say("Opération annulée.")

    def show_list(self, r):
        moved, (self.path, self.all) = r[0] != self.path, r
        if moved:
            self.view.get_selection().unselect_all()
            self.entry.set_text(self.path.encode("utf-8", "replace").decode())
        self.fill()

    def open(self, path, otherwise=None):
        fs = self.fs
        self.attempt("Lecture…", lambda: fs.list(path), self.show_list, otherwise)

    def up(self):
        self.open(normalize(self.path + "/.."))

    def reload(self):
        fs, path = self.fs, self.path
        ui.background(lambda: fs.list(path), lambda r: self.show_list(r) if path == self.path and not self.closed else None, lambda e: None)

    def change(self, label, work):
        """Modifie puis relit le dossier ; l'erreur éventuelle reste affichée."""
        self.attempt(label, work, lambda _: self.reload(), lambda e: (self.say(str(e)), self.reload()))

    def activate(self, f):
        # Un lien peut viser un dossier ou un fichier : on tente le dossier.
        if f.is_dir or f.is_link:
            self.open(self.full(f), None if f.is_dir else lambda e: self.edit(f))
        else:
            self.edit(f)

    def upload(self, paths):
        clash = [n for n in map(os.path.basename, paths) if any(f.name == n for f in self.all)]
        if not paths or clash and not ui.confirm("Remplacer sur cet ordinateur ?" if self.is_local else "Remplacer sur le serveur ?", "\n".join(clash[:20]), "Remplacer", True):
            return
        fs, to = self.fs, self.path
        if self.is_local:
            def copy():
                for p in paths:
                    t = join(to, os.path.basename(p))
                    if os.path.realpath(p) != os.path.realpath(t):
                        shutil.copytree(p, t, symlinks=True) if os.path.isdir(p) else shutil.copy2(p, t)
            return self.change("Copie…", copy)
        self.transfer([Transfer(fs, p, to) for p in paths], "Envoi…")

    def transfer(self, items, label, then=None):
        if self.fs.queued:
            self.queue.add(items)
            return self.show_lists()

        def work():
            # Hors file (sudo) : même code de transfert, l'un après l'autre.
            for t in items:
                t.run()
                if t.state != "done":
                    raise CommandError(t.error or "Opération annulée.")
        self.attempt(label, work, lambda _: (self.reload(), then and then()))

    def ask_upload(self):
        self.upload(ui.choose("Envoyer dans ce dossier", many=True) or [])

    def ask_download(self):
        d = self.selected and ui.choose("Télécharger dans…", Gtk.FileChooserAction.SELECT_FOLDER, GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_DOWNLOAD) or "~")
        if d:
            self.download(self.selected, d)

    def download(self, files, folder):
        clash = [f.name for f in files if os.path.lexists(os.path.join(folder, f.name))]
        if clash and not ui.confirm("Remplacer sur cet ordinateur ?", "\n".join(clash[:20]), "Remplacer", True):
            return
        self.transfer([Transfer(self.fs, self.full(f), folder, f) for f in files], "Téléchargement…", lambda: self.arrived(folder))

    def transferred(self, t):
        """Appelé du fil des transferts."""
        def show():
            if t.state == "done" and not self.closed:
                if not t.upload:
                    self.arrived(t.destination)
                elif t.destination == self.path:
                    self.reload()
            return False
        GLib.idle_add(show)

    def name(self, title, value=""):
        r = ui.ask(title, [("Nom", value, False)], "Valider")
        n = r[0] if r else None
        if n is None:
            return None
        why = "Nom invalide" if n in ("", ".", "..") or "/" in n else f"« {n} » existe déjà" if any(f.name == n for f in self.all) else ""
        return self.say(why) if why else n

    def make_folder(self):
        n = self.name("Nouveau dossier")
        if n:
            fs, p = self.fs, join(self.path, n)
            self.change("Création…", lambda: fs.mkdir(p))

    def make_file(self):
        n = self.name("Nouveau fichier")
        if n:
            fs, p = self.fs, join(self.path, n)
            if self.is_local:
                return self.change("Création…", lambda: open(p, "x").close())
            self.change("Création…", lambda: self.put_empty(fs, p))

    def put_empty(self, fs, path):
        fd, empty = tempfile.mkstemp(prefix="passerelle-")
        os.close(fd)
        try:
            fs.put(empty, path)
        finally:
            os.unlink(empty)

    def rename(self, f):
        n = self.name("Renommer", f.name)
        if n:
            fs, a, b = self.fs, self.full(f), join(self.path, n)
            self.change("Renommage…", lambda: fs.rename(a, b))

    def chmod(self, f):
        r = ui.ask("Permissions", [("Mode octal", f.octal or "", False)], "Appliquer", f"« {f.name} » : par exemple 644 pour un fichier, 755 pour un dossier.")
        if not r:
            return
        if not re.fullmatch("[0-7]{3,4}", r[0]):
            return self.say("Mode octal attendu, par exemple 644")
        fs, p = self.fs, self.full(f)
        self.change("Permissions…", lambda: fs.chmod(p, r[0]))

    def delete(self, files):
        if not files:
            return
        n = sum(f.is_dir for f in files)
        detail = "\n".join(f.name for f in files[:20]) + ("\n…" if len(files) > 20 else "")
        if not self.is_local:
            detail += (f"\n\n{n} dossier(s) avec tout leur contenu." if n else "") + "\nCette action est définitive."
        title = "Mettre à la corbeille ?" if self.is_local else "Supprimer du serveur en tant qu'administrateur ?" if self.is_sudo else "Supprimer du serveur ?"
        if ui.confirm(title, detail, "Supprimer", True):
            fs, path = self.fs, self.path
            self.change("Suppression…", lambda: fs.delete(files, path))

    def toggle_sudo(self):
        if self.is_sudo:
            self.fs = self.ssh
            self.lock_icon()
            return self.open(self.path, lambda e: self.open(""))
        why = "Mot de passe de votre compte sur le serveur. Il n'est gardé qu'en mémoire, jusqu'à la fin de la session."

        def work():
            try:
                fs = Sudo(self.ssh, lambda: ui.on_main(lambda: ui.ask_secret("Mode administrateur (sudo)", why)))
            except Cancelled:
                return None
            return fs, fs.list(self.path)

        def done(r):
            if r:
                self.fs = r[0]
                self.lock_icon()
                self.show_list(r[1])
                for e in self.edits:  # ouvert en administrateur avant une reconnexion : retrouve ses droits
                    if isinstance(e.fs, Sudo) and not e.fs.open:
                        e.fs = self.fs
        self.attempt("Vérification…", work, done)

    def lock_icon(self):
        self.lock.get_child().get_children()[0].set_from_surface(art.surface("🔓" if self.is_sudo else "🔒", 18, art.scale()))
        self.lock.set_tooltip_text("Quitter le mode administrateur" if self.is_sudo else "Mode administrateur (sudo)")

    # Modification

    def edit(self, f):
        if self.is_local:
            return ui.open_path(self.full(f))
        target = self.full(f)
        if not (f.mode.startswith("-") or f.is_link):
            return self.say("Seul un fichier ordinaire peut être modifié.")
        if any(e.remote == target for e in self.edits):
            return self.say(f"« {f.name} » est déjà ouvert.")
        if f.size > RemoteEdit.LARGE and not ui.confirm("Ouvrir ce gros fichier ?", f"« {f.name} » fait {ui.size(f.size)}. Il sera téléchargé puis renvoyé en entier, et l'éditeur peut devenir lent.", "Ouvrir"):
            return
        self.temp = self.temp or tempfile.mkdtemp(prefix="passerelle-")
        fs, temp = self.fs, self.temp

        def opened(e):
            try:
                self.launch_editor(e.local)
            except GLib.Error as x:
                e.discard()
                return self.say(x.message)
            self.edits.append(e)
            self.show_lists()
            self.watch()
        self.attempt("Ouverture…", lambda: RemoteEdit(fs, target, temp), opened)

    def launch_editor(self, path):
        """Toujours un éditeur de texte : ne jamais exécuter un script venu du serveur."""
        app = Gio.AppInfo.get_default_for_type("text/plain", False)
        if app and not (hasattr(app, "get_boolean") and app.get_boolean("Terminal")):
            app.launch([Gio.File.new_for_path(path)], None)
        else:
            editor = next((e for e in (os.environ.get("EDITOR", ""), "nano", "vim", "vi") if e and shutil.which(e.split()[0])), "vi")
            self.tab.app.open_shell(f"{editor} {shlex.quote(path)}; exit", os.path.basename(path))

    # shortcut: relève les dates chaque seconde, passer à inotify si beaucoup de fichiers sont ouverts.
    def watch(self):
        if not self.watching:
            self.watching = True
            GLib.timeout_add_seconds(1, self.look)

    def look(self):
        for e in self.edits:
            if e.waiting and e.fs.open:
                self.send(e)
        self.watching = bool(self.edits) and not self.closed
        return self.watching

    def send(self, e, force=False):
        if not e.fs.open:
            return self.say("La connexion est fermée. Reconnectez l'onglet puis réessayez.")

        def done(sent):
            if sent:
                self.say(f"{e.name} enregistré sur le serveur à {time.strftime('%H:%M:%S')}")
                self.reload()
            self.show_lists()
        self.attempt(f"Enregistrement de {e.name}…", lambda: e.sync(force), done, lambda x: (self.say(str(x)), self.show_lists()))

    def retry(self, e):
        if e.conflict and not ui.confirm("Écraser la version du serveur ?", f"« {e.name} » a changé sur le serveur depuis que vous l'avez ouvert. Ces changements seront perdus.", "Écraser", True):
            return
        self.send(e, force=e.conflict)

    def forget(self, e):
        if e.dirty and not ui.confirm(f"Abandonner les modifications de « {e.name} » ?", "Elles n'ont pas été renvoyées au serveur et la copie de cet ordinateur sera effacée.", "Abandonner", True):
            return
        e.discard()
        self.edits.remove(e)
        self.show_lists()

    def adopt(self, old):
        """Reprend les fichiers ouverts et les transferts d'avant une reconnexion."""
        self.edits, old.edits = old.edits, []
        self.temp, old.temp = old.temp, None
        self.queue, old.queue = old.queue, Queue()
        self.queue.finished = self.transferred
        self.queue.reconnect(self.ssh or self.fs)
        for e in self.edits:
            if not isinstance(e.fs, Sudo):
                e.fs = self.fs
        self.show_lists()
        if self.edits:
            self.watch()

    def close(self):
        """Fin de l'onglet. Une copie non renvoyée est gardée sur l'ordinateur."""
        self.closed = True
        for j in self.jobs:
            j.cancel()
        self.queue.abandon()
        for e in self.edits:
            if not e.dirty:
                e.discard()
        self.edits = []
        if self.temp:
            try:
                os.rmdir(self.temp)  # échoue, volontairement, s'il reste une copie non renvoyée
            except OSError:
                pass

    # Listes du bas

    def show_lists(self):
        for w in self.lists.get_children():
            w.destroy()
        self.rows = {}
        for e in self.edits:
            row = ui.cls(Gtk.Box(spacing=2, margin_start=6), "small")
            row.pack_start(Gtk.Image.new_from_icon_name("dialog-warning-symbolic" if e.failure else "document-edit-symbolic", Gtk.IconSize.MENU), False, False, 0)
            row.pack_start(Gtk.Label(label=e.name + ("  (sudo)" if isinstance(e.fs, Sudo) else ""), xalign=0, ellipsize=2, tooltip_text=e.remote), True, True, 4)
            if e.failure:
                row.add(ui.button("Écraser" if e.conflict else "Réessayer", action=lambda e=e: self.retry(e)))
                row.add(ui.button("Ma copie", tip="Voir ma copie dans le gestionnaire de fichiers", action=lambda e=e: ui.open_path(os.path.dirname(e.local))))
            row.add(ui.button("", tip="Ne plus renvoyer ce fichier", name="window-close-symbolic", action=lambda e=e: self.forget(e)))
            self.lists.add(row)
            if e.failure:
                self.lists.add(ui.cls(Gtk.Label(label=str(e.failure), xalign=0, wrap=True, margin_start=6, max_width_chars=30), "small", "warning"))
        if self.queue.items:
            head = ui.cls(Gtk.Box(margin_start=6), "small")
            head.pack_start(Gtk.Label(label="Transferts", xalign=0), True, True, 0)
            head.add(ui.button("", tip="Tout reprendre", name="media-playback-start-symbolic", action=lambda: (self.queue.resume(), self.show_lists())))
            head.add(ui.button("", tip="Effacer les terminés", name="edit-clear-symbolic", action=lambda: (self.queue.clear(), self.show_lists())))
            self.lists.add(head)
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
            for t in (self.queue.active + [t for t in reversed(self.queue.items) if t.is_finished])[:200]:
                box.add(self.transfer_row(t))
            s = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True, max_content_height=170)
            s.add(box)
            self.lists.add(s)
            GLib.timeout_add(400, self.progress, self.rows)
        self.lists.show_all()
        self.progress(self.rows)

    def transfer_row(self, t):
        row, col = ui.cls(Gtk.Box(spacing=2, margin_start=6), "small"), Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        row.pack_start(art.icon("#arrow.up orange" if t.upload else "#arrow.down bleu", 14), False, False, 2)
        col.add(Gtk.Label(label=t.name, xalign=0, ellipsize=2, tooltip_text=t.destination))
        bar, text = Gtk.ProgressBar(), Gtk.Label(xalign=0, wrap=True, wrap_mode=2, max_width_chars=26)
        bar.get_accessible().set_name(f"Avancement de {t.name}")
        col.add(bar)
        col.add(text)
        row.pack_start(col, True, True, 2)
        go = ui.button("", tip="Pause ou reprise", name="media-playback-pause-symbolic", action=lambda: self.pause(t))
        stop = ui.button("", tip="Annuler", name="window-close-symbolic", action=lambda: ui.background(t.cancel))
        row.add(go)
        row.add(stop)
        self.rows[t] = (bar, text, go, stop)
        return row

    def pause(self, t):
        if t.state in ("running", "waiting"):
            t.pause()
        else:
            t.retry()
            self.queue.start()

    def progress(self, rows):
        if self.closed or rows is not self.rows:
            return False
        for t, (bar, text, go, stop) in rows.items():
            total = t.total
            amount = f"{ui.size(t.done)} sur {ui.size(total)}" if total is not None else "Préparation…"
            left = f" · reste {int((total - t.done) / t.speed) // 60} min {int((total - t.done) / t.speed) % 60} s" if total and t.speed > 0 else ""
            text.set_text({"waiting": "En attente", "paused": "En pause · " + amount, "done": "Terminé · " + ui.size(total or 0), "cancelled": "Annulé. " + t.note,
                           "failed": t.error, "running": amount + (f" · {ui.size(t.speed)}/s" if t.speed else "") + left}[t.state])
            c = text.get_style_context()
            c.add_class("warning") if t.state == "failed" else c.remove_class("warning")
            bar.set_fraction(min(1, t.done / total) if total else 0)
            for w in (bar, go, stop):
                w.set_visible(not t.is_finished)
            go.get_child().get_children()[0].set_from_icon_name("media-playback-pause-symbolic" if t.state in ("running", "waiting") else "media-playback-start-symbolic", Gtk.IconSize.BUTTON)
        return bool(self.queue.active)

    # Souris et clavier

    def clicked(self, v, e):
        if e.button != 3 or e.window != v.get_bin_window():
            return False
        hit = v.get_path_at_pos(int(e.x), int(e.y))
        if hit and not v.get_selection().path_is_selected(hit[0]):
            v.get_selection().unselect_all()
            v.get_selection().select_path(hit[0])
        elif not hit:
            v.get_selection().unselect_all()
        return ui.popup(self.menu(), e)

    def key(self, v, e):
        if e.keyval == Gdk.KEY_Delete:
            self.delete(self.selected)
        elif e.keyval == Gdk.KEY_BackSpace:
            self.up()
        elif e.keyval == Gdk.KEY_F2 and len(self.selected) == 1:
            self.rename(self.selected[0])
        elif e.keyval == Gdk.KEY_F5:
            self.open(self.path)
        else:
            return False
        return True

    def menu(self):
        s = self.selected
        if not s:
            return ui.menu([("Actualiser", "", lambda: self.open(self.path)), ("Nouveau dossier…", "", self.make_folder), ("Nouveau fichier…", "", self.make_file)])
        f, out = s[0], []
        if len(s) == 1:
            if not f.is_dir:
                out.append(("Ouvrir" if self.is_local else "Modifier", "", lambda: self.edit(f)))
            out.append(("Renommer…", "", lambda: self.rename(f)))
            if self.fs.modes:
                out.append(("Permissions…", "", lambda: self.chmod(f)))
        paths = [self.full(x) for x in s]
        out.append(("Copier le chemin", "", lambda: Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).set_text("\n".join(paths), -1)))
        if self.tab.is_terminal:
            out.append(("Écrire le chemin dans le terminal", "", lambda: self.tab.term.write(" ".join(map(shlex.quote, paths)).encode("utf-8", "surrogateescape"))))
        if not self.is_local:
            out.append(("Télécharger…", "", self.ask_download))
        return ui.menu(out + [None, ("Supprimer…", "", lambda: self.delete(s))])


class Dual(Gtk.Paned):
    """Cet ordinateur à gauche, le serveur à droite."""

    def __init__(self, fs, tab):
        super().__init__(wide_handle=True)
        self.local, self.remote = FilePanel(Local(), tab, "Cet ordinateur"), FilePanel(fs, tab, f"{KINDS[tab.session.kind]} : {tab.title}")
        middle = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10, valign=Gtk.Align.CENTER, margin=4)
        middle.add(ui.button("", tip="Envoyer vers le serveur", name="go-next-symbolic", flat=False, action=lambda: self.remote.upload([self.local.full(f) for f in self.local.selected])))
        middle.add(ui.button("", tip="Copier sur cet ordinateur", name="go-previous-symbolic", flat=False, action=lambda: self.remote.selected and self.remote.download(self.remote.selected, self.local.path)))
        right = Gtk.Box()
        right.pack_start(middle, False, False, 0)
        right.pack_start(self.remote, True, True, 0)
        self.pack1(self.local, True, False)
        self.pack2(right, True, False)
        self.remote.arrived = lambda d: d == self.local.path and self.local.reload()
        self.connect_after("map", lambda *_: self.set_position(self.get_allocated_width() // 2) if self.get_allocated_width() > 100 else None)
        self.show_all()
        self.local.refresh_state()
        self.remote.refresh_state()
        self.local.open("")
        self.remote.open("")
