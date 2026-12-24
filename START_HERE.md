# Start here

Pocket Native doesn't come with games. You use your own, and each one gets
rebuilt for your device before you can play it. That only takes a few
seconds for most games.

## What you need

- A Linux handheld from the [list](README.md#handhelds), or an Android phone
  or handheld with Android 11 or newer, 64-bit (almost any from the last few
  years).
- Your own games, dumped from your own console as `.3ds`, `.cci` or `.cia`.
  Compressed ones (`.zcci`, `.zcia`) work too, and so does any region.
- Your console's `aes_keys.txt`, if your games are encrypted.

It's worth checking [which games work](docs/compatibility.md) and
[which systems](README.md#systems) first.

## Pick your way

Find your row and follow its steps, you can skip the others.

| You play on | You build on | Steps |
|---|---|---|
| Linux handheld | the handheld itself | [A](#a-linux-handheld-built-on-the-handheld) |
| Linux handheld | a PC with Windows or Linux | [B](#b-linux-handheld-built-on-a-pc) |
| Linux handheld | a Mac | [C](#c-linux-handheld-built-on-a-mac) |
| Linux handheld | an Android phone | [D](#d-linux-handheld-built-on-a-phone) |
| Android | the phone or handheld itself | [E](#e-android-built-on-the-device) |
| Android | a PC with Windows or Linux | [F](#f-android-built-on-a-pc) |

If you're not sure, take A for a Linux handheld and E for Android.

If you already have Pocket Native, you can go right to
[updating](#updating), [game updates and DLC](#game-updates-and-dlc),
[mods](#mods), [cheats](#cheats),
[your save from another device](#your-save-from-another-device),
[texture packs](#texture-packs) or
[when something goes wrong](#if-something-goes-wrong).

## A. Linux handheld, built on the handheld

1. Download `pocket-native-handheld-*version*-aarch64.zip` from the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest).
   It's under Assets.
2. Put the handheld's SD card in your PC and open its ports folder. It's in a
   different place on each system, [this table](#the-ports-folder) has them
   all.
3. Unzip the download right into the ports folder. You should see these two
   in it now:
   ```
   Pocket Native
   Pocket Native.sh
   ```
   If they ended up in a folder named like the zip, move them out of it.
4. Copy your games into the `3ds` folder next to `ports`, or into `ports`
   itself if you don't have one. Don't put them in folders of their own, they
   won't be found there. If they're encrypted, copy your `aes_keys.txt` there
   too, it's found by itself.
5. Put the card back in the handheld and start it.
6. Open **Pocket Native** under Ports. On BananaOS it's on the Nintendo 3DS
   shelf. If you can't find it, see
   [this](#if-pocket-native-or-your-games-arent-in-the-list).
7. It opens on **Add games** and lists the games it found. Pick them with A,
   or press X for all of them.
8. Press Start and let it finish. It needs 20% battery or a charger, and you
   can stop it with B.
9. Press L1 to go to **Games**, then X on a game to play it.

Mario Kart 7 takes about a minute and a half on my RG DS, most of that is
copying the game. Its shaders come after that and can take longer, but only
once.

Each game also gets its own entry in your list after a restart. If your games
are in another folder, pick it under **ROM folder**. If your card is almost
full, turn off **Keep original ROM**, then your games get moved instead of
copied, which is a lot faster too.

Now go to [your first game](#your-first-game).

## B. Linux handheld, built on a PC

You don't need to install anything else for this, just have about two to
three times your game's size free.

1. Download the kit from the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest).
   It's under Assets: `pocket-native-kit.exe` for Windows, or
   `Pocket_Native_Kit-*version*-x86_64.AppImage` for Linux.
2. Open it. It sets itself up the first time.
   - If Windows says it protected your PC, click **More info**, then **Run
     anyway**.
   - If nothing happens on Linux, right-click the file, open Properties and
     tick "Allow executing file as program".
3. Drop your games on the window, or use **Add games…** or **Find games in a
   folder…**.
4. If your games are encrypted, click **Choose…** next to **Console keys** and
   pick your `aes_keys.txt`.
5. Leave **Precache shaders** ticked, so your games stutter less.
6. Click **Build** and let it finish.
7. Click **Open the build folder**. You should see a `Pocket Native` folder in
   it.
8. Put the handheld's SD card in your PC and copy that whole folder into the
   card's ports folder. It's in a different place on each system,
   [this table](#the-ports-folder) has them all.
9. Put the card back in the handheld and start it.
10. Open your game under Ports. On BananaOS it's on the Nintendo 3DS shelf. If
    you can't find it, see
    [this](#if-pocket-native-or-your-games-arent-in-the-list).

To add more games later, just do the same again and copy the folder over the
one on the card.

Now go to [your first game](#your-first-game).

## C. Linux handheld, built on a Mac

There's no kit window for macOS yet, but you can do it in Terminal. I don't
have a Mac, but people have built games this way on Apple Silicon, so it
should work.

1. Install Rust from [rustup.rs](https://rustup.rs).
2. Open Terminal and get Pocket Native:
   ```bash
   git clone https://github.com/whovian64/pocket-native
   cd pocket-native
   ```
3. Build your game, with the path to your own file:
   ```bash
   bash scripts/build.sh path/to/game.3ds
   ```
   If it's encrypted, add `--keys path/to/aes_keys.txt` at the end. The first
   time takes a few minutes longer.
4. Put the handheld's SD card in your Mac and copy the whole
   `build/Pocket Native` folder into the card's ports folder. It's in a
   different place on each system, [this table](#the-ports-folder) has them
   all.
5. Put the card back in the handheld and start it.
6. Open your game under Ports. On BananaOS it's on the Nintendo 3DS shelf.

If a game can't be built this way, it's tried again in Docker Desktop if you
have it running. If it still doesn't work, please
[open an issue](https://github.com/whovian64/pocket-native/issues) with what
Terminal says.

Now go to [your first game](#your-first-game).

## D. Linux handheld, built on a phone

You need a card reader for your phone for this one.

1. Build your games on the phone with steps 1 to 8 of
   [E](#e-android-built-on-the-device).
2. Connect the handheld's SD card to the phone.
3. In the app, hold a game to open its page.
4. Tap **Copy to a handheld or another phone**, then **Pick a folder**.
5. Pick the card's ports folder. It's in a different place on each system,
   [this table](#the-ports-folder) has them all. The game's save gets copied
   too.
6. Do the same for your other games, then put the card back in the handheld
   and start it.
7. Open your game under Ports. On BananaOS it's on the Nintendo 3DS shelf.

Now go to [your first game](#your-first-game).

## E. Android, built on the device

1. On your phone, download `pocket-native.apk` from the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest).
   It's under Assets.
2. Open it and install it. Android asks you to allow installing apps from your
   browser or file manager the first time.
3. Put your games in a folder on the phone, like `Download/3ds`. Folders in it
   are fine too.
4. Open Pocket Native and tap **Build**.
5. If your games are encrypted, tap **Add console keys** and pick your
   `aes_keys.txt`.
6. Tap **Choose a folder**, pick the one with your games, then tap **Use this
   folder** and **Allow**.
7. Tick your games, or tap **Select all**. Leave **Precache shaders** on, so
   they stutter less.
8. Tap **Start** and let it finish. You can leave the app, the notification
   shows how far it is.
9. Go back to **Games** and tap your game.

Now go to [your first game](#your-first-game).

## F. Android, built on a PC

1. Build your games on the PC with steps 1 to 7 of
   [B](#b-linux-handheld-built-on-a-pc).
2. Copy the `Pocket Native` folder onto the phone over USB, `Download` is
   fine.
3. Install the app with steps 1 and 2 of
   [E](#e-android-built-on-the-device).
4. Open Pocket Native and tap **Add game** under **Games**.
5. Tap **A folder the kit built** and pick the `Pocket Native` folder, then tap
   **Use this folder** and **Allow**. It adds every game in it.
6. Tap your game.

The app makes its own copy, so you can delete the folder from `Download`
after.

Now go to [your first game](#your-first-game).

## The ports folder

| System | Folder on the card |
|---|---|
| ArkOS, ArkOS4Clones, dArkOS, dArkOSRE | `roms/ports`, or `roms2/ports` with two cards |
| Knulli | `roms/ports` on the SHARE partition |
| muOS | `ROMS/Ports` |
| ROCKNIX | `roms/ports` on the GAMES partition (`/storage/roms/ports`) |
| BananaOS | `roms/3ds`, the 3DS shelf. Your game files go there too |

Don't rename anything in `Pocket Native`. If you want to know what's in it,
the [README](README.md#what-goes-where) has a list.

### If Pocket Native or your games aren't in the list

1. Restart the handheld. New games only show up after that.
2. Check that `Pocket Native` is right in the ports folder, not in another
   folder in it.
3. On ArkOS, turn on **Scan Ports folder on boot** (Start > UI Settings). It's
   off by default.
4. Some systems, like dArkOS, only list what's right in the ports folder. Move
   the `.sh` files out of `Pocket Native` into the ports folder and leave the
   rest where it is:
   ```
   ports/Pokémon Omega Ruby.sh
   ports/Pocket Native.sh
   ports/Pocket Native/engine/
   ports/Pocket Native/games/
   ```

## Your first game

The first time you start a game, it shows "Preparing shaders" and the time
left. That can take several minutes on a handheld like the R36S. Let it finish
once. If you skip it, those shaders get built while you play, and that's when
it stutters. It may come up again after an update.

On a Linux handheld:

- Tap FN to pause and open the menu, or press L3 and R2 together if you don't
  have an FN button.
- FN + Start quits (L3 + Start without FN). Save in the game first.
- The right stick moves a cursor on the bottom screen and R2 taps. If you only
  have one stick, set it under **Controls > Sticks > Left stick > Touch
  cursor**.

On Android:

- Tap **Menu** on the screen or use your back button to open the menu.
- The touch controls hide while you use a gamepad and come back when you touch
  the screen.
- You can add, remove, move and resize them under **Device > Edit touch
  controls**.

All the controls are in the [README](README.md#controls).

A few settings to play around with:

- **Settings > Speed > Frame cap** is 60 fps by default, or 30 on small
  handhelds like the R36S.
- **Settings > Resolution** has 0.5x and 0.75x for games that are slow at 1x.
- **Settings > Layout** has both screens, one big screen, side by side and
  more.
- **Advanced settings > Most compatible** might help if a game crashes or looks
  wrong. Pick **Restart game** after. It makes games a lot slower, so use
  **Reset to defaults** if it doesn't help.

The [README](README.md#the-menu) has the rest.

## The app

On a Linux handheld, **Pocket Native** is in the list next to your games. L1
and R1 switch between its pages:

- **Games** has your games. X plays one, A opens its page with its settings,
  cheats, button mapping, mods, texture pack, **Import save** and **Remove**.
  Removing a game keeps its saves unless you pick those too.
- **Add games** builds new ones.
- **Settings** are for every game.

On Android, tap a game under **Games** to play it, or hold it to open its page
with its settings, buttons, cheats, mods, amiibo, texture pack, **Import
save**, **Add to the home screen** and **Delete**. **Settings** are for every
game.

If you uninstall the Android app, your games and saves are deleted with it. To
keep them, turn on **Settings > Games and storage > Keep games in a
PocketNative folder**.

## Updating

It's the same steps from any version, even a very old one. Your games and
saves get moved to where they belong by themselves, and `migration.txt` in
`Pocket Native` lists what was moved.

Save in your games first, save states from an older version don't load in a
new one.

### Linux handheld, built on the handheld

1. Download `pocket-native-handheld-*version*-aarch64.zip` from the
   [latest release](https://github.com/whovian64/pocket-native/releases/latest).
2. Put the card in your PC and unzip it right into the
   [ports folder](#the-ports-folder), over what's there.
3. Put the card back in the handheld, start it and open **Pocket Native**.
   Your games should still run.
4. Pick **Update all** under **Games**, so they get everything that's new. It
   needs 20% battery or a charger.

### Linux handheld, built on a PC

1. Open the kit and click **Update to *version***. It builds your games again
   too, you don't need the game files for that.
2. Click **Open the build folder**.
3. Put the card in your PC and copy the `Pocket Native` folder into the
   [ports folder](#the-ports-folder), over the old one. Your saves stay.
4. Put the card back in the handheld and play.

### Linux handheld, built on a Mac

1. Open Terminal in the `pocket-native` folder and run `git pull`.
2. Build your games again and copy the folder over, with steps 3 to 6 of
   [C](#c-linux-handheld-built-on-a-mac).

### Linux handheld, built on a phone

1. Update the app and your games on the phone with the steps for Android
   below.
2. Copy the games to the card again, with steps 2 to 7 of
   [D](#d-linux-handheld-built-on-a-phone).

### Android

1. Open the app. It tells you when there's a new version, or you can check
   under **Settings > About > Look for an update**.
2. Tap **Update** and install it. Your games and saves stay.
3. Update your games too:
   - If you built them on the phone, tap **Build**, then **Update games**, tick
     them and tap **Start**.
   - If you built them on a PC, update the kit like above, then add the
     `Pocket Native` folder again with steps 2 to 5 of
     [F](#f-android-built-on-a-pc).

You can also install a newer `.apk` over the old one. Don't uninstall the old
one first, that deletes your games and saves.

## Adding more to your games

### Game updates and DLC

They get built into the game, so you need the game file too. This works on a
PC, on a phone and right on the handheld.

1. Put the update (`.cia` or `.3ds`) or DLC (`.cia`) next to the game. Folders
   called `updates` and `dlc` next to it work too. If they're encrypted, your
   `aes_keys.txt` goes there as well.
2. Build the game:
   - On a Linux handheld, add the game under **Add games**, they go in with it.
     If the game is already there, press A on it under **Games** and pick
     **Build again**.
   - In the kit, add the game. They show up under it, already ticked.
   - In the Android app, choose the folder on the **Build** page. They show up
     under the game, already ticked.
3. If you built it on another device, copy it over like before. Your saves
   stay.

DLC is new and might not work in every game. If it doesn't, please send your
log.txt!

### Mods

- On a Linux handheld, copy the mod's folder onto the card, unzipped. In
  **Pocket Native**, press A on the game, go to **Mods > Import mod**, open the
  mod's folder and pick **Use this folder**.
- On Android, hold the game and tap **Import mod**.
- In the kit or the Android app, you can also put the mod (a folder or a
  `.zip`) next to the game or in a folder called `mods` next to it, and tick it
  under the game when you build it.

You can turn them on and off under **Mods**. The [README](README.md#the-menu)
says what kinds work.

### Cheats

- On a Linux handheld, copy Citra's or Azahar's cheat file to
  `Pocket Native/cheats/<title id>.txt` on the card. In **Pocket Native**,
  press A on the game and turn them on under **Cheats**. You can also type them
  in there with **Add cheats**.
- On Android, hold the game and tap **Import cheats**, or **Add cheats** to
  type them in.

### Your save from another device

You need the save as a folder from Checkpoint, JKSM or Citra.

1. Start the game once in Pocket Native, save in it and quit.
2. Copy the save's folder onto the card or your phone.
3. Import it:
   - On a Linux handheld, press A on the game in **Pocket Native**, pick
     **Import save**, open the folder and pick **Use this folder**.
   - On Android, hold the game, tap **Import save** and pick the folder.
4. Start the game, your save should be there.

The save you had before is kept too.

### Texture packs

Citra's and Azahar's packs with PNG files work.

- On a Linux handheld, copy the pack's folder onto the card. In **Pocket
  Native**, press A on the game, pick **Texture pack**, open the folder and
  pick **Use this folder**.
- On Android, hold the game and tap **Import texture pack**.

### Precache shaders

Games stutter when a shader gets built while you play. With **Precache
shaders** on, they get built before that instead. It can take several minutes
on an R36S, but only once. A few may still get built while you play.

You can also help games stutter less for everyone:

1. Play a game for a while, then copy the card's `Pocket Native` folder back
   into the kit's build folder.
2. Click **Rebuild all games** in the kit with **Precache shaders** ticked.
3. Send me `Pocket Native/shaders to share/<title id>.txt` in a GitHub issue or
   on the Discord, and I'll put it in the next version. There's no game data in
   it.

### If a game has slow spots

Some parts of a game may run slower than the rest. Building it again after you
played it should fix those:

- If you built it on the handheld, press A on the game in **Pocket Native** and
  pick **Build again**.
- If you built it on your phone, use **Update games** on the **Build** page.
- If you built it on a PC for a handheld, copy the card's `Pocket Native` folder
  back over the one in the kit's build folder, click **Rebuild all games** and
  copy it onto the card again.
- If you built it on a PC for Android, copy `title.hints` from
  `PocketNative/games/<title id>/` (or
  `Android/data/io.github.pocketnative/files/games/<title id>/`) into the same
  game's folder in the kit's build folder, click **Rebuild all games** and add
  the game in the app again.

## More about the kit

- **Build games only** leaves Pocket Native itself out, if your handheld or
  phone already has it. Copy the folder it makes over the one you have.
- **Use the C compiler** builds a game the older way. That takes a few minutes
  or longer, but you can try it if a game doesn't run right. The kit also does
  it by itself for games that need it.
- **Build into** is where your games go. It's `C:\Users\<you>\Pocket Native` on
  Windows and `~/Pocket Native` on Linux unless you change it.
- Each game shows what the [compatibility list](docs/compatibility.md) says
  about it.

### The kit as a folder

For scripts or a terminal, download **pocket-native-kit-*version*.zip**
under Assets instead and unzip it somewhere: the folder you get is the kit,
with the same program in it (`pocket-native-kit.exe` or `pocket-native-kit`)
and the scripts beside it. It builds into the `build` folder inside it.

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

## If something goes wrong

### Starting a game

**It isn't in the list.** Try
[these steps](#if-pocket-native-or-your-games-arent-in-the-list).

**It's in the list but won't start.** Some files probably didn't copy right.
Delete `engine`, `games` and `roms` in `Pocket Native`, but keep `saves`,
then copy the whole folder again. If the game's `log.txt` says that a file
in `engine` is damaged, copying only the `engine` folder again is enough.

If you copied the folder over USB on ROCKNIX, copy `Fix-Pocket-Native.sh`
from the [release](https://github.com/whovian64/pocket-native/releases) next
to the games' `.sh` files, update your game list and start it once from
Ports. It goes right back to the menu, then your games should start. Games
built with 0.7.2 or newer don't need it.

**A black screen that doesn't go away.** Games built with 0.7.0 or 0.7.1 can
do this. Build the game again with a newer version. If that doesn't help,
please send your log.txt!

**It crashes while its shaders build.** This happens in some games on the
RX6H. Start the game again, it leaves that shader out the next time. Please
send your log.txt from the first time!

**The Android app says there's no game there.** Pick the `Pocket Native`
folder the kit made, the one with `games` inside. If a very old kit built
it, update the kit and build the games again.

### Playing

**A game stutters a lot.** If you skipped **Preparing shaders**, start the
game again and let it finish. If you built it without **Precache shaders**,
build it again with it ticked. Also check that **Advanced settings > Most
compatible** isn't on.

**A game crashes, freezes or looks wrong.** Try **Advanced settings > Most
compatible** and **Restart game** first. The
[compatibility list](docs/compatibility.md) says what's known for each game.

**A game that ran well is slow now.** Use **Reset to defaults** in
**Advanced settings**, then **Restart game**. It's also worth doing after an
update.

**Pokémon says an imported save is corrupted.** The game's own files are
missing next to it. Start the game, save in it and quit, then import the save
again with [these steps](#your-save-from-another-device). When you back up a
Pocket Native save, copy the whole `saves/<title id>/user` folder.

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
  on its own), works too, as does a game you build that carries them (Animal
  Crossing: New Leaf does).

Without them, Miis get an open-source placeholder head with no face. After
adding them, run **Rebuild all games** and copy the folder onto the card
again. This may not work in every game. The game's log says which head it
used, so if your Miis look wrong, please send your log.txt!

### Building

**It says the game is encrypted.** Give it your console's `aes_keys.txt` and
build again, or decrypt the dump first (GodMode9: Decrypt file). An eShop
game's `.cia` is encrypted with its title key too: that needs the full
`aes_keys.txt`, with the `slot0x3DKeyX` and `common0` lines.

**It says your aes_keys.txt has no line for a key.** Your aes_keys.txt is
missing keys. It needs a `generator=` line and a `slot0x2CKeyX=` line, and
newer games need `slot0x25KeyX`, `slot0x18KeyX` or `slot0x1BKeyX` too. Dump
it from your console again, or decrypt the game first (GodMode9: Decrypt
file) and build it without keys.

**The handheld says "Not enough memory" or "Too big, update on a PC".**
Build that game with [the kit](#b-linux-handheld-built-on-a-pc) or on a
phone instead.

**A build in the kit fails or crashes.** Please send me
`pocket-native-kit-log.txt` from the build folder. A game that won't build is
also tried in Docker or Podman if you have one of them running.

**The PC slows to a crawl or the build stops with "Killed".** The PC ran out
of memory. A "Killed" line on its own is fine, the kit tries that part again.
If the build stops or the PC freezes, close other programs and build that
game on its own. If that doesn't help, please send the kit's log.

**PowerShell says `build.ps1` is not digitally signed.** PowerShell won't run
scripts from the internet when started straight from it. Use the kit's
window or `Build a game.bat`, or start the script with
`-ExecutionPolicy Bypass` as in [The kit as a folder](#the-kit-as-a-folder).

**The update can't reach GitHub.** Check the connection and try again, or
download the new version by hand.

## Reporting a problem

Open an [issue](https://github.com/whovian64/pocket-native/issues) or ask
on the [Discord](https://discord.gg/fZ7Q9hmWCd), and say:

- the device and the system on it (ArkOS, Knulli, muOS, Android ...)
- the game, and which region
- the Pocket Native version, from the top of the menu
- what happened, and where in the game

and attach the game's log:

- **Linux handheld:** open **Pocket Native** and pick **Settings > Storage >
  Save report**. It makes a `report.txt` in the `Pocket Native` folder on the
  card. The game's own menu has it too, under **Advanced settings**. If the
  app doesn't open, send `Pocket Native/saves/<title id>/log.txt`.
- **Android:** **Settings > Games and storage > Copy game logs to
  Downloads** makes a `pocket-native-logs.txt` there.
- **A build problem:** send `pocket-native-kit-log.txt` from the kit's build
  folder, or the app's `build.log`.

Do it soon after the problem, only that game's last two runs are kept.

A game that works is worth an issue too, it goes on the
[compatibility list](docs/compatibility.md).

## For frontends and themes

Each game's folder, `games/<title id>/`, also holds what the
3DS HOME Menu shows for it: `icon.png` and `name.txt`, and from the game's
banner `banner.cgfx` (the 3D banner's model and its animations, with
`banner.<region>-<language>.cgfx` where one has its own), `banner.wav` (its
jingle), and `banner.bin` and `banner.bcwav` as the game has them.
