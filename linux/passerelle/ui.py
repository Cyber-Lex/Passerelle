"""Aides communes de l'interface : tâches en arrière-plan, boîtes de dialogue, mots de passe, réglages, style."""
import json, os, sys, threading, traceback

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gio, GLib, Gtk

from . import art
from .files import Cancelled, CommandError, Job, current
from .session import write_private

CONFIG = os.path.join(GLib.get_user_config_dir(), "passerelle")
DATA = os.path.join(GLib.get_user_data_dir(), "passerelle")
STATE = os.path.join(os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state"), "passerelle")
APP_ID = "io.github.passerelle.Passerelle"


class Settings(dict):
    """Réglages de l'interface, dans un petit fichier JSON."""
    DEFAULTS = {"theme": "system", "font": "", "size": 11, "scheme": "Automatique", "highlight": True, "monitoring": True, "sidebar": True, "width": 260, "recent": [], "window": [1180, 768], "cursor": "block", "scrollback": 10000, "open": []}

    def __init__(self):
        super().__init__(self.DEFAULTS)
        self.path = os.path.join(CONFIG, "reglages.json")
        try:
            with open(self.path, encoding="utf-8") as f:
                d = json.load(f)
            self.update({k: v for k, v in d.items() if type(v) is type(self.DEFAULTS.get(k))})
        except (OSError, ValueError, AttributeError):
            pass

    def put(self, **changes):
        self.update(changes)
        try:
            write_private(self.path, json.dumps(self, ensure_ascii=False, indent=2).encode())
        except OSError as e:
            print("Réglages non enregistrés :", e, file=sys.stderr)


settings = Settings()


def log(text):
    """Journal de diagnostic : ni nom de serveur, ni utilisateur, ni texte de terminal."""
    path = os.path.join(STATE, "diagnostic.log")
    try:
        os.makedirs(STATE, mode=0o700, exist_ok=True)
        if os.path.exists(path) and os.path.getsize(path) > 1 << 20:
            os.replace(path, path + ".1")
        with open(path, "a", encoding="utf-8") as f:
            f.write(f"{GLib.DateTime.new_now_local().format('%F %T')} {text}\n")
        os.chmod(path, 0o600)
    except OSError:
        pass


def background(work, done=None, failed=None):
    """`work` dans un fil, puis `done(résultat)` ou `failed(erreur)` dans l'interface. Rend le travail, annulable."""
    job = Job()

    def thread():
        current.job = job
        try:
            r = work()
            job.cancelled or GLib.idle_add(lambda: (done(r) if done else None) and False)
        except Cancelled:
            pass
        except (CommandError, OSError, ValueError) as e:
            message = e
            if not job.cancelled:
                GLib.idle_add(lambda: ((failed or error)(message)) and False)
        except Exception:
            log(traceback.format_exc())
            message = RuntimeError(f"Erreur inattendue : {sys.exc_info()[1]}")
            GLib.idle_add(lambda: ((failed or error)(message)) and False)
    threading.Thread(target=thread, daemon=True).start()
    return job


def on_main(work):
    """Appelé d'un fil de travail : exécute dans l'interface et attend le résultat."""
    ready, out = threading.Event(), []

    def go():
        try:
            out.append(work())
        except Exception:  # sinon le fil attendrait toujours
            log(traceback.format_exc())
            out.append(None)
        ready.set()
        return False
    GLib.idle_add(go)
    ready.wait()
    return out[0]


def window():
    app = Gio.Application.get_default()
    return app.get_active_window() if app else None


def error(e, title="Passerelle"):
    d = Gtk.MessageDialog(transient_for=window(), modal=True, message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.CLOSE, text=title)
    d.format_secondary_text(str(e))
    d.connect("response", lambda d, r: d.destroy())
    d.show_all()


def confirm(title, detail="", action="Continuer", danger=False):
    d = Gtk.MessageDialog(transient_for=window(), modal=True, message_type=Gtk.MessageType.QUESTION, buttons=Gtk.ButtonsType.NONE, text=title)
    d.format_secondary_text(detail)
    d.add_button("Annuler", Gtk.ResponseType.CANCEL)
    b = d.add_button(action, Gtk.ResponseType.OK)
    b.get_style_context().add_class("destructive-action" if danger else "suggested-action")
    d.set_default_response(Gtk.ResponseType.CANCEL if danger else Gtk.ResponseType.OK)
    ok = d.run() == Gtk.ResponseType.OK
    d.destroy()
    return ok


def ask(title, fields, action="OK", detail=""):
    """`fields` : (libellé, valeur, secret). Rend la liste des réponses, ou None."""
    d = Gtk.Dialog(title=title, transient_for=window(), modal=True)
    d.add_button("Annuler", Gtk.ResponseType.CANCEL)
    d.add_button(action, Gtk.ResponseType.OK).get_style_context().add_class("suggested-action")
    d.set_default_response(Gtk.ResponseType.OK)
    d.set_default_size(420, -1)
    g = Gtk.Grid(row_spacing=8, column_spacing=10, margin=14)
    d.get_content_area().add(g)
    if detail:
        l = Gtk.Label(label=detail, xalign=0, wrap=True, max_width_chars=60)
        g.attach(l, 0, 0, 2, 1)
    entries = []
    for i, (label, value, secret) in enumerate(fields):
        e = Gtk.Entry(text=value, visibility=not secret, activates_default=True, hexpand=True)
        if secret:
            e.set_input_purpose(Gtk.InputPurpose.PASSWORD)
        l = Gtk.Label(label=label, xalign=1)
        l.set_mnemonic_widget(e)
        g.attach(l, 0, i + 1, 1, 1)
        g.attach(e, 1, i + 1, 1, 1)
        entries.append(e)
    d.show_all()
    next((e for e in entries if not e.get_text()), entries[0]).grab_focus()
    out = [e.get_text() for e in entries] if d.run() == Gtk.ResponseType.OK else None
    d.destroy()
    return out


def ask_secret(title, detail):
    r = ask(title, [("Mot de passe", "", True)], "Se connecter", detail)
    return r[0] if r else None


def choose(title, action=Gtk.FileChooserAction.OPEN, folder="", name="", many=False, hidden=False):
    save = action == Gtk.FileChooserAction.SAVE
    d = Gtk.FileChooserDialog(title=title, transient_for=window(), modal=True, action=action, select_multiple=many, do_overwrite_confirmation=True)
    d.add_button("Annuler", Gtk.ResponseType.CANCEL)
    d.add_button("Enregistrer" if save else "Choisir", Gtk.ResponseType.OK)
    d.set_default_response(Gtk.ResponseType.OK)
    if folder:
        d.set_current_folder(os.path.expanduser(folder))
    if name:
        d.set_current_name(name)
    d.set_show_hidden(hidden)
    out = d.get_filenames() if d.run() == Gtk.ResponseType.OK else []
    d.destroy()
    return out if many else (out[0] if out else None)


def open_path(path):
    """Ouvre un dossier dans le gestionnaire de fichiers."""
    try:
        Gio.AppInfo.launch_default_for_uri(GLib.filename_to_uri(path, None), None)
    except GLib.Error as e:
        error(f"{path}\n{e.message}")


# Composants

def button(label="", spec="", tip="", action=None, size=16, name=None, flat=True):
    """`spec` : dessin de Passerelle ; `name` : icône symbolique du thème."""
    b = Gtk.Button()
    row = Gtk.Box(spacing=6)
    if spec:
        row.add(art.icon(spec, size))
    if name:
        row.add(Gtk.Image.new_from_icon_name(name, Gtk.IconSize.BUTTON))
    if label:
        row.add(Gtk.Label(label=label))
    b.add(row)
    if flat:
        b.set_relief(Gtk.ReliefStyle.NONE)
    if tip:
        b.set_tooltip_text(tip)
    if tip or label:
        b.get_accessible().set_name(label or tip)
    if action:
        b.connect("clicked", lambda *_: action())
    return b


def menu(items):
    """(libellé, icône, action) ; None : séparateur ; action None : grisé ; action liste : sous-menu."""
    m = Gtk.Menu()
    for it in items:
        if it is None:
            m.append(Gtk.SeparatorMenuItem())
            continue
        label, spec, action = it
        i, row = Gtk.MenuItem(), Gtk.Box(spacing=8)
        if spec:
            row.add(art.icon(spec, 16))
        row.add(Gtk.Label(label=label, xalign=0))
        i.add(row)
        i.get_accessible().set_name(label)
        if isinstance(action, list):
            i.set_submenu(menu(action))
        elif action:
            i.connect("activate", lambda _, a=action: a())
        i.set_sensitive(bool(action))
        m.append(i)
    m.show_all()
    return m


def popup(m, event=None, widget=None):
    if widget:
        m.popup_at_widget(widget, Gdk.Gravity.SOUTH_WEST, Gdk.Gravity.NORTH_WEST, None)
    else:
        m.popup_at_pointer(event)
    return True


def size(n):
    n = float(n)
    for u in ("o", "Ko", "Mo", "Go"):
        if n < 1000:
            return f"{n:.0f} {u}" if u == "o" or n >= 100 else f"{n:.1f} {u}".replace(".", ",")
        n /= 1000
    return f"{n:.1f} To".replace(".", ",")


# Mots de passe : service de secrets du bureau (GNOME, KDE, KeePassXC). Jamais dans un fichier de Passerelle.

def _secret():
    gi.require_version("Secret", "1")
    from gi.repository import Secret
    return Secret, Secret.Schema.new(APP_ID, Secret.SchemaFlags.NONE, {"session": Secret.SchemaAttributeType.STRING})


def password(id):
    try:
        Secret, schema = _secret()
        return Secret.password_lookup_sync(schema, {"session": id}, None)
    except (ValueError, ImportError, GLib.Error):
        return None


def set_password(id, value):
    try:
        Secret, schema = _secret()
        if Secret.password_store_sync(schema, {"session": id}, Secret.COLLECTION_DEFAULT, "Passerelle", value, None):
            return
        why = "refusé"
    except (ValueError, ImportError):
        why = "libsecret n'est pas installé"
    except GLib.Error as e:
        why = e.message
    raise CommandError(f"Le mot de passe n'a pas pu être gardé dans le trousseau du bureau ({why}). Laissez le champ vide : il sera demandé à la connexion.")


def forget_password(id):
    try:
        Secret, schema = _secret()
        Secret.password_clear_sync(schema, {"session": id}, None)
    except (ValueError, ImportError, GLib.Error):
        pass


# Style

CSS = b"""
.ribbon { padding: 4px 8px; border-bottom: 1px solid alpha(@theme_fg_color, 0.1); }
.ribbon button { padding: 4px 8px; border-radius: 9px; min-width: 52px; }
.ribbon label { font-size: 11px; font-weight: 500; }
.on { background: alpha(#ff9500, 0.28); }
.rail button { padding: 8px 5px; border-radius: 8px; }
.rail button:checked { background: alpha(@theme_selected_bg_color, 0.25); }
.card { background: @theme_base_color; border: 1px solid alpha(@theme_fg_color, 0.12); border-radius: 9px; }
.tabs { padding: 4px 0; }
.tab { padding: 2px 4px 2px 9px; border-radius: 8px; background: alpha(@theme_fg_color, 0.05); border: 1px solid transparent; }
.tab.active { background: @theme_base_color; border-color: @theme_selected_bg_color; }
.tab button { padding: 0 2px; min-height: 22px; min-width: 18px; }
.tab.ended label { opacity: 0.55; }
.pane-title { padding: 1px 8px; font-size: 11px; }
.pane-title.active { background: alpha(@theme_selected_bg_color, 0.3); }
.monitor { padding: 2px 8px; font-size: 11px; border-top: 1px solid alpha(@theme_fg_color, 0.1); }
.warning { color: #d97706; }
.failure { color: #dc3545; }
.tools button { padding: 3px; min-width: 20px; min-height: 22px; }
.sudo { background: #b3261e; color: white; padding: 3px 8px; }
.tile { padding: 12px 16px; border-radius: 10px; }
.title { font-size: 26px; font-weight: 700; }
.subtle { opacity: 0.65; }
.small { font-size: 11px; }
.kind { padding: 5px 4px; border-radius: 9px; min-width: 50px; }
.kind:checked { background: alpha(@theme_selected_bg_color, 0.3); }
"""


def cls(widget, *names):
    for n in names:
        widget.get_style_context().add_class(n)
    return widget


def apply_theme():
    s, wanted = Gtk.Settings.get_default(), settings["theme"]
    dark = wanted == "dark"
    source = Gio.SettingsSchemaSource.get_default()
    schema = source and source.lookup("org.gnome.desktop.interface", True)
    if wanted == "system":
        dark = bool(schema and schema.has_key("color-scheme") and Gio.Settings.new("org.gnome.desktop.interface").get_string("color-scheme") == "prefer-dark") or s.props.gtk_theme_name.lower().endswith("dark")
    s.props.gtk_application_prefer_dark_theme = dark
    return dark


def load_style():
    p = Gtk.CssProvider()
    p.load_from_data(CSS)
    Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), p, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
    apply_theme()
