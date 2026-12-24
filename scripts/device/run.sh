#!/bin/bash
# engine/run <title id> [rom]: plays a game Pocket Native was built with, or with
# manage in place of one shows the games to update and remove, from the
# launcher scripts/build.sh puts in the Pocket Native folder this engine
# folder is in, or from engine/3ds with the ROM it was given. EmulationStation
# waits, stopped, while the game runs, and the game starts again when its
# menu's Reset asks for it. The folders are as recompiler/abi/src/folders.rs
# lays them out.
dir="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$dir")"
# a card from before 0.7.0, its pocket-native folder in this one or beside it
bash "$dir/migrate" "$root"
# a copy over USB leaves them not executable (ROCKNIX)
chmod +x "$dir/pocket-native" "$dir/power" "$dir/3ds" "$dir/tools/3dsrecomp" "$dir/tools/llvm" 2>/dev/null

# a game's build folder, a Download Play child's in Download Play's
folder() {
    case "$1" in
        download-play) echo "$root/games/download-play" ;;
        00040001*) echo "$root/games/download-play/$1" ;;
        *) echo "$root/games/$1" ;;
    esac
}
game="$(folder "$1")"
rom="${2:-$root/roms/$1.3ds}"
# Download Play's folder has no game of its own, its children are in it
[ "$1" != download-play ] || rom="$game"
data="$root/saves/$1"
[ "$1" != manage ] || { game="$dir" rom=--manage data="$root/config/manage"; }
mkdir -p "$data" "$root/config"
# an update the power went out on as it put the new build in place
[ -f "$game/title.so" ] || [ ! -f "$game/title.so.old" ] || mv "$game/title.so.old" "$game/title.so"

# launchers an earlier build named by the title id, beside the one named as the
# game: the ports list would have it twice. Only one as we wrote it goes
for top in "$root" "$(dirname "$root")"; do
    for old in "$top"/000400??????????.sh; do
        id="$(basename "$old" .sh)"
        ours="\"\$d/engine/run\" $id"
        first="#!/bin/bash"$'\n'"d=\"\$(dirname \"\$0\")\"; [ -f \"\$d/engine/run\" ] || d=\"\$d/Pocket Native\""
        # without bash up to 0.7.1
        [ -f "$old" ] && { [ "$(cat "$old")" = "$first"$'\n'"exec bash $ours" ] || [ "$(cat "$old")" = "$first"$'\n'"exec $ours" ]; } || continue
        grep -lxF -e "exec bash $ours" -e "exec $ours" "$top"/*.sh 2>/dev/null | grep -qvxF "$old" && rm -f "$old"
    done
done

export ZAKURO_FAST=1 ZAKURO_KMS=1 ZAKURO_ROOT="$root" ZAKURO_DATA="$data" ZAKURO_RECOMPILED="$game/title.so" ZAKURO_SHADER_MANIFEST="$data/shaders.txt" ZAKURO_VERTEX_LIST="$game/vertex/vertex.txt"
export POCKET_NATIVE_TITLES="$dir/titles" POCKET_NATIVE_POWER="$dir/power" POCKET_NATIVE_CONFIG="$root/config"
# BananaOS: its launcher names the top panel and keeps Mesa's shaders on the
# card, and runs this one in its place for Download Play and for launchers it
# doesn't read, which all are from 0.7.0 on
if [ -d /usr/libexec/banana ]; then
    export ZAKURO_KMS_TOP=${ZAKURO_KMS_TOP:-${BANANA_TOP:-DSI-2}} HOME=/data/home MESA_SHADER_CACHE_DIR=/data/cache/pocket-native/mesa MESA_SHADER_CACHE_MAX_SIZE=512M
    mkdir -p "$HOME" "$MESA_SHADER_CACHE_DIR"
    # a file per shader takes 128 KB each on a big exFAT card and one game
    # filled the cache: in one database
    export MESA_DISK_CACHE_DATABASE=1
    # each look for a shader that isn't there opens every part, 50 by default
    export MESA_DISK_CACHE_DATABASE_NUM_PARTS=8
    [ -d /data/cache/pocket-native/mesa/mesa_shader_cache ] && rm -rf /data/cache/pocket-native/mesa/mesa_shader_cache &
    [ -d /data/cache/pocket-native/mesa/mesa_shader_cache_db/part49 ] && rm -rf /data/cache/pocket-native/mesa/mesa_shader_cache_db
fi
# draws to leave out besides the game's options, as ZAKURO_DROP_DRAWS takes them
[ -f "$data/drops.txt" ] && export ZAKURO_DROP_DRAWS="$(cat "$data/drops.txt")"

es=$(pgrep -f "^/usr/bin/emulationstation/emulationstation( |$)" || true)
[ -n "$es" ] && kill -STOP $es
# ROCKNIX: sway has the panels. Switching the console away from its VT has
# seatd take them from it for the game, and switching back gives them back.
# tty12 stays a text console, cleared, as the kernel ignores switches from
# one in graphics mode
vt="" kwin="" dark=""
if systemctl is-active -q sway.service 2>/dev/null && command -v chvt >/dev/null; then
    vt=$(fgconsole 2>/dev/null)
    [ -z "$vt" ] || [ "$vt" = 12 ] && vt=1
    printf '\033[2J\033[H\033[?25l' > /dev/tty12 2>/dev/null
    chvt 12
elif systemctl is-active -q kwin.service 2>/dev/null; then
    # ROCKNIX 20261208 on: kwin opens the panels itself, in no logind session,
    # so a VT switch takes nothing from it and it stops for the game. Alone:
    # the menu's unit needs it, and this script's unit goes with that one
    kwin=1
    systemctl stop --job-mode=ignore-requirements kwin.service
    printf '\033[2J\033[H' > /dev/tty0 2>/dev/null
    # a second panel kwin had nothing on has its light off
    for b in /sys/class/backlight/*/bl_power; do
        [ -f "$b" ] && [ "$(cat "$b")" != 0 ] && { dark="$dark $b"; echo 0 > "$b" 2>/dev/null; }
    done
fi
# a blanked console turns the panels off under the game
[ -n "$vt$kwin" ] && echo 0 > /sys/class/graphics/fb0/blank 2>/dev/null
# spruceOS (Miyoo Flip) keeps two of the four cores offline to save battery;
# wake them for the game and put them back as they were afterwards
offline=""
for c in /sys/devices/system/cpu/cpu[1-9]/online; do
    [ -f "$c" ] && [ "$(cat "$c")" = 0 ] && { offline="$offline $c"; echo 1 > "$c" 2>/dev/null; }
done
if [ "$(id -u)" = 0 ]; then echo 1 > /proc/sys/debug/exception-trace 2>/dev/null; else sudo -n sh -c "echo 1 > /proc/sys/debug/exception-trace" 2>/dev/null; fi
# what in engine isn't as it was built, a copy cut short. after each new engine,
# and after a crash
damaged() {
    [ -f "$dir/pocket-native.sha256" ] && command -v sha256sum >/dev/null && (cd "$dir" && while read -r sum file; do
        [ ! -f "$file" ] || [ "$(sha256sum "$file" | cut -c1-64)" = "$sum" ] || echo "engine/$file is damaged, copy the engine folder onto the card again"
    done < pocket-native.sha256)
}
bad=""
if ! cmp -s "$dir/pocket-native.sha256" "$root/config/engine.sha256"; then
    bad="$(damaged)"
    [ -z "$bad" ] && cp "$dir/pocket-native.sha256" "$root/config/engine.sha256" 2>/dev/null
fi
cd "$game"
while true; do
    # the run before, a crash's log is asked for after the next start
    [ -s "$data/log.txt" ] && mv -f "$data/log.txt" "$data/log.prev.txt"
    printf %s "${bad:+$bad$'\n'}" > "$data/log.txt"
    "$dir/pocket-native" "$rom" >> "$data/log.txt" 2>&1
    status=$?
    # Download Play started a child, which plays from its own folder
    if [ $status -eq 4 ] && [ -f "$game/next" ]; then
        next="$(cat "$game/next")"
        rm -f "$game/next"
        game="$(folder "$next")" rom="$root/roms/$next.3ds" data="$root/saves/$next"
        mkdir -p "$data"
        export ZAKURO_DATA="$data" ZAKURO_RECOMPILED="$game/title.so" ZAKURO_SHADER_MANIFEST="$data/shaders.txt" ZAKURO_VERTEX_LIST="$game/vertex/vertex.txt"
        cd "$game"
        continue
    fi
    [ $status -eq 3 ] || break
done
if [ $status -ne 0 ]; then
    echo "exit status $status" >> "$data/log.txt"
    [ $status -gt 128 ] && [ -z "$bad" ] && damaged >> "$data/log.txt"
    { dmesg | grep -iE "pocket|segv|sigsegv|fault|Oops|killed" | tail -20; dmesg | tail -10; } >> "$data/log.txt"
fi
"$dir/power" normal
for c in $offline; do echo 0 > "$c" 2>/dev/null; done
if [ -n "$vt" ]; then
    chvt "$vt"
    # sway's libinput finds its devices again only once one changes
    udevadm trigger --action=change /sys/class/input/event0 2>/dev/null
    # a sway that came back with no panels is started again, outside the
    # menu's unit, which goes with it
    sock=${SWAYSOCK:-$(ls "${XDG_RUNTIME_DIR:-/var/run/0-runtime-dir}"/sway-ipc.*.sock 2>/dev/null | head -n1)}
    if [ -n "$sock" ] && command -v swaymsg >/dev/null; then
        i=0
        until swaymsg -s "$sock" -t get_outputs 2>/dev/null | grep -q '"active": true'; do
            i=$((i + 1))
            if [ $i -ge 60 ]; then
                echo "sway has no panels after the game, starting it again" >> "$data/log.txt"
                systemd-run --no-block --collect sh -c 'systemctl restart sway.service; systemctl is-active -q essway.service || systemctl start essway.service' >/dev/null 2>&1
                break
            fi
            sleep 0.05
        done
    fi
fi
# the menu drew through the kwin that stopped, so it starts again after kwin,
# which waits for kwin's panels, queued before the menu wakes: it can end then
# and take this script's unit with it
if [ -n "$kwin" ]; then
    for b in $dark; do echo 4 > "$b" 2>/dev/null; done
    systemd-run --no-block --collect sh -c 'systemctl start kwin.service; systemctl restart essway.service' >/dev/null 2>&1
fi
[ -n "$es" ] && kill -CONT $es
sudo -n systemctl restart oga_events >/dev/null 2>&1 &
exit 0
