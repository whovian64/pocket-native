#!/bin/bash
# inside.sh <rom> [aes_keys.txt]: the build, in the container. /src is the
# repository, read only, /work the scratch space kept between builds, and
# /out where "Pocket Native" is put together.
set -euo pipefail

# the open-source system font from Azahar's archives, generated from them
# at build time rather than shipped
FONT_URL=https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/shared_font.app.romfs.h
# and their open-source Mii parts, heads with no faces, for Mii heads where
# the console's own aren't given
MII_URL=https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/mii.app.romfs.h
# from GitHub, else jsDelivr's copy of the same commit
get() { curl -sSfL "$1" -o "$2" || curl -sSfL "$(sed 's#^https://raw.githubusercontent.com/\([^/]*\)/\([^/]*\)/\([^/]*\)/#https://cdn.jsdelivr.net/gh/\1/\2@\3/#' <<< "$1")" -o "$2"; }

rom="$1"
keys="${2:-}"
cd /src

# a Z3DS-compressed .zcci/.zcia is its zstd stream after the header and
# the metadata, whose sizes the header gives
case "${rom,,}" in
    *.zcci|*.zcia)
        echo "== decompressing the ${rom##*.} (Z3DS)"
        kind=.${rom##*.}
        skip=$(( $(od -An -tu2 -j10 -N2 "$rom") + $(od -An -tu4 -j12 -N4 "$rom") ))
        tail -c +$((skip + 1)) "$rom" | zstd -d -c > "/work/game.${kind#.z}"
        rom="/work/game.${kind#.z}"
        ;;
esac
# a .cia by its header's size, whatever its name says
case "$(od -An -tx4 -N4 "$rom" | tr -d ' ')" in
    00002020)
        echo "== decrypting the .cia"
        python3 tools/cia2cci.py "$rom" /work/game.3ds ${keys:+"$keys"}
        game=/work/game.3ds
        ;;
    *)
        game="$rom"
        # without the no-crypto flag, decrypted with the keys, or only the
        # flag fixed where an older tool decrypted it and left the flag set
        if [ "$(dd if="$rom" bs=4 skip=64 count=1 2>/dev/null)" = NCSD ]; then
            first=$(od -An -tu4 -j$((0x120)) -N4 "$rom")
            if (( ! ($(od -An -tu1 -j$((first * 0x200 + 0x18F)) -N1 "$rom") & 4) )); then
                echo "== decrypting the game"
                python3 tools/cia2cci.py "$rom" /work/game.decrypted.3ds ${keys:+"$keys"}
                game=/work/game.decrypted.3ds
            fi
        fi
        ;;
esac
id=$(python3 tools/title_id.py "$game")
name=$(sed -n '/^name = "/{s/^name = "\(.*\)"$/\1/p;q}' "titles/$id/profile.toml" 2>/dev/null || true)
# the folders as recompiler/abi/src/folders.rs lays them out, a Download Play
# child in Download Play's folder, which starts it
top="/out/Pocket Native"
folder="$top/games/$id"
case "$id" in 00040001*) folder="$top/games/download-play/$id"; name=${name:-Download Play} ;; esac
echo "== $id ${name:-(no profile yet)}"

echo "== building the recompiler and Pocket Native"
cargo build --release --locked -p recomp3ds --bin 3dsrecomp
# a Pocket Native folder from before 0.7.0 into the layout of now
"$CARGO_TARGET_DIR/release/3dsrecomp" migrate /out
# what the game hands out through Download Play, built after it
rm -f /work/child.cci
case "$id" in 00040001*) ;; *) "$CARGO_TARGET_DIR/release/3dsrecomp" child "$game" /work ${keys:+--keys "$keys"} || echo "== its Download Play child is left out" ;; esac
if [ -z "${PN_GAME_ONLY:-}" ]; then
    cargo build --release --locked --target aarch64-unknown-linux-gnu -p pocket-native
fi
# the updates and mods picked, else the ones beside the game that start
# ticked: the mods put in, the update decrypted for its code
rm -rf /work/update
update=$("$CARGO_TARGET_DIR/release/3dsrecomp" take "$1" "$id" /out --work /work ${keys:+--keys "$keys"} ${PN_EXTRAS:+--extras "$PN_EXTRAS"} | tee /dev/stderr | sed -n 's/^update\t//p')

echo "== recompiling the game for the handheld"
# where the handheld had to interpret, which it writes beside the game on
# the card, comes back with the card's folder and is recompiled too
hints="$HOME/.local/share/3dsrecomp/$id.hints"
rm -f "$hints"
if [ -s "$folder/title.hints" ]; then
    mkdir -p "$(dirname "$hints")"
    cp "$folder/title.hints" "$hints"
    echo "== with $(wc -l < "$hints") places the handheld interpreted"
fi
# the game's code mods and code cheats on go into its code
RECOMP_CFLAGS=-DRECOMP_FASTMEM RECOMP_A64=1 CC=aarch64-linux-gnu-gcc-8 "$CARGO_TARGET_DIR/release/3dsrecomp" build "$game" "/work/recomp/$id" --mods "$top" --titles titles ${update:+--update "$update"}

echo "== finding the game's shaders"
rm -rf /work/vertex
# the title's own shader list first, a blank one where it has none, with
# what the handheld built while it played, then every other title's, whose
# lines count for the shaders this one shares
titled=()
if [ -n "${PN_PRECACHE:-}" ]; then
    own="titles/$id/shaders.txt"
    played="$top/saves/$id/shaders.txt"
    if [ -f "$played" ]; then
        rm -f "/work/played-$id.txt"
        "$CARGO_TARGET_DIR/release/3dsrecomp" learn "$game" "$played" "/work/played-$id.txt" | tail -1 || true
        if [ -f "/work/played-$id.txt" ]; then
            # the list to share, its vertex shaders by key and no game data
            mkdir -p "$top/shaders to share"
            cp "/work/played-$id.txt" "$top/shaders to share/$id.txt"
            ours=()
            if [ -f "$own" ]; then ours=("$own"); fi
            { head -1 "/work/played-$id.txt"; tail -q -n +2 "/work/played-$id.txt" "${ours[@]}" | sort -u; } > "/work/own-$id.txt"
            own="/work/own-$id.txt"
        fi
    fi
    titled=("$own")
    for list in titles/*/shaders.txt; do
        [ -f "$list" ] && [ "$list" != "titles/$id/shaders.txt" ] && titled+=("$list")
    done
fi
"$CARGO_TARGET_DIR/release/3dsrecomp" shaders "$game" /work/vertex ${PN_PRECACHE:+precache} "${titled[@]}" | tail -5 || echo "none found, they get built as the game needs them"

if [ ! -f /work/shared_font.bin ]; then
    echo "== making the system font"
    get "$FONT_URL" /work/shared_font.app.romfs.h
    python3 tools/make_shared_font.py /work/shared_font.app.romfs.h /work/shared_font.bin
fi

echo "== putting Pocket Native together"
engine="$top/engine"
mkdir -p "$folder/sysdata"
# Pocket Native itself, unless only the game is wanted, for a card or the
# Android app that has it already
if [ -z "${PN_GAME_ONLY:-}" ]; then
    mkdir -p "$engine"
    aarch64-linux-gnu-strip -o "$engine/pocket-native" "$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/pocket-native"
    (cd "$engine" && sha256sum pocket-native > pocket-native.sha256)
    rm -rf "$engine/titles" && cp -r titles "$engine/titles"
    for script in run migrate power 3ds; do cp "scripts/device/$script.sh" "$engine/$script"; done
    cp LICENSE CREDITS.md assets/fonts/OFL.txt "$engine/"
    python3 tools/third_party.py "$engine/THIRD_PARTY_LICENSES.txt" >/dev/null
    chmod +x "$engine/run" "$engine/migrate" "$engine/power" "$engine/3ds" "$engine/pocket-native"
fi
aarch64-linux-gnu-strip -o "$folder/title.so" "/work/recomp/$id/$id.so"
# gcc's objects aren't kept for an update on the handheld, and an earlier
# build's aren't this one's
rm -rf "$folder/parts"
sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1 > "$folder/built.txt"
cp /work/shared_font.bin "$folder/sysdata/shared_font.bin"
# Mii heads, experimental: the console's Mii parts from the kit's folder, a
# game that carries them (Animal Crossing: New Leaf does) or Nintendo's
# servers with the keys' common key, into every game built, else Azahar's
# placeholder
for own in CFL_Res.dat 00000000.app.romfs; do
    [ -f "$own" ] && python3 tools/mii_parts.py "$own" /work/mii_parts.dat && break
done
[ -f "/work/recomp/$id/CFL_Res.dat" ] && [ ! -f /work/mii_parts.dat ] && cp "/work/recomp/$id/CFL_Res.dat" /work/mii_parts.dat
if [ ! -f /work/mii_parts.dat ] && [ -n "$keys" ]; then
    python3 tools/mii_download.py "$keys" /work/mii_parts.dat || true
fi
if [ ! -f /work/mii_parts.dat ] && [ ! -f /work/mii_placeholder.dat ]; then
    get "$MII_URL" /work/mii.app.romfs.h && python3 tools/mii_parts.py /work/mii.app.romfs.h /work/mii_placeholder.dat || echo "== no Mii placeholder, Mii heads stay blank"
fi
for sysdata in "$top"/games/*/sysdata "$top"/games/download-play/*/sysdata; do
    [ -d "$sysdata" ] || continue
    if [ -f /work/mii_parts.dat ]; then
        cp /work/mii_parts.dat "$sysdata/CFL_Res.dat"
        rm -f "$sysdata/CFL_Res.placeholder.dat"
    elif [ -f /work/mii_placeholder.dat ]; then
        cp /work/mii_placeholder.dat "$sysdata/CFL_Res.placeholder.dat"
    fi
done
# the card's padding left off, the image ending with its last partition, so
# a 4 GB card fits a FAT32 card
size=$(stat -c %s "$game")
if [ "$(dd if="$game" bs=4 skip=64 count=1 2>/dev/null)" = NCSD ]; then
    unit=$(( 0x200 << $(od -An -tu1 -j$((0x18E)) -N1 "$game") ))
    end=0
    for i in 0 1 2 3 4 5 6 7; do
        read -r offset length < <(od -An -tu4 -j$((0x120 + 8 * i)) -N8 "$game")
        (( offset + length > end )) && end=$(( offset + length ))
    done
    (( end > 0 && end * unit < size )) && size=$(( end * unit ))
fi
# one the same as before is left as it is, its time with it, for a copy to
# the card to skip; else beside it first, a build from the copy in roms
# reading it whole
target="$top/roms/$id.3ds"
if [ -f "$target" ] && [ "$(stat -c %s "$target")" = "$size" ] && cmp -s -n "$size" "$game" "$target"; then
    echo "== the game is in roms already"
else
    mkdir -p "$top/roms"
    head -c "$size" "$game" > "$target.part"
    mv "$target.part" "$target"
fi
# its update beside it, which the engine lays over it, gone with a build
# without one
if [ -n "$update" ]; then
    cp "$update" "$top/roms/$id.update.3ds.part"
    mv "$top/roms/$id.update.3ds.part" "$top/roms/$id.update.3ds"
else
    rm -f "$top/roms/$id.update.3ds"
fi
# its HOME Menu icon, name, 3D banner and jingle, for frontends
python3 tools/banner.py "$game" "$folder" || echo "== no icon or banner taken from the game"
rm -rf "${folder:?}/vertex"
[ -f /work/vertex/vertex.txt ] && mkdir -p "$folder/vertex" && cp /work/vertex/vertex.txt /work/vertex/*.pica "$folder/vertex/"
[ -f /work/vertex/precache.txt ] && [ -d "$folder/vertex" ] && cp /work/vertex/precache.txt "$folder/vertex/"
rm -rf /work/game.* "/work/recomp/${id:?}" /work/update
# named as its profile, else its HOME Menu name, as kit.rs names it: FAT
# cards and Windows take no colons and a few other characters in a name, and
# a frontend's quoting trips on others
[ -n "$name" ] || name=$(head -n1 "$folder/name.txt" 2>/dev/null || true)
named=$(printf %s "$name" | sed 's/: / - /g' | tr -d '\\/:*?"<>|'"'"'!$`' | sed 's/^ *//; s/ *$//')
# Download Play, beside every build: a host hands its child to one with
# none. A child has no launcher of its own, Download Play starts it
# the launcher as folders.rs writes it: the engine beside it, or in the
# Pocket Native folder beside it where only the launchers were moved up
launcher() { printf '#!/bin/bash\nd="$(dirname "$0")"; [ -f "$d/engine/run" ] || d="$d/Pocket Native"\nexec bash "$d/engine/run" %s\n' "$1"; }
mkdir -p "$top/games/download-play" && printf 'Download Play\n' > "$top/games/download-play/name.txt"
launcher download-play > "$top/Download Play.sh"
chmod +x "$top/Download Play.sh"
case "$id" in 00040001*) ;; *)
    launcher="$top/${named:-$id}.sh"
    # two games of one name, a USA and a European copy, each keep their own
    [ -f "$launcher" ] && ! grep -q "\" $id\$" "$launcher" && launcher="$top/${named:-$id} ($id).sh"
    launcher "$id" > "$launcher"
    chmod +x "$launcher"
    # the one an earlier build named by the title id
    [ "$launcher" = "$top/$id.sh" ] || ! cmp -s "$launcher" "$top/$id.sh" || rm -f "$top/$id.sh"
    ;;
esac
if [ -f /work/child.cci ]; then
    mv /work/child.cci /work/child-build.cci
    PN_GAME_ONLY=1 bash "$0" /work/child-build.cci "$keys" || echo "== its Download Play child didn't build"
    rm -f /work/child-build.cci
fi
echo "== done: copy \"Pocket Native\" into roms/ports on the handheld's card"
