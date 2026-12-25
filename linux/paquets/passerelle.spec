Name: passerelle
Version: @VERSION@
Release: 1
Summary: Terminal à onglets et connexions distantes
License: LicenseRef-Proprietary
Packager: CyberLex
BuildArch: noarch
AutoReqProv: no
Requires: python3 >= 3.9, openssh-clients >= 8.4, curl, util-linux
# Fedora et openSUSE ne nomment pas ces paquets de la même façon.
Requires: (python3-gobject or python313-gobject or python314-gobject)
Requires: (python3-cairo or python313-pycairo or python314-pycairo)
Requires: (python3-gobject or python313-gobject-cairo or python314-gobject-cairo)
Requires: (gtk3 or typelib-1_0-Gtk-3_0)
Requires: (vte291 or typelib-1_0-Vte-2_91)
Requires: (google-noto-color-emoji-fonts or google-noto-coloremoji-fonts)
Requires: (dejavu-sans-mono-fonts or dejavu-fonts)
# Noms Fedora puis openSUSE : un nom inconnu est ignoré. Pas de « or » : openSUSE se contenterait de la bibliothèque, sans son module Python.
Recommends: libsecret, typelib-1_0-Secret-1
Recommends: gtk-vnc2, typelib-1_0-GtkVnc-2_0
Recommends: freerdp, mosh, traceroute, bind-utils, xauth

%description
SSH, Mosh, Telnet, port série, SFTP, FTP, S3, RDP et VNC dans une seule fenêtre.
Les mots de passe sont gardés dans le trousseau du bureau.

%install
cp -a %{_sourcedir}/racine/. %{buildroot}/

%files
/usr/bin/passerelle
/usr/share/passerelle
/usr/share/applications/passerelle.desktop
/usr/share/icons/hicolor/*/apps/passerelle.png
/usr/share/doc/passerelle
