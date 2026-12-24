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
  - **a PC with Windows or Linux.** The kit builds by itself, there's
    nothing else to install. Windows on Arm laptops work too in my testing.
    Free space: two to three times each game's size for each game you
    build, plus a small compiler the first build downloads once (45 MB on
    Linux, 75 MB on Windows). On a Mac there's
    [a script](README.md#building-games-on-a-mac) for it.
  - **the Android app on a phone with 4 GB of memory or more.** With less
    than 8 GB a big game may not build, and on a slower phone a big game
    takes half an hour or more. The app tells you before it starts.
- **Your own games**, dumped from your own console: a `.3ds`/`.cci` or
  a `.cia`, also compressed as `.zcci`/`.zcia`. An encrypted one needs
  your console's `aes_keys.txt` too. Any region works.
- **Updates and mods** for your games, if you want them:
  [more below](#game-updates-and-mods).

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
   - **Precache shaders** has a game's shaders built before you play
     instead of while you play, so it stutters less. More on it
     [below](#precache-shaders).
   - **Build games only** leaves Pocket Native itself out, for a handheld
     or Android app that already has it: copy the folder it makes over the
     one you have.
   - a game's update and mods, if the kit found some.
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

### Game updates and mods

Put a game's update (a `.cia` or `.3ds`) or its mods (folders or `.zip`
files) next to the game, or in a folder beside it like `updates` or
`mods`. The kit and the Android app's Build page list them under the game,
with a box for each. Updates start ticked and get built into the game,
mods don't, and the ones you tick go into its `mods` folder. You can turn
mods on and off later in the game's menu.

DLC doesn't work yet, and an update or DLC can't be built without its
game.

### Precache shaders

A 3DS game's graphics need shaders, small programs for your handheld's
GPU, and building one while you play is what makes a game stutter. With
**Precache shaders** ticked, the kit works out which ones a game needs from
its files and the lists that come with Pocket Native, and your handheld
builds them the first time the game starts. That can take several minutes
on an R36S, but only that once. Some effects may still get built the first
time you see them.

**Share your shaders.** Each game keeps a list of the shaders it needed on
your handheld. Copy the card's `Pocket Native` folder back into the kit's
build folder and run **Rebuild all games** with Precache shaders ticked:
your own games get those shaders ready too, and the kit writes
`Pocket Native/shaders to share/<title id>.txt`. That file holds only GPU
settings, no game data. Send it to me (a GitHub issue or the Discord) and
it goes into the next version, so everyone's first start of that game has
them.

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

Shaders are precached unless you add `--no-precache` (`-NoPrecache`), and
`--game-only` (`-GameOnly`) does what the window's box does. `Update Pocket
Native` and `Rebuild all games` (`.bat` on Windows) are its update and
rebuild.

## 2b. Or build on your phone

1. **Install the app.** Download `pocket-native.apk` under Assets on the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest)
   onto the phone and open it. The first time, Android asks you to allow
   installing apps from your browser or file manager.
2. **Open Build** in the app. It checks the phone first, and says so
   if it's too weak to build or may struggle.
3. **Add console keys** if your games are encrypted.
4. **Choose a folder** with your 3DS games. The folders inside it are
   searched too, and [updates and mods](#game-updates-and-mods) show up
   under their game.
5. Tick the games, leave **Precache shaders** on for less stutter, then
   start. The app builds them one after the other, with a bar for the game
   and one for all of them. You can leave the app: the progress is in the
   notification.

The first build downloads a compiler once. Each game shows up in the
list as soon as it's built, and the build's log is `build.log` beside the
games.

**Built on your phone, playing on a handheld?** Hold a game in the list to
open its page, then **Copy to a handheld or another phone** and pick the
card's ports folder (see [below](#on-a-linux-handheld)). It goes there with
its saves and Pocket Native itself.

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
roms/ports/Pocket Native/Manage Games.sh
roms/ports/Pocket Native/engine/
roms/ports/Pocket Native/games/
roms/ports/Pocket Native/roms/
```

The `.sh` files are what you start, one per game and a few of Pocket
Native's own. `engine` holds the program, `games` the games' builds and
`roms` their ROMs. Playing adds `saves`, and you can add `mods`, `cheats`,
`textures`, `amiibo` and `filters` (see the [README](README.md)). Copy the
folder as it is and don't rename anything in it.

If the games don't show up under Ports (dArkOS lists only what is right
in `ports`, ArkOS needs **Scan Ports folder on boot** for folders), move
only the `.sh` files up one level, into `ports`, and leave the rest in
`Pocket Native`:

```
roms/ports/Pokémon Omega Ruby.sh
roms/ports/Manage Games.sh
roms/ports/Pocket Native/engine/
```

Put the card back, restart the handheld's frontend (EmulationStation on
ArkOS), and your games are under Ports, or Nintendo 3DS on BananaOS.

### On Android

1. **Install the app**, as in [step 2b](#2b-or-build-on-your-phone).
2. **Copy your games over.** Copy the `Pocket Native` folder from the
   kit's build folder onto the device, for example into `Download`
   over USB.
3. **Add them in the app.** On **Games**, tap **Add game**, pick **A folder
   the kit built**, choose that `Pocket Native` folder, tap **Use this
   folder** and **Allow**. The app adds every game it finds in there, so one go
   does them all.

The app keeps its own copy of each game, so you can delete the one you
copied over afterwards.

Uninstalling the app deletes the games and saves it holds, Android
removes an app's folder along with it. To update, install a newer
`.apk` over the old one instead. **Settings > Games and storage** has two
settings for where games go:

- **Keep games in a PocketNative folder** puts them on the device's
  storage, where a file manager can reach them and uninstalling leaves
  them.
- **Storage for new games** picks the SD card or the internal storage, on a
  device with both.

### For frontends and themes

Each game's folder, `games/<title id>/`, also holds what the
3DS HOME Menu shows for it: `icon.png` and `name.txt`, and from the game's
banner `banner.cgfx` (the 3D banner's model and its animations, with
`banner.<region>-<language>.cgfx` where one has its own), `banner.wav` (its
jingle), and `banner.bin` and `banner.bcwav` as the game has them.

## 4. Play

**The first start of each game takes longer.** It shows **Preparing
shaders**, with a bar and the time left, and can take several minutes on a
handheld like the R36S. Let it finish once. B skips it, but then those
shaders get built while you play, and that's when it stutters. After that,
a start should only take a few seconds. An update of Pocket Native may
need to go through it once more.

### On a Linux handheld

The buttons you need right away:

- **A tap of FN** opens the menu and pauses the game. No FN button? Press
  **L3 and R2** together.
- **FN + Start** quits (**L3 + Start** without FN). Save in the game first.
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
  resize it. **Controls opacity** makes them easier to see. New 3DS games
  get a C-stick and ZL/ZR.
- **Hold a game** in the list to open its page: its advanced settings and
  buttons, cheats, mods, amiibo and texture packs, **Import save**,
  **Add to the home screen**, copying it to another device, and deleting
  it.
- **Settings** in the app is for every game: **Display** has the
  orientation, aspect ratio, resolution, smooth scaling, filters and, on a
  handheld with two screens (AYN Thor, RG DS), whether the bottom screen
  goes on the second one. **Device** has the touch controls, the graphics
  API and the GPU driver, and **Games and storage** where games go and
  **Copy game logs to Downloads**, for reports.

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
  Wi-Fi, or with Azahar in a room. More in the
  [README](README.md#the-menu).
- **This game:** cheats, mods, amiibo, and options for that game where it
  has any.
- **Device > Graphics API:** OpenGL ES or Vulkan, from the next start.
  Vulkan may be faster on some devices. If it crashes while a game starts,
  the next start goes back to OpenGL ES by itself.
- **Advanced settings > Most compatible:** for a game that crashes or
  looks wrong, then **Restart game**. If that fixes it, the setting
  that broke it is one of the ones it turned off. It makes games slower, so
  **Reset to defaults** if it doesn't help.

## Updating

Save in your games first: save states from an older version don't load in
a new one. The menu shows which version you're running, at the top.

### On a Linux handheld

Without a PC build:

1. Download `pocket-native-handheld-*version*-aarch64.zip` from the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest)
   and put what's in it in `Pocket Native` on the card. Its `engine` folder
   replaces the old one. If your games' `.sh` files are right in `ports`,
   `Manage Games.sh` goes there too.
2. Your games should run like that already. To get everything new for them,
   open **Manage Games** and pick **Update all**, see
   [step 4](#4-play). Games from before 0.7.2 are better built again on
   the PC.

With the kit on your PC:

1. The kit tells you when a new version is out: click **Update to
   *version*** in its window (or, with the kit as a folder, open `Update
   Pocket Native`). It downloads the new version and builds every game in
   the build folder again from the copies the last build kept, so you don't
   need your game files for it.
2. Copy the `Pocket Native` folder onto the card again, over the old one.
   Only `engine`, `games` and the `.sh` files change, so copying those is
   enough.

### On Android

The app looks for a new version itself and offers to download and install
it (or **Settings > About > Look for an update**). Your games and saves
stay.

- **Games built on the phone:** **Update games** on the **Build** tab
  builds them again with the new version, from their own copies.
- **Games built on the PC:** update the kit as above, then add the rebuilt
  `Pocket Native` folder in the app again. A game added again keeps its
  saves and settings.

### From a version before 0.7.0

The folder layout changed in 0.7.0. The kit, the handheld and the app each
move everything over by themselves: the kit before it builds, a handheld
the first time a game starts. Nothing already in the new place gets
written over, and `migration.txt` in `Pocket Native` lists what moved. If
you had moved everything up out of `Pocket Native` before, copy the new
`Pocket Native` folder in and move only its `.sh` files up.

### If a game has slow spots

A game that ran parts of itself slowly writes down where, in `title.hints`
in its folder in `games`. The next build makes those parts run at full
speed too:

- **Built on the PC:** copy the `Pocket Native` folder from the card back
  over the one in the kit's build folder, then **Rebuild all games** in the
  kit and copy the folder onto the card again.
- **Built on the PC, played on Android:** `title.hints` is in
  `PocketNative/games/<title id>/` with a PocketNative folder, else in
  `Android/data/io.github.pocketnative/files/games/<title id>/`. Copy it
  into the same game's folder in the kit's build folder, **Rebuild all
  games** and add the game in the app again.
- **Built on the phone:** **Update games** does it.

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

**The PC slows to a crawl or the build stops with "Killed".** The PC ran
out of memory while compiling. The kit builds fewer files at once when
memory runs short, so a "Killed" line on its own is fine. If the build
stops even so, or the PC freezes, update the kit, close other programs and
build that game on its own. If that doesn't help, please send the kit's
log.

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
Native` folder the kit made, the one with `games` inside. If a very old kit
built it, update the kit and build the games again.

**A black screen that doesn't go away.** Games built with 0.7.0 or 0.7.1
can do that at a few fps: build the game again with a newer version. If
that's not it, look in the game's `log.txt`. On a Linux handheld, a line
with `could not initialize EGL` means the GPU didn't start for Pocket
Native, please report it.

**A game stutters a lot.** If you skipped **Preparing shaders**, start the
game again and let it finish. If you built it without **Precache shaders**,
build it again with it ticked. Then check that **Advanced settings > Most
compatible** isn't on, it makes a game stop for every new shader.

**A game crashes, freezes or looks wrong.** Try **Advanced settings >
Most compatible** and **Restart game** first. The
[compatibility list](docs/compatibility.md) says what's known for each
game.

**A game that ran well is slow now.** An advanced setting may have been
changed: **Generic lighting** On, for one, is very slow on an R36S.
**Reset to defaults** in **Advanced settings**, then **Restart game**. That
also picks up a game's new defaults after an update.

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
  Downloads** makes a `pocket-native-logs.txt` there, with the last run's
  log too.

Do it soon after the problem, only that game's last two runs are
kept. For a build problem, send `pocket-native-kit-log.txt` from
the kit's build folder, or the app's `build.log`.

A game that works is worth an issue too, it goes on the
[compatibility list](docs/compatibility.md).
