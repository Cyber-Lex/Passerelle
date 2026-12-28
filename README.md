<div align="center">
  <img src="assets/banniere.png" alt="Passerelle">
</div>

<h1 align="center">Passerelle — terminal et connexions distantes</h1>

<p align="center"><i>SSH, RDP, VNC, SFTP, FTP, S3, Telnet, Mosh et port série : un onglet pour chacun, une seule fenêtre pour tous.</i></p>

<div align="center">
  <img src="https://img.shields.io/badge/Version-0.20.0-blue?style=for-the-badge" alt="Version : 0.20.0"/>
  <img src="https://img.shields.io/badge/macOS-puce%20Apple-30363d?style=for-the-badge&amp;logo=apple&amp;logoColor=white" alt="macOS, puce Apple"/>
  <img src="https://img.shields.io/badge/Linux-.deb%20.rpm%20.tar.gz-E95420?style=for-the-badge&amp;logo=linux&amp;logoColor=white" alt="Linux : .deb, .rpm, .tar.gz"/>
  <img src="https://img.shields.io/badge/Windows-10%20et%2011-0078D4?style=for-the-badge" alt="Windows 10 et 11"/>
  <img src="https://img.shields.io/badge/Rust-2024-B7410E?style=for-the-badge&amp;logo=rust&amp;logoColor=white" alt="Rust, édition 2024"/>
  <br/>
  <img src="https://img.shields.io/badge/Auteur-Cyber--Lex-8B5CF6?style=for-the-badge" alt="Auteur : Cyber-Lex"/>
</div>

<br/>

![Accueil de Passerelle](assets/accueil.png)

La version 0.20 est une réécriture complète en Rust : un seul code pour macOS, Linux et Windows, sans Python, GTK ni FreeRDP à installer. Elle reprend les sessions de la 0.10. Voir le [journal des versions](CHANGELOG.md).

## Télécharger

Les fichiers sont sur la page **[Releases](https://github.com/Cyber-Lex/Passerelle/releases)**.

| Système | Fichier |
|---|---|
| **macOS**, puce Apple | `Passerelle-0.20.0.dmg` |
| **Windows 10 et 11**, 64 bits | `Passerelle-0.20.0-windows.exe` |
| **Debian, Ubuntu, Mint…** | `passerelle_0.20.0_amd64.deb` (PC) ou `_arm64.deb` (ARM) |
| **Fedora, RHEL 9, openSUSE** | `passerelle-0.20.0-1.x86_64.rpm` ou `.aarch64.rpm` |
| **Arch et les autres** | `passerelle-0.20.0-linux-x86_64.tar.gz` ou `-aarch64.tar.gz` |

Étapes pour chaque système, avertissements de premier lancement et vérification des empreintes : **[guide d'installation](docs/INSTALLATION.md)**.

## Fonctions

| | |
|---|---|
| **Terminaux** | SSH, Mosh, Telnet, port série, terminal local ; coloration des mots importants, recherche, macros, journal |
| **Bureaux distants** | RDP avec NLA, presse-papiers, dossier partagé, son, H.264 et RemoteFX ; VNC |
| **Fichiers** | SFTP, FTP, FTPS, S3 ; pause et reprise, modification directe d'un fichier distant, mode `sudo` |
| **Fenêtre** | onglets, jusqu'à quatre volets, onglets détachables, thèmes clair et sombre |
| **MultiExec** | une seule saisie envoyée à plusieurs terminaux |
| **Réseau** | tunnels SSH, rebonds, SOCKS, ping, traceroute, DNS, ports, appareils du réseau, réveil à distance |
| **Outils** | générateur de clés SSH, mini-serveurs HTTP et TFTP |
| **X11** | programmes graphiques distants ; serveur intégré sur macOS, VcXsrv sous Windows |
| **Sessions** | arbre de dossiers, icône au choix, import et export ; même format sur les trois systèmes |

Absents de la version Windows : Mosh, et un serveur X11 intégré.

## Captures

**Session SSH et ses fichiers**

![Session SSH et ses fichiers](assets/ssh-fichiers.png)

**MultiExec : une saisie pour plusieurs terminaux**

![MultiExec sur deux terminaux](assets/volets.png)

## Sécurité

- Les mots de passe sont demandés à la connexion ou, si vous le choisissez, gardés dans le trousseau du système. Le fichier des sessions et les exports n'en contiennent jamais.
- La clé d'un serveur SSH est vérifiée à chaque connexion : une clé changée ou révoquée est refusée, une clé d'un autre type que celle déjà connue déclenche un avertissement.
- Un certificat inconnu (RDP, FTPS, S3) demande une décision, et n'est accepté que pour ce serveur.
- Telnet, VNC et FTP sans TLS ne chiffrent rien : la fenêtre le signale. Préférez une passerelle SSH.
- Une macro est enregistrée en clair : n'y tapez pas de mot de passe.
- Les mini-serveurs HTTP et TFTP n'ont pas de mot de passe : à fermer dès la fin du transfert.

Détails et limites connues : [Architecture](docs/ARCHITECTURE.md#sécurité).

## Construire depuis les sources

```sh
cargo run --release -p application
```

Tests et fabrication des paquets : [Construire](docs/CONSTRUIRE.md).

## Architecture

| Dossier | Contenu |
|---|---|
| `crates/coeur` | sessions, enregistrement, imports, recherche, coloration ; ni réseau ni interface |
| `crates/systeme` | ce qui dépend du système : dossiers, polices, trousseau |
| `crates/connexions` | tous les protocoles, sans interface |
| `crates/application` | la fenêtre (egui) |
| `paquets/` | fabrication du `.dmg`, des paquets Linux et de l'installateur Windows |

## Documentation

- [Installation](docs/INSTALLATION.md)
- [Construire](docs/CONSTRUIRE.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Journal des versions](CHANGELOG.md)
- [Reste à faire et à essayer](BACKLOG.md)

## Auteur

**Cyber-Lex** — [@Cyber-Lex](https://github.com/Cyber-Lex)

## Licence

Aucune licence n'est encore choisie : tous droits réservés. Les composants tiers gardent la leur : bibliothèques Rust ([liste et textes](paquets/licences/LICENCES-TIERCES.txt)), police d'emojis (OFL-1.1), et, dans la version Mac, TigerVNC (GPL-2) et X.Org (type MIT), dont les sources accompagnent chaque version publiée.
