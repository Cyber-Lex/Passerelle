#!/bin/sh
# Installe Passerelle sur n'importe quelle distribution : dépendances par le gestionnaire de paquets, puis copie des fichiers.
#   sudo ./installer.sh              pour tous les comptes, dans /usr/local
#   ./installer.sh --utilisateur     pour ce compte seulement, dans ~/.local, sans installer de dépendance
#   ./installer.sh --supprimer       retire Passerelle (ajouter --utilisateur si elle a été installée ainsi)
set -eu
cd "$(dirname "$0")"
prefix=/usr/local; user=non; remove=non
for a in "$@"; do
  case $a in
    --utilisateur) user=oui; prefix=${XDG_DATA_HOME:-$HOME/.local/share}; prefix=${prefix%/share} ;;
    --supprimer) remove=oui ;;
    *) sed -n '2,5s/^# *//p' "$0"; exit 2 ;;
  esac
done
if [ $user = non ] && [ "$(id -u)" != 0 ]; then
  echo "Lancez : sudo ./installer.sh   (ou ./installer.sh --utilisateur pour ce compte seulement)"; exit 1
fi
if [ $remove = oui ]; then
  # Noms fixes, posés par ce programme. Vos sessions (~/.config/passerelle) ne sont pas touchées.
  rm -f "$prefix/bin/passerelle" "$prefix/share/applications/passerelle.desktop" "$prefix"/share/icons/hicolor/*/apps/passerelle.png
  # Avec --utilisateur, share/passerelle contient aussi vos copies automatiques : ne retirer que le programme.
  rm -rf "$prefix/share/passerelle/passerelle"; rmdir "$prefix/share/passerelle" 2>/dev/null || true
  echo "Passerelle est retirée. Vos sessions restent dans ~/.config/passerelle."; exit 0
fi

# Essaie tout d'un coup, puis un par un : un paquet facultatif absent ne doit pas tout arrêter.
optional() { "$@" $extra || for p in $extra; do "$@" "$p" || echo "  facultatif, non installé : $p"; done; }
if [ $user = non ]; then
  if command -v apt-get >/dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y python3 python3-gi python3-gi-cairo gir1.2-gtk-3.0 gir1.2-vte-2.91 openssh-client curl util-linux fonts-noto-color-emoji fonts-dejavu-core
    extra="gir1.2-secret-1 gir1.2-gtk-vnc-2.0 mosh traceroute iputils-ping dnsutils netcat-openbsd xauth adwaita-icon-theme"; optional apt-get install -y
    apt-get install -y freerdp3-x11 || apt-get install -y freerdp2-x11 || echo "  facultatif, non installé : freerdp"
  elif command -v dnf >/dev/null; then
    dnf install -y python3 python3-gobject python3-cairo gtk3 vte291 openssh-clients curl util-linux google-noto-color-emoji-fonts dejavu-sans-mono-fonts
    extra="libsecret gtk-vnc2 freerdp mosh traceroute iputils bind-utils nmap-ncat xauth adwaita-icon-theme"; optional dnf install -y
  elif command -v zypper >/dev/null; then
    zypper --non-interactive install python3 python3-gobject python3-gobject-cairo typelib-1_0-Gtk-3_0 typelib-1_0-Vte-2_91 openssh-clients curl util-linux google-noto-coloremoji-fonts dejavu-fonts
    extra="typelib-1_0-Secret-1 typelib-1_0-GtkVnc-2_0 freerdp mosh traceroute iputils bind-utils netcat-openbsd xauth adwaita-icon-theme"; optional zypper --non-interactive install
  elif command -v pacman >/dev/null; then
    # Sans -y : rafraîchir la liste sans tout mettre à jour peut casser un système Arch.
    pacman -S --needed --noconfirm python python-gobject python-cairo gtk3 vte3 openssh curl util-linux noto-fonts-emoji ttf-dejavu || { echo "Mettez d'abord le système à jour : pacman -Syu"; exit 1; }
    extra="libsecret gtk-vnc freerdp mosh traceroute iputils bind openbsd-netcat xorg-xauth adwaita-icon-theme"; optional pacman -S --needed --noconfirm
  elif command -v apk >/dev/null; then
    apk add python3 py3-gobject3 py3-cairo gtk+3.0 vte3 openssh-client curl font-noto-emoji font-dejavu
    extra="libsecret gtk-vnc freerdp mosh iputils bind-tools netcat-openbsd xauth adwaita-icon-theme"; optional apk add
  else
    echo "Gestionnaire de paquets inconnu. Installez vous-même : Python 3.9+, PyGObject, pycairo, GTK 3, VTE (GTK 3), OpenSSH, curl, Noto Color Emoji."
  fi
fi

if [ -e /usr/share/passerelle ] && [ "$prefix" != /usr ]; then echo "Note : un paquet Passerelle est aussi installé dans /usr. Retirez l'un des deux pour éviter la confusion."; fi
mkdir -p "$prefix/bin" "$prefix/share/applications"
rm -rf "$prefix/share/passerelle/passerelle"      # ancienne version ; les copies automatiques, à côté, restent
cp -R racine/usr/share/passerelle racine/usr/share/icons "$prefix/share/"
cp racine/usr/bin/passerelle "$prefix/bin/passerelle"
sed "s#^Exec=.*#Exec=$prefix/bin/passerelle#" racine/usr/share/applications/passerelle.desktop > "$prefix/share/applications/passerelle.desktop"
for c in "update-desktop-database -q $prefix/share/applications" "gtk-update-icon-cache -qtf $prefix/share/icons/hicolor"; do
  if command -v "${c%% *}" >/dev/null; then $c || true; fi
done
if "$prefix/bin/passerelle" --verifier; then echo "Passerelle est installée. Lancez-la depuis le menu des applications, ou avec : $prefix/bin/passerelle"
else echo "Passerelle est copiée, mais il manque des éléments (voir ci-dessus)."; exit 1; fi
