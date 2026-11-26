#!/bin/bash
# web/build.sh <out dir> <llvm dir> <engine dir>: the builder page as a site
# to put up as it is: the page, the recompiler built for WASI, LLVM's
# llvm.wasm and its headers from kit/build-llvm.sh's llvm-wasi folder, and
# kit.pack, the kit's files the folder is put together from with the
# handheld's engine and its licences from the engine dir.
set -euo pipefail
out="$(realpath -m "${1:?usage: web/build.sh <out dir> <llvm dir> <engine dir>}")"
llvm="$(realpath "${2:?the llvm-wasi folder kit/build-llvm.sh leaves}")"
engine="$(realpath "${3:?a folder with pocket-native and THIRD_PARTY_LICENSES.txt}")"
repo="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$out"
cp "$repo/web/"{index.html,app.js,wasi.js,build-worker.js,cc-worker.js} "$out/"
cargo build -q --release --locked --manifest-path "$repo/Cargo.toml" --target wasm32-wasip1 -p recomp3ds --bin 3dsrecomp
cp "$(cargo metadata -q --format-version 1 --manifest-path "$repo/Cargo.toml" | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/wasm32-wasip1/release/3dsrecomp.wasm" "$out/"
# LLVM's memory made unshared: built for threads, it never starts one, and
# a page with shared memory would need headers a static host can't give
python3 -c '
import sys
data = bytearray(open(sys.argv[1], "rb").read())
def leb(at):
    value = shift = 0
    while True:
        byte = data[at]; at += 1
        value |= (byte & 0x7f) << shift; shift += 7
        if byte < 0x80: return value, at
at = 8
while at < len(data):
    size, body = leb(at + 1)
    if data[at] == 5:
        limits = leb(body)[1]
        data[limits] &= ~2
        break
    at = body + size
open(sys.argv[2], "wb").write(data)
' "$(ls "$llvm/bin/llvm.wasm" "$llvm/bin/llvm" 2>/dev/null | head -1)" "$out/llvm.wasm"
# files as kit.pack has them: u32 name length, name, u32 mode, u64 size, bytes
pack() {
    python3 -c '
import os, struct, sys
out, root = sys.argv[1], sys.argv[2]
with open(out, "wb") as pack:
    for item in sys.argv[3:]:
        name, path = item.split("=", 1)
        data = open(os.path.join(root, path), "rb").read()
        pack.write(struct.pack("<I", len(name.encode())) + name.encode() + struct.pack("<IQ", 0o644, len(data)) + data)
' "$@"
}
(cd "$llvm/include" && pack "$out/include.pack" . $(for header in *.h; do echo "$header=$header"; done))
kit=$(mktemp -d)
git -C "$repo" archive HEAD titles scripts/device LICENSE CREDITS.md assets/fonts/OFL.txt | tar -x -C "$kit"
mkdir -p "$kit/bin/aarch64" && cp "$engine/pocket-native" "$engine/THIRD_PARTY_LICENSES.txt" "$kit/bin/aarch64/"
(cd "$kit" && pack "$out/kit.pack" . $(find . -type f | sed 's|^\./||' | sort | while read -r file; do echo "$file=$file"; done))
rm -rf "$kit"
# the big three gzipped, a quarter of the download, under the file size
# limits of free static hosts
gzip -9 -n -f "$out/llvm.wasm" "$out/3dsrecomp.wasm" "$out/kit.pack"
ls -l "$out"
