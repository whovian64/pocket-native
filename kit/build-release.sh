#!/bin/bash
# kit/build-release.sh <out dir> [all|linux|windows]: the kit's window, Linux built
# in the handhelds' build image (its old C library runs on most systems) and
# Windows cross built with MinGW, each carrying the kit with the programs to
# build games without a container, and those programs again as the assets
# update.sh and update.ps1 fetch. LLVM_HANDHELD names llvm-18.1.8-linux.tar.zst,
# which kit/build-llvm.sh linux makes, for games to be updated on a handheld,
# without it the app is left out
set -euo pipefail
out="$(realpath -m "${1:?usage: kit/build-release.sh <out dir>}")"
platform="${2:-all}"
case "$platform" in
    all|linux|windows) ;;
    *) echo "unknown platform: $platform (use all, linux or windows)" >&2; exit 2 ;;
esac
repo="$(cd "$(dirname "$0")/.." && pwd)"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -1)
engine=$(command -v podman || command -v docker)
work="$out/.work"
mkdir -p "$work"
hash=$(sha256sum "$repo/scripts/container/Containerfile" | cut -c1-12)
linux="pocket-native-build:$hash"
"$engine" image exists "$linux" 2>/dev/null || "$engine" build -t "$linux" -f "$repo/scripts/container/Containerfile" "$repo/scripts/container"
if [ "$platform" != linux ]; then
    "$engine" build -q -t pocket-native-kit-windows -f "$repo/kit/Containerfile.windows" "$repo/kit" >/dev/null
fi
user=(--user "$(id -u):$(id -g)")
[ "$(basename "$engine")" = podman ] && user=(--userns=keep-id)
# a target folder for each image, as one's build scripts may not run in the other
run() { "$engine" run --rm "${user[@]}" -v "$repo:/src:ro" -v "$work:/work" -e CARGO_HOME=/work/cargo -e CARGO_TARGET_DIR="/work/target-$([[ $1 == *windows* ]] && echo windows || echo linux)" -e HOME=/work -e POCKET_NATIVE_KIT_PACK "$@"; }

# the programs: the recompiler for each system and the handhelds' engine,
# with the licenses of what each is built from
rm -rf "$work/bin" && mkdir -p "$work/bin/linux/aarch64" "$work/bin/windows/aarch64"
if [ "$platform" != windows ]; then
    run "$linux" sh -c 'cd /src && cargo build -q --release --locked -p recomp3ds --bin 3dsrecomp && cargo build -q --release --locked --target aarch64-unknown-linux-gnu -p pocket-native &&
        strip -o /work/bin/linux/3dsrecomp $CARGO_TARGET_DIR/release/3dsrecomp && aarch64-linux-gnu-strip -o /work/bin/linux/aarch64/pocket-native $CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/pocket-native &&
        python3 tools/third_party.py /work/bin/linux/aarch64/THIRD_PARTY_LICENSES.txt >/dev/null &&
        python3 tools/third_party.py /work/bin/linux/THIRD_PARTY_LICENSES.txt recomp3ds x86_64-unknown-linux-gnu >/dev/null &&
        python3 tools/third_party.py /work/bin/windows/THIRD_PARTY_LICENSES.txt recomp3ds x86_64-pc-windows-gnu >/dev/null'
else
    # Both kits carry the handheld engine, even when only Windows is selected.
    run "$linux" sh -c 'cd /src && cargo build -q --release --locked --target aarch64-unknown-linux-gnu -p pocket-native &&
        aarch64-linux-gnu-strip -o /work/bin/linux/aarch64/pocket-native $CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/pocket-native &&
        python3 tools/third_party.py /work/bin/linux/aarch64/THIRD_PARTY_LICENSES.txt >/dev/null &&
        python3 tools/third_party.py /work/bin/windows/THIRD_PARTY_LICENSES.txt recomp3ds x86_64-pc-windows-gnu >/dev/null'
fi
if [ "$platform" != linux ]; then
    run localhost/pocket-native-kit-windows sh -c 'cd /src && cargo build -q --release --locked --target x86_64-pc-windows-gnu -p recomp3ds --bin 3dsrecomp &&
        x86_64-w64-mingw32-strip -o /work/bin/windows/3dsrecomp.exe $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/3dsrecomp.exe'
fi
# PanVK for handhelds with a Mali Bifrost GPU, the default on the RG DS, to pick in
# Device > Graphics, and Mesa's license beside the engine's others
bash "$repo/kit/build-panvk.sh" "$work/panvk" >/dev/null
mkdir -p "$work/bin/linux/aarch64/drivers" && cp -r "$work/panvk/out/panvk" "$work/bin/linux/aarch64/drivers/"
# and Mesa's OpenGL ES for the same GPUs, to pick there too
bash "$repo/kit/build-panfrost.sh" "$work/panvk" >/dev/null
cp -r "$work/panvk/out/panfrost" "$work/bin/linux/aarch64/drivers/"
for driver in panvk panfrost; do
    cat "$work/bin/linux/aarch64/drivers/$driver/LICENSES.txt" >> "$work/bin/linux/aarch64/THIRD_PARTY_LICENSES.txt"
    rm "$work/bin/linux/aarch64/drivers/$driver/LICENSES.txt"
done
# what the app adds and updates games with
if [ -n "${LLVM_HANDHELD:-}" ]; then
    tools="$work/bin/linux/aarch64/tools"
    mkdir -p "$work/llvm" "$tools" && tar --zstd -xf "$LLVM_HANDHELD" -C "$work/llvm"
    run "$linux" sh -c 'cd /src && cargo build -q --release --locked --target aarch64-unknown-linux-gnu -p recomp3ds --bin 3dsrecomp &&
        aarch64-linux-gnu-strip -o /work/bin/linux/aarch64/tools/3dsrecomp $CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/3dsrecomp &&
        python3 tools/third_party.py /work/bin/linux/aarch64/tools/LICENSES.txt recomp3ds aarch64-unknown-linux-gnu >/dev/null'
    cp "$work/llvm/bin/llvm" "$tools/" && cp -r "$work/llvm/include" "$tools/"
    cat "$work/llvm/"LICENSE-*.txt >> "$tools/LICENSES.txt"
    # the system font, a first game added has no internet to get it from
    font="${FONT_HEADER:-$work/shared_font.h}"
    [ -f "$font" ] || curl -fsSL -o "$font" "$(sed -n 's/^const FONT_URL: &str = "\(.*\)";$/\1/p' "$repo/recompiler/src/kit.rs")"
    python3 "$repo/tools/make_shared_font.py" "$font" "$tools/shared_font.bin"
    echo 'cf8d18f3ce039383ee627d1167609c5710cadde8db4bd95caebcaefafade82cf  '"$tools/shared_font.bin" | sha256sum -c --quiet
    { printf '\n== shared_font.bin (GPL-2.0) ==\n\n'; sed -n '/^## System font$/,/^## Rust crates$/p' "$repo/CREDITS.md" | sed '1,2d;$d'
      printf 'Montserrat: Copyright 2011 The Montserrat Project Authors, SIL Open Font License 1.1 as in OFL.txt\n\n'; cat "$repo/assets/fonts/GPL-2.0.txt"; } >> "$tools/LICENSES.txt"
fi
# engine/run checks the engine against it after a crash
(cd "$work/bin/linux/aarch64" && if [ -d tools ]; then zstd -q -19 -k tools/llvm; fi &&
    sha256sum pocket-native $(find drivers -name "*.so*") $(ls tools/3dsrecomp tools/llvm* tools/shared_font.bin 2>/dev/null) > pocket-native.sha256 && rm -f tools/llvm)
if [ "$platform" != linux ]; then
    cp -r "$work/bin/linux/aarch64/"* "$work/bin/windows/aarch64/"
    rm -f "$out/pocket-native-bin-$version-windows.zip" && (cd "$work/bin/windows" && zip -qr "$out/pocket-native-bin-$version-windows.zip" .)
fi
[ "$platform" = windows ] || tar -czf "$out/pocket-native-bin-$version-linux.tar.gz" -C "$work/bin/linux" .
# the handhelds' app alone, unzipped into the ports folder: its launcher and
# the Pocket Native folder with the engine
h="$work/handheld/Pocket Native/engine"
rm -rf "$work/handheld" && mkdir -p "$h"
cp "$work/bin/linux/aarch64/pocket-native" "$work/bin/linux/aarch64/pocket-native.sha256" "$work/bin/linux/aarch64/THIRD_PARTY_LICENSES.txt" "$repo/LICENSE" "$repo/CREDITS.md" "$repo/assets/fonts/OFL.txt" "$h/"
cp "$repo/assets/logo/pocket-native.png" "$h/icon.png"
cp -r "$repo/titles" "$h/titles"
cp -r "$work/bin/linux/aarch64/drivers" "$h/drivers"
[ ! -d "$work/bin/linux/aarch64/tools" ] || cp -r "$work/bin/linux/aarch64/tools" "$h/tools"
echo "$version" > "$h/VERSION"
echo "Pocket Native $version (github.com/whovian64/pocket-native, MIT, its multiplayer code GPL-3.0-or-later, see LICENSE), commit $(git -C "$repo" rev-parse HEAD)" > "$h/SOURCE.txt"
for script in run migrate power 3ds store; do cp "$repo/scripts/device/$script.sh" "$h/$script"; done
chmod 755 "$h/pocket-native" "$h/run" "$h/migrate" "$h/power" "$h/3ds" "$h/store"
# its launcher takes the folder beside it over an older engine it was
# unzipped next to
if [ -d "$h/tools" ]; then
    cat > "$work/handheld/Pocket Native.sh" <<'END'
#!/bin/bash
d="$(dirname "$0")"; [ ! -f "$d/Pocket Native/engine/run" ] || d="$d/Pocket Native"
exec bash "$d/engine/run" manage
END
    chmod 755 "$work/handheld/Pocket Native.sh"
fi
rm -f "$out/pocket-native-handheld-$version-aarch64.zip" && (cd "$work/handheld" && find * | LC_ALL=C sort | zip -q -X -@ "$out/pocket-native-handheld-$version-aarch64.zip")

# for launchers from before 0.7.2 on a card filled over USB
install -m 755 "$repo/scripts/device/fix.sh" "$out/Fix-Pocket-Native.sh"

# the kit as git has it with that system's programs in bin/, carried in the
# window for when there's no kit around
pack() {
    git -C "$repo" archive --format=tar HEAD | python3 -c '
import os, struct, sys, tarfile, zlib
pack = bytearray()
def add(name, mode, data):
    name = name.encode()
    pack.extend(struct.pack("<I", len(name)) + name + struct.pack("<IQ", mode, len(data)) + data)
with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as kit:
    for item in kit:
        if item.isfile():
            add(item.name, item.mode, kit.extractfile(item).read())
for root, _, files in os.walk(sys.argv[2]):
    for name in sorted(files):
        path = os.path.join(root, name)
        add("bin/" + os.path.relpath(path, sys.argv[2]).replace(os.sep, "/"), 0o755, open(path, "rb").read())
open(sys.argv[1], "wb").write(zlib.compress(pack, 9))
' "$work/kit-$1.pack" "$work/bin/$1"
}
# again without the kit, for the kit zip, which has it beside them
mkdir -p "$work/bare"
made=("$out/pocket-native-handheld-$version-aarch64.zip")
if [ "$platform" != windows ]; then
    pack linux
    POCKET_NATIVE_KIT_PACK=/work/kit-linux.pack run "$linux" sh -c 'cd /src && cargo build -q --release --locked -p pocket-native-kit && strip -o /work/pocket-native-kit $CARGO_TARGET_DIR/release/pocket-native-kit'
    mv "$work/pocket-native-kit" "$out/"
    run "$linux" sh -c 'cd /src && cargo build -q --release --locked -p pocket-native-kit && strip -o /work/bare/pocket-native-kit $CARGO_TARGET_DIR/release/pocket-native-kit'
    made+=("$out/pocket-native-kit" "$out/pocket-native-bin-$version-linux.tar.gz")
fi
if [ "$platform" != linux ]; then
    pack windows
    POCKET_NATIVE_KIT_PACK=/work/kit-windows.pack run localhost/pocket-native-kit-windows sh -c 'cd /src && cargo build -q --release --locked --target x86_64-pc-windows-gnu -p pocket-native-kit && x86_64-w64-mingw32-strip -o /work/pocket-native-kit.exe $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/pocket-native-kit.exe'
    mv "$work/pocket-native-kit.exe" "$out/"
    run localhost/pocket-native-kit-windows sh -c 'cd /src && cargo build -q --release --locked --target x86_64-pc-windows-gnu -p pocket-native-kit && x86_64-w64-mingw32-strip -o /work/bare/pocket-native-kit.exe $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/pocket-native-kit.exe'
    made+=("$out/pocket-native-kit.exe" "$out/pocket-native-bin-$version-windows.zip")
fi
ls -l "${made[@]}"
