#!/bin/bash
# build.sh <rom>... [--keys aes_keys.txt] [--out dir] [--no-precache] [--game-only] [--compile] [--wait]
#
# Builds Pocket Native and games for the handheld from your own ROMs,
# .3ds/.cci or .cia files, compressed (.zcci/.zcia) or not, with your
# console's aes_keys.txt where they are encrypted, on this PC with a kit
# that carries its programs, else inside a container (podman or docker). With no ROM it asks for them. The
# shaders the games' models need are listed for the handheld to build when a
# game first starts, --no-precache (or PN_PRECACHE=0) leaves that out, --game-only (or PN_GAME_ONLY=1) leaves
# Pocket Native itself out, for a card or the Android app that has it
# already, --compile (or PN_COMPILE=1) builds with the C compiler, as a game
# that can't be translated without one is, and --wait waits for Enter at the end.
# Leaves "Pocket Native" in the output directory, build/ by default, to copy
# into roms/ports on the card.
set -euo pipefail

unset CDPATH
repo="$(cd "$(dirname "$0")/.." && pwd)"
# a full path with links followed, as the container mounts its folder; older
# Macs have no realpath
absolute() { realpath "$1" 2>/dev/null || echo "$(cd "$(dirname "$1")" 2>/dev/null && pwd -P || dirname "$1")/$(basename "$1")"; }
roms=() keys="" out="$repo/build"
while [ $# -gt 0 ]; do
    case "$1" in
        --keys) keys="$(absolute "$2")"; shift 2 ;;
        --out) out="$(mkdir -p "$2" && cd "$2" && pwd -P)"; shift 2 ;;
        --precache) PN_PRECACHE=1; shift ;;
        --no-precache) PN_PRECACHE=0; shift ;;
        --game-only) export PN_GAME_ONLY=1; shift ;;
        --compile) export PN_COMPILE=1; shift ;;
        --wait) trap 'code=$?; read -rp "press Enter to close " _ || true; exit $code' EXIT; shift ;;
        -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
        *) roms+=("$(absolute "$1")"); shift ;;
    esac
done
if [ "${PN_PRECACHE:-1}" = 0 ]; then PN_PRECACHE=""; else PN_PRECACHE=1; fi
export PN_PRECACHE

# a file picker from the desktop's own toolkit, one path a line
pick() {
    local title="$1" name="$2" patterns="$3" many="${4:-}"
    if command -v kdialog >/dev/null && { [ "${XDG_CURRENT_DESKTOP:-}" = KDE ] || ! command -v zenity >/dev/null; }; then
        kdialog --title "$title" --getopenfilename ${many:+--multiple --separate-output} "$HOME" "$patterns|$name" 2>/dev/null
    elif command -v zenity >/dev/null; then
        zenity --file-selection --title="$title" ${many:+--multiple} --file-filter="$name | $patterns" 2>/dev/null | tr '|' '\n'
    fi
}

if [ ${#roms[@]} -eq 0 ] && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
    while IFS= read -r rom; do
        [ -n "$rom" ] && roms+=("$rom")
    done < <(pick "Pick the games to build" "3DS games" "*.3ds *.cci *.cia *.zcci *.zcia *.3DS *.CCI *.CIA *.ZCCI *.ZCIA" many || true)
    [ ${#roms[@]} -eq 0 ] && { echo "no game picked"; exit 2; }
fi
if [ ${#roms[@]} -eq 0 ]; then
    echo "usage: scripts/build.sh <rom>... [--keys aes_keys.txt] [--out dir]"
    exit 2
fi
for rom in "${roms[@]}"; do
    [ -f "$rom" ] || { echo "no such file: $rom"; exit 2; }
done
# a kit that carries its programs builds on this PC, without a compiler; what
# that can't do is compiled with zig, downloaded once it's needed, and what
# doesn't build there either, or every game in a kit without the programs,
# builds in a container
native="" system=linux recomp="$repo/bin/3dsrecomp"
sha256() { { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -c1-64; }
if [ "$(uname -s)" = Darwin ]; then
    # a Mac builds the recompiler from this source, with Rust's cargo, and
    # takes the handhelds' engine from the release
    system=macos recomp=""
    if command -v cargo >/dev/null && echo "== building the recompiler, the first time takes a few minutes" &&
        (cd "$repo" && cargo build -q --release --locked -p recomp3ds --bin 3dsrecomp); then
        recomp="$repo/target/release/3dsrecomp"
    fi
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -1)
    # again after a git pull
    if [ -n "$recomp" ] && ! grep -qa "Pocket Native $version, " "$repo/bin/aarch64/pocket-native" 2>/dev/null; then
        echo "== downloading the handhelds' engine, Pocket Native $version, once"
        mkdir -p "$repo/bin" && curl -fsSL "https://github.com/whovian64/pocket-native/releases/download/v$version/pocket-native-bin-$version-linux.tar.gz" | tar xz -C "$repo/bin" ||
            echo "could not get it"
    fi
fi
if [ -n "$recomp" ] && [ -x "$recomp" ] && [ -f "$repo/bin/aarch64/pocket-native" ]; then
    case "$system-$(uname -m)" in
        linux-x86_64) native=x86_64 zig_sum=d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea ;;
        linux-aarch64) native=aarch64 zig_sum=041ac42323837eb5624068acd8b00cd5777dac4cf91179e8dad7a7e90dd0c556 ;;
        macos-x86_64) native=x86_64 zig_sum=8b06ed1091b2269b700b3b07f8e3be3b833000841bae5aa6a09b1a8b4773effd ;;
        macos-arm64) native=aarch64 zig_sum=46fae219656545dfaf4dce12fb4e8685cec5b51d721beee9389ab4194d43394c ;;
    esac
fi
fetch_zig() {
    echo "== downloading the C compiler, zig 0.13.0, once"
    local archive="$repo/toolchain/$zig_name.tar.xz"
    mkdir -p "$repo/toolchain" || return 1
    curl -fSL "https://ziglang.org/download/0.13.0/$zig_name.tar.xz" -o "$archive" && [ "$(sha256 "$archive")" = "$zig_sum" ] ||
        { rm -f "$archive"; echo "the download isn't the compiler it should be"; return 1; }
    rm -rf "$repo/toolchain/.part" && mkdir "$repo/toolchain/.part" && tar -xJf "$archive" -C "$repo/toolchain/.part" &&
        mv "$repo/toolchain/.part/$zig_name" "$repo/toolchain/" || return 1
    rm -rf "$archive" "$repo/toolchain/.part"
}
# a game takes the keys given, else the aes_keys.txt beside it or in the
# kit, for an encrypted one, and a .cia else the one picked when asked
keys_for() {
    rom_keys="$keys"
    [ -n "$rom_keys" ] && return
    for near in "$(dirname "$1")/aes_keys.txt" "$repo/aes_keys.txt"; do
        [ -f "$near" ] && { rom_keys="$near"; return; }
    done
    case "$1" in *.[cC][iI][aA]|*.[zZ][cC][iI][aA]) ;; *) return 0 ;; esac
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
        keys=$(pick "Pick your console's aes_keys.txt, or cancel if the .cia is decrypted" "aes_keys.txt" "aes_keys.txt *.txt" || true)
        rom_keys="$keys"
    fi
}

mkdir -p "$out/.work"
engine=$(command -v podman || command -v docker || true)
failed=() hopeless=()
kit() {
    local rom="$1"
    shift
    keys_for "$rom"
    env "$@" "$recomp" kit "$rom" "$out" --kit "$repo" --work "$out/.work" ${rom_keys:+--keys "$rom_keys"} ${PN_PRECACHE:+--precache} ${PN_GAME_ONLY:+--game-only} ${PN_EXTRAS:+--extras "$PN_EXTRAS"}
}
if [ -n "$native" ] && [ -z "${PN_COMPILE:-}" ]; then
    left=()
    for rom in "${roms[@]}"; do
        code=0
        kit "$rom" RECOMP_DIRECT=1 || code=$?
        # 1 is a ROM no way builds: damaged, encrypted without keys, a full disk
        case $code in 0) ;; 1) hopeless+=("$rom") ;; *) echo "== building it with the C compiler instead"; left+=("$rom") ;; esac
    done
    roms=(${left[@]+"${left[@]}"})
fi
if [ -n "$native" ] && [ ${#roms[@]} -gt 0 ]; then
    zig_name="zig-$system-$native-0.13.0"
    zig="$repo/toolchain/$zig_name/zig"
    [ -x "$zig" ] || fetch_zig || native=""
fi
if [ -n "$native" ]; then
    for rom in ${roms[@]+"${roms[@]}"}; do
        kit "$rom" RECOMP_TARGET=aarch64-linux-gnu CC="$zig" RECOMP_A64=1 RECOMP_CFLAGS=-DRECOMP_FASTMEM || failed+=("$rom")
    done
    roms=()
    if [ ${#failed[@]} -gt 0 ] && [ -n "$engine" ] && "$engine" info >/dev/null 2>&1; then
        echo "== building in a container instead: ${failed[*]}"
        roms=("${failed[@]}") failed=()
    fi
elif [ -z "$engine" ]; then
    [ "$system" = macos ] && echo "the build needs Rust (rustup.rs) or Docker" || echo "the build needs podman or docker"
    exit 1
fi
if [ ${#roms[@]} -gt 0 ]; then
    image=pocket-native-build:$(sha256 "$repo/scripts/container/Containerfile" | cut -c1-12)
    # an Arm Mac runs the x86 container, through Rosetta in Docker Desktop
    platform=()
    [ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] && platform=(--platform linux/amd64)
    if ! "$engine" image inspect "$image" >/dev/null 2>&1; then
        echo "== making the build container, once"
        "$engine" build ${platform[@]+"${platform[@]}"} -f "$repo/scripts/container/Containerfile" -t "$image" "$repo/scripts/container"
    fi
    user=(--user "$(id -u):$(id -g)")
    [ "$(basename "$engine")" = podman ] && user=(--userns=keep-id)
fi
for rom in ${roms[@]+"${roms[@]}"}; do
    mounts=(-v "$repo:/src:ro,Z" -v "$out/.work:/work" -v "$out:/out" -v "$(dirname "$rom"):/rom:ro,Z")
    # the picks as the container sees them, the game's folder at /rom
    picks=()
    if [ -n "${PN_EXTRAS:-}" ] && [ -f "$PN_EXTRAS" ]; then
        awk -F'\t' -v OFS='\t' -v d="$(dirname "$rom")/" 'index($3, d) == 1 { $3 = "/rom/" substr($3, length(d) + 1) } 1' "$PN_EXTRAS" > "$out/.work/extras-container.txt"
        picks=(-e PN_EXTRAS=/out/.work/extras-container.txt)
    fi
    args=("/rom/$(basename "$rom")")
    keys_for "$rom"
    if [ -n "$rom_keys" ]; then
        mounts+=(-v "$(dirname "$rom_keys"):/keys:ro")
        args+=("/keys/$(basename "$rom_keys")")
    fi
    "$engine" run --rm ${platform[@]+"${platform[@]}"} "${user[@]}" "${mounts[@]}" -e CARGO_HOME=/work/cargo -e CARGO_TARGET_DIR=/work/target -e HOME=/work -e PN_PRECACHE="${PN_PRECACHE:-}" -e PN_GAME_ONLY="${PN_GAME_ONLY:-}" ${picks[@]+"${picks[@]}"} \
        "$image" bash /src/scripts/container/inside.sh "${args[@]}" || failed+=("$rom")
done
bash "$repo/scripts/update.sh" --check || true
failed+=(${hopeless[@]+"${hopeless[@]}"})
if [ ${#failed[@]} -gt 0 ]; then
    printf '== these did not build:\n'
    printf '   %s\n' "${failed[@]}"
    exit 1
fi
