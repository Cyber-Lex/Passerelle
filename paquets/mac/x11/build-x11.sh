#!/bin/zsh
# Compile le serveur X embarqué (Xvnc de TigerVNC sur X.Org) et xkbcomp dans vendor/x11, sans dépendre de XQuartz.
# Prérequis : brew install cmake ninja meson pkgconf autoconf automake libtool
set -e
cd "${0:A:h}/../../.."
unset SDKROOT
root=$PWD/vendor; work=${X11_WORK:-$root/build-x11}; p=$work/prefix; out=$root/x11; jobs=$(sysctl -n hw.ncpu)
export MACOSX_DEPLOYMENT_TARGET=26.0 PATH=$p/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin
export PKG_CONFIG="pkgconf --static" PKG_CONFIG_LIBDIR=$p/lib/pkgconfig:$p/share/pkgconfig ACLOCAL_PATH=$p/share/aclocal CFLAGS="-O2 -I$p/include" CXXFLAGS="-O2 -I$p/include" LDFLAGS="-L$p/lib"
mkdir -p $work/src $p/lib $p/share/aclocal

# Les empreintes sont celles des recettes Homebrew.
fetch() {   # adresse, empreinte, dossier
  local f=$work/src/$3.tar
  [ -f $f ] || { curl -fsSL -o $f.tmp $1 && mv $f.tmp $f; }
  echo "$2  $f" | shasum -a 256 -c - >/dev/null || { echo "Empreinte fausse : $3"; exit 1; }
  [ -d $work/$3 ] || { mkdir $work/$3 && tar xf $f -C $work/$3 --strip-components 1; }
}
auto() {    # dossier, options
  [ -f $work/$1/.fait ] && return
  ( cd $work/$1; shift; ./configure -q --prefix=$p --enable-static --disable-shared --disable-silent-rules "$@" && make -s -j$jobs && make -s install ) >$work/$1.log 2>&1 || { tail -25 $work/$1.log; exit 1; }
  touch $work/$1/.fait; echo "  $1"
}
mes() {     # dossier, options
  [ -f $work/$1/.fait ] && return
  ( cd $work/$1; shift; meson setup b --wipe --prefix=$p --libdir=lib --default-library=static --buildtype=release "$@" && ninja -C b install ) >$work/$1.log 2>&1 || { tail -25 $work/$1.log; exit 1; }
  touch $work/$1/.fait; echo "  $1"
}
x=https://xorg.freedesktop.org/archive/individual
fetch $x/util/util-macros-1.20.2.tar.xz 9ac269eba24f672d7d7b3574e4be5f333d13f04a7712303b1821b2a51ac82e8e util-macros
fetch $x/font/font-util-1.4.2.tar.xz 02e4f8afdcf03cc8372ca9c37aa104b1e36b47722dbc79531be08f0a4c622999 font-util
fetch $x/proto/xorgproto-2026.1.tar.gz 7fa90e48cbaca6bc4c99d176e88c5c147ab0ed42358e14a0869ee9c8a610ae7e xorgproto
fetch $x/lib/xtrans-1.6.0.tar.xz faafea166bf2451a173d9d593352940ec6404145c5d1da5c213423ce4d359e92 xtrans
fetch $x/lib/libXau-1.0.12.tar.xz 74d0e4dfa3d39ad8939e99bda37f5967aba528211076828464d2777d477fc0fb libXau
fetch $x/lib/libXdmcp-1.1.5.tar.xz d8a5222828c3adab70adf69a5583f1d32eb5ece04304f7f8392b6a353aa2228c libXdmcp
fetch $x/proto/xcb-proto-1.17.0.tar.xz 2c1bacd2110f4799f74de6ebb714b94cf6f80fb112316b1219480fd22562148c xcb-proto
fetch $x/lib/libxcb-1.17.0.tar.xz 599ebf9996710fea71622e6e184f3a8ad5b43d0e5fa8c4e407123c88a59a6d55 libxcb
fetch $x/lib/libX11-1.8.14.tar.gz ebb8a58549ddde50aa2e742b3b256557f451053d173be8dbfc2e8ac078eee1d6 libX11
fetch $x/lib/libXext-1.3.7.tar.gz 6564608dc3b816b0cfddf0c7ddc62bc579055dd70b2f28113a618df2acb64189 libXext
fetch $x/lib/libxkbfile-1.2.0.tar.xz 7f71884e5faf56fb0e823f3848599cf9b5a9afce51c90982baeb64f635233ebf libxkbfile
fetch $x/lib/libfontenc-1.1.10.tar.xz daa186a49e3cc2b6fc585ca09971351e6f010f618abc6a164eda82e42e4aa4d6 libfontenc
fetch $x/lib/libXfont2-2.0.10.tar.gz f43ccbc4c65f24ee1d5130cf96e0f2146f34c41461d461625804df995809f5e5 libXfont2
fetch https://www.x.org/releases/individual/app/xkbcomp-1.5.0.tar.xz 2ac31f26600776db6d9cd79b3fcd272263faebac7eb85fb2f33c7141b8486060 xkbcomp
fetch $x/data/xkeyboard-config/xkeyboard-config-2.48.tar.xz b77041324f0109f77161ee43743fe04baa485866af8460d31e476ad3f7648fd5 xkeyboard-config
fetch https://cairographics.org/releases/pixman-0.46.4.tar.gz d09c44ebc3bd5bee7021c79f922fe8fb2fb57f7320f55e97ff9914d2346a591c pixman
fetch https://github.com/libjpeg-turbo/libjpeg-turbo/releases/download/3.2.2/libjpeg-turbo-3.2.2.tar.gz 6d47c2b56790451c118a7a5d6a905c7a0f0ca51ba7adeaf5321f576d95ed385a jpeg
fetch https://www.x.org/releases/individual/xserver/xorg-server-21.1.26.tar.xz c8609f9cdafde14de7ec7cb406dac9507add1d536df8d3c3e3d3d9c1cd864066 xserver
fetch https://github.com/TigerVNC/tigervnc/archive/refs/tags/v1.16.2.tar.gz b107c0c8b8a962594281690366c24186e95c2ea4a169acbc0076aa62ed01f467 tigervnc

# macOS fournit zlib sans fichier pkg-config.
mkdir -p $p/lib/pkgconfig; printf 'Name: zlib\nDescription: zlib de macOS\nVersion: 1.2.12\nLibs: -lz\nCflags:\n' > $p/lib/pkgconfig/zlib.pc
auto util-macros; auto font-util; auto xorgproto; auto xtrans; auto libXau; auto libXdmcp --without-xmlto; auto xcb-proto
auto libxcb --disable-devel-docs --without-doxygen; auto libX11 --disable-specs --without-xmlto --disable-xf86bigfont; auto libXext --disable-specs --without-xmlto; mes libxkbfile
auto libfontenc; auto libXfont2 --disable-freetype --disable-devel-docs --without-xmlto
mes pixman -Dtests=disabled -Ddemos=disabled -Dgtk=disabled -Dlibpng=disabled -Dopenmp=disabled
if [ ! -f $work/jpeg/.fait ]; then
  ( cd $work/jpeg && cmake -B b -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=$p -DENABLE_SHARED=OFF -DWITH_TURBOJPEG=OFF && ninja -C b install ) >$work/jpeg.log 2>&1 || { tail -25 $work/jpeg.log; exit 1; }
  touch $work/jpeg/.fait; echo "  jpeg"
fi
# Jeux de caractères de xkbcomp : un chemin relatif serait refusé, l'application donne le sien avec -xkbdir.
auto xkbcomp
mes xkeyboard-config -Dnls=false
if [ ! -f $work/tigervnc/.fait ]; then
  # Le dossier « unix » est ignoré sous macOS : seule sa partie commune sert ici.
  sed -i '' -e 's/  if(NOT APPLE)$/  if(TRUE)/' -e 's/add_subdirectory(unix)/add_subdirectory(unix\/common)/' $work/tigervnc/CMakeLists.txt
  ( cd $work/tigervnc && cmake -B . -S . -G "Unix Makefiles" -DCMAKE_BUILD_TYPE=Release -DBUILD_VIEWER=OFF -DBUILD_JAVA=OFF -DENABLE_NLS=OFF -DENABLE_GNUTLS=OFF -DENABLE_NETTLE=OFF -DENABLE_H264=OFF -DENABLE_PWQUALITY=OFF -DENABLE_WAYLAND=OFF -DCMAKE_PREFIX_PATH=$p -DJPEG_INCLUDE_DIR=$p/include -DJPEG_LIBRARY=$p/lib/libjpeg.a && make -j$jobs core.la rdr.la network.la rfb.la unixcommon.la ) >$work/tigervnc.log 2>&1 || { tail -30 $work/tigervnc.log; exit 1; }
  touch $work/tigervnc/.fait; echo "  tigervnc"
fi

xs=$work/tigervnc/unix/xserver
if [ ! -f $xs/.fait ]; then
  # Aucun chemin de commande figé pour xkbcomp : l'application place le sien dans le PATH.
  ( [ -f $xs/configure.ac ] || { cp -R $work/xserver/. $xs/ && cd $xs && patch -p1 < ../xserver21.patch && autoreconf -fi; }
    # Mot de passe Unix : non compilé sous macOS et inutile sur une prise locale privée.
    sed -i '' '/UnixPasswordValidator::setDisplayName/d' $xs/hw/vnc/RFBGlue.cc
    # frameTick relit un élément déjà effacé : macOS vide la mémoire rendue, et l'extension Present ne dessinait plus rien.
    perl -0pi -e 's/pendingMsc\.erase\(iter->first\);\s*vncPresentMscEvent\(iter->first, msc\);/{ uint64_t id = iter->first; pendingMsc.erase(iter); vncPresentMscEvent(id, msc); }/' $xs/hw/vnc/XserverDesktop.cc
    grep -q 'erase(iter);' $xs/hw/vnc/XserverDesktop.cc || exit 1
    # « unsigned long » et « unsigned long long » font 64 bits tous les deux ici.
    export CFLAGS="$CFLAGS -Wno-error=incompatible-function-pointer-types"
    cd $xs && ./configure -q --prefix=$p --with-pic --disable-static --enable-shared=no --without-dtrace --with-sha1=CommonCrypto \
      --disable-xorg --disable-xvfb --disable-xnest --disable-xephyr --disable-xwin --disable-xquartz --disable-kdrive --disable-glamor \
      --disable-dri --disable-dri2 --disable-dri3 --disable-glx --disable-libdrm --disable-xinerama --disable-config-udev --disable-config-hal --disable-systemd-logind --disable-secure-rpc \
      --disable-xdmcp --disable-xdm-auth-1 --disable-unit-tests --disable-docs --disable-devel-docs --without-xmlto --disable-tcp-transport --disable-listen-tcp \
      --with-xkb-path=/usr/share/X11/xkb --with-xkb-bin-directory= --with-default-font-path=built-ins &&
    make -j$jobs TIGERVNC_SRCDIR=$work/tigervnc TIGERVNC_BUILDDIR=$work/tigervnc ) >$work/xvnc.log 2>&1 || { grep -E 'error|Error|Undefined|not found' $work/xvnc.log | head -30; tail -15 $work/xvnc.log; exit 1; }
  touch $xs/.fait; echo "  Xvnc"
fi

mkdir -p $out/bin $out/licences
cp $xs/hw/vnc/Xvnc $p/bin/xkbcomp $out/bin/
clang -O2 -Wall -mmacosx-version-min=26.0 -I$p/include paquets/mac/x11/gestionnaire.c -o $out/bin/gestionnaire $p/lib/libX11.a $p/lib/libxcb.a $p/lib/libXau.a $p/lib/libXdmcp.a
strip -x $out/bin/*
[ -d $out/xkb ] || cp -RL $p/share/X11/xkb $out/xkb
# TigerVNC est sous GPL 2 : son texte accompagne le programme, et ce script indique où prendre les sources exactes.
cp $work/tigervnc/LICENCE.TXT $out/licences/TigerVNC-GPL2.txt; cp $work/xserver/COPYING $out/licences/XOrg-server.txt
for d in pixman jpeg libX11 libxcb libXau libXdmcp libXext libXfont2 libfontenc libxkbfile xkbcomp xkeyboard-config; do
  for f in COPYING LICENSE LICENSE.md; do [ -f $work/$d/$f ] && cp $work/$d/$f $out/licences/$d.txt && break; done || true
done
echo "OK : $out"
