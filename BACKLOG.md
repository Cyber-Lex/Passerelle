# À reprendre avant la livraison finale

Reporté :
- [ ] Choix de la police du terminal
- [ ] Liens cliquables dans le terminal
- [ ] Modification de plusieurs sessions à la fois
- [ ] Suivi du dossier du terminal sans rien régler sur le serveur (aujourd'hui, le shell doit annoncer son dossier, séquence OSC 7)
- [ ] Fichiers d'un onglet SSH détaché : le panneau n'existe que dans la fenêtre principale
- [ ] Glisser un fichier d'un panneau à l'autre (aujourd'hui : les flèches entre les deux)
- [ ] Dates FTP : affichées dans le fuseau du serveur, que le protocole n'indique pas
- [ ] Quitter pendant un envoi peut laisser un fichier incomplet sur le serveur (l'utilisateur en est averti)
- [ ] Fichiers copiés-collés en RDP sous Linux : la bibliothèque n'y passe que le texte et les images
- [ ] Envoyer un dossier par le bouton « Envoyer » sous Linux : le panneau n'y choisit que des fichiers (le double panneau envoie les dossiers)
- [ ] Glisser un fichier du bureau vers la fenêtre sous Wayland : la bibliothèque de fenêtres ne le transmet pas
- [ ] Coller au clic du milieu sous Linux
- [ ] Panneau Fichiers : si le serveur ferme SFTP seul, sans fermer le terminal, il faut rouvrir l'onglet
- [ ] Texte copié par la commande `clip` de Windows : des caractères nuls invisibles suivent le texte
- [ ] Certificat Apple et notarisation, pour supprimer « Ouvrir quand même »
- [ ] Signature Windows, pour supprimer l'avertissement « Éditeur inconnu »
- [ ] Faille RUSTSEC-2026-0724 de `zbus` 5 (Linux) : un programme de la même session peut couper Passerelle du trousseau. Corrigée dans `zbus` 6, que `egui` et `keyring` n'acceptent pas encore
- [ ] Mosh sous Windows, et serveur X11 fourni avec le programme
- [ ] Windows : le panneau « Cet ordinateur » écrit `/C:/Users` (taper `C:\Users` fonctionne)
- [ ] Dossier partagé RDP de Windows avec xrdp : un dossier créé puis supprimé ne disparaît qu'à la fermeture de la session, car xrdp le garde ouvert
- [x] Vidéo H.264 en RDP : décodeur du Mac (VideoToolbox), si le serveur la propose
- [ ] AVC444 et Windows avec H.264 : aucun serveur d'essai ne les propose

Écrit, mais pas encore essayé en conditions réelles :
- [ ] Lecture d'un mot de passe enregistré par la 0.10 dans le Trousseau du Mac (vérifiée sous Linux)
- [ ] Vrai Amazon S3 (essayé avec versitygw et SeaweedFS) et FTPS d'un hébergeur public
- [ ] RDP par une passerelle Microsoft, et Windows sans NLA
- [ ] Fichiers copiés-collés en RDP (le texte est essayé)
- [ ] Vrai port série (essayé avec un port virtuel)
- [ ] VNC vers un autre Mac
- [ ] Windows : agent SSH, WSL, VcXsrv, vrai port série, S3, TFTP, et un vrai PC x86 (essayé sur Windows 11 ARM, qui émule le programme)
- [ ] Linux : GNOME et KDE complets, KWallet, et un vrai PC x86 (essayé dans une machine virtuelle ARM sous Hyprland)

Réglé à l'étape 5 :
- [x] Session RDP coupée par xrdp (Linux) à un changement de taille : ni RemoteFX ni compression pour les serveurs sans NLA, canal graphique EGFX à la place (retard mesuré : 1,4 s sans, 0,2 s avec, à 18 Mbit/s) ; taille de l'onglet en points et non en pixels Retina, sauf zoom choisi (défilement plein écran 3,5 fois plus rapide)
- [x] Finesse Retina du bureau à distance
- [x] Question « Touches bascules » de Windows : jamais réapparue en une vingtaine de connexions
- [x] Signature du programme : le trousseau reconnaît une version à la suivante

Réglé à l'étape 8 :
- [x] Essayés depuis la fenêtre : imports, export, retour à une copie, journal, molette (`less`, `vim`), SOCKS4, session Web, dépôt, envoi, téléchargement, renommage, permissions, nouveau fichier, suppression
- [x] Générateur de clés, mini-serveurs HTTP et TFTP, balayage du réseau, réveil à distance, raccourcis réglables
- [x] Quatre volets : `⌥⌘G`, car macOS ne transmet pas `⌥⌘4` sur un clavier AZERTY

Reste de l'étape 8 :
- [ ] Réveil d'une vraie machine éteinte (le paquet est vérifié octet par octet)
- [ ] TFTP avec un vrai équipement réseau (essayé avec `curl` et le client `tftp` du Mac)

Réglé à l'étape 6 (Linux) :
- [x] Fenêtre X11 et Wayland, trousseau Secret Service, reprise des sessions et mots de passe de la 0.10
- [x] Presse-papiers RDP (texte et images), disposition du clavier, H.264 par la bibliothèque OpenH264 du système
- [x] Copier et coller au clavier, dans les champs et dans le terminal ; raccourcis utilisables en AZERTY comme en QWERTY
- [x] Paquets `.deb`, `.rpm` et `.tar.gz`, PC et ARM
- [x] Icônes en couleur partout : police d'emojis réduite, embarquée (carrés vides ou noir et blanc sinon)
- [x] Copier et coller dans un onglet SSH hors du Mac, coins blancs des fenêtres détachées, message S3 quand le serveur n'est pas en HTTPS

Réglé à l'étape 7 (Windows) :
- [x] Fenêtre, polices, clavier AZERTY (accents, AltGr, touches mortes), PowerShell, onglet détaché, édition avec le Bloc-notes
- [x] SSH, SFTP, FTP, Telnet, VNC et RDP contre des serveurs réels ; noms de fichiers interdits sous Windows remplacés
- [x] RDP : clavier, presse-papiers dans les deux sens, dossier partagé, H.264 par Media Foundation
- [x] Ping, traceroute, DNS, réveil et balayage avec adresses MAC, sans question du pare-feu ; mini-serveur HTTP
- [x] Installation, mise à jour, reprise des sessions et mots de passe de la vraie 0.10, désinstallation qui garde les sessions
