#!/bin/bash
# engine/3ds <rom>: plays a game Pocket Native was built with from
# EmulationStation's 3DS list, for a system whose command runs this with
# %ROM%, from the ROM there instead of the copy in roms
id=$(od -An -tx8 -j 264 -N 8 "$1" | tr -d ' ' | tr a-f A-F)
exec bash "$(dirname "$0")/run" "$id" "$1"
