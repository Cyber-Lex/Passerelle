"""Outils réseau : ping, traceroute, DNS et test de ports."""
from concurrent.futures import ThreadPoolExecutor

from gi.repository import GLib, Gtk

from . import network, ui
from .files import Cancelled, CommandError, current

MODES = {"ping": ("Ping", ["N°", "Temps (ms)"]), "route": ("Traceroute", ["Saut", "Machine", "Temps (ms)"]), "dns": ("DNS", ["Type", "Valeur", "Durée de vie (s)"]), "ports": ("Ports", ["Port", "État"])}


class NetworkWindow(Gtk.Window):
    def __init__(self, app, host):
        super().__init__(title="Outils réseau", transient_for=app.window)
        self.set_default_size(640, 460)
        self.job, self.mode = None, "ping"
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin=10)
        self.add(box)
        row, first = Gtk.Box(halign=Gtk.Align.CENTER), None
        for k, (label, _) in MODES.items():
            b = Gtk.RadioButton.new_with_label_from_widget(first, label)
            first = first or b
            b.set_mode(False)
            b.connect("toggled", lambda b, k=k: b.get_active() and self.set_mode(k))
            row.add(b)
        row.get_style_context().add_class("linked")
        box.add(row)
        row = Gtk.Box(spacing=8)
        self.host = Gtk.Entry(text=host, placeholder_text="serveur.exemple.fr", hexpand=True)
        self.host.get_accessible().set_name("Machine")
        self.ports = Gtk.Entry(text="22, 80, 443, 3389, 5900", width_chars=26, no_show_all=True)
        self.ports.get_accessible().set_name("Ports")
        self.go = Gtk.Button(label="Lancer")
        for w in (self.host, self.ports):
            w.connect("activate", lambda *_: self.toggle())
            row.pack_start(w, w is self.host, True, 0)
        self.go.connect("clicked", lambda *_: self.toggle())
        row.add(self.go)
        box.add(row)
        self.scroll = Gtk.ScrolledWindow(shadow_type=Gtk.ShadowType.IN)
        box.pack_start(self.scroll, True, True, 0)
        self.status = Gtk.Label(xalign=0, wrap=True, selectable=True)
        box.add(self.status)
        self.connect("destroy", lambda *_: self.job and self.job.cancel())
        self.set_mode("ping")
        self.show_all()
        self.host.grab_focus()

    def set_mode(self, k):
        self.stop()
        self.mode = k
        names = MODES[k][1]
        self.store, view = Gtk.ListStore(*[str] * len(names)), Gtk.TreeView()
        view.set_model(self.store)
        for i, n in enumerate(names):
            c = Gtk.TreeViewColumn(n, Gtk.CellRendererText(), text=i)
            c.set_resizable(True)
            view.append_column(c)
        if self.scroll.get_child():
            self.scroll.get_child().destroy()
        self.scroll.add(view)
        view.show()
        self.ports.set_visible(k == "ports")
        self.status.set_text("")

    def stop(self):
        if self.job:
            self.job.cancel()
            self.job = None
        self.go.set_label("Lancer")

    def toggle(self):
        if self.job:
            return self.stop()
        try:
            h = network.host(self.host.get_text())
            wanted = network.ports(self.ports.get_text()) if self.mode == "ports" else []
        except CommandError as e:
            return self.status.set_text(str(e))
        self.store.clear()
        self.status.set_text("En cours…")
        store, mode = self.store, self.mode
        add = lambda *r: GLib.idle_add(lambda: store.append([str(v) for v in r]) and False)

        def work():
            job = current.job
            if mode == "ping":
                times, last = [], ""
                for l in network.lines(job, network.ping_args(h, 20)):
                    t = network.ping_time(l)
                    if t:
                        times.append(t[1])
                        add(t[0], f"{t[1]:.2f}")
                    elif l:
                        last = l if "packets" in l or not times else last
                return (f"Moyenne {sum(times) / len(times):.2f} ms · {last}" if times else f"Aucune réponse. {last}")
            if mode == "route":
                n = 0
                for l in network.lines(job, network.route_args(h)):
                    t = network.hop(l)
                    if t:
                        n += 1
                        add(t[0], t[1], "" if t[2] is None else f"{t[2]:.2f}")
                    elif not n and l:
                        GLib.idle_add(lambda l=l: self.status.set_text(l) and False)
                return f"{n} étape(s)"
            if mode == "dns":
                rows = network.dns(h)
                for r in rows:
                    add(*r)
                return f"{len(rows)} enregistrement(s)"
            opened = 0
            with ThreadPoolExecutor(32) as pool:
                for p, r in zip(wanted, pool.map(lambda p: None if job.cancelled else network.test(h, p), wanted)):
                    if job.cancelled:
                        raise Cancelled()
                    opened += r == "Ouvert"
                    add(p, r)
            return f"{opened} port(s) ouvert(s) sur {len(wanted)}"

        def finish(text):
            self.job = None
            self.go.set_label("Lancer")
            self.status.set_text(str(text))
        self.go.set_label("Arrêter")
        self.job = ui.background(work, finish, finish)
