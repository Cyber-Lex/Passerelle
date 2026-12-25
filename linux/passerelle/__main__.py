import os, sys


def verify():
    """Liste ce qui est présent. Échoue s'il manque un élément indispensable. Ne demande pas d'écran."""
    import shutil, subprocess
    import gi
    bad = False

    def look(label, ok, needed=False):
        nonlocal bad
        bad |= needed and not ok
        print(f"  {'✓' if ok else '✗' if needed else '–'} {label}{'' if ok else ' : manque' if needed else ' : absent (facultatif)'}")

    def library(*names):
        for n, v in names:
            try:
                gi.require_version(n, v)
                return True
            except ValueError:
                pass
        return False
    try:
        import cairo
        gi.require_foreign("cairo")
        drawing = True
    except ImportError:
        drawing = False
    look("Python 3.9 ou plus récent", sys.version_info >= (3, 9), True)
    look("GTK 3", library(("Gtk", "3.0")), True)
    look("Terminal (VTE)", library(("Vte", "2.91")), True)
    look("Dessin (pycairo)", drawing, True)
    for label, command in (("SSH et SFTP", "ssh"), ("FTP et S3 (curl)", "curl"), ("setsid", "setsid")):
        look(label, shutil.which(command), True)
    if shutil.which("fc-list"):  # sans police de texte, tout s'affiche en petits carrés
        fonts = lambda q: subprocess.run(["fc-list", q, "family"], stdout=subprocess.PIPE).stdout.decode("utf-8", "replace")
        look("Police à chasse fixe", any("Emoji" not in l for l in fonts(":spacing=100:lang=fr").splitlines()), True)
        look("Emoji en couleurs", "Emoji" in fonts(""))
    look("Trousseau (libsecret)", library(("Secret", "1")))
    look("VNC (gtk-vnc)", library(("GtkVnc", "2.0")))
    look("RDP (FreeRDP)", shutil.which("xfreerdp3") or shutil.which("xfreerdp"))
    look("Mosh", shutil.which("mosh"))
    look("Pages web dans un onglet (WebKitGTK)", library(("WebKit2", "4.1"), ("WebKit2", "4.0")))
    sys.exit(bad)


def main():
    launcher = os.path.realpath(sys.argv[0])
    if sys.argv[1:2] == ["--console"]:
        from .console import main as console
        return console(sys.argv[2:])
    if sys.argv[1:] == ["--version"]:
        from . import VERSION
        return print("Passerelle", VERSION)
    if sys.argv[1:] == ["--verifier"]:
        return verify()
    # FreeRDP s'affiche dans une fenêtre X11 : sous Wayland, passer par XWayland quand il est là.
    forced = bool(os.environ.get("DISPLAY")) and "GDK_BACKEND" not in os.environ
    if forced:
        os.environ["GDK_BACKEND"] = "x11"
    try:
        import gi
        gi.require_version("Gtk", "3.0")
        gi.require_version("Vte", "2.91")
        from gi.repository import Gtk
        import cairo
    except (ImportError, ValueError) as e:
        sys.exit(f"Passerelle : il manque une bibliothèque ({e}).\nDebian, Ubuntu : sudo apt install python3-gi python3-gi-cairo gir1.2-gtk-3.0 gir1.2-vte-2.91\nAilleurs : relancez installer.sh, fourni avec Passerelle.")
    if not Gtk.init_check([])[0]:
        sys.exit("Passerelle : aucun affichage graphique disponible.")
    if "PASSERELLE_ASKPASS" in os.environ:
        from .askpass import main as ask
        sys.exit(ask(sys.argv[1] if len(sys.argv) > 1 else ""))
    from gi.repository import GLib
    GLib.set_prgname("passerelle")
    GLib.set_application_name("Passerelle")
    from .app import App
    import signal
    app = App(launcher, forced)
    # Arrêt de la session du bureau ou kill : couper proprement les connexions.
    GLib.unix_signal_add(GLib.PRIORITY_HIGH, signal.SIGTERM, lambda: ([t.stop() for t in app.tabs], app.quit()) and False)
    sys.exit(app.run([]))


if __name__ == "__main__":
    main()
