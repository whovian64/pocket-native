#!/bin/bash
# engine/migrate <Pocket Native folder>: a card from before 0.7.0 moved into the
# layout of now, as recompiler/src/migrate.rs moves the kit's. The old
# pocket-native folder, in the Pocket Native folder or beside it where it was
# moved up, had the engine, and games/<id>/ the game's ROM, its data/, mods/
# and cheats/ with its build. Everything moves by mv, nothing is written over,
# and what can't move stays where it was, said in migration.txt. An engine put
# on the card with no games goes to the ones there are, and where is printed.
root="$1"
[ -n "$root" ] && [ -d "$root" ] || exit 0
shopt -s nullglob dotglob

# a line in migration.txt, once
say() { grep -qxF -- "$*" "$root/migration.txt" 2>/dev/null || echo "$*" >> "$root/migration.txt"; }

# whether two files hold the same bytes, for a ROM its size and 17 parts of it:
# reading all of two takes minutes from a card
same() {
    [ -f "$1" ] && [ -f "$2" ] || return 1
    local size part=1048576 i
    size="$(stat -c %s "$1")"
    [ "$size" = "$(stat -c %s "$2")" ] || return 1
    [ "$size" -gt $((64 * part)) ] || { cmp -s "$1" "$2"; return; }
    for i in {0..15}; do
        cmp -s -n $part "$1" "$2" $(((size - part) / 16 * i)) $(((size - part) / 16 * i)) || return 1
    done
    cmp -s "$1" "$2" $((size - part)) $((size - part))
}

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
    [ -d "$old/games" ] || [ -f "$old/run.sh" ] || { rmdir "$old" 2>/dev/null; return 0; }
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
        # the engine's files by name, and the profiles in titles/ two deep.
        # run.sh last, a move cut short goes on from it
        for entry in "$old"/titles/*/*/* "$old"/titles/*/*; do
            [ -f "$entry" ] && rm -f "$entry"
        done
        for entry in "$old"/titles/*/* "$old"/titles/* "$old/titles"; do
            [ -d "$entry" ] && rmdir "$entry" 2>/dev/null
        done
        for name in pocket-native power.sh 3ds.sh LICENSE CREDITS.md OFL.txt THIRD_PARTY_LICENSES.txt run.sh; do
            [ -f "$old/$name" ] && rm -f "$old/$name"
        done
        if rmdir "$old" 2>/dev/null; then say "$old is gone, the engine is in $root/engine now"; else say "$old stays, it still has $(cd "$old" && echo *)"; fi
    else
        say "$old stays, it still has$left"
    fi
}

# whether a folder has games as they are now, and as before 0.7.0
now_in() {
    local file
    [ -f "$1/engine/run" ] || [ -f "$1/engine.old/run" ] || return 1
    for file in "$1"/games/*/title.so "$1"/games/download-play/*/title.so; do return 0; done
    return 1
}
old_in() {
    local file
    [ -f "$1/pocket-native/run.sh" ] || return 1
    for file in "$1"/pocket-native/games/*/title.so; do return 0; done
    return 1
}

# the engine moved to another Pocket Native's games, path from the launcher
# beside this one to them
join() {
    local there="$1" path="$2" from="$root" name launcher="$above/Pocket Native.sh"
    mkdir -p "$there" || return
    # finds the engine in either place while it moves
    if [ "$path" != . ] && [ -f "$launcher" ]; then
        printf '#!/bin/bash\nd="$(dirname "$0")"; for p in "Pocket Native" %q; do [ -f "$d/$p/engine/run" ] && d="$d/$p" && break; done\nexec bash "$d/engine/run" manage\n' "$path" > "$launcher.part" &&
            chmod +x "$launcher.part" && mv "$launcher.part" "$launcher" || return
    fi
    if [ -d "$there/engine" ]; then
        rm -rf "$there/engine.old"
        mv "$there/engine" "$there/engine.old" || return
    fi
    if ! mv "$from/engine" "$there/engine" && [ -f "$from/engine/pocket-native" ]; then
        rm -rf "$there/engine"
        [ ! -d "$there/engine.old" ] || mv "$there/engine.old" "$there/engine"
        return
    fi
    rm -rf "$there/engine.old"
    root="$there"
    say "== the engine from $from is here now"
    place "$from/config" "$there/config"
    [ ! -f "$from/Pocket Native.sh" ] || mv -f "$from/Pocket Native.sh" "$there/Pocket Native.sh"
    # the app's launcher in 0.7.2
    for name in "$there/Manage Games.sh" "$(dirname "$there")/Manage Games.sh"; do
        [ "$(tail -n 1 "$name" 2>/dev/null)" = 'exec bash "$d/engine/run" manage' ] && rm -f "$name"
    done
    rmdir "$from" 2>/dev/null
    sync
    echo "$there"
}

# an engine with no games of its own goes to the ones around it: it was
# unzipped into their folder, beside it, in a folder of its own or in another
# one a frontend lists
settle() {
    local above rel at folder
    above="$(dirname "$root")"
    now_in "$root" || old_in "$root" && return
    for folder in "$root"/saves/0004*; do return; done
    for rel in . {..,../..}/{3ds,n3ds,ports,Ports,PORTS} ..; do
        at="$(cd "$above/$rel" 2>/dev/null && pwd)" || continue
        if now_in "$at" || { [ "$(basename "$at")" = "Pocket Native" ] && old_in "$at"; }; then
            join "$at" "$rel"
            return
        # moved up beside its launchers
        elif old_in "$at"; then
            [ "$at/Pocket Native" = "$root" ] || join "$at/Pocket Native" "$rel/Pocket Native"
            return
        fi
        for folder in "$at"/*/; do
            folder="${folder%/}"
            if [ "$folder" != "$root" ] && { now_in "$folder" || old_in "$folder"; }; then
                join "$folder" "$rel/$(basename "$folder")"
                return
            fi
        done
    done
}

[ ! -f "$root/engine/run" ] || rm -rf "$root/engine.old"
settle
migrate "$root/pocket-native"
migrate "$(dirname "$root")/pocket-native"
exit 0
