<p align="center"><img src="assets/logo/pocket-native.png" alt="" width="200"></p>

# Pocket Native

Nintendo 3DS games on cheap handhelds and Android, rebuilt for them
instead of emulated.

**[Start here](START_HERE.md)** to play · [Which games work](docs/compatibility.md) ·
[Handhelds](#handhelds) · [Systems](#systems) ·
[Latest release](https://github.com/whovian64/pocket-native/releases/latest)

[![Discord](https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/fZ7Q9hmWCd)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-support-FF5E5B?logo=ko-fi&logoColor=white)](https://ko-fi.com/whovian64)

## New in 0.7.0

- **Multiplayer!** Local wireless games play between Pocket Native devices
  on the same Wi-Fi, Download Play included!
- **Save states**, three per game. They're experimental, so keep saving in
  the game too.
- **A real 60 fps** in Resident Evil: Revelations and Federation Force,
  and 90 or 120 on screens that fast.
- A new menu, layouts, filters, mods, cheats and amiibo.

The full list is in the [release notes](https://github.com/whovian64/pocket-native/releases/latest).

## How it works

An emulator translates a game's code while you play, and a $40 handheld
doesn't have the power to spare for that on top of a 3DS game. Pocket
Native does the translating once, ahead of time: the kit on your PC, or the
Android app on your phone, recompiles each game's code into a native
program for the handheld's CPU, mostly straight to ARM64. What runs on the
handheld is that program, plus the parts of an emulator the game still
needs: the 3DS's system services, its GPU redone in OpenGL ES and
Vulkan, sound, and a frontend made for handhelds.

That's enough even for an R36S, a quad Cortex-A35 with a Mali-G31 and
1 GB of RAM.

You bring your own games: **no game data is included**, and Pocket
Native only works with games dumped from your own console. **No
precompiled shaders are included either**, so each game builds its own
the first time it runs.

Pocket Native is a fork of [Zakuro](https://github.com/fearkov/zakuro),
a 3DS emulator built to run recompiled code, and
[3dsrecomp](https://github.com/fearkov/3dsrecomp), its recompiler, both
by fearkov. On top of them it adds:

- an OpenGL ES 3.1 renderer, tuned for Mali GPUs, and a Vulkan one
- a recompiler that writes most of a game's code as ARM64 itself, with C
  for the rest
- a frontend for handhelds with no desktop: KMS or the framebuffer for
  the screens, evdev for the buttons, ALSA for sound
- an in-game menu for layouts, frame cap, power, controls and per-game
  settings
- per-game profiles in `titles/`, and a probe mode for trying games
- a kit with a window that builds your games on Windows or Linux with no
  container, works out their shaders ahead of time
- an Android app that plays the games and can build them on the phone
- a lot of performance work for low-powered handhelds and Android

## Games

Pokémon Omega Ruby and Alpha Sapphire are the showcase and play well.
Pokémon X and Y, Sun and Moon, Animal Crossing: New Leaf, Mario Kart 7,
Smash, A Link Between Worlds, both Project X Zones and Minecraft: New
Nintendo 3DS Edition are playable, and plenty more get somewhere. It's
still early days: a game nobody has tried may not boot at all, or it might
run at 60 fps, we won't know till you try it.

The [compatibility list](docs/compatibility.md) has what's known for
each game, and the kit's window shows it next to each game you add. Tried
one that isn't on it? Please
[open an issue](https://github.com/whovian64/pocket-native/issues),
working or not, with the game's `log.txt`.

Played a game a while? Rebuild it with the kit, **Precache shaders**
left ticked, and send us `Pocket Native/shaders to share/<title id>.txt`: it
lists the shaders your play needed, with nothing of the game in it, and
goes into the lists that ship so the next build has them ready at the
first start.

## Handhelds

| Handheld | Chip | Systems | State |
|---|---|---|---|
| R36S and its clones | RK3326, Mali-G31 | ArkOS, dArkOS, dArkOSRE, ArkOS and dArkOS for clones, ROCKNIX | The main target, developed and tested on an R36S with ArkOS |
| Powkiddy RX6H | RK3326, Mali-G31 | dArkOS for clones | Played by testers. No FN button: L3 does its job. Its Mali driver crashes while building some games' shaders: the game notes the shader and gets past it on its next start |
| Anbernic RG351P and RG351M | RK3326, Mali-G31 | ArkOS, ROCKNIX | The OSH PB board's buttons and sticks are mapped, under ROCKNIX too |
| Anbernic H700 handhelds: RG35XX and RG40XX families, RG CubeXX | H700, Mali-G31 | Knulli, muOS | Played by testers: Super Mario 3D Land, A Link Between Worlds, Smash, Project X Zone 1 and 2, Shantae and the Pirate's Curse, Dragon Ball Z: Extreme Butoden, Kingdom Hearts 3D, Pokémon Omega Ruby, Donkey Kong Country Returns 3D, Bravely Default |
| Anbernic RG353 and RG503 | RK3566, Mali-G52 | ArkOS, ROCKNIX | Buttons mapped, no tester report yet |
| Miyoo Flip | RK3566, Mali-G52 | spruceOS 4.2 | Played: Ocarina of Time 3D, Majora's Mask 3D, Pokémon Omega Ruby/Sun/Y, Metroid: Samus Returns, Mario Kart 7, NSMB2, SM3DL, ALBW. Pad `MIYOO Player1`; spruce leaves two cores offline, `engine/run` wakes them |
| Anbernic RG52 Mini | RK3562 | dArkOS | Played by testers |
| Anbernic RG DS and RG DS Plus | RK3568, Mali-G52, two screens | ROCKNIX, BananaOS, Android | Both screens and both touch screens. Played under ROCKNIX: Pokémon Alpha Sapphire at full speed. Anbernic's own Linux not yet: one screen only, buttons not found |
| TrimUI handhelds | PowerVR | TrimUI's own firmware | Draws on the PowerVR GPU since 0.6.0 ([#70](https://github.com/whovian64/pocket-native/pull/70), AleWiccan) |
| MagicX Zero 40 | | | Its portrait panel is handled, both screens using the whole of it ([#88](https://github.com/whovian64/pocket-native/issues/88)) |
| One-stick handhelds (Dgame, Miniloong Pocket 1 ...) | | | **Controls > Sticks > Left stick > Touch cursor** puts the touch cursor on the only stick |
| AYN Thor | Snapdragon 8 Gen 2, two screens | Android | Works, both screens |
| Android phones | | Android | Works, with touch controls or a gamepad |

Screens other than the R36S's 640x480 work: the layouts follow the
panel's shape (16:9, square, portrait, 720x480, 1024x768), and **Settings >
Rotation** turns the picture for a panel mounted sideways.

## Systems

| System | State |
|---|---|
| ArkOS | The main target. Its EmulationStation lists the `Pocket Native` folder under Ports only with **Scan Ports folder on boot** on (Start > UI Settings) |
| dArkOS, dArkOSRE, ArkOS and dArkOS for clones | Played by testers on R36S clones, the RX6H and the RG52 Mini |
| Knulli | Played by testers on H700 handhelds. Ports run as root, with no sudo. **Power**'s Balanced and Performance hold the H700's GPU at its top speed, and the game's log says what it got |
| muOS | Played by testers on H700 handhelds. The screens go through `/dev/fb0`, muOS having no `libgbm`, and both of muOS's pads are read: its kernel's `muOS-Keys` and the one muOS makes itself. **Power**'s Balanced and Performance raise the H700's GPU clock as well as the CPU's |
| spruceOS 4.2 | Played on the Miyoo Flip. The TrimUI Smart Pro's pad is found under it too |
| ROCKNIX | Played on the RG DS, with Mali's own driver. The launcher hands sway's panels to the game and back. Pads numbering their buttons the usual way are read (the R36S's `r36s_Gamepad` among them), and the PS5 pad InputPlumber stands in for the RK3566 handhelds' own from ROCKNIX 20261101 |
| BananaOS | Played by testers on the RG DS and the RG DS Plus. Both panels are lit since 0.6.0, the picture stacked as under ROCKNIX |
| TrimUI's own firmware | Draws on the PowerVR GPU since 0.6.0 |
| nuubOS | Its desktop keeps the panel while a port runs, so the screens go to a Wayland window there instead, slowly so far |
| Android 11 or newer, 64-bit | Works on phones, the AYN Thor and the RG DS, with one screen or two. The device's motion sensors stand in for the console's, and the app can build games itself on a phone with 4 GB of memory or more (8 GB for big games) |
| AmberELEC | Not yet |

### The RG DS under ROCKNIX

The 3DS's top screen goes on the top panel and its bottom screen on the
bottom one, which you can touch. A tap of L2 or FN + L1 swaps them.
**Settings > Aspect ratio** shapes the top screen on its panel as it does
on one screen, and **Crop** there fills the top panel with the top
screen's 4:3 middle, its sides cut off. **Settings > Stretch** fills a
panel instead of keeping the screen's shape.
Sway, ROCKNIX's desktop, keeps running while you play: the launcher
switches the console away from it, which hands the panels to the game,
and switches back when you quit.

If something comes out wrong, these go in `engine/run` (a text file, any
text editor opens it) next to the other `export` lines:

| Setting | Does |
|---|---|
| `ZAKURO_KMS_TOP=DSI-1` | Puts the top screen on the other panel (`DSI-2` by default) |
| `ZAKURO_KMS_SINGLE=1` | Uses one panel only, as on a handheld with one screen |
| `ZAKURO_TOUCH_BOTTOM=...` | Names the bottom panel's touch screen by its place in `/sys` (`fe5e0000.i2c` by default) |
| `ZAKURO_TOUCH_FLIP=x`, `y` or `xy` | Mirrors the touch screens, for touches landing on the wrong side |

The game's log is `log.txt` in its saves folder, `saves/<title id>/`:
please add it to a report.

## What goes where

Everything is in one folder, `Pocket Native`. The kit makes it with your
games in it, and the folders you fill yourself, like `mods`, you can add
when you need them:

```text
Pocket Native/
  <game>.sh               starts a game, there's one for each
  engine/                 Pocket Native itself, an update replaces this folder
  games/<title id>/       what the kit built for a game
  roms/<title id>.3ds     the game's ROM
  saves/<title id>/       its saves, settings and log.txt
  mods/<title id>/<mod>/  mods, a folder for each
  cheats/<title id>.txt   cheats
  textures/<title id>/    a texture pack
  amiibo/                 dumps of your amiibo
  filters/                RetroArch shaders
  config/                 settings all games share
```

A game needs its folder in `games` and its ROM in `roms`, one without the
other won't start. If you copy things over by hand, leave `saves` alone,
that's the one folder the kit can't make again.

This is the layout since 0.7.0. Older folders are moved into it the first
time you start a game.

## Controls

| Handheld | 3DS |
|---|---|
| A / B / X / Y | A / B / X / Y |
| L1 / R1 | L / R |
| D-pad | D-pad |
| Left stick | Circle pad, or the D-pad, the touch cursor or the C-stick (**Controls > Sticks**) |
| Right stick | Moves the touch cursor, or is the C-stick, circle pad or D-pad (**Controls > Sticks**) |
| R2 | Touches the bottom screen under the cursor |
| R3 | Switches the right stick to the C-stick, with L2 and R2 as ZL and ZR, and back |
| Touch screen | Touches the bottom screen where it is shown (RG DS under ROCKNIX, Android) |
| L2 held + right stick | Tilts the console, for games that use motion. Tilting the device does too, on Android and on Linux handhelds with a gyroscope |
| A button of your choice | Blows into the microphone, for games that ask you to: **Controls > Buttons > Blow**. On Android the touch controls have one to **Add** |
| Start / Select | Start / Select |

| Shortcut | Does |
|---|---|
| Tap FN, or L3 + R2 | Opens the menu and pauses |
| FN + Start | Quits |
| Tap L2, or FN + L1 | Swaps the screens |
| FN + R1 | Switches between both screens and one big screen |
| FN + Select | Switches the D-pad between D-pad, circle pad and touch cursor |

On a handheld with no FN button, L3 does what FN does. These are the
defaults, and the menu can change all of them:

- **Controls > Buttons** puts any of your handheld's buttons, or a stick
  pushed one way, on each 3DS button, the D-pad, the circle pad, the New
  3DS's ZL, ZR and C-stick, and touching. Pick a row, press A, then press
  the button; B cancels and X clears it. **Apply to** at the top switches
  between this game's buttons and those of every game: a game takes its
  own where it has them and every game's for the rest. Mappings from
  earlier versions should keep working as they were.
- **Controls > Sticks** sets what each stick moves, turns it the other way
  and sets how far it goes before it counts (its dead zone).
- **Controls > Shortcuts** changes the combos above, or turns them off:
  pick one, press A, hold the new buttons and let go. A button alone works
  on a quick tap. There are a few new ones too, with nothing on them yet:
  the next layout, showing the fps and fast forward. A tap of FN always
  opens the menu whatever you set, and its own shortcut can't be turned
  off, for handhelds with no FN.

On Android, the touch controls cover all of this, with a Menu button in
place of FN, and a C-stick with ZL and ZR for New 3DS games. They hide
while you use a gamepad. With **Device > Edit touch controls** in the menu
you can add, remove, move and resize every button and stick, separately
for holding the device upright and sideways. Tap one, then drag it to
move it or its corner to resize it. **Split** turns ABXY into four
buttons of their own, and **Add** has a tilt stick as well for games with
motion controls.

## The menu

Every setting has a line of help at the bottom of the menu.

- **Settings:** layout (big top, side by side, one screen, original size,
  the small screen over the big one, your own and more), a **Filter** over
  the screens, aspect ratio, render resolution (Native up to 10x), smooth
  scaling, frame interpolation, rotation, the fps counter, clock and
  battery, shader and saving popups, and **Speed**, kept per game: frame
  cap (20, 30 or 60, and 90, 120 or Unlimited on a faster display),
  power (saver, balanced, performance), skip bottom screen, skip right
  eye, skip hidden frames and frame skip, and fast forward's speed, the
  same for every game
- **Device:** the touch controls on Android and **Edit touch controls**,
  touch cursor speed, the touch cursor shown or hidden (on two screens
  Auto shows it only while the stick moves it), Play Coins, the
  **Graphics API** (OpenGL ES or Vulkan) and, with Vulkan on a Linux
  handheld or an Adreno phone, the **GPU driver**, both from the next
  start, and on an Adreno phone **Import driver**, which adds a driver
  .zip or .so and picks it. Vulkan is the default on Adreno phones and on
  Mali-G52 handhelds with the open driver (Panfrost), like the RG DS under
  BananaOS. Linux handhelds with a Mali GPU get a Vulkan driver with
  Pocket Native, others need one in their system
- **Controls:** **Buttons** (this game's or every game's), **Sticks** (what
  each one moves, turned the other way, dead zone, and the D-pad's job),
  **Shortcuts**, Nintendo or Xbox A/B, and tilt directions
- **This game:** options from the game's profile, where it has some, and
  **Cheats**, each on or off, with **Import cheats** and **Add cheats**
- **Advanced settings**, **Reset** and **Quit**

The layout, which screen is on top and the filter are kept per game once
you change them there. **Set as default** uses them in every game without
its own, and **Save for this game** turned off goes back to that default.
Strong devices (PCs, strong phones) start at 2x resolution and 60 fps.

**Advanced settings** are saved per game. They switch the engine's speed
hacks and its graphics, CPU and loading options for a game that doesn't
run or look right, and set the language and region the game is told,
and **Your name**, which every game is told.
**Most compatible** turns off every speed hack at once: if that fixes a
game, turn them back on one at a time to find the one it trips over.
Settings under a "requires restart" heading need **Restart game**, and
**Reset to defaults** puts a game back to what it starts with.

**Experimental cores.** **Advanced > CPU** has **3DS second core** and
**New 3DS third core**, which run those cores on threads of their own.
They're off by default. They can help on devices with 6 or more cores; on
4-core handhelds like the R36S the second core is about even in my testing
and the third core is a bit slower.

**Aspect ratio > Crop** shows the top screen's 4:3 middle, its sides cut
off, a little bigger than the whole of it would be: on a 4:3 panel the
top screen fills it.

**Widescreen** draws the top screen's 3D wider so a 16:9 screen shows
more of it at the sides, in any game, with the aspect ratio at 16:9 by
itself (or 16:10, or Stretch to the panel's shape). The HUD is stretched
a little, and things the game only draws for the 3DS's own view can pop
in at the edges. It takes effect the next time the game starts. Auto,
the default, turns it on for screens wider than 5:3, such as phones and
the Thor, and leaves it off on 4:3 handhelds and for 2D games: a game
that drew nothing in 3D the last time it ran five minutes or more starts
at 5:3. Turn it off with a widescreen cheat, or the 3D is widened twice.

**Frame interpolation** draws in-between pictures for a game running
below the frame cap: a 30 fps game at 60, or a 60 fps game at 90 or 120
on a display that fast. With the frame cap under 60 the game is drawn at
the cap and filled up to 60, which looks smooth while the GPU does less.
It follows motion in 16 pixel blocks, so slow scenes come out smooth and
fast ones can smear thin details. It's off by default.

**Fast forward** has no buttons until you set some under **Controls >
Shortcuts**. It runs the game at 2x, 3x, 4x or as fast as it goes, set
under **Settings > Speed**, and the sound skips along with it.

**Local wireless.** Games that play over the 3DS's local wireless play
between Pocket Native devices on the same Wi-Fi, phones, handhelds and PCs
mixed. Turn on **Local wireless** on the menu's **Multiplayer** page on
each device, then host and join from the game's own menus like on a 3DS.
The page lists everyone nearby running Pocket Native, with their game, and
a player on another network (using a VPN/Tailscale) can be added by
address. Everyone needs the same Pocket Native version.

**Download Play.** When a game hosts Download Play, the others start
**Download Play**, which the kit puts next to every game that has it, and
join. The host sends its copy, and it's gone once the game ends. Copies
cannot play across CPU architectures.

**Save states** are experimental: keep saving in the game too. **State
slot** picks one of three, **Save state** and **Load state** use it. A
state loads only in the same game and Pocket Native version, and not with
the second or third core on, during local wireless or with the keyboard
open. Loading one doesn't take the game's own save file back with it.

**Typing.** A game that asks for a name or other text opens a keyboard
over the bottom screen, the game waiting under it: the d-pad and A type,
or a finger on the bottom screen. On one panel where the bottom screen
is small, it's shown by itself while you type.

**Layouts.** Overlay puts the small screen over a corner of the big one,
with its position, size and opacity below the layout. Hybrid shows the big
screen with both small ones beside it. Custom is experimental: **Edit
layout** moves and resizes both screens, by touch or with the buttons, for
the way the device is held then.

**Filters.** LCD grid and Scanlines are built in. Your own go in the
`filters` folder in `Pocket Native`, in folders as their packs come: RetroArch's presets
and shaders (`.glslp`, `.slangp`, `.glsl`, `.slang`) and the one file shaders
of Dolphin, Citra and Azahar. In the Android app, Import filters is under
Settings > Display. Not every shader works on OpenGL ES, the menu says "Not
supported" for one that doesn't, and big presets are too slow for handhelds.
A filter that takes a game down at the start is off the next time.

**Texture packs.** A Citra or Azahar texture pack goes in
`textures/<title id>/` in `Pocket Native`: what the pack puts in
`load/textures/<title id>/`, its PNGs and `pack.json`. Only PNG
pictures load for now, not DDS or KTX. It needs
the GPU drawing, and its pictures take memory, so a big pack may be too
much for a handheld with 1 GB. On Android these folders are in the
app's own storage, out of a file manager's reach: Import texture pack on
the game's page picks that folder.

**Mods.** A Luma3DS or Citra mod, a fan translation say, goes in a folder
of its own in the game's mods folder:
`mods/<title id>/<any name>/`, with the mod's `romfs` folder inside.
A mod laid out for Luma (`luma/titles/<title id>/romfs`) should work as it
is. The game reads the mod's files in place of its own, the names matched
whatever their case like on the console's SD card, and nothing gets
copied, so a big mod costs no extra space. Several mods go over each
other in name order, a later one's files over an earlier one's. **This
game > Mods** turns each one on or off, from the next start of the game.
On Android, Import mod on the game's page picks the mod's folder.

A mod's `code.ips`, `code.bps` or whole `code.bin` (beside its `romfs`,
or in `exefs/`) changes the game's code. It goes in when the game starts, with no
rebuild: the parts it changes run interpreted and the rest stays
recompiled. That's slower for those parts, so if a mod that changes a lot
of code slows your game down, rebuild the game with the mod on and its
code gets recompiled too, and so do a mod's own modules, `.cro` files in
its `romfs`. Games built with 0.6.6 or before need one rebuild first, and
say so at the start. A patch that doesn't fit the game, one made for
another version of it say, is left out, and the build and `log.txt` say
why, so you can send us that line.

Mods that add a lot of code of their own come with an `exheader.bin`.
Keep it beside the patch, the mod needs it. Their code always runs
interpreted, a rebuild doesn't change that. If a mod comes in a folder
per version of the game, copy only the one for yours.

**amiibo.** Dumps of your own amiibo, the `.bin` files, go in the `amiibo`
folder in `Pocket Native`, or Import amiibo on the
Android app's game page. **This game > amiibo** puts one on the reader
while the game runs. The dump is read without keys, so it shows up as
registered to your name, and what a game saves on it is kept in
`amiibo/data/` rather than written into your dump.

**Cheats.** Cheats are kept the way Citra and Azahar keep them: one file
per game named after its title id, `cheats/<title id>.txt` in
`Pocket Native`, with Gateway (Action Replay) codes and a `*citra_enabled`
line on the ones that are on, so the same file should work in either, and
Citra's whole `cheats` folder can go there as it is. To add some to a game
that has cheats already, put Citra's or Azahar's file for the game there,
then pick **This game > Cheats > Import cheats**. It adds the ones the game
doesn't have yet and leaves the rest, on or off, as they are. A
`cheats.txt` put in the game's saves folder is taken in when the game
starts. Codes that write into the game's own code work right
away too, also ones under a condition, like a button held. Only games
built with 0.6.6 or before need one rebuild first; the menu marks those
codes there.

A few games come with cheats Pocket Native finds by the game's own code
rather than by address, so they should fit any region or update: **No
outlines** for Pokémon X, Y, Omega Ruby and Alpha Sapphire takes away the
black outlines around characters. They show up in the game's cheats,
off, once it has started, and only where the game's code has a place for
them.

**Add cheats** takes codes typed or pasted in, either codes alone, which
it asks a name for (Cheat 1 if left blank), or a cheat file's text with
its names. It shows what it will add first; lines that aren't codes, two
groups of 8 hex digits, are listed and left out. New ones start off. On a
handheld the keyboard opens on hex digits, and R starts a new line. In a
desktop's window a real keyboard should type too, with Ctrl+V to paste,
and on Android the keyboard has a Paste key; the app's game page has its
own **Add cheats** as well.

## Building games on a Mac

There's no kit window for macOS yet, but `scripts/build.sh` should work
from Terminal. I haven't been able to test it on a real Mac, so if it
doesn't work for you, please
[open an issue](https://github.com/whovian64/pocket-native/issues) with
what it printed. You need:

- Rust, from [rustup.rs](https://rustup.rs). The script builds the
  recompiler with it the first time, which takes a few minutes.
- This repository: `git clone https://github.com/whovian64/pocket-native`,
  or the source code zip from the latest release.

Then, in Terminal, from that folder:

```bash
bash scripts/build.sh path/to/game.3ds --keys path/to/aes_keys.txt
```

The first time it also downloads the handhelds' engine from the release
and its C compiler (zig). It leaves `build/Pocket Native` to copy into
`roms/ports` on the card, the same as the kit. A game that fails this way
is tried again in Docker Desktop, if it's running.

## For developers

| Path | What's in it |
|---|---|
| `engine/` | The Zakuro emulator: CPU, GPU, file systems, system services |
| `engine/core/src/wireless.rs` | Local wireless between devices over UDP; the 3DS's side in `services/uds.rs`, Download Play's in `services/dlp.rs` |
| `engine/core/src/state.rs` | Save states |
| `engine/gpu/src/raster.rs` | The software renderer, its vertices, textures and pixels in `raster/` |
| `engine/gpu/src/raster/gles.rs` | The OpenGL ES renderer: surfaces, textures, draws and transfers |
| `engine/gpu/src/raster/gles/` | Its parts: the GLSL (`sources.rs`), building programs and the compiler threads (`programs.rs`), getting pictures onto the panels (`display.rs`) |
| `recompiler/` | 3dsrecomp, which turns a game's code into ARM64 and C, and the kit's build (`kit.rs`, `compile.rs`) |
| `recompiler/abi/src/folders.rs` | Where everything goes in the `Pocket Native` folder; `recompiler/src/migrate.rs` moves a folder from before 0.7.0 into it |
| `frontend/` | The `pocket-native` program: panel, input, sound, menu, probe, Download Play (`download_play.rs`), mods, cheats and filters |
| `android/` | The Android app: its Java (`app/java`, the launcher's pages in `Launcher.java`, the game in `Game.java`), pictures and manifest (`app/`), and its native side (`src/`), the build on the phone included |
| `kit/` | The kit's window |
| `titles/` | Per-game profiles and shader lists, and the patches found by a game's code (`patches.txt`) |
| `scripts/` | The kit's build scripts (`build.sh`, `build.ps1`, `container/`), the scripts that build the APK (`android/`) and what runs on the handheld (`device/`, `migrate.sh` moving a card from before 0.7.0) |
| `tools/` | Build helpers: title IDs, `.cia` and `.3ds` decryption, the system font, licenses |

Pocket Native builds and runs on a Linux PC too, with Mesa's OpenGL ES or
Vulkan:

```bash
cargo build --release -p pocket-native
cargo test --workspace --features zakuro-gpu/gles
```

With no panel, `ZAKURO_PANEL_SHOT=file.ppm` draws offscreen and saves
what the panel would show (a `%` in the name saves every frame).
`--probe` runs a game unattended and writes a report.
[docs/games.md](docs/games.md) covers probing a game, writing its
profile and the advanced settings a profile can set.

## Credits and license

See [CREDITS.md](CREDITS.md). Pocket Native is under the MIT license,
like Zakuro, see [LICENSE](LICENSE). The Pocket Native logos are not: they
are only for my releases and forks I've approved. The multiplayer code
(local wireless, Download Play and Azahar rooms) is under the GPL 3.0 or
later instead, with credit kept: anyone can use it in a program whose
source is open too. Both are explained in [LICENSE](LICENSE). The menu
font is under the SIL Open Font License, see
[assets/fonts/OFL.txt](assets/fonts/OFL.txt).
Every build also puts `LICENSE`, `CREDITS.md`, `OFL.txt` and
`THIRD_PARTY_LICENSES.txt` in `Pocket Native/engine`.

Pocket Native is not affiliated with or endorsed by Nintendo. Nintendo
3DS and the game names are trademarks of their owners.
