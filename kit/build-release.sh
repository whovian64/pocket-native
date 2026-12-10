#!/bin/bash
# kit/build-release.sh <out dir> [all|linux|windows]: the kit's window, Linux built
# in the handhelds' build image (its old C library runs on most systems) and
# Windows cross built with MinGW, each carrying the kit with the programs to
# build games without a container, and those programs again as the assets
# update.sh and update.ps1 fetch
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
    cp "$work/bin/linux/aarch64/"* "$work/bin/windows/aarch64/"
fi
[ "$platform" = windows ] || tar -czf "$out/pocket-native-bin-$version-linux.tar.gz" -C "$work/bin/linux" .
if [ "$platform" != linux ]; then
    rm -f "$out/pocket-native-bin-$version-windows.zip" && (cd "$work/bin/windows" && zip -qr "$out/pocket-native-bin-$version-windows.zip" .)
fi

# the kit as git has it with that system's programs in bin/, carried in the
# window for when there's no kit around
pack() {
    git -C "$repo" archive --format=tar HEAD | python3 -c '
import os, struct, sys, tarfile
def add(pack, name, mode, data):
    name = name.encode()
    pack.write(struct.pack("<I", len(name)) + name + struct.pack("<IQ", mode, len(data)) + data)
with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as kit, open(sys.argv[1], "wb") as pack:
    for item in kit:
        if item.isfile():
            add(pack, item.name, item.mode, kit.extractfile(item).read())
    for root, _, files in os.walk(sys.argv[2]):
        for name in sorted(files):
            path = os.path.join(root, name)
            add(pack, "bin/" + os.path.relpath(path, sys.argv[2]).replace(os.sep, "/"), 0o755, open(path, "rb").read())
' "$work/kit-$1.pack" "$work/bin/$1"
}
if [ "$platform" != windows ]; then
    pack linux
    POCKET_NATIVE_KIT_PACK=/work/kit-linux.pack run "$linux" sh -c 'cd /src && cargo build -q --release --locked -p pocket-native-kit && strip -o /work/pocket-native-kit $CARGO_TARGET_DIR/release/pocket-native-kit'
    mv "$work/pocket-native-kit" "$out/"
fi
if [ "$platform" != linux ]; then
    pack windows
    POCKET_NATIVE_KIT_PACK=/work/kit-windows.pack run localhost/pocket-native-kit-windows sh -c 'cd /src && cargo build -q --release --locked --target x86_64-pc-windows-gnu -p pocket-native-kit && x86_64-w64-mingw32-strip -o /work/pocket-native-kit.exe $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/pocket-native-kit.exe'
    mv "$work/pocket-native-kit.exe" "$out/"
fi
