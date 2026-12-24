# Start here

Pocket Native doesn't come with games, and it doesn't play your game
files directly. Each of your 3DS games is rebuilt into a program made for
your device first. There are two ways to do that:

- **On a PC (Windows or Linux)** with the kit, a program for any device:
  drop your games on it, then copy the `Pocket Native` folder it makes to
  your handheld's card, or add it in the Android app.
- **On an Android phone**, in the app itself: pick a folder with your
  games and it builds them right there.

Before you start, check [which games work](docs/compatibility.md),
[which handhelds](README.md#handhelds) and
[which systems](README.md#systems).

## What you need

- **A device:**
  - a Linux handheld from the [list](README.md#handhelds), or
  - an Android phone or handheld with Android 11 or newer, 64-bit (almost
    any from the last few years)
- **Something to build the games on**, one of:
  - **a PC with Windows or Linux.** Docker or Podman aren't needed any
    more, the kit builds by itself. Windows on Arm laptops work too in my
    testing. Free space: two to three times each game's size for each game
    you build, plus a small compiler the first build downloads once (44 MB
    on Linux, 75 MB on Windows).
  - **the Android app on a phone with 4 GB of memory or more.** With less
    than 8 GB a big game may not build, and on a slower phone a big game
    takes half an hour or more. The app tells you before it starts.
- **Your own games**, dumped from your own console: a `.3ds`/`.cci` or
  a `.cia`, also compressed as `.zcci`/`.zcia`. An encrypted one needs
  your console's `aes_keys.txt` too. Any region works.

## 1. Get the kit (PC)

Building on your phone instead? Skip to [step 2b](#2b-or-build-on-your-phone).

Open the [latest release](https://github.com/whovian64/pocket-native/releases/latest)
and download, under Assets:

- **Windows:** `pocket-native-kit.exe`
- **Linux:** `Pocket_Native_Kit-*version*-x86_64.AppImage`. Make it
  executable first: right-click it, Properties, tick "Allow executing file as
  program" (or `chmod +x` it in a terminal).

That one file is the whole kit. Open it and it sets itself up the first
time, and it tells you when a new version is out.

Rather use scripts or a terminal? See [The kit as a folder](#the-kit-as-a-folder)
below.

## 2. Build your games (PC)

Open the kit. Then:

1. **Drop your games on the window**, or use **Add games…** or **Find
   games in a folder…**. Each game shows what the
   [compatibility list](docs/compatibility.md) says about it.
2. **Console keys:** an encrypted game needs your console's
   `aes_keys.txt`. **Choose…** it, or put it next to the game and the kit
   finds it.
3. Tick what you want:
   - **Precache shaders** works out, from a game's files, the shaders its
     3D models need, and the handheld builds them the first time the game
     starts instead of while you play. More on it [below](#precache-shaders).
   - **Build games only** leaves Pocket Native itself out, for a handheld
     or Android app that already has it: copy the folder it makes over the
     one you have.
4. **Build**, and wait. The window shows how far along each game is and
   keeps the log, which is also saved as `pocket-native-kit-log.txt` in
   the build folder as it goes.

The very first build downloads the small compiler once. After that, each
game takes a few minutes, a big one longer, most of it recompiling the
game's code. If the PC runs short on memory, the kit holds a compile back
and runs it again later, so a build may slow down near the end on a PC
with little memory.

When it's done, **Open the build folder**. Unless you changed it with
**Build into**, that's a `Pocket Native` folder in your home folder
(`C:\Users\<you>\Pocket Native` on Windows, `~/Pocket Native` on Linux).
In it is the `Pocket Native` folder with your games, the one that goes on
your device. Building more games later adds them to the same folder.

Windows says it protected your PC, or Linux won't open the kit? See
[If something goes wrong](#if-something-goes-wrong).

### Precache shaders

With **Precache shaders** ticked, a game's first start builds its 3D
models' shaders before the game itself, with a progress bar and the time
left. That first start takes longer, several minutes on a Mali-G31 device
like the R36S, and B skips the rest. It reads the 3D models of games made
with Nintendo's own formats (NintendoWare and the SDK's H3D: Mario Kart 7,
Super Mario 3D Land, Animal Crossing, the Pokémon X/Y and Omega
Ruby/Alpha Sapphire games, Kirby, A Link Between Worlds and many more), and
games the kit has a shader list for. Menus, text, effects and other
games' shaders are built the first time they're drawn, as before.

**Share your shaders.** Each game keeps a list of the shaders it built on
your handheld. Copy the card's `Pocket Native` folder back into the kit's
build folder and run **Rebuild all games** with Precache shaders ticked:
the kit builds those shaders in too, and writes `Pocket Native/shaders to
share/<title id>.txt`. That file holds only GPU settings, no game data.
Send it to us (a GitHub issue or the Discord) and it goes into the kit, so
everyone's first start of that game has them, and other games' too where
they use the same shaders.

### The kit as a folder

For scripts or a terminal, download **pocket-native-kit-*version*.zip**
under Assets instead and unzip it somewhere: the folder you get is the kit,
with the same program in it (`pocket-native-kit.exe` or `pocket-native-kit`)
and the scripts beside it. Its build folder is `build` inside it.

Drag your games onto `Build a game.bat` (Windows) or `Build a game` (Linux),
or in a terminal in the kit's folder:

```bash
scripts/build.sh path/to/game.3ds path/to/other.cia --keys path/to/aes_keys.txt
```

or on Windows, in PowerShell, with your own files' paths:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.ps1 C:\path\to\game.3ds -Keys C:\path\to\aes_keys.txt
```

`--precache` (`-Precache`) and `--game-only` there do what the window's
boxes do. `Update Pocket Native` and `Rebuild all games` (`.bat` on Windows)
are its update and rebuild.

## 2b. Or build on your phone

1. **Install the app.** Download `pocket-native.apk` under Assets on the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest)
   onto the phone and open it. The first time, Android asks you to allow
   installing apps from your browser or file manager.
2. **Open Build** in the app. It checks the phone first, and says so
   if it's too weak to build or may struggle.
3. **Add console keys** if your games are encrypted.
4. **Choose a folder** with your 3DS games. The folders inside it are
   searched too.
5. Tick the games, and **Precache shaders** if you want it, then start.
   The app builds them one after the other, with a bar for the game and
   one for all of them. You can leave the app: the progress is in the
   notification.

The first build downloads a compiler once. Each game shows up in the
list as soon as it's built, and the build's log is `build.log` beside the
games.

## 3. Put the games on your device

Built on your phone? They're in the app already, skip to [step 4](#4-play).

### On a Linux handheld

Put the handheld's SD card in your PC and copy the **whole**
`Pocket Native` folder from the build folder into the folder your system
keeps ports in:

| System | Where it goes |
|---|---|
| ArkOS, ArkOS4Clones, dArkOS, dArkOSRE | `roms/ports`, or `roms2/ports` with two cards |
| Knulli | `roms/ports` on the SHARE partition |
| muOS | `ROMS/Ports` |
| ROCKNIX | `roms/ports` on the GAMES partition (`/storage/roms/ports`) |
| BananaOS | `roms/3ds`, the 3DS shelf |

On ArkOS it ends up like this:

```
roms/ports/Pocket Native/Pokémon Omega Ruby.sh
roms/ports/Pocket Native/engine/
roms/ports/Pocket Native/games/
roms/ports/Pocket Native/roms/
```

The `.sh` files are the launchers, one per game, `engine` holds the
program, `games` the games' builds and `roms` their ROMs. Playing adds
`saves`, and you can add `mods`, `cheats`, `textures`, `amiibo` and
`filters` (see the [README](README.md)). Copy the folder as it is and
don't rename anything in it.

If the games don't show up under Ports (dArkOS lists only what is right
in `ports`, ArkOS needs **Scan Ports folder on boot** for folders), move
only the `.sh` files up one level, into `ports`, and leave the rest in
`Pocket Native`:

```
roms/ports/Pokémon Omega Ruby.sh
roms/ports/Pocket Native/engine/
```

Put the card back, restart the handheld's frontend (EmulationStation on
ArkOS), and your games are under Ports, or Nintendo 3DS on BananaOS.

### On Android

1. **Install the app**, as in [step 2b](#2b-or-build-on-your-phone).
2. **Copy your games over.** Copy the `Pocket Native` folder from the
   kit's build folder onto the device, for example into `Download`
   over USB.
3. **Add them in the app.** On **Games**, tap **Add game**, pick **A folder the kit
   built**, choose that `Pocket Native` folder, tap **Use this folder**
   and **Allow**. The app adds every game it finds in there, so one go
   does them all.

The app keeps its own copy of each game, so you can delete the one in
the original location afterwards.

Uninstalling the app deletes the games and saves it holds, Android
removes an app's folder along with it. To update, install a newer
`.apk` over the old one instead. **Settings > Games and storage > Keep
games in a PocketNative folder** puts them on the device's storage
instead, where a file manager can reach them and uninstalling leaves them.

### For frontends and themes

Each game's folder, `games/<title id>/`, also holds what the
3DS HOME Menu shows for it: `icon.png` and `name.txt`, and from the game's
banner `banner.cgfx` (the 3D banner's model and its animations, with
`banner.<region>-<language>.cgfx` where one has its own), `banner.wav` (its
jingle), and `banner.bin` and `banner.bcwav` as the game has them.

## 4. Play

**The first start of each game is slow.** It builds the GPU programs
the game needs, which can take a few minutes with a black screen or a
stuttering title screen. Let it run. After that, each start shows
**Preparing shaders** for a few seconds while it loads the ones it built
before (B skips it), and any that were still missing get built as you
play.

### On a Linux handheld

The buttons you need right away:

- **A tap of FN** opens the menu and pauses the game. No FN button? Press
  **L3 and R2** together.
- **FN + Start** quits (**L3 + Start** without FN).
- The **right stick** moves a cursor over the bottom screen, **R2**
  touches it. Only one stick? **Controls > Sticks > Left stick > Touch cursor**.

The full list of controls is in the [README](README.md#controls).

**Manage Games** in the same list updates and removes games right on the
handheld, no PC needed. After you put a newer `engine` folder on the card,
open it and pick **Update all**, or a single game:

- Games built with 0.7.2 or newer only get the parts that changed. Mario
  Kart 7 takes about two minutes on my R36S.
- Older ones are built whole the first time, which can take a very long
  time. Do those on the PC if you can.
- Some games are too big for a handheld. It tells you, and those need the
  PC.
- **B** stops it, and it picks up from there the next time. Your game
  still plays until its update is done.
- Charge to 20% first, or plug it in.

Removing a game keeps its saves unless you tell it not to.

### On Android

Tap a game to play it. Touch controls cover everything, and a gamepad
works too: the touch controls hide while you use one and come back when
you touch the screen.

- The on-screen **Menu** button, or **Back**, opens the menu.
- **Device > Edit touch controls** in the menu lets you add, remove,
  move and resize every button and stick, separately for holding the
  device upright and sideways: tap one, then drag it, or its corner to
  resize it. New 3DS games get a C-stick and ZL/ZR.
- **Settings** in the app is for every game: **Display** has the
  orientation, aspect ratio, resolution, smooth scaling and, on a handheld
  with two screens (AYN Thor, RG DS), whether the bottom screen goes on
  the second one. **Device** has the touch controls and graphics, and
  **Games and storage** has **Copy game logs to Downloads**, for reports.
- Long-press a game to put it on your home screen, with launchers that
  take shortcuts.

### The menu

The menu has a line of help for each setting at the bottom. The ones
worth knowing first:

- **Settings > Speed > Frame cap:** 30 fps by default on handhelds, which is
  what most 3DS games run at, kept per game. 60 is there for the games made
  for 60. Strong devices (PCs, strong phones) start at 60, and at 2x
  resolution.
- **Settings > Layout:** both screens, one big screen, side by side and
  more. FN + R1 switches between both screens and one big one in game
  on a Linux handheld.
- **Multiplayer:** with **Local wireless** on, games that play over the
  3DS's local wireless play with other Pocket Native devices on the same
  Wi-Fi. More in the [README](README.md).
- **This game:** options for that game, where it has any.
- **Device > Graphics API:** OpenGL ES or Vulkan, from the next start.
  Vulkan may be faster on some devices. If it crashes while a game starts,
  the next start goes back to OpenGL ES by itself.
- **Advanced settings > Most compatible:** for a game that crashes or
  looks wrong, then **Restart game**. If that fixes it, the setting
  that broke it is one of the ones it turned off.

## Updating

**The kit** tells you when a new version is out: click **Update to
*version*** in its window (or, with the kit as a folder, open `Update
Pocket Native`). It downloads the new version into the kit and builds
every game in the build folder again from the copies the last build kept,
so you don't need your game files for it.

Then:

- **Linux handheld:** copy the `Pocket Native` folder onto the card
  again, over the old one. Only `engine`, `games` and the `.sh` files
  change, so copying those is enough. When the release notes say games
  don't need building again, `pocket-native-handheld-*version*-aarch64.zip`
  from the release has just the new `engine` folder to put in place of the
  old one.
- **Android, games built on the PC:** install the new `.apk`, then add the
  rebuilt `Pocket Native` folder in the app again. A game added again
  keeps its saves and settings.

0.7.0 lays the folder out anew. The kit moves your build folder over by
itself before it builds, and a handheld moves its card the first time a
game starts: the `pocket-native` folder's saves go to `saves`, mods to
`mods`, cheats to `cheats`, texture packs to `textures` and the ROMs to
`roms`, all moved, not copied. Nothing already in the new place gets
written over: what can't move stays where it was, and `migration.txt` in
`Pocket Native` lists everything. The old `pocket-native` folder goes once
only the old program is left in it. If you had moved everything up out of
`Pocket Native` before, copy the new `Pocket Native` folder in and move
only its `.sh` files up: the old `pocket-native` folder beside them moves
in as well. The Android app moves its own games by itself.

**The Android app** looks for a new version itself and offers to download
and install it, your games and saves stay. Games built on the phone:
**Update games** on the **Build** tab builds them again with the new
version, from their own copies.

The menu shows which version you're running, at the top.

A game that ran parts of itself slowly, interpreted, writes down where in
`title.hints` in its folder in `games` on the card. Copy the `Pocket Native` folder from
the card back over the one in the kit's build folder, then **Rebuild all
games** in the kit, and the build makes those parts run at full speed too. Copy the
folder onto the card again after. Games built on the phone keep their
hints themselves, **Update games** builds them in.

On Android with games built on the PC, the app keeps `title.hints` in the
game's own folder, `Android/data/io.github.pocketnative/files/games/<title id>/`
on the card (or on the phone's storage without one), or
`PocketNative/games/<title id>/` with a PocketNative folder. Copy it into the same
game's folder in the kit's build folder, `Pocket Native/games/<title id>/`,
then **Rebuild all games** and add the rebuilt game in the app again: its
saves, settings and hints stay.

## If something goes wrong

**Pokémon says an imported save is corrupted on a Linux handheld.**
A backup from a 3DS save manager can contain a single file named
`main`. Pocket Native also needs the save archive information that the
game creates on first use.

1. Quit the game. Keep a copy of the imported save on your PC. If the
   handheld already has progress, back up its whole
   `saves/<title-id>/user/` folder first.
2. In a fresh slot for the same title, start the game and let it
   initialize its own save. Quit. Under
   `saves/<title-id>/user/savedata/`, look for both
   `<title-id>.format` and the `<title-id>/` directory.
3. With the game closed, copy the imported `main` into that directory,
   keeping the game's `.format` file beside the directory. Start the game
   and check the trainer and location under **Continue**.

When backing up a Pocket Native save, copy the whole `user/` folder in
`saves/<title-id>/` so the archive information travels with the save.

On Android, start the game once and save, then use **Import save** on the
game's page.

**Windows says it protected your PC, or asks whether to run the file.**
It does that for anything from the internet. Click **More info**, then
**Run anyway**.

**Nothing happens when you open the kit on Linux.** The file manager
doesn't run programs it doesn't trust yet. Allow it when it asks, or tick
"Allow executing file as program" in the file's properties, or `chmod +x`
it in a terminal.

**PowerShell says `build.ps1` is not digitally signed.** PowerShell
won't run scripts from the internet when started straight from it. Use
the kit's window or `Build a game.bat`, or start the script with
`-ExecutionPolicy Bypass` as in [The kit as a folder](#the-kit-as-a-folder).

**A build fails or crashes.** The kit's log is
`pocket-native-kit-log.txt` in the build folder: please send it. A game
that won't build with the kit's own compiler falls back to Docker or
Podman if one of them is running.

**The PC slows to a crawl or freezes during a big build.** It ran out of
memory. 0.6.5 holds a compile back when memory runs short, so update the
kit first. If it still happens, close other programs and build that game
on its own, and please send the kit's log.

**The build stops with "Killed" (`Killed signal terminated program
cc1`).** The PC ran out of memory while compiling. The build starts only
as many compiles at once as memory has room for, and when one runs out
anyway it goes again with fewer at once, so a "Killed" line on its own is
fine. If the build stops even so, close other programs and build again.

**Miis have no heads, or heads with no faces (experimental).** Mii heads
are drawn from the console's Mii parts, which are Nintendo's and can't come
with Pocket Native. The build gets them and copies them into every game it
builds:
- with your console's full `aes_keys.txt` (one with the `slot0x3DKeyX` and
  `common0` lines), it downloads them from Nintendo's update servers and
  opens them with your keys, as a 3DS gets its system data;
- a `CFL_Res.dat` from your own console, or the `00000000.app.romfs` Citra
  and Azahar keep them in (`nand/.../title/0004009b/00010202/content/`), put
  in the kit's folder (`%LOCALAPPDATA%\Pocket Native\kit` on Windows,
  `~/.local/share/pocket-native/kit` on Linux, when you use the kit's program
  on its own), works too, as does a game you build that carries
  them (Animal Crossing: New Leaf does).

Without them, Miis get an open-source placeholder head with no face. After
adding them, run **Rebuild all games** and copy the folder onto the card
again. This is experimental and may not work in every game. The game's log
says which head it used, so if your Miis look wrong, please send it.

**The build says the game is encrypted.** Give the kit your console's
`aes_keys.txt` and build again, or decrypt the dump first (GodMode9:
Decrypt file). An eShop game's `.cia` is encrypted with its title key too:
that needs the full `aes_keys.txt`, with the `slot0x3DKeyX` and `common0`
lines.

**The build says your aes_keys.txt has no line for a key.** Your
aes_keys.txt is missing keys. It needs a `generator=` line and a
`slot0x2CKeyX=` line, and newer games need `slot0x25KeyX`, `slot0x18KeyX`
or `slot0x1BKeyX` too. Dump it from your console again, or decrypt the game
first (GodMode9: Decrypt file) and build it without keys.

**The phone says it can't build games.** Building needs an Arm phone with
4 GB of memory or more and a processor that isn't too slow. Build them on
a PC with the kit instead, with **Build games only** ticked, and add them
with **Add game**.

**The update can't reach GitHub.** Check the connection and try again, or
download the new kit by hand as in step 1.

**The game isn't under Ports.** The folder is in the wrong place, or
the frontend hasn't been restarted. The whole `Pocket Native` folder
goes inside the ports folder. If it still doesn't show, your system may
only list launchers sitting directly in the ports folder. On ArkOS
that's EmulationStation's **Scan Ports folder on boot** (Start > UI
Settings), which is off by default: turn it on. Or move only the `.sh`
files out of `Pocket Native` into the ports folder itself.

**The game is listed but won't start.** The folder arrived in pieces.
Delete `engine`, `games` and `roms` in it, but keep `saves`, then copy
the whole folder again. If the game's `log.txt` says that a file in
`engine` is damaged, copying only the `engine` folder again is enough.

If you copied the folder over USB on ROCKNIX and there's no `saves`
folder in it after you tried a game, its files aren't allowed to run
yet. Copy `Fix-Pocket-Native.sh` from the
[release](https://github.com/whovian64/pocket-native/releases) next to
the games' `.sh` files, update your game list and start it once from
Ports. It goes right back to the menu, then start your game. Games built
with 0.7.2 or newer don't need it.

**The Android app says there's no game there.** Pick the `Pocket
Native` folder the kit made, the one with `games` inside.
Games built with a kit from 0.3.0 or before don't load on Android:
update the kit and build them again.

**A black screen for minutes on the first start.** Usually the GPU
programs being built, see step 4. If it never comes up, look in the
game's `log.txt`. On a Linux handheld, a line with
`could not initialize EGL` means the GPU didn't start for Pocket
Native, please report it.

**A game crashes, freezes or looks wrong.** Try **Advanced settings >
Most compatible** and **Restart game** first. The
[compatibility list](docs/compatibility.md) says what's known for each
game.

**A game that ran well is slow now.** An advanced setting may have been
changed: **Generic lighting** On, for one, makes Pokémon Sun and Moon
run at a fifth of their speed on an R36S. **Reset to defaults** at the
bottom of **Advanced settings**, then **Restart game**. That also picks up
a game's new defaults after an update, as Minecraft's in 0.6.5.

**A game crashes while its shaders build, with `gles-compiler` in
`log.txt`.** That's the GPU driver's own shader compiler crashing, as
the RX6H's does on some games. The log names the shader and the next
start leaves it out, so start the game again. Please send that first log,
it shows what the driver can't take.

## Reporting a problem

Open an [issue](https://github.com/whovian64/pocket-native/issues) or ask
on the [Discord](https://discord.gg/fZ7Q9hmWCd), and say:

- the device and the system on it (ArkOS, Knulli, muOS, Android ...)
- the game, and which region
- the Pocket Native version, from the top of the menu
- what happened, and where in the game

and attach the game's log:

- **Linux handheld:** in the game's menu, **Advanced settings > Save report**
  makes a `report.txt` in the `Pocket Native` folder on the card, with
  the last run's log too. If the game doesn't start, send
  `Pocket Native/saves/<title id>/log.txt`.
- **Android:** **Settings > Games and storage > Copy game logs to
  Downloads** makes a
  `pocket-native-logs.txt` in Downloads, with the last run's log too.

Do it soon after the problem, only that game's last two runs are
kept. For a build problem, send `pocket-native-kit-log.txt` from
the kit's build folder, or the app's `build.log`.

A game that works is worth an issue too, it goes on the
[compatibility list](docs/compatibility.md).
