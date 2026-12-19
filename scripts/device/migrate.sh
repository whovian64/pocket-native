#!/bin/bash
# engine/migrate <Pocket Native folder>: a card from before 0.7.0 moved into the
# layout of now, as recompiler/src/migrate.rs moves the kit's. The old
# pocket-native folder, in the Pocket Native folder or beside it where it was
# moved up, had the engine, and games/<id>/ the game's ROM, its data/, mods/
# and cheats/ with its build. Everything moves by mv, nothing is written over,
# and what can't move stays where it was, said in migration.txt.
root="$1"
[ -n "$root" ] && [ -d "$root" ] || exit 0
shopt -s nullglob dotglob

# a line in migration.txt, once
say() { grep -qxF -- "$*" "$root/migration.txt" 2>/dev/null || echo "$*" >> "$root/migration.txt"; }

# whether two files hold the same bytes
same() { [ -f "$1" ] && [ -f "$2" ] && cmp -s "$1" "$2"; }

# from moved to to when nothing is there; a folder into the one there, entry
# by entry; a file that is there the same goes, one that differs stays
place() {
    local from="$1" to="$2" entry
    [ -e "$from" ] || [ -L "$from" ] || return 0
    if [ ! -e "$to" ] && [ ! -L "$to" ]; then
        if mkdir -p "$(dirname "$to")" && mv "$from" "$to"; then say "moved $from to $to"; else say "could not move $from to $to"; fi
    elif [ -d "$from" ] && [ ! -L "$from" ] && [ -d "$to" ]; then
        for entry in "$from"/*; do
            place "$entry" "$to/$(basename "$entry")"
        done
        rmdir "$from" 2>/dev/null
    elif same "$from" "$to"; then
        rm -f "$from" && say "$from was in $to already"
    else
        say "left $from: $to is there already"
    fi
}

# a cheat file's cheats another lacks, by their [name] lines
missing() {
    awk 'function name(line) { sub(/^[ \t]*\[[ \t]*/, "", line); sub(/[ \t]*\][ \t\r]*$/, "", line); return line }
        NR == FNR { if ($0 ~ /^[ \t]*\[/) have[name($0)] = 1; next }
        /^[ \t]*\[/ { keep = !(name($0) in have); if (keep && out && !blank) print "" }
        keep { print; out = 1; blank = ($0 ~ /^[ \t\r]*$/) }' "$2" "$1"
}

# cheat files into the cheats folder. One already there takes the cheats of
# the old file it doesn't have, as Import adds them, and the old file stays
cheats() {
    local from="$1" file there added
    [ -d "$from" ] || return 0
    for file in "$from"/*; do
        there="$root/cheats/$(basename "$file")"
        case "$file" in *.[tT][xX][tT]) ;; *) place "$file" "$there"; continue ;; esac
        if [ -f "$file" ] && [ -f "$there" ] && ! same "$file" "$there"; then
            added="$(missing "$file" "$there")"
            if [ -n "$added" ]; then
                { cat "$there"; [ -z "$(tail -c 1 "$there")" ] || echo; printf '%s\n' "$added"; } > "$there.part" && mv "$there.part" "$there"
            fi
            say "left $file: its cheats $there doesn't have went into it"
        else
            place "$file" "$there"
        fi
    done
    rmdir "$from" 2>/dev/null
}

# what a build put in a game's folder, which a newer build there has again;
# title.hints isn't one of them, the handheld wrote it
built() {
    case "$1" in title.so|vertex|sysdata|name.txt|icon.png|built.txt|.temporary|banner.*) return 0 ;; esac
    return 1
}

# a file of an old build into the build folder, or gone where a newer
# build is there
build_file() {
    local file
    [ -e "$1" ] || return 0
    if [ -n "$3" ] && built "$(basename "$1")"; then
        if [ -d "$1" ]; then
            for file in "$1"/*; do [ -f "$file" ] && rm -f "$file"; done
            rmdir "$1" 2>/dev/null
        else
            rm -f "$1"
        fi
    else
        place "$1" "$2"
    fi
}

# a game's folder from before: what playing made and its ROM to their places,
# its build into games/, or gone where a newer build is there
game() {
    local folder="$1" id="$2" target entry name there
    [ -d "$folder" ] || return 0
    place "$folder/data/textures" "$root/textures/$id"
    place "$folder/data" "$root/saves/$id"
    place "$folder/cheats.txt" "$root/saves/$id/cheats.txt"
    place "$folder/mods" "$root/mods/$id"
    cheats "$folder/cheats"
    if [ "$id" != download-play ]; then
        # a copy from a host whose ROM in roms was there before keeps it when
        # the copy goes
        there=""
        [ -e "$root/roms/$id.3ds" ] && there=1
        place "$folder/game.3ds" "$root/roms/$id.3ds"
        [ -n "$there" ] && [ -f "$folder/.temporary" ] && printf 'kept\n' > "$folder/.temporary"
    fi
    case "$id" in
        download-play) target="$root/games/download-play" ;;
        00040001*) target="$root/games/download-play/$id" ;;
        *) target="$root/games/$id" ;;
    esac
    local newer="" file
    [ -f "$target/title.so" ] && newer=1
    # the code last, so that a move cut short finds the rest still to do
    for entry in "$folder"/*; do
        name="$(basename "$entry")"
        [ "$name" = title.so ] && continue
        case "$name" in data|cheats.txt|mods|cheats|game.3ds) continue ;; esac
        [ "$id" = download-play ] && [ -d "$entry" ] && continue
        build_file "$entry" "$target/$name" "$newer"
    done
    build_file "$folder/title.so" "$target/title.so" "$newer"
    if ! rmdir "$folder" 2>/dev/null && [ "$id" != download-play ]; then
        say "$folder stays, it still has $(cd "$folder" && echo *)"
    fi
}

# the launchers that started the old folder's run.sh, as a build wrote them,
# start the engine where it is now
launchers() {
    local launcher id
    for launcher in "$1"/*.sh; do
        [ -f "$launcher" ] && [ "$(wc -c < "$launcher")" -lt 200 ] || continue
        id="$(tail -n 1 "$launcher")" id="${id##* }"
        case "$id" in ''|*[!0-9A-Za-z-]*) continue ;; esac
        [ "$(cat "$launcher")" = "#!/bin/bash"$'\n'"exec \"\$(dirname \"\$0\")/pocket-native/run.sh\" $id" ] || continue
        printf '#!/bin/bash\nd="$(dirname "$0")"; [ -f "$d/engine/run" ] || d="$d/Pocket Native"\nexec bash "$d/engine/run" %s\n' "$id" > "$launcher.part" &&
            chmod +x "$launcher.part" && mv "$launcher.part" "$launcher" && say "$(basename "$launcher") starts the engine in engine now"
    done
}

migrate() {
    local old="$1" entry name left=""
    [ -d "$old/games" ] || [ -f "$old/run.sh" ] || return 0
    say "== moving $old into the layout of 0.7.0"
    for entry in "$old"/games/download-play/*/; do
        name="$(basename "$entry")"
        case "$name" in .*|download-play) continue ;; 00040001*) game "${entry%/}" "$name" ;; esac
    done
    for entry in "$old"/games/*/; do
        name="$(basename "$entry")"
        case "$name" in .*|download-play|00040001*) continue ;; esac
        game "${entry%/}" "$name"
    done
    game "$old/games/download-play" download-play
    rmdir "$old/games" 2>/dev/null
    for name in amiibo filters config; do
        place "$old/$name" "$root/$name"
    done
    cheats "$old/cheats"
    launchers "$(dirname "$old")"
    for entry in "$old"/*; do
        case "$(basename "$entry")" in pocket-native|run.sh|power.sh|3ds.sh|titles|LICENSE|CREDITS.md|OFL.txt|THIRD_PARTY_LICENSES.txt) ;; *) left="$left $(basename "$entry")" ;; esac
    done
    if [ -z "$left" ]; then
        # the engine's files by name, and the profiles in titles/ two deep
        for name in pocket-native run.sh power.sh 3ds.sh LICENSE CREDITS.md OFL.txt THIRD_PARTY_LICENSES.txt; do
            [ -f "$old/$name" ] && rm -f "$old/$name"
        done
        for entry in "$old"/titles/*/*/* "$old"/titles/*/*; do
            [ -f "$entry" ] && rm -f "$entry"
        done
        for entry in "$old"/titles/*/* "$old"/titles/* "$old/titles"; do
            [ -d "$entry" ] && rmdir "$entry" 2>/dev/null
        done
        if rmdir "$old" 2>/dev/null; then say "$old is gone, the engine is in $root/engine now"; else say "$old stays, it still has $(cd "$old" && echo *)"; fi
    else
        say "$old stays, it still has$left"
    fi
}

migrate "$root/pocket-native"
migrate "$(dirname "$root")/pocket-native"
exit 0
