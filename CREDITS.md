# Credits

## Zakuro and 3dsrecomp

Pocket Native is a fork of [Zakuro](https://github.com/fearkov/zakuro), the
3DS emulator, and [3dsrecomp](https://github.com/fearkov/3dsrecomp), its
ahead-of-time recompiler, both by **fearkov** under the MIT license. The
emulator in `engine/` and the recompiler in `recompiler/` are their work.
This fork changed and added to them, but the CPU, the OS services, the file
systems, the PICA200 emulation and the recompiler itself all come from
upstream.

This fork started from the repository that put the two together,
[WINDROID-EMU/3dsrecomp](https://github.com/WINDROID-EMU/3dsrecomp), by
**genrogamer**.

## Android

The Android port started from **gopnikcosmoslav2077**'s work in
[#8](https://github.com/whovian64/pocket-native/pull/8): the renderer drawing
into an Android window and onto a second display, touch, AAudio sound and the
first APK build.

## Contributors

Code from these people is in Pocket Native, through their commits and
pull requests:

- **gopnikcosmoslav2077**: the Android port ([#8](https://github.com/whovian64/pocket-native/pull/8)),
  the profiler, hint and shader diagnostics ([#7](https://github.com/whovian64/pocket-native/pull/7)),
  and faster shader building on first runs ([#42](https://github.com/whovian64/pocket-native/pull/42))
- **AeolusUX**: the RG52 Mini's stick and screen rotation, the RK3566
  right stick and profile names ([#31](https://github.com/whovian64/pocket-native/pull/31)),
  the battery on Knulli, the Pokémon profiles ([#9](https://github.com/whovian64/pocket-native/pull/9)),
  README fixes ([#13](https://github.com/whovian64/pocket-native/pull/13)),
  the Windows kit's icon ([#138](https://github.com/whovian64/pocket-native/pull/138))
  and test builds for pull requests ([#139](https://github.com/whovian64/pocket-native/pull/139))
- **iArti**: the RG DS under ROCKNIX, both panels, both touch screens and
  its pad ([#17](https://github.com/whovian64/pocket-native/pull/17)),
  every toggle shown in the advanced settings ([#16](https://github.com/whovian64/pocket-native/pull/16))
  and the tables buffer bound from the start ([#28](https://github.com/whovian64/pocket-native/pull/28))
- **Sekyleky**: the New 3DS system modes' memory ([#33](https://github.com/whovian64/pocket-native/pull/33)),
  Stretch filling both displays on two-screen handhelds ([#32](https://github.com/whovian64/pocket-native/pull/32))
  the device's motion sensors on Android ([#53](https://github.com/whovian64/pocket-native/pull/53))
  and texture packs ([#52](https://github.com/whovian64/pocket-native/pull/52))
- **kxn203**: game profiles ([#3](https://github.com/whovian64/pocket-native/pull/3), [#97](https://github.com/whovian64/pocket-native/pull/97))
  the script that rebuilds every game built before ([#34](https://github.com/whovian64/pocket-native/pull/34))
  and Bravely Default's real-time GPU ([#67](https://github.com/whovian64/pocket-native/pull/67))
- **Kvn0l**: the Monster Hunter 4 Ultimate profile
- **peuic**: the Miyoo Flip under spruceOS ([#27](https://github.com/whovian64/pocket-native/pull/27))
- **sabogalc**: Z3DS-compressed `.zcci` games ([#29](https://github.com/whovian64/pocket-native/pull/29))
- **trbocode**: the muOS controls fix ([#5](https://github.com/whovian64/pocket-native/pull/5))
- **kadeshar**: the DSP filter fix that keeps PCM sound from going silent ([#37](https://github.com/whovian64/pocket-native/pull/37))
- **ecer96**: culling that leaves a mesh drawn more than once alone,
  which made Super Mario 3D Land's coins and blocks flicker
- **birgitzprinz**: the RG351P/M's OSH PB pad ([#45](https://github.com/whovian64/pocket-native/pull/45))
- **AleWiccan**: TrimUI handhelds on their stock firmware's PowerVR driver ([#70](https://github.com/whovian64/pocket-native/pull/70))
- **buffgwen**: nuubOS's Wayland window ([#82](https://github.com/whovian64/pocket-native/pull/82))
- **Marlos001**: homebrew saves on the SD card ([#78](https://github.com/whovian64/pocket-native/pull/78))
  vertex buffers kept alive through index uploads ([#87](https://github.com/whovian64/pocket-native/pull/87)),
  stale textures from overlapping rows ([#79](https://github.com/whovian64/pocket-native/pull/79)),
  Mario Kart 7's Time Trials ghosts ([#116](https://github.com/whovian64/pocket-native/pull/116))
  the guides to restoring a Pokémon save and Emerald 3DS's map tiles ([#117](https://github.com/whovian64/pocket-native/pull/117), [#118](https://github.com/whovian64/pocket-native/pull/118)),
  and textures and files read with less copying
- **itsaldrincr**: games translated with no compiler ([#178](https://github.com/whovian64/pocket-native/pull/178)),
  also while they run ([#179](https://github.com/whovian64/pocket-native/pull/179)),
  and small files written off the game's thread ([#177](https://github.com/whovian64/pocket-native/pull/177))
- **lavilao**: games reading their DLC
- **jacob-sl**: draws merged on Panfrost handhelds ([#151](https://github.com/whovian64/pocket-native/pull/151)),
  less memory used there ([#150](https://github.com/whovian64/pocket-native/pull/150)),
  right eye skipping that lasts a whole session ([#153](https://github.com/whovian64/pocket-native/pull/153)),
  Mario Kart 7's lens flare without reading back the whole depth buffer ([#154](https://github.com/whovian64/pocket-native/pull/154)),
  copies and depth reads that stay small and on the GPU at 2x ([#165](https://github.com/whovian64/pocket-native/pull/165), [#166](https://github.com/whovian64/pocket-native/pull/166)),
  screens found again after a cropped copy ([#167](https://github.com/whovian64/pocket-native/pull/167)),
  no waiting on the GPU to drop shaders that aren't there ([#168](https://github.com/whovian64/pocket-native/pull/168)),
  a toggle for lighter upscaling in games with anti-aliasing ([#169](https://github.com/whovian64/pocket-native/pull/169))
  and lighter Vulkan drawing on Mali ([#171](https://github.com/whovian64/pocket-native/pull/171))

## Menu font

The menu uses [M PLUS Rounded 1c](https://fonts.google.com/specimen/M+PLUS+Rounded+1c),
Copyright 2016 The Rounded M+ Project Authors, under the SIL Open Font
License 1.1 ([assets/fonts/OFL.txt](assets/fonts/OFL.txt)). It is baked
into `assets/fonts/menu.font` by `tools/bake_font.py`.

## Android launcher fonts

The Android app's launcher uses [IBM Plex Sans](https://github.com/IBM/plex),
Copyright 2017 IBM Corp. with Reserved Font Name "Plex", cut down and so
named Launcher Sans here,
[Barlow Semi Condensed](https://fonts.google.com/specimen/Barlow+Semi+Condensed),
Copyright 2017 The Barlow Project Authors, and
[JetBrains Mono](https://fonts.google.com/specimen/JetBrains+Mono), Copyright
2020 The JetBrains Mono Project Authors, all under the SIL Open Font License
1.1 ([assets/fonts/OFL.txt](assets/fonts/OFL.txt)). Their Latin and Latin
Extended letters are in `android/app/res/font`.

## System font

Games that use the 3DS's shared system font get the open-source replacement
made by [citra_system_archives](https://github.com/B3n30/citra_system_archives)
by **B3n30** (GPL-2.0), as kept in [Azahar](https://github.com/azahar-emu/azahar).
It is drawn from [Montserrat](https://github.com/JulietaUla/Montserrat) (SIL
Open Font License 1.1) and [GNU Unifont](https://unifoundry.com/unifont/)
(GPL-2.0-or-later with the GNU font embedding exception). It's not part of
this repository: the kit and the handheld's tools come with it, made from
Azahar's file by `tools/make_shared_font.py`, with its license in
`tools/LICENSES.txt`.

## Rust crates

The program is built from about seventy crates from crates.io, nearly all
under MIT, Apache-2.0 or similar permissive licenses. The AAC decoder,
[Symphonia](https://github.com/pdeljanov/Symphonia), is under MPL-2.0 and
used unmodified. Every build writes the full list with each crate's license
text to `THIRD_PARTY_LICENSES.txt` (`tools/third_party.py`).

## Compatibility notes

Which games need the right eye's picture drawn, and which need the PICA's
own multiplication, come from the compatibility lists of
[Azahar](https://github.com/azahar-emu/azahar). Their profiles in `titles/`
turn the matching switch off.
