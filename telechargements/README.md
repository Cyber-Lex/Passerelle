# Télécharger Passerelle 0.10

| Système | Fichier |
|---|---|
| macOS 26, puce Apple | [Passerelle-0.10.dmg](https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/Passerelle-0.10.dmg) |
| Debian, Ubuntu, Mint… | [passerelle_0.10_all.deb](https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle_0.10_all.deb) |
| Fedora, openSUSE | [passerelle-0.10-1.noarch.rpm](https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle-0.10-1.noarch.rpm) |
| Arch, Alpine et les autres Linux | [passerelle-0.10-linux.tar.gz](https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle-0.10-linux.tar.gz) |

## macOS

1. Ouvrez le `.dmg` et glissez **Passerelle** dans **Applications**.
2. Au premier lancement, macOS bloque l'application, car elle n'est pas signée auprès d'Apple. Ouvrez **Réglages Système → Confidentialité et sécurité**, puis cliquez sur **Ouvrir quand même**.

## Debian, Ubuntu, Mint…

```bash
curl -LO https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle_0.10_all.deb
sudo apt install ./passerelle_0.10_all.deb
```

## Fedora

```bash
sudo dnf install https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle-0.10-1.noarch.rpm
```

## openSUSE

```bash
curl -LO https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle-0.10-1.noarch.rpm
sudo zypper install --allow-unsigned-rpm ./passerelle-0.10-1.noarch.rpm
```

## Arch, Alpine et les autres Linux

```bash
curl -LO https://github.com/Cyber-Lex/Passerelle/raw/v0.10/telechargements/passerelle-0.10-linux.tar.gz
tar xf passerelle-0.10-linux.tar.gz
cd passerelle-0.10-linux
sudo ./installer.sh
```

Raccourcis, installation sans droits d'administrateur, désinstallation : [mode d'emploi Linux](../linux/LISEZMOI.md).

## Vérifier un téléchargement

`SHA256SUMS` contient l'empreinte de chaque fichier : `shasum -a 256 passerelle_0.10_all.deb` doit afficher la même.

## Sources du serveur X11

`Passerelle-0.10.dmg` contient le serveur X11 de TigerVNC (licence GPL-2). `sources-serveur-x11.tar` réunit ses sources et `build-x11.sh`, qui le construit. Ce fichier n'est pas nécessaire pour utiliser Passerelle.
