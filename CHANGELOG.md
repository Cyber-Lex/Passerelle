# Journal des versions

## 0.20.0

Réécriture complète en Rust. Un seul code pour macOS, Linux et Windows remplace les versions Swift et Python.

### Nouveau
- Version Windows 10 et 11, avec installateur, sans droits d'administrateur.
- Paquets Linux pour PC et ARM, sans Python, GTK ni FreeRDP à installer.
- SSH, SFTP, FTP, S3, RDP et VNC intégrés au programme : plus d'appel à `ssh`, `curl` ou `xfreerdp`.
- RDP : décodage sur un fil séparé, H.264 par le système, profils de qualité, statistiques, finesse Retina.
- Générateur de clés SSH, mini-serveurs HTTP et TFTP, balayage du réseau, réveil à distance.
- Raccourcis clavier réglables ; création de dossiers par clic droit dans le panneau des sessions.

### Sécurité
- Un serveur SSH connu qui présente une clé d'un autre type est signalé, au lieu de passer pour une première connexion.
- Une clé marquée `@revoked` dans `known_hosts` est refusée.
- Importer un fichier de sessions qui lancent une commande locale affiche un avertissement.

### Changé
- Les sessions de la 0.10 sont copiées au premier lancement ; ses fichiers ne sont que lus.
- Sous Linux et Windows, les raccourcis prennent Ctrl+Maj, car Ctrl seul appartient au terminal.
- Linux demande la glibc 2.31 ou plus récente : Alpine n'est plus pris en charge.
- Les fichiers à télécharger quittent le dépôt pour la page Releases.

### Limites connues
- Programmes non signés auprès d'Apple ni de Microsoft : avertissement au premier lancement.
- Mosh absent sous Windows ; X11 y demande VcXsrv.
- `zbus` 5, employé sous Linux pour le trousseau, a une faille de blocage local (RUSTSEC-2026-0724), sans correctif compatible pour l'instant.

La liste complète est dans [BACKLOG.md](BACKLOG.md).

## 0.10

Versions macOS (Swift, FreeRDP) et Linux (Python, GTK 3). Son code et ses fichiers à télécharger sont dans la branche [`v0.10`](https://github.com/Cyber-Lex/Passerelle/tree/v0.10).
