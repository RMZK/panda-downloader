#!/bin/sh
# Build the Linux AppImage on a Linux machine.
#   needs: Rust (rustup.rs), curl, and a C compiler (gcc or clang) for the TLS library.
# Output: dist/linux/Panda_Downloader-x86_64.AppImage
# (From Windows, use packaging\cross-build-linux.cmd and then the packer step below.)
set -eu
cd "$(dirname "$0")/.."

cargo build --release --bin panda-downloader

RUNTIME="target/appimage-runtime-x86_64"
if [ ! -f "$RUNTIME" ]; then
  curl -fL -o "$RUNTIME" https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64
fi

cargo run --release --features packaging --bin pack-appimage -- \
  --binary target/release/panda-downloader \
  --runtime "$RUNTIME" \
  --out dist/linux/Panda_Downloader-x86_64.AppImage

chmod +x dist/linux/Panda_Downloader-x86_64.AppImage
echo "AppImage: dist/linux/Panda_Downloader-x86_64.AppImage"
