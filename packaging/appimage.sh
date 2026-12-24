#!/usr/bin/env bash
# Builds dist/OxideSend-linux-x86_64.AppImage. Needs linuxdeploy on the PATH.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release --locked -p oxidesend

# winit loads these with dlopen, so linuxdeploy does not find them. libwayland-client and -egl must come from the
# system: the graphics driver needs its own version.
libs=()
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-cursor.so.0 libXcursor.so.1 libXi.so.6 libXrandr.so.2; do
    libs+=(--library "/usr/lib/x86_64-linux-gnu/$lib")
done

rm -rf target/AppDir
mkdir -p dist
# Works without FUSE, which containers and CI lack.
export APPIMAGE_EXTRACT_AND_RUN=1
OUTPUT=dist/OxideSend-linux-x86_64.AppImage linuxdeploy --appdir target/AppDir \
    --executable target/release/oxidesend \
    --desktop-file packaging/oxidesend.desktop \
    --icon-file app/assets/icon.png --icon-filename oxidesend \
    "${libs[@]}" --output appimage
