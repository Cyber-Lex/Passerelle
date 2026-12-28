Name: passerelle
Version: %{version}
Release: 1
Summary: Terminal à onglets et connexions distantes
License: LicenseRef-Proprietary
Packager: Cyber-Lex
# Bibliothèques ouvertes en cours de route, donc invisibles à la recherche automatique. Leur nom de fichier vaut
# sur toutes les distributions, celui de leur paquet non.
Requires: libxkbcommon.so.0()(64bit), libxkbcommon-x11.so.0()(64bit), libX11.so.6()(64bit), libX11-xcb.so.1()(64bit)
Requires: libXcursor.so.1()(64bit), libXi.so.6()(64bit), libwayland-client.so.0()(64bit), libEGL.so.1()(64bit)
Requires: libfontconfig.so.1()(64bit), ca-certificates
# Noms Fedora ou openSUSE : un nom inconnu en « Recommends » est ignoré.
Requires: (dejavu-sans-mono-fonts or dejavu-fonts)
Recommends: mesa-dri-drivers, Mesa-dri, mesa-vulkan-drivers, openh264, xdg-desktop-portal, xdg-utils
Recommends: gtk3, gtk3-tools, setxkbmap, xauth, openssh-clients, iputils, iproute, iproute2
Suggests: mosh, gnome-keyring

%global debug_package %{nil}
%global __strip /bin/true
%global _build_id_links none
%define _binary_payload w9.gzdio

%description
SSH, Mosh, Telnet, port série, SFTP, FTP, S3, RDP et VNC dans une seule fenêtre.
Les mots de passe sont gardés dans le trousseau du bureau.

%install
cp -a %{racine}/. %{buildroot}/

%files
/usr/bin/passerelle
/usr/share/applications/passerelle.desktop
/usr/share/icons/hicolor/*/apps/passerelle.png
/usr/share/doc/passerelle
