#!/bin/zsh
# Construit Passerelle.app et son image disque dans dist/. Le serveur X11 vient de x11/build-x11.sh, ou de X11=…
set -euo pipefail
here="${0:A:h}"
cd "$here/../.."
root="$PWD"
x11="${X11:-$root/vendor/x11}"
[ -x "$x11/bin/Xvnc" ] || { echo "Serveur X11 absent de $x11 : lancez paquets/mac/x11/build-x11.sh"; exit 1; }
"$here/signature.sh"

# Chemins de cet ordinateur absents du programme distribué.
sep=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home${sep}--remap-path-prefix=$root=/passerelle${sep}--remap-path-prefix=$HOME/.cargo=/cargo"
export CFLAGS="-ffile-prefix-map=$HOME=/home" MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --release --locked --target-dir target/paquet

v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/Passerelle.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/paquet/release/passerelle "$app/Contents/MacOS/Passerelle"
strip -x "$app/Contents/MacOS/Passerelle" 2>/dev/null
cp "$here/AppIcon.icns" crates/application/polices/LICENCE-OFL.txt paquets/licences/LICENCES-TIERCES.txt "$app/Contents/Resources/"
cp -R "$x11" "$app/Contents/Resources/x11"
cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Passerelle</string>
<key>CFBundleIdentifier</key><string>local.passerelle.app20</string>
<key>CFBundleExecutable</key><string>Passerelle</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleShortVersionString</key><string>$v</string>
<key>CFBundleVersion</key><string>$v</string>
<key>CFBundleDevelopmentRegion</key><string>fr</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHumanReadableCopyright</key><string>Cyber-Lex</string>
<key>NSLocalNetworkUsageDescription</key><string>Passerelle se connecte aux machines de votre réseau que vous choisissez : SSH, bureaux distants, fichiers.</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P

# Ce que les compilateurs C ont laissé de ces chemins est masqué à longueur égale.
LC_ALL=C perl -0777 -pi -e 's{/Users/\Q$ENV{USER}\E(?=/)}{"/Users/" . "_" x length $ENV{USER}}ge; s{/private/tmp/([^\0\n]*?)(?=/prefix/)}{"/private/var/" . "_" x length $1}ge; s{/private/tmp/([\w.-]+)(?=/)}{"/private/var/" . "_" x length $1}ge' \
  "$app/Contents/MacOS/Passerelle" "$app"/Contents/Resources/x11/bin/*

# Trousseau jetable, le temps de signer : ceux de l'utilisateur ne sont pas touchés.
tmp=$(mktemp -d)
keys="$tmp/signature.keychain-db"
trap 'security delete-keychain "$keys" 2>/dev/null || true; rm -rf "$tmp"' EXIT
pass=$(uuidgen)
security create-keychain -p "$pass" "$keys"
security unlock-keychain -p "$pass" "$keys"
security import "$HOME/.passerelle-signature/identite.pem" -k "$keys" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keys" >/dev/null 2>&1
# Le nom de l'identité reste celui des versions précédentes : un autre ferait redemander l'accès au trousseau.
id=$(security find-certificate -Z -c "Passerelle (CyberLex)" "$keys" | sed -n 's/^SHA-1 hash: //p')
for f in "$app"/Contents/Resources/x11/bin/* "$app"; do
  codesign --force --options runtime --timestamp=none --keychain "$keys" --sign "$id" "$f"
done
codesign --verify --deep --strict "$app"

mkdir "$tmp/image"
ditto "$app" "$tmp/image/Passerelle.app"
ln -s /Applications "$tmp/image/Applications"
dmg="dist/Passerelle-$v.dmg"
hdiutil create -quiet -ov -volname Passerelle -srcfolder "$tmp/image" -fs HFS+ -format UDZO "$dmg"
hdiutil verify -quiet "$dmg"
echo "OK : $dmg"
