#!/bin/zsh
# Image disque à partir de dist/Passerelle.app : l'application et un raccourci vers Applications.
set -euo pipefail
cd "${0:A:h}/.."
[ -d dist/Passerelle.app ] || ./scripts/build-app.sh
codesign --verify --deep --strict dist/Passerelle.app
v=$(plutil -extract CFBundleShortVersionString raw dist/Passerelle.app/Contents/Info.plist)
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
ditto dist/Passerelle.app "$tmp/Passerelle.app"; ln -s /Applications "$tmp/Applications"
hdiutil create -quiet -ov -volname Passerelle -srcfolder "$tmp" -fs HFS+ -format UDZO "dist/Passerelle-$v.dmg"
hdiutil verify -quiet "dist/Passerelle-$v.dmg"
echo "OK : $PWD/dist/Passerelle-$v.dmg"
