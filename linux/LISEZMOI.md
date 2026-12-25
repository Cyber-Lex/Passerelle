# Passerelle pour Linux

Terminal à onglets et connexions distantes : SSH, Mosh, Telnet, port série, SFTP, FTP, S3, RDP, VNC et pages web.
Même format de sessions que la version Mac : un export de l'une s'importe dans l'autre, sans les mots de passe.

## Installer

| Distribution | Commande |
|---|---|
| Debian 11 à 13, Ubuntu 22.04 et suivantes, Mint, Pop!_OS… | `sudo apt install ./passerelle_0.10_all.deb` |
| Fedora | `sudo dnf install ./passerelle-0.10-1.noarch.rpm` |
| openSUSE | `sudo zypper install --allow-unsigned-rpm ./passerelle-0.10-1.noarch.rpm` |
| Arch, Alpine et les autres | `tar xf passerelle-0.10-linux.tar.gz && cd passerelle-0.10-linux && sudo ./installer.sh` |

Sans droits d'administrateur : `./installer.sh --utilisateur`. Le même paquet convient aux PC (x86) et aux machines ARM.
`passerelle --verifier` liste ce qui est présent et ce qui manque.

Pour retirer : `sudo apt remove passerelle`, `sudo dnf remove passerelle`, `sudo zypper remove passerelle` ou `sudo ./installer.sh --supprimer`. Vos sessions restent.

## Raccourcis

Ctrl+Maj+T terminal, +N session, +D dupliquer, +W fermer, +C copier, +V coller, +F rechercher, +S enregistrer la sortie, +P palette, +B barre latérale.
Ctrl+Tab et Ctrl+Page suivante : onglet suivant. Ctrl+Alt+1 à 4 : volets. Ctrl+Plus et Ctrl+Moins : taille du texte. F11 : plein écran.
Dans un bureau distant, toutes les touches partent vers lui, sauf Ctrl+Tab en VNC.

## Où sont mes données

| Dossier | Contenu |
|---|---|
| `~/.config/passerelle` | Sessions, macros, réglages |
| `~/.local/share/passerelle/copies` | Copies automatiques des sessions |
| `~/.local/state/passerelle` | Journaux |

Les mots de passe sont dans le trousseau du bureau (GNOME, KDE, KeePassXC), jamais dans ces fichiers.

## Développer

`linux/bin/passerelle` lance l'application depuis le projet. `linux/construire.sh` fabrique les paquets.
