#!/bin/bash
# Fix-Pocket-Native.sh, a file of its own in the release: copied over USB,
# ROCKNIX doesn't let Pocket Native's files run. Beside the launchers or in
# the Pocket Native folder, started once from Ports, this allows it. Launchers
# from 0.7.2 on don't need it
d="$(dirname "$0")"
[ -d "$d/engine" ] || d="$d/Pocket Native"
cd "$d/engine" && chmod +x run migrate power 3ds pocket-native
