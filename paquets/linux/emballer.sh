#!/bin/sh
# Lancé par construire.sh dans le conteneur : compile, puis emballe pour chaque architecture demandée.
set -eu
cd /src
here=paquets/linux
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export CARGO_TARGET_DIR=/cible/paquet PKG_CONFIG_ALLOW_CROSS=1 CFLAGS="-ffile-prefix-map=/root/.cargo=/cargo"
export CXXFLAGS="$CFLAGS"
sep=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=/root/.cargo=/cargo${sep}--remap-path-prefix=/src=/passerelle"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc

for arch in "$@"; do
  case $arch in
    x86_64) deb=amd64 ;;
    aarch64) deb=arm64 ;;
    *) echo "Architecture inconnue : $arch"; exit 2 ;;
  esac
  PKG_CONFIG_LIBDIR=/usr/lib/$arch-linux-gnu/pkgconfig:/usr/share/pkgconfig \
    cargo build --release --locked --target $arch-unknown-linux-gnu

  work=$(mktemp -d)
  root=$work/racine
  install -D "$CARGO_TARGET_DIR/$arch-unknown-linux-gnu/release/passerelle" "$root/usr/bin/passerelle"
  $arch-linux-gnu-strip "$root/usr/bin/passerelle"
  install -Dm644 $here/passerelle.desktop "$root/usr/share/applications/passerelle.desktop"
  for i in 48 64 128 256; do
    install -Dm644 $here/icones/$i.png "$root/usr/share/icons/hicolor/${i}x$i/apps/passerelle.png"
  done
  install -Dm644 $here/LISEZMOI.txt "$root/usr/share/doc/passerelle/LISEZMOI.txt"
  install -m644 crates/application/polices/LICENCE-OFL.txt paquets/licences/LICENCES-TIERCES.txt "$root/usr/share/doc/passerelle/"

  # .tar.gz
  name=passerelle-$v-linux-$arch
  mkdir "$work/$name"
  cp -R "$root/usr" $here/installer.sh $here/LISEZMOI.txt "$work/$name/"
  chmod 755 "$work/$name/installer.sh"
  tar -C "$work" --owner=0 --group=0 -czf "/dist/$name.tar.gz" "$name"

  # .rpm
  rpmbuild -bb --quiet --target $arch --define "_topdir $work/rpm" --define "version $v" --define "racine $root" \
    $here/passerelle.spec
  cp "$work"/rpm/RPMS/$arch/*.rpm /dist/

  # .deb
  mkdir "$root/DEBIAN"
  sed "s/@VERSION@/$v/; s/@ARCH@/$deb/; s/@SIZE@/$(du -sk "$root/usr" | cut -f1)/" $here/control > "$root/DEBIAN/control"
  dpkg-deb --root-owner-group -b "$root" "/dist/passerelle_${v}_$deb.deb" >/dev/null
  rm -rf "$work"
  echo "OK : $arch"
done
