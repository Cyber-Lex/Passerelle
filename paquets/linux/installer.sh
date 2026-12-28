#!/bin/sh
# Installe Passerelle sans gestionnaire de paquets.
#   sudo ./installer.sh              pour tous les comptes, dans /usr/local
#   ./installer.sh --utilisateur     pour ce compte seulement, dans ~/.local
#   ./installer.sh --supprimer       la retire (ajouter --utilisateur si elle a été installée ainsi)
set -eu
cd "$(dirname "$0")"
prefix=/usr/local; remove=
for a in "$@"; do
  case $a in
    --utilisateur) prefix=$HOME/.local ;;
    --supprimer) remove=oui ;;
    *) sed -n '2,5s/^# *//p' "$0"; exit 2 ;;
  esac
done
if [ "$prefix" = /usr/local ] && [ "$(id -u)" != 0 ]; then
  echo "Lancez : sudo ./installer.sh   (ou ./installer.sh --utilisateur pour ce compte seulement)"; exit 1
fi
# Noms fixes, posés par ce programme. Vos sessions ne sont pas touchées.
rm -f "$prefix/bin/passerelle" "$prefix/share/applications/passerelle.desktop" \
  "$prefix"/share/icons/hicolor/*/apps/passerelle.png
if [ "$remove" ]; then echo "Passerelle est retirée. Vos sessions sont conservées."; exit 0; fi

mkdir -p "$prefix/bin" "$prefix/share/applications"
cp usr/bin/passerelle "$prefix/bin/"
cp -R usr/share/icons "$prefix/share/"
sed "s#^Exec=.*#Exec=\"$prefix/bin/passerelle\"#" usr/share/applications/passerelle.desktop \
  > "$prefix/share/applications/passerelle.desktop"
for c in "update-desktop-database -q $prefix/share/applications" "gtk-update-icon-cache -qtf $prefix/share/icons/hicolor"; do
  if command -v "${c%% *}" >/dev/null; then $c || true; fi
done

libs=$(PATH=$PATH:/sbin:/usr/sbin ldconfig -p 2>/dev/null || true)
missing=
for l in libasound.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0 libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 \
  libwayland-client.so.0 libEGL.so.1 libfontconfig.so.1; do
  case $libs in *"$l "*) ;; *) missing="$missing $l" ;; esac
done
if [ "$missing" ]; then echo "À installer avec le gestionnaire de paquets du système, bibliothèques absentes :$missing"; fi
if ! ls /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/ca-bundle.pem >/dev/null 2>&1 \
  && [ -z "$(ls /etc/ssl/certs 2>/dev/null)" ]; then
  echo "À installer aussi : le paquet ca-certificates. Sans lui, RDP et les connexions TLS échouent."
fi
if ldd "$prefix/bin/passerelle" 2>&1 | grep -q 'GLIBC_.*not found'; then
  echo "Ce système est trop ancien : Passerelle demande la glibc 2.31 ou une version plus récente."; exit 1
fi
echo "Passerelle est installée : menu des applications, ou $prefix/bin/passerelle"
