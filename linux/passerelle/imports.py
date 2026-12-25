"""Import de ~/.ssh/config et des sessions MobaXterm (observation du format)."""
from .session import Invalid, Session


def ssh_config(text):
    """ssh relit lui-même le fichier : l'alias suffit."""
    out = []
    for line in text.splitlines():
        w = line.replace("=", " ").replace("\t", " ").split()
        if not w or w[0].lower() != "host":
            continue
        for name in w[1:]:
            if name.startswith("#"):
                break
            if not any(c in name for c in '*?!"'):
                out.append(Session(name=name, host=name, folder="~/.ssh/config"))
    return out


# Icône par défaut de chaque type, d'après la description publique du format (gist de Ruzgfpegk).
ICONS = {109: "ssh", 98: "telnet", 91: "rdp", 128: "vnc", 130: "ftp", 140: "sftp", 131: "serial", 97: "shell", 313: "web", 145: "mosh", 343: "s3"}


def mobaxterm(text):
    """Sections [Bookmarks…], entrées « nom=#icône#type%hôte%port%utilisateur%… ». Les mots de passe ne sont jamais lus."""
    out, active, folder = [], False, ""
    for line in text.splitlines():
        if line.startswith("["):
            active, folder = line.startswith("[Bookmarks"), ""
            continue
        key, eq, value = line.partition("=")
        if not active or not eq:
            continue
        if key == "SubRep":
            folder = value.replace("\\", "/")
            continue
        parts = value.split("#")
        f = parts[2].split("%") if len(parts) > 2 else []
        kind = {"0": "ssh", "4": "rdp", "5": "vnc", "7": "sftp", "11": "web"}.get(f[0]) if len(f) > 2 else None
        if not kind:
            continue
        s = Session(name=key, folder=folder, kind=kind, host=f[1])
        if kind != "web" and f[2].isdigit():
            s.port = int(f[2])
        # « <…> » désigne une demande à la connexion ou un identifiant du coffre.
        if kind not in ("vnc", "web") and len(f) > 3 and f[3][:1] not in ("<", "["):
            s.user = f[3]
        if parts[1].isdigit() and ICONS.get(int(parts[1]), kind) != kind:
            s.icon = "type:" + ICONS[int(parts[1])]
        try:
            s.validate()
        except Invalid:
            continue
        out.append(s)
    return out
