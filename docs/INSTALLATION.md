# Installer Passerelle 0.20

Fichiers : page [Releases](https://github.com/Cyber-Lex/Passerelle/releases). Au premier lancement, les sessions de la 0.10 sont copiées ; ses fichiers ne sont que lus.

## macOS

Puce Apple. Essayé sur macOS 27 ; le serveur X11 intégré demande macOS 26 ou plus récent.

1. Ouvrez `Passerelle-0.20.0.dmg` et glissez **Passerelle** dans **Applications**.
2. Au premier lancement, macOS bloque l'application, car elle n'est pas signée auprès d'Apple. Ouvrez **Réglages Système → Confidentialité et sécurité**, puis cliquez sur **Ouvrir quand même**.

## Windows

Windows 10 ou 11, 64 bits ; fonctionne aussi sur un PC ARM, par l'émulation de Windows.

1. Ouvrez `Passerelle-0.20.0-windows.exe`. Aucun droit d'administrateur n'est demandé.
2. Si Windows affiche « Windows a protégé votre ordinateur » : **Informations complémentaires**, puis **Exécuter quand même**. Le programme n'est pas signé.

La 0.10, si elle est installée, est remplacée ; ses sessions et ses mots de passe sont repris. Installation sans question : ajouter `/S`. Les programmes graphiques distants demandent [VcXsrv](https://github.com/marchaesen/vcxsrv).

## Linux

Glibc 2.31 ou plus récente (Ubuntu 20.04, Debian 11, RHEL 9 et après). Sur une machine ARM, remplacez `amd64` par `arm64` et `x86_64` par `aarch64`.

```sh
# Debian, Ubuntu, Mint…
sudo apt install ./passerelle_0.20.0_amd64.deb

# Fedora, RHEL 9…
sudo dnf install ./passerelle-0.20.0-1.x86_64.rpm

# openSUSE
sudo zypper install --allow-unsigned-rpm ./passerelle-0.20.0-1.x86_64.rpm

# Arch et les autres
tar xzf passerelle-0.20.0-linux-x86_64.tar.gz
cd passerelle-0.20.0-linux-x86_64
sudo ./installer.sh          # ou ./installer.sh --utilisateur, sans droits d'administrateur
```

Facultatif : `libopenh264` pour les images H.264 en RDP, `mosh` pour les sessions Mosh.

## Vérifier un téléchargement

`SHA256SUMS` contient l'empreinte de chaque fichier.

```sh
sha256sum --ignore-missing -c SHA256SUMS         # Linux
shasum -a 256 Passerelle-0.20.0.dmg              # macOS, à comparer
Get-FileHash Passerelle-0.20.0-windows.exe       # PowerShell, à comparer
```

## Où sont mes données

| Système | Sessions et réglages | Mots de passe |
|---|---|---|
| macOS | `~/Library/Application Support/Passerelle 0.20` | Trousseau |
| Linux | `~/.local/share/Passerelle 0.20` | trousseau du bureau (Secret Service) |
| Windows | `%LOCALAPPDATA%\Passerelle 0.20` | Gestionnaire d'identification |

Désinstaller conserve les sessions.
