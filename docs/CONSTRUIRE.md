# Construire Passerelle

Rust est installé dans la bonne version par `rustup`, d'après `rust-toolchain.toml`. Sous Linux, il faut aussi `libasound2-dev`, `cmake` et `clang`.

```sh
cargo run --release -p application
cargo clippy --workspace --all-targets
cargo test --workspace
```

Essayer sans toucher aux vraies sessions ni au vrai trousseau :

```sh
PASSERELLE_DONNEES=/un/dossier/vide cargo run --release -p application
```

## Essais contre de vrais serveurs

Ils sont ignorés par défaut. N'employez que des serveurs jetables.

```sh
# SSH ; le test complète `authorized_keys` :
PASSERELLE_ESSAI=utilisateur:motdepasse@hôte:port cargo test -p connexions -- --ignored
# Fichiers et tunnels, voir l'en-tête de crates/connexions/tests/fichiers.rs :
PASSERELLE_ESSAI=… PASSERELLE_FTP=… PASSERELLE_S3=… cargo test --release -p connexions --test fichiers -- --ignored
# Bureaux, Telnet et série, voir l'en-tête de crates/connexions/tests/bureaux.rs :
PASSERELLE_VNC=… PASSERELLE_X11=… PASSERELLE_TELNET=… PASSERELLE_RDP=… cargo test --release -p connexions --test bureaux -- --ignored
# Relire une copie de ses propres sessions 0.10 (un dossier de fichiers .json), jamais l'original :
PASSERELLE_COPIE=/chemin/de/la/copie cargo test -p coeur --test compatibilite -- --ignored
# Mesurer un bureau RDP qui affiche un compteur en code-barres :
cargo run --release -p connexions --example mesure
```

## Image disque pour Mac

```sh
brew install cmake ninja meson pkgconf autoconf automake libtool
paquets/mac/x11/build-x11.sh     # une fois : serveur X11, dans vendor/x11
paquets/mac/construire.sh        # dist/Passerelle.app et dist/Passerelle-0.20.0.dmg
```

`X11=/un/dossier` emploie un serveur X11 déjà construit.

La première fois, une identité de signature est créée dans `~/.passerelle-signature`. **À sauvegarder, et à ne jamais publier** : avec une autre identité, macOS redemanderait l'accès au trousseau. Ce n'est pas un certificat Apple.

## Paquets Linux

```sh
paquets/linux/construire.sh            # .deb, .rpm et .tar.gz, PC et ARM ; demande Docker
paquets/linux/construire.sh aarch64    # une seule architecture
```

La compilation se fait sur Debian 11, d'où la glibc 2.31 demandée.

## Installateur Windows

Sous Windows, avec Rust et les « Build Tools » de Visual Studio 2022 (C++ et CMake) :

```sh
cargo build --release --locked -p application --target x86_64-pc-windows-msvc
```

Un chemin de projet trop long arrête la compilation du codec audio : `subst P: dossier` et `CARGO_TARGET_DIR=P:\t` le raccourcissent. Puis, sur une machine avec Docker :

```sh
paquets/windows/construire.sh chemin/passerelle.exe    # dist/Passerelle-0.20.0-windows.exe
```

## Licences des bibliothèques

`paquets/licences/LICENCES-TIERCES.txt` accompagne chaque paquet. À refaire quand `Cargo.lock` change ; la commande est en tête de `paquets/licences/about.toml`.
