#!/bin/bash
# engine/store <package> <app folder>: how BananaOS's Store installs and
# updates the app. it goes on the 3DS shelf, or to the games there are, and what
# an older version left moves into the layout of now. the app folder gets the
# program BananaOS plays with where a card has no engine, and remove, which
# takes the app off the shelf while it has no games
set -e
engine="$1/Pocket Native/engine" app="$2" roms="${2%/store/apps/*}/roms"
# the second card, where the games are there
for place in "$roms" "$(cat "${BANANA_RUN:-/run/banana}/sd2/roms" 2>/dev/null)"; do
    for had in "$place"/{3ds,ports}/{,*/}{engine/run,pocket-native/run.sh}; do
        [ -n "$place" ] && [ -f "$had" ] && roms="$place" && break 2
    done
done
root="$roms/3ds/Pocket Native" launcher="$roms/3ds/Pocket Native.sh" picture="$roms/3ds/media/box/Pocket Native.png"

trap 'rm -rf "$root/engine.new" "$app.new"' EXIT
rm -rf "$root/engine.new" "$app.new"
mkdir -p "$root" "$app.new/titles" "$(dirname "$picture")"
cp -r "$engine" "$root/engine.new"
cp "$engine"/{pocket-native,VERSION,SOURCE.txt,LICENSE,CREDITS.md,OFL.txt,THIRD_PARTY_LICENSES.txt} "$app.new/"
cp "$engine/power" "$app.new/power.sh"
for profile in "$engine"/titles/*/profile.toml; do
    title="$app.new/titles/$(basename "$(dirname "$profile")")"
    mkdir "$title" && cp "$profile" "$title/"
done
chmod 755 "$app.new/pocket-native" "$app.new/power.sh"

if [ -d "$root/engine" ]; then
    rm -rf "$root/engine.old"
    mv "$root/engine" "$root/engine.old"
fi
mv "$root/engine.new" "$root/engine"
cp "$1/Pocket Native.sh" "$launcher"
[ -f "$picture" ] || cp "$engine/icon.png" "$picture"
there="$(bash "$root/engine/migrate" "$root")"
[ -z "$there" ] || { root="$there"; bash "$root/engine/migrate" "$root"; }

{
    echo '#!/bin/bash'
    printf 'root=%q launcher=%q picture=%q\n' "$root" "$launcher" "$picture"
    echo 'for game in "$root"/games/*/title.so "$root"/games/download-play/*/title.so; do [ ! -f "$game" ] || exit 0; done'
    echo 'rm -rf "$root/engine"; rm -f "$launcher" "$picture"; rmdir "$root" 2>/dev/null; exit 0'
} > "$app.new/remove"
chmod 755 "$app.new/remove"
rm -rf "$app.old"
[ ! -d "$app" ] || mv "$app" "$app.old"
mv "$app.new" "$app"
rm -rf "$app.old"
sync
