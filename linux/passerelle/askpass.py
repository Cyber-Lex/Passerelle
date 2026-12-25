"""ssh relance ce programme pour poser ses questions quand un mot de passe est enregistré."""
import os, sys

from .session import is_password_prompt


def environment(s, launcher, folder):
    return {"SSH_ASKPASS": launcher, "SSH_ASKPASS_REQUIRE": "force", "PASSERELLE_ASKPASS": s.id, "PASSERELLE_USER": s.user, "PASSERELLE_HOST": s.host,
            "PASSERELLE_ONCE": os.path.join(folder, "une-fois-" + os.urandom(6).hex())}


def claim(path):
    """Crée le fichier ; faux s'il existait déjà."""
    try:
        os.close(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
        return True
    except OSError:
        return False


def main(prompt):
    e = os.environ
    from . import ui
    # Une seule tentative automatique : un mot de passe périmé ne doit pas verrouiller le compte.
    if is_password_prompt(prompt, e.get("PASSERELLE_USER", ""), e.get("PASSERELLE_HOST", "")) and claim(e.get("PASSERELLE_ONCE", "")):
        saved = ui.password(e["PASSERELLE_ASKPASS"])
        if saved is not None:
            print(saved)
            return 0
    kind = e.get("SSH_ASKPASS_PROMPT", "")
    if kind == "none":  # simple information, par exemple « touchez votre clé de sécurité »
        return 0
    if kind == "confirm":
        return 0 if ui.confirm("Connexion SSH", prompt, "Autoriser") else 1
    if "(yes/no" in prompt:
        print("yes" if ui.confirm("Clé d'hôte inconnue", prompt, "Faire confiance") else "no")
        return 0
    answer = ui.ask_secret("Connexion SSH", prompt)
    if answer is None:
        return 1
    print(answer)
    return 0
