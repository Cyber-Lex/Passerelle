#!/bin/sh
# Fabrique dist/Passerelle-VERSION-windows.exe à partir du programme compilé sous Windows par
#   cargo build --release --locked --target x86_64-pc-windows-msvc
# Usage : paquets/windows/construire.sh CHEMIN/passerelle.exe. Demande Docker, pour NSIS.
set -eu
cp "$1" "$(dirname "$0")/passerelle.exe"
cd "$(dirname "$0")/../.."
trap 'rm -f paquets/windows/passerelle.exe' EXIT
# Masque, à longueur égale, en ASCII puis en UTF-16, le nom du compte dans les chemins de compilation.
LC_ALL=C perl -0777 -pi -e 's{(C:[\\/]Users[\\/])([^\\/\0]{1,64})(?=[\\/])}{$1 . "_" x length $2}ge;
  s{(C\0:\0[\\/]\0U\0s\0e\0r\0s\0[\\/]\0)((?:[^\\/\0]\0){1,64})(?=[\\/]\0)}{$1 . "_\0" x (length($2) / 2)}ge' paquets/windows/passerelle.exe
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
taille=$(($(wc -c < paquets/windows/passerelle.exe) / 1024))
printf 'FROM debian:13\nRUN apt-get update -qq && apt-get install -y -qq --no-install-recommends nsis >/dev/null\n' |
  docker build -q -t passerelle-nsis - >/dev/null
mkdir -p dist
docker run --rm -v "$PWD":/src:ro -v "$PWD/dist":/src/dist -w /src/paquets/windows passerelle-nsis \
  makensis -V2 -INPUTCHARSET UTF8 -DVERSION="$version" -DTAILLE="$taille" -DPROGRAMME=passerelle.exe passerelle.nsi
(cd dist && shasum -a 256 "Passerelle-$version-windows.exe" | tee "Passerelle-$version-windows.exe.sha256")
