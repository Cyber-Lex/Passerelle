#!/bin/zsh
# Crée, une seule fois, l'identité qui signe Passerelle. Elle reste sur cet ordinateur, hors du projet.
# Ce n'est pas un certificat Apple : il sert à ce que macOS reconnaisse la même application d'une version à l'autre.
set -euo pipefail
umask 077
dir="$HOME/.passerelle-signature"
[ -f "$dir/identite.pem" ] && exit 0
mkdir -p "$dir"
cd "$dir"
/usr/bin/openssl req -x509 -newkey rsa:3072 -sha256 -days 7300 -nodes -keyout cle.pem -out cert.pem -config /dev/stdin <<'C' 2>/dev/null
[req]
distinguished_name = nom
x509_extensions = usage
prompt = no
[nom]
CN = Passerelle (CyberLex)
[usage]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
C
cat cle.pem cert.pem > identite.pem
rm cle.pem cert.pem
echo "Identité de signature créée dans $dir : à sauvegarder, une nouvelle ferait redemander les accès au trousseau."
