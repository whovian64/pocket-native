#!/bin/bash
# batch-rebuild.sh [--out dir] [--wait]: builds every game already in the
# output directory, build/ by default, again with this kit, as after an
# update or with the title.hints a handheld wrote, a Pocket Native folder
# from before 0.7.0 moved into the layout of now first. --wait waits for
# Enter at the end.
set -euo pipefail

unset CDPATH
repo="$(cd "$(dirname "$0")/.." && pwd)"
out="$repo/build" wait=""
while [ $# -gt 0 ]; do
    case "$1" in
        --out) out="$(mkdir -p "$2" && cd "$2" && pwd -P)"; shift 2 ;;
        --wait) wait=1; shift ;;
        -h|--help) sed -n '2,6p' "$0"; exit 0 ;;
        *) echo "usage: scripts/batch-rebuild.sh [--out dir] [--wait]"; exit 2 ;;
    esac
done
[ -n "$wait" ] && trap 'code=$?; read -rp "press Enter to close " _ || true; exit $code' EXIT

shopt -s nullglob
top="$out/Pocket Native"
# a game a rebuild from before 0.7.0 moved out of the way, left there when it
# stopped halfway, goes to roms
for copy in "$repo/.update/games"/*.3ds; do
    rom="$top/roms/$(basename "$copy")"
    if [ ! -e "$rom" ]; then
        mkdir -p "$top/roms" && mv "$copy" "$rom"
    elif cmp -s "$copy" "$rom"; then
        rm -f "$copy"
    else
        echo "== left $copy: $rom is there already"
    fi
done
rmdir "$repo/.update/games" "$repo/.update" 2>/dev/null || true
# the folder from before 0.7.0 moved as the kit moves it, by its own
# recompiler where it has one
if [ -x "$repo/bin/3dsrecomp" ]; then
    "$repo/bin/3dsrecomp" migrate "$out"
else
    bash "$repo/scripts/device/migrate.sh" "$top"
fi

# each game builds from its copy in roms, which stays as it is; a Download
# Play child builds with its game, an update with the game it's beside
roms=()
for rom in "$top"/roms/*.3ds; do
    case "$(basename "$rom")" in 00040001* | *.update.3ds) ;; *) roms+=("$rom") ;; esac
done
if [ ${#roms[@]} -eq 0 ]; then
    echo "== no games in $out to build again, build them as before"
    exit 0
fi
echo "== building ${#roms[@]} game$([ ${#roms[@]} = 1 ] || echo s) again"
status=0
bash "$repo/scripts/build.sh" "${roms[@]}" --out "$out" || status=$?
[ $status -eq 0 ] && echo "== done: copy \"Pocket Native\" onto the card again, over the old one"
exit $status
