#!/bin/bash
# Fabrique dist/ : .deb, .rpm et .tar.gz. Demande Docker, pour dpkg-deb et rpmbuild ; ne touche à rien d'autre.
set -euo pipefail
cd "$(dirname "$0")"
V=$(sed -n 's/^VERSION = "\(.*\)"/\1/p' passerelle/__init__.py)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
R="$T/racine/usr"; mkdir -p "$R/bin" "$R/share/passerelle/passerelle" "$R/share/applications" "$R/share/doc/passerelle" ../dist
cp passerelle/*.py passerelle/passerelle.png "$R/share/passerelle/passerelle/"
cp bin/passerelle "$R/bin/"; cp paquets/passerelle.desktop "$R/share/applications/"; cp LISEZMOI.md paquets/copyright "$R/share/doc/passerelle/"
for s in 48 64 128 256; do mkdir -p "$R/share/icons/hicolor/${s}x$s/apps"; cp "paquets/icones/$s.png" "$R/share/icons/hicolor/${s}x$s/apps/passerelle.png"; done
find "$T" -type d -exec chmod 755 {} +; find "$T" -type f -exec chmod 644 {} +; chmod 755 "$R/bin/passerelle"
mkdir -p "$T/deb/DEBIAN"; sed "s/@VERSION@/$V/; s/@SIZE@/$(du -sk "$R" | cut -f1)/" paquets/control > "$T/deb/DEBIAN/control"
sed "s/@VERSION@/$V/" paquets/passerelle.spec > "$T/passerelle.spec"
D="$T/passerelle-$V-linux"; mkdir "$D"; cp -R "$T/racine" "$D/"; cp paquets/installer.sh LISEZMOI.md "$D/"; chmod 755 "$D/installer.sh"
tar --no-xattrs --no-mac-metadata --uid 0 --gid 0 --uname root --gname root -czf "../dist/passerelle-$V-linux.tar.gz" -C "$T" "passerelle-$V-linux"
# Les fichiers passent par des tubes : un dossier partagé ne garde pas toujours les droits.
tar --no-xattrs --no-mac-metadata -cf - -C "$T" racine deb | docker run --rm -i debian:12 sh -c 'mkdir /t && cd /t && tar -xof - && cp -a racine/usr deb/ && chown -R 0:0 deb && dpkg-deb -Zxz --build deb p.deb >&2 && cat p.deb' > "../dist/passerelle_${V}_all.deb"
docker image inspect passerelle-rpm >/dev/null 2>&1 || printf 'FROM fedora\nRUN dnf install -y rpm-build\n' | docker build -q -t passerelle-rpm - >/dev/null
tar --no-xattrs --no-mac-metadata -cf - -C "$T" racine passerelle.spec | docker run --rm -i "${IMAGE_RPM:-passerelle-rpm}" sh -c 'mkdir /t && cd /t && tar -xof - && chown -R 0:0 . && rpmbuild -bb --quiet --define "_sourcedir /t" --define "_rpmdir /t/out" passerelle.spec >&2 && cat out/noarch/*.rpm' > "../dist/passerelle-$V-1.noarch.rpm"
(cd ../dist && shasum -a 256 passerelle*"$V"* && ls -l passerelle*"$V"*)
