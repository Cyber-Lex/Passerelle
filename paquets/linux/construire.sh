#!/bin/sh
# Construit les paquets Linux dans dist/ : .deb, .rpm et .tar.gz, pour PC (x86_64) et ARM (aarch64). Demande Docker.
#   paquets/linux/construire.sh [x86_64|aarch64]
set -eu
cd "$(dirname "$0")/../.."
rust=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
docker build -q -t passerelle-linux --build-arg RUST="$rust" - < paquets/linux/Dockerfile >/dev/null
mkdir -p dist
docker run --rm -v "$PWD":/src:ro -v "$PWD/dist":/dist \
  -v passerelle-cargo:/root/.cargo/registry -v passerelle-cible:/cible \
  passerelle-linux sh /src/paquets/linux/emballer.sh ${1:-x86_64 aarch64}
