#!/bin/zsh
# Compile FreeRDP (Apache 2.0) en bibliothèques statiques dans vendor/freerdp.
# Prérequis : cmake et ninja dans le PATH, OpenSSL 3 (brew install cmake ninja openssl@3).
set -e
cd "${0:A:h}/.."
unset SDKROOT
version=3.35.0
root=$PWD/vendor; src=${FREERDP_SRC:-$root/src/FreeRDP}; ssl=${OPENSSL_ROOT:-/opt/homebrew/opt/openssl@3}
[ -d "$src" ] || git clone --depth 1 --branch $version https://github.com/FreeRDP/FreeRDP "$src"
rm -rf "$root/build"
cmake -S "$src" -B "$root/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$root/freerdp" \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=26.0 -DBUILD_SHARED_LIBS=OFF -DOPENSSL_ROOT_DIR="$ssl" -DOPENSSL_USE_STATIC_LIBS=ON \
  -DWITH_CLIENT_COMMON=ON -DWITH_CLIENT=OFF -DWITH_CLIENT_SDL=OFF -DWITH_SERVER=${WITH_SERVER:-OFF} -DWITH_SAMPLE=${WITH_SERVER:-OFF} -DWITH_SHADOW=OFF -DWITH_PROXY=OFF \
  -DWITH_X11=OFF -DWITH_FFMPEG=OFF -DWITH_SWSCALE=OFF -DWITH_MANPAGES=OFF -DWITH_JSON_DISABLED=ON -DCHANNEL_REMDESK=OFF -DWITH_AAD=OFF -DWITH_CCACHE=OFF \
  -DWITH_KRB5=OFF -DWITH_CUPS=OFF -DWITH_PCSC=OFF -DWITH_FUSE=OFF -DWITH_OPUS=OFF -DWITH_FIDO2=OFF -DCHANNEL_URBDRC=OFF -DCHANNEL_RDPEWA=OFF \
  -DWITH_UNICODE_BUILTIN=ON -DWITH_INTERNAL_RC4=ON -DWITH_INTERNAL_MD4=ON -DWITH_INTERNAL_MD5=ON -DWITH_WINPR_TOOLS=OFF -DWITH_CLANG_FORMAT=OFF
cmake --build "$root/build"
cmake --install "$root/build" >/dev/null
cp -f "$ssl/lib/libssl.a" "$ssl/lib/libcrypto.a" "$root/freerdp/lib/"
cp "$src/LICENSE" "$root/freerdp/FreeRDP-LICENSE.txt"; cp "$ssl/LICENSE.txt" "$root/freerdp/OpenSSL-LICENSE.txt" 2>/dev/null || true
echo "OK : $root/freerdp"
