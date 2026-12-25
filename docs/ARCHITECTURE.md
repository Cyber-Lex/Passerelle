# Architecture

- `PasserelleCore` : sessions, validation, arguments SSH, imports, systèmes de fichiers, Telnet, série, client VNC. Sans interface, testé.
- `CRDP` : pont C vers FreeRDP 3.35.0 (Apache-2.0) et OpenSSL 3, liés en statique. Un fil réseau par connexion.
- `Passerelle` : interface SwiftUI et terminal SwiftTerm 1.21.0 (MIT).
- `linux/` : version Linux, indépendante du code Swift, même format de `sessions.json`. `session.py` (modèle, arguments), `files.py` (SFTP, FTP, S3), `desktop.py` (VNC, RDP : fenêtre de `xfreerdp` placée dans l'onglet), `terminal.py`, `app.py`.

## Choix

| Sujet | Choix | Raison |
|---|---|---|
| SSH | `/usr/bin/ssh` dans un pseudo-terminal | Agent, `~/.ssh/config`, clés matérielles, vérification des hôtes et correctifs viennent du système |
| Fichiers, état | multiplexage OpenSSH (`ControlMaster`) | Une seule authentification. `ProxyCommand=false` interdit toute connexion cachée si le terminal est fermé |
| RDP | FreeRDP dans l'onglet | Windows App ne s'intègre pas dans une autre fenêtre |
| Clavier RDP | texte en Unicode si le serveur emploie NLA, raccourcis en codes de touche | Les caractères d'un clavier Mac arrivent justes ; sinon frappes équivalentes d'un clavier PC français |
| RDP derrière un rebond | tunnel `ssh -L` sur un port local fixe par session | FreeRDP mémorise le certificat par hôte et port |
| Mot de passe SSH | Trousseau, transmis par `SSH_ASKPASS` | Le programme se relance lui-même ; une seule tentative automatique |
| VNC | client écrit d'après la RFC 6143 | S'affiche dans l'onglet, sans dépendance |
| Telnet, série | l'application se relance dans un pseudo-terminal (`PASSERELLE_CONSOLE`) | Journal, MultiExec et reconnexion marchent comme pour SSH |
| Serveurs HTTP et TFTP | même relance que Telnet, dans un onglet | Le journal s'affiche dans le terminal ; fermer l'onglet arrête le serveur |
| FTP, S3 | `/usr/bin/curl`, réglages par l'entrée standard | Fourni par macOS ; aucun mot de passe dans la liste des processus |
| Modifier un fichier distant | copie privée, puis envoi à côté, somme de contrôle, sauvegarde, écriture dans le fichier existant | Garde propriétaire, groupe, droits et liens ; en cas d'échec l'ancien contenu est rétabli |
| Idem sans shell (FTP, SFTP seul) | fichier provisoire puis renommage | Le fichier d'origine n'est jamais à moitié écrit ; un renommage refusé donne une écriture directe avec rétablissement |
| File de transferts | un `sftp` ou `curl` par fichier ; avancement lu dans la taille du fichier reçu ou la position de lecture du fichier envoyé | Pause = arrêter le programme, reprise = continuer à la taille arrivée. Un fichier reçu garde le suffixe `.passerelle-part` jusqu'à la fin |
| Copies de `sessions.json` | avant chaque écriture qui change quelque chose | Un seul point d'écriture, donc aucune modification sans copie |
| X11 | `ssh -Y` ; serveur X de TigerVNC (`Xvnc`) livré dans l'application, montré par le client VNC ; petit gestionnaire de fenêtres (`Sources/X11`) ; XQuartz au choix | macOS n'a pas de serveur X ; programmes à part (GPL), prises locales privées, rien sur le réseau |
| Stockage | un fichier JSON en droits 600 | Lisible ; un fichier illisible n'est jamais écrasé |

## Règles de sécurité

- Hôte, utilisateur, rebond et tunnels refusent espaces, caractères de contrôle et « - » initial ; `--` précède l'hôte.
- Un nom de fichier reçu du serveur contenant « / » est ignoré.
- Le mode administrateur des fichiers passe le mot de passe à `sudo` par l'entrée standard ; il n'est jamais enregistré. Un bandeau rouge signale le mode.
- Telnet, FTP sans TLS et VNC ne chiffrent pas : préférer un tunnel SSH quand il est proposé.
- Une machine distante peut écrire dans le presse-papiers (OSC 52), pas le lire.
- Un fichier distant s'ouvre toujours dans l'éditeur de texte, jamais avec son application associée.
- Un fichier changé sur le serveur depuis son ouverture n'est jamais écrasé sans confirmation.
- Les serveurs intégrés n'ont pas de mot de passe et sont visibles de tout le réseau local : ils ne partagent que le dossier choisi, sans fichier caché ni lien qui en sort. TFTP ne remplace jamais un fichier.
- Un collage de plusieurs lignes demande confirmation.
- La saisie simultanée ne répète que les frappes, pas les réponses automatiques du terminal, et seulement dans les volets visibles.
- Un mot de passe enregistré n'est donné qu'à la question de la machine de la session, jamais à celle d'un rebond ou d'une clé.
- Un certificat RDP inconnu ou modifié demande toujours une décision. L'authentification réseau (NLA) est active par défaut.
- Une session RDP coupée moins de 10 secondes après son ouverture n'est pas relancée automatiquement.
