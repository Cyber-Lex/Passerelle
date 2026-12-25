#!/bin/zsh
# Construit dist/Passerelle.app (signature locale ad hoc).
set -e
cd "${0:A:h}/.."
unset SDKROOT
[ -d vendor/freerdp/lib ] || ./scripts/build-freerdp.sh
[ -x vendor/x11/bin/gestionnaire ] || ./scripts/build-x11.sh
# Moteur « native » : le moteur par défaut exige la chaîne d'outils Metal, inutile ici.
# « reproducible » : sans date dans le binaire, deux constructions au même endroit sont identiques.
# « prefix-map » : le programme est distribué, il ne doit pas contenir le chemin de ce dossier.
swift build -c release --build-system native -Xlinker -reproducible -Xswiftc -file-prefix-map -Xswiftc "$PWD=." -Xcc "-ffile-prefix-map=$PWD=."
app=dist/Passerelle.app
rm -rf "$app"; mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp .build/release/Passerelle "$app/Contents/MacOS/"
cp -R .build/release/SwiftTerm_SwiftTerm.bundle "$app/Contents/Resources/"
cp Resources/AppIcon.icns "$app/Contents/Resources/"
cp vendor/freerdp/*-LICENSE.txt "$app/Contents/Resources/"
cp .build/checkouts/SwiftTerm/LICENSE "$app/Contents/Resources/SwiftTerm-LICENSE.txt"
cp -R vendor/x11 "$app/Contents/Resources/x11"; cp scripts/build-x11.sh "$app/Contents/Resources/x11/licences/"
cat > "$app/Contents/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Passerelle</string>
<key>CFBundleIdentifier</key><string>local.passerelle.app</string>
<key>CFBundleExecutable</key><string>Passerelle</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>0.10</string>
<key>CFBundleVersion</key><string>11</string>
<key>CFBundleDevelopmentRegion</key><string>fr</string>
<key>LSMinimumSystemVersion</key><string>26.0</string>
<key>NSLocalNetworkUsageDescription</key><string>Passerelle se connecte aux machines de votre réseau que vous choisissez : SSH, bureaux distants, fichiers.</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
# Les bibliothèques gardent leur chemin de construction : l'anonymiser à longueur égale, hors de /tmp où n'importe qui peut écrire.
LC_ALL=C perl -0777 -pi -e 's{/Users/\Q$ENV{USER}\E(?=/)}{"/Users/" . "_" x length $ENV{USER}}ge; s{/private/tmp/([\w.-]+)(?=/)}{"/private/var/" . "_" x length $1}ge' \
  "$app/Contents/MacOS/Passerelle" "$app"/Contents/Resources/x11/bin/*
for b in "$app"/Contents/Resources/x11/bin/*; do codesign --force --sign - "$b"; done
codesign --force --sign - "$app"
echo "OK : $PWD/$app"
