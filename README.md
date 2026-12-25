<div align="center">
  <img src="assets/banniere.png" alt="Passerelle">
</div>

<h1 align="center">Passerelle — terminal et connexions distantes</h1>

<p align="center"><i>SSH, RDP, VNC, SFTP, FTP, S3, Telnet, Mosh et port série : un onglet pour chacun, une seule fenêtre pour tous.</i></p>

<div align="center">
  <img src="https://img.shields.io/badge/Version-0.10-blue?style=for-the-badge" alt="Version : 0.10"/>
  <img src="https://img.shields.io/badge/macOS-26-30363d?style=for-the-badge&amp;logo=apple&amp;logoColor=white" alt="macOS : 26"/>
  <img src="https://img.shields.io/badge/Linux-.deb%20.rpm%20.tar.gz-E95420?style=for-the-badge&amp;logo=linux&amp;logoColor=white" alt="Linux : .deb%20.rpm%20.tar.gz"/>
  <img src="https://img.shields.io/badge/Swift-6-F05138?style=for-the-badge&amp;logo=swift&amp;logoColor=white" alt="Swift : 6"/>
  <img src="https://img.shields.io/badge/Python-3.9+-3776AB?style=for-the-badge&amp;logo=python&amp;logoColor=white" alt="Python : 3.9+"/>
  <br/>
  <img src="https://img.shields.io/badge/Auteur-CyberLex-8B5CF6?style=for-the-badge" alt="Auteur : CyberLex"/>
</div>

<br/>

![Accueil de Passerelle sur macOS](assets/accueil-mac.png)

## Télécharger

| Système | Fichier |
|---|---|
| **macOS 26**, puce Apple | [Passerelle-0.10.dmg](https://github.com/Cyber-Lex/Passerelle/raw/main/telechargements/Passerelle-0.10.dmg) |
| **Debian, Ubuntu, Mint…** | [passerelle_0.10_all.deb](https://github.com/Cyber-Lex/Passerelle/raw/main/telechargements/passerelle_0.10_all.deb) |
| **Fedora, openSUSE** | [passerelle-0.10-1.noarch.rpm](https://github.com/Cyber-Lex/Passerelle/raw/main/telechargements/passerelle-0.10-1.noarch.rpm) |
| **Arch, Alpine et les autres** | [passerelle-0.10-linux.tar.gz](https://github.com/Cyber-Lex/Passerelle/raw/main/telechargements/passerelle-0.10-linux.tar.gz) |

Sur Debian et Ubuntu, par exemple :

```bash
curl -LO https://github.com/Cyber-Lex/Passerelle/raw/main/telechargements/passerelle_0.10_all.deb
sudo apt install ./passerelle_0.10_all.deb
```

Étapes pour chaque système : **[guide d'installation](telechargements/README.md)**.

### Construire depuis les sources

```bash
./scripts/build-app.sh      # macOS : dist/Passerelle.app
linux/construire.sh         # Linux : .deb, .rpm et .tar.gz dans dist/ (Docker nécessaire)
```

Sur macOS, il faut Xcode (Swift 6), et `cmake`, `ninja` et OpenSSL 3 de Homebrew. La première construction compile FreeRDP et le serveur X.

## Fonctions

| | |
|---|---|
| **Terminaux** | SSH, Mosh, Telnet, port série, terminal local ; coloration des mots importants, recherche, macros, journal |
| **Bureaux distants** | RDP avec NLA et passerelle, VNC ; l'image suit la taille de la fenêtre en RDP |
| **Fichiers** | SFTP, FTP, FTPS, S3 ; pause et reprise des transferts, modification directe d'un fichier distant, mode `sudo` |
| **Fenêtre** | onglets, jusqu'à quatre volets, onglets détachables, thèmes clair et sombre |
| **MultiExec** | une seule saisie envoyée à plusieurs terminaux |
| **Réseau** | tunnels SSH, rebonds, ping, traceroute, DNS, ports ; partage d'un dossier en HTTP ou TFTP |
| **X11** | programmes graphiques distants ; serveur intégré sur macOS, sans XQuartz |
| **Sessions** | arbre de dossiers, icône au choix, import et export ; même format sur macOS et Linux |

## Captures

**Terminal SSH et bureau RDP côte à côte (macOS)**

![Deux volets sur macOS](assets/volets-mac.png)

**MultiExec sur trois terminaux (Linux)**

![MultiExec sur Linux](assets/multiexec-linux.png)

**Session SSH et ses fichiers (Linux)**

![Session SSH sur Linux](assets/sftp-linux.png)

## Sécurité

- Les mots de passe sont demandés à la connexion ou, si vous le choisissez, gardés dans le trousseau du système. Le fichier des sessions n'en contient jamais.
- Une macro est enregistrée en clair : n'y tapez pas de mot de passe.
- Les serveurs HTTP et TFTP intégrés n'ont pas de mot de passe : à fermer dès la fin du transfert.

## Architecture

| Dossier | Contenu |
|---|---|
| `Sources/PasserelleCore` | protocoles, sessions et transferts pour macOS, sans interface |
| `Sources/Passerelle` | interface macOS (SwiftUI, SwiftTerm) |
| `Sources/CRDP` | pont vers FreeRDP |
| `linux/` | version Linux (Python, GTK 3, VTE) |

## État du projet

La version Linux a été essayée sur Debian 11 à 13, Ubuntu 22.04 à 26.04, Fedora, openSUSE, Arch et Alpine, dans des conteneurs avec un écran virtuel. Restent à essayer un vrai PC sous GNOME ou KDE, et Windows depuis Linux. Sur macOS, RDP a été essayé avec Windows 11 Pro.

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Mode d'emploi Linux](linux/LISEZMOI.md)

## Auteur

**CyberLex** — [@Cyber-Lex](https://github.com/Cyber-Lex)

## Licence

Aucune licence n'est encore choisie : tous droits réservés. Les composants tiers gardent la leur : FreeRDP (Apache-2.0), SwiftTerm (MIT), TigerVNC (GPL-2), X.Org (type MIT).

Passerelle est un projet indépendant, sans lien avec Mobatek ni MobaXterm.
