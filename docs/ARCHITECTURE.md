# Architecture

Quatre crates, chacun ne connaissant que les précédents :

| Crate | Rôle |
|---|---|
| `coeur` | sessions, validation, enregistrement, imports, recherche, coloration ; `unsafe` interdit |
| `systeme` | dossiers, polices, ouverture de fichiers et trousseau, un fichier par système |
| `connexions` | protocoles, fichiers, tunnels, transferts et outils réseau, derrière des traits, sans interface |
| `application` | la fenêtre |

## Choix

| Sujet | Choix | Raison |
|---|---|---|
| Interface | egui | un seul code et une seule apparence sur trois systèmes |
| Terminal | `alacritty_terminal`, dessin propre | émulation éprouvée |
| SSH, SFTP, tunnels | russh | une seule connexion et une seule authentification pour le terminal, les fichiers et les tunnels |
| RDP | IronRDP, d'après les spécifications publiques de Microsoft | bibliothèque Rust, sans FreeRDP |
| Image RDP | décodée sur son propre fil (`image.rs`) ; relais local (`relais.rs`) pour la négociation | la fenêtre reste fluide pendant le décodage |
| H.264 | VideoToolbox, Media Foundation, ou la bibliothèque OpenH264 de la distribution | aucun décodeur livré |
| VNC | client écrit d'après la RFC 6143 | sans dépendance |
| TLS | rustls | FTPS, S3 et passerelles RDP |
| X11 sur Mac | serveur de TigerVNC livré à part (GPL), montré par le client VNC ; petit gestionnaire de fenêtres (`paquets/mac/x11`) | macOS n'a pas de serveur X |
| Modifier un fichier distant | copie privée, envoi à côté, comparaison, puis écriture | en cas d'échec, l'ancien contenu est rétabli |
| Enregistrement | un fichier JSON, copié avant chaque changement | lisible ; un fichier illisible n'est jamais écrasé |

## Sécurité

- **Mots de passe** : dans le trousseau du système seulement, jamais dans `sessions.json`, les copies, les exports, les journaux ou les arguments d'un programme. Un mot de passe enregistré n'est donné qu'à la machine de la session, jamais à un rebond, et une seule fois.
- **Serveurs SSH** : clés comparées aux fichiers de Passerelle et de `~/.ssh/known_hosts`. Clé changée ou `@revoked` : refus. Clé d'un autre type que celle connue : avertissement.
- **Certificats** : vérifiés ; un certificat refusé peut être accepté par son empreinte, pour ce seul serveur et ce port.
- **Fichiers privés** : sessions, copies et journaux en `0600`, dossiers en `0700`. Une clé SSH existante n'est jamais remplacée.
- **Entrées** : hôte, utilisateur et rebonds refusent espaces, caractères de contrôle et « - » initial. Un nom de fichier reçu d'un serveur ne peut pas sortir du dossier choisi. Les chemins envoyés à un shell sont entre guillemets ; `sudo` reçoit son mot de passe par l'entrée standard.
- **Terminal** : un collage de plusieurs lignes demande confirmation et ne peut pas sortir du mode « collage ». Une machine distante peut écrire dans le presse-papiers (OSC 52), jamais le lire.
- **Dossier partagé RDP** : limité au dossier choisi, liens symboliques non suivis.
- **Mini-serveurs** : dossier choisi seulement, sans fichier caché ni lien qui en sort ; TFTP ne remplace jamais un fichier.

### Limites connues

- Les mots de passe ne sont pas effacés de la mémoire après usage.
- Tunnels et relais écoutent sur `127.0.0.1` : un autre compte du même ordinateur peut s'y connecter.
- Telnet, VNC et FTP sans TLS ne chiffrent rien.
- Programmes non signés par Apple ni Microsoft.
- `zbus` 5 (Linux) : RUSTSEC-2026-0724, blocage possible du trousseau par un programme de la même session.
