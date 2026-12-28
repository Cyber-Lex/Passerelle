# Compilation des paquets Linux. Base ancienne exprès : le programme demande alors une glibc 2.31 au moins,
# présente sur Ubuntu 20.04, Debian 11, RHEL 9 et tout ce qui a suivi.
FROM debian:11
# Debian 11 n'est plus servie par les miroirs : archives officielles datées, donc sans date limite.
RUN printf 'deb http://snapshot.debian.org/archive/%s\n' \
      'debian/20260824T000000Z bullseye main' \
      'debian-security/20260824T000000Z bullseye-security main' > /etc/apt/sources.list \
 && dpkg --add-architecture amd64 && dpkg --add-architecture arm64 \
 && apt-get -o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 update \
 && apt-get -o Acquire::Retries=5 install -y --no-install-recommends \
      ca-certificates curl build-essential cmake clang pkg-config nasm rpm file \
      crossbuild-essential-amd64 crossbuild-essential-arm64 libasound2-dev:amd64 libasound2-dev:arm64
ENV PATH=/root/.cargo/bin:$PATH
ARG RUST
RUN curl --proto =https -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain $RUST -c clippy -c rustfmt \
      -t x86_64-unknown-linux-gnu -t aarch64-unknown-linux-gnu
