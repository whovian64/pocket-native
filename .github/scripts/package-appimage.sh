#!/bin/bash
# Package the self-contained Linux kit for testing; no FUSE mount required.
set -euo pipefail
binary="$(realpath "${1:?kit binary}")"
out="$(realpath -m "${2:?output AppImage}")"
repo="$(cd "$(dirname "$0")/../.." && pwd)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/PocketNative.AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/512x512/apps"
install -m755 "$binary" "$appdir/usr/bin/pocket-native-kit"
cat > "$appdir/usr/share/applications/pocket-native-kit.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Pocket Native Kit (test)
Exec=pocket-native-kit
Icon=pocket-native-kit
Terminal=false
Categories=Game;
EOF
python3 - "$repo/assets/logo/pocket-native.png" "$appdir/usr/share/icons/hicolor/512x512/apps/pocket-native-kit.png" <<'PY'
import sys
from PIL import Image
with Image.open(sys.argv[1]) as source:
    logo = source.convert("RGBA")
logo.thumbnail((512, 512), Image.Resampling.LANCZOS)
canvas = Image.new("RGBA", (512, 512))
canvas.paste(logo, ((512 - logo.width) // 2, (512 - logo.height) // 2))
canvas.save(sys.argv[2])
PY
ln -s usr/bin/pocket-native-kit "$appdir/AppRun"
ln -s usr/share/applications/pocket-native-kit.desktop "$appdir/pocket-native-kit.desktop"
ln -s usr/share/icons/hicolor/512x512/apps/pocket-native-kit.png "$appdir/pocket-native-kit.png"
ln -s pocket-native-kit.png "$appdir/.DirIcon"
desktop-file-validate "$appdir/pocket-native-kit.desktop"
curl --fail --location --retry 3 https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage -o "$work/appimagetool"
echo "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  $work/appimagetool" | sha256sum -c --quiet
chmod +x "$work/appimagetool"
mkdir -p "$(dirname "$out")"
# Extract the tool rather than mounting it. Disable signing for test builds.
(cd "$work" && ./appimagetool --appimage-extract >/dev/null)
ARCH=x86_64 "$work/squashfs-root/AppRun" --no-appstream "$appdir" "$out"
