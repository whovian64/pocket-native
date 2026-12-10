#!/bin/bash
# kit/build-appimage.sh <kit binary> <out.AppImage>
# Package the Linux kit produced by build-release.sh. Requires appimagetool
# on PATH, or APPIMAGETOOL pointing to it. Run on Linux.
set -euo pipefail
binary="$(realpath "${1:?usage: kit/build-appimage.sh <kit binary> <out.AppImage>}")"
out="$(realpath -m "${2:?usage: kit/build-appimage.sh <kit binary> <out.AppImage>}")"
repo="$(cd "$(dirname "$0")/.." && pwd)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/PocketNative.AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/512x512/apps"
install -m755 "$binary" "$appdir/usr/bin/pocket-native-kit"
install -m644 "$repo/kit/appimage/pocket-native-kit.desktop" "$appdir/usr/share/applications/"
install -m644 "$repo/assets/logo/pocket-native-icon.png" "$appdir/usr/share/icons/hicolor/512x512/apps/pocket-native-kit.png"
ln -s usr/bin/pocket-native-kit "$appdir/AppRun"
ln -s usr/share/applications/pocket-native-kit.desktop "$appdir/pocket-native-kit.desktop"
ln -s usr/share/icons/hicolor/512x512/apps/pocket-native-kit.png "$appdir/pocket-native-kit.png"
ln -s pocket-native-kit.png "$appdir/.DirIcon"
mkdir -p "$(dirname "$out")"
ARCH=x86_64 "${APPIMAGETOOL:-appimagetool}" "$appdir" "$out"
