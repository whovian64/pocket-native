# Game compatibility

What's known about each game so far. It's early days, so most entries
come from a short run on a PC or from one tester's report, and a game
that isn't listed hasn't been tried by anyone yet.

Tried a game? Please [open an issue](https://github.com/whovian64/pocket-native/issues)
whether it works or not, with your handheld, its system, the game's
region and the Pocket Native version from the top of the menu.

## How to read it

| Status | Means |
|---|---|
| **Plays well** | Plays like on the console, at or close to full speed |
| **Playable** | You can play it, with slowdowns or small glitches |
| **Slow** | Gets into the game, but too slow to enjoy yet |
| **Starts** | Gets through its intro or menus, the game itself not tried yet |
| **Broken** | Crashes or black screens before the game |

Where each was tried:

- **R36S**: played or measured on an R36S with ArkOS.
- **R36S sim**: speed measured on a PC held to the R36S's CPU and GPU.
- **PC**: the current version ran the game for about a minute and a
  half of game time on a PC, pressing buttons, with no errors. That
  says the game boots and draws right, not how fast a handheld runs it.
- **Reported**: a tester's report, with their handheld and version.
  Many of these are from 0.2 and earlier, and plenty has been fixed
  since.

The first start of every game is slow while it builds its shaders. That
isn't counted against any game here.

Several games below crashed in the Mali driver's own shader compiler on
an RX6H. From 0.5.0 such a crash names the shader in the game's
`log.txt`, and the next start leaves it out and gets past it.

## Games

| Game | Status | Tried on | Notes |
|---|---|---|---|
| 2048 | Plays well | Reported: RG CubeXX (knulli), 0.6 and 0.6.7 tests | 30 fps, or 60 with the cap at 60. One of its two pictures flickered or went black on the 0.6.7 tests, which should be fixed in 0.6.7. If it isn't, **Skip right eye** off should do it |
| 6180 the Moon | Slow | Reported: H700 (knulli), 0.6 test | Mostly above 25 fps in play, with dips to 15 to 20 and the level select at 10 fps with stuttering sound. The bottom screen disappears and comes back now and then. The same in New 3DS mode |
| 80's Overdrive | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Aero Porter | Plays well | Reported: RG CubeXX (knulli), 0.6 tests | 60 fps with the cap at 60. The splash video runs at about 15 fps with its sound fine. Its profile turns on **Real-time GPU**, without which the video flickers at 60 |
| Alien on the Run | Playable | Reported: H700 (knulli), 0.6 test | In the low 20s fps. Some things looked wrong with Speed hacks on, fine with them off |
| Andro Dunos II | Starts | Reported: H700 (muOS), 0.4.6 | Full speed for the half minute its log covers, European version |
| The Angry Video Game Nerd Adventures | Plays well | Reported: H700 (knulli), 0.6 test | 30 fps with no problems |
| Animal Crossing: New Leaf | Playable | R36S, PC, reported: RG DS (Android), 0.4.6 | Tuned on the US version. A steady 30 fps on the RG DS, where its own bottom screen used to show the game's bottom screen at half the rate, fixed now. The first visit to town takes a few minutes building shaders. One report of things no longer drawing after a long session on a Mali-G31 handheld is being looked into. A rock solid 30 fps on an H700 under knulli on the 0.6 test |
| Ace Combat: Assault Horizon Legacy | Slow | Reported: RG CubeXX (knulli), 0.6.7 test | About 8 fps in play on the test. It should be faster in 0.6.7, which hasn't been tried yet |
| Apollo Justice: Ace Attorney | Playable | Reported: H700 (knulli), 0.6 test, RG CubeXX (knulli), 0.6.7 test | Close to 30 fps on the 0.6.7 test, its intro videos too, which ran at about 5 before. Some transitions still flash white |
| Art of Balance TOUCH! | Slow | Reported: H700 (knulli), 0.6 test, RG CubeXX (knulli), 0.6.7 test | 10 to 15 fps in play, with choppy sound. Its reflection showed the top of the screen on the 0.6.7 test, which should be fixed in 0.6.7 |
| Attack of the Friday Monsters! A Tokyo Tale | Plays well | Reported: RG CubeXX (knulli), 0.6 tests | 60 fps. The splash video runs at about 15 fps with its sound fine. A train in the distance came and went with **Hide scenery out of view** on |
| Azure Striker Gunvolt: Striker Pack | Plays well | Reported: RX6H, 0.2, H700 (knulli), 0.6 test | Full speed on an H700 on the 0.6 test through the first game's first level and its boss, menus included. Skipped frames in the game select menu on 0.2 |
| Banana Bliss: Jungle Puzzles | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| The Battle Cats POP! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| Ben 10: Omniverse 2 | Slow | Reported: RG DS (Android), 0.4.6 | Doesn't run well, textures flicker all the time |
| Blaster Master Zero | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Bloodstained: Curse of the Moon | Slow | Reported: H700 (knulli), 0.6 test | 12 fps in play, with choppy sound |
| BoxBoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed through the first world |
| BoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test, H700 (muOS), 0.6.5 | Full speed through the first world |
| Bravely Default | Starts | Reported: RX6H, 0.2 | Sometimes crashed at the title on 0.2.0, got past the opening on a later version. Its intro videos ran at about 6 fps on an H700 on the 0.6 test, the game itself at full speed on an RK3326 handheld once its shaders were built |
| Bye-Bye BoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed through the first six levels. Finds the first two games' saves, as on the console |
| Captain Toad: Treasure Tracker | Slow | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 10 to 15 fps in play on the 0.6.7 test. 4 to 8 fps with choppy sound on the 0.6 test, on a first run while its shaders built |
| Cave Story 3D | Playable | Reported: RG CubeXX, 0.6.7 test | Flickered, and shot blocks stayed up for a few seconds, both gone with **Skip right eye** and **Speed hacks** off, which it now starts with. Slow in the first town, some flicker in the flower area |
| Chicken Wiggle | Starts | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | Runs at full speed but shows only the backgrounds: the main character and most of the game are missing, still on the 0.6.7 test |
| Corpse Party | Playable | Reported: H700 (knulli), 0.6 test | The opening runs at 8 to 9 fps with choppy sound, the game decoding its video on the CPU, then it plays at full speed |
| Crashmo | Plays well | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 60 fps throughout on the 0.6.7 test. The levels ran at 12 to 20 fps on the 0.6 test |
| Crimson Shroud | Playable | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 55 fps and up in play on the 0.6.7 test, the opening video and menu at 25 to 26 |
| Cursed Castilla | Plays well | Reported: RG CubeXX, 0.6.7 test | 55 to 60 fps |
| Donkey Kong Country Returns 3D | Playable | Reported: RX6H, 0.4.6, RG CubeXX, 0.4.7, H700 (muOS), 0.6.5 | Keeps up full speed by skipping pictures, about 20 a second on the RG CubeXX. Crashed once in the Mali driver's shader compiler on the RX6H. On 0.6.5 an H700 plays it a little choppy, with small glitches now and then |
| Dragon Ball Z: Extreme Butoden | Playable | Reported: H700 (muOS), 0.4.7 | 95% speed on average in a tester's log |
| Dragon Fantasy: The Black Tome of Ice | Plays well | Reported: RG CubeXX, 0.6.5 | 60 fps, battles included, with **Real-time GPU** on |
| Dragon Quest Monsters: Joker 3 | Playable | Reported: RG CubeXX, 0.6.5 | About 30 fps in play, the opening videos 20 to 30 fps |
| Etrian Odyssey Untold | Playable | Reported: RG DS (Android), 0.5.0 | Full speed and 60 fps on the first floor, its videos close to full speed. Menus, portraits and some text flicker every few seconds |
| Fantasy Life | Playable | Reported: RG DS (ROCKNIX), 0.5.0, RG CubeXX, 0.6.6 | Full speed through a 48-minute log on the RG DS, dipping only while its shaders built. On the RG CubeXX 60 fps indoors and about 30 outdoors. The colours to pick from in the character maker show as white squares, and a few glitches went away with **Speed hacks** off |
| Final Fantasy Explorers | Plays well | Reported: RG DS (ROCKNIX), 0.5.0 | Full speed through a 6-minute log once its first shaders built |
| Fire Emblem: Awakening | Starts | PC | Plays through the avatar maker into the prologue battle, with the map's sprites fine. If it stutters, try **Frame skip** off in the advanced settings |
| Fire Emblem Echoes: Shadows of Valentia | Slow | Reported: RG CubeXX, 0.6.6 | The opening video about 10 fps and the splash screen about 5 fps, both with choppy sound. Not played further |
| Fire Emblem Fates | Slow | Reported: Logitech G Cloud (Android), 0.4.0, 0.4.6 | US Special Edition. Plays without crashing, battles and cutscenes at 10 to 15 fps. From chapter 2 most character sprites on the map show as grey boxes, still on 0.4.6. Didn't start with **Most compatible** on. On 0.6.6 on an RG CubeXX the menus run at 60 fps with **Speed hacks** off (they flicker with them on), the opening video about 14 fps and the character maker about 8 fps |
| Fluidity: Spin Cycle | Playable | Reported: RG CubeXX, 0.6.6 | Close to 60 fps through the first level, its videos about 14 fps with small sound skips. Tilting is L2 and the right stick |
| Fractured Soul | Broken | Reported: RG CubeXX, 0.6.6 | Stays on "Accessing save game data..." |
| Futuridium EP Deluxe | Slow | Reported: RG CubeXX, 0.6.6 | About 15 fps in play with choppy sound. Parts of it ran interpreted, rebuilding with its title.hints may help |
| Go! Go! Kokopolo 3D: Space Recipe for Disaster | Plays well | Reported: RG CubeXX, 0.6.6 | 60 fps through the tutorial and the opening videos |
| Go! Go! Kokopolo: Harmonious Forest Revenge | Broken | Reported: RG CubeXX, 0.6.6 | A black screen with sound. Parts of it ran interpreted, rebuilding with its title.hints may help |
| Gotta Protectors | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | A steady 60 fps on the default settings. It asks you to blow into the microphone at the start, which START skips |
| Gunman Clive | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | A steady 60 fps through the first three levels on the default settings |
| Gunman Clive 2 | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | A steady 60 fps through most of the first level |
| Gurumin 3D: A Monstrous Adventure | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps indoors and about 30 in town, so a cap of 30 suits it. The opening video runs at 14 to 15 fps with its sound fine. Slight rectangles in the background here and there |
| Hyrule Warriors Legends | Starts | PC | The opening plays, but it keeps the 3DS's CPU three quarters busy, so expect it to be slow on a handheld |
| Ikachan | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Inazuma Eleven 3: Team Ogre Attacks! | Playable | Reported: RG DS (Android), 0.5.5 | European release with an undub patch. 16 to 18 fps, the sound no longer stutters and the touch screen answers. Its intro flashes less than before |
| Kid Icarus: Uprising | Starts | PC | Plays into the first chapter. Text in menus and dialogue showed as bars up to 0.4.7, fixed in 0.5.0, which also draws its effects made with the geometry shader's fixed primitive mode, left out before. Crashed a few seconds in on 0.4.5. 0.5.5 stops reading a depth buffer back every frame, a third faster on the PC |
| Kingdom Hearts 3D: Dream Drop Distance | Slow | PC, R36S sim, reported: H700 (muOS), 0.4.7 | The opening plays into Destiny Islands. About 60% speed in the R36S sim, three quarters on average on an H700, dropping to a fifth in places |
| Kirby Battle Royale | Playable | PC, R36S sim | Full speed at 30 fps in the R36S sim, not played on a handheld yet |
| Kirby: Planet Robobot | Slow | PC, reported: H700 (muOS), 0.6.5 | Gets into the first levels. Since 0.4.3 it no longer asks you to accept the Service User Agreement. Drops into the low 20s on an H700 (0.6.5) |
| Kirby: Triple Deluxe | Playable | PC, reported: H700 (muOS), 0.6.5 | Gets into the first stage. Since 0.4.3 it no longer asks you to accept the Service User Agreement. Some slowdowns and texture glitches on an H700 (0.6.5) |
| Kirby's Blowout Blast | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Kirby's Extra Epic Yarn | Playable | Reported: R36S clone, 0.4.7, H700 (muOS), 0.6.5 | Cutscenes up to 30 fps, levels around 12. Some backgrounds glitch or go black while the camera moves. Since 0.4.7 a transformation no longer drops it to 1 fps. On 0.6.5 an H700 plays it, the background flashing and popping in |
| The Legend of Zelda: A Link Between Worlds | Playable | PC, reported: RX6H, 0.2, RG DS (Android), 0.4.3, H700 (muOS), 0.4.7 | About 40 fps on the RG DS, with glitches during transitions. Good speed on an H700 with **Frame skip** at 2, where grass popped in and out: most likely the culling bug 0.5.0 fixes for Super Mario 3D Land. Some glitches in effects reported. Some R36S players find 0.4.3 slower than 0.4.0 here: if it is for you, try **Compressed alpha textures** off in the advanced settings |
| The Legend of Zelda: Ocarina of Time 3D | Playable | PC, R36S sim, reported: RG DS (Android), 0.5.0 | Full speed in Link's house in the R36S sim, about half in the Kokiri Forest fly-in. Stutter reported on 0.2. Full speed and 60 fps on the RG DS on 0.5.0, shaders taking 5 to 10 seconds to build. The bottom screen's menu slips out of place for a second or two when Link gets a new item |
| LEGO City Undercover: The Chase Begins | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Luigi's Mansion | Plays well | PC, R36S sim, reported: H700 (muOS), 0.6.5 | The opening plays into the mansion. About 20 fps in the R36S sim, with dips. Both screens were black on 0.1. Full speed on an H700 (0.6.5) |
| Luigi's Mansion: Dark Moon | Broken | Reported: H700 (muOS), 0.6.5, Redmi 10 (Android), 0.6.6 | Also called Luigi's Mansion 2. 3 to 4 fps on an H700 (0.6.5) and on a Redmi 10 (Android, Mali-G52, 0.6.6, #121), and on the H700 nothing shows while the sound plays |
| Mario & Luigi: Bowser's Inside Story + Bowser Jr.'s Journey | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario & Luigi: Dream Team | Plays well | Reported: 0.2, H700 (muOS), 0.6.5 | A black screen on 0.2. Full speed on an H700 (0.6.5). On a Retroid Pocket G2 (Adreno) it crashes while building its shaders, #108 |
| Mario & Luigi: Paper Jam | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario & Luigi: Superstar Saga + Bowser's Minions | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario Kart 7 | Playable | R36S, PC, reported: H700 (muOS), 0.6.5 | Tuned on the US version. Races run well once a track's shaders are built, the first race on a track stutters. Some testers report it slower than that. On 0.5.5 races run at full speed on my R36S on the default settings, dipping at the countdown. Since 0.4.3 a first start goes straight to the menus, where it used to stop at "There are currently no Mii characters". Full speed on an H700 (0.6.5) Miis have their faces from 0.6.7, given the console's Mii parts, see [START_HERE](../START_HERE.md) |
| Mario Tennis Open | Plays well | Reported: Mali-G57, 0.6.7 test | Runs great. Miis had no eyes or mouth, which should be fixed in 0.6.7 |
| Metroid Prime: Federation Force | Slow | PC, R36S sim | The opening plays into the training. About 6 fps in the R36S sim, its GPU flat out |
| Metroid: Samus Returns | Starts | R36S, PC | The intro plays into the game. The black frames between its intro pictures are the game's own fades. About 60% of full speed on the R36S on 0.4.3, against about a third on 0.4.0 |
| Minecraft: New Nintendo 3DS Edition | Playable | R36S, PC, S25 (Android) | A New 3DS title. On 0.6.5 it runs at full speed in a world at around 14 fps on my R36S. Its profile turns on Real-time GPU and turns frame skip off, which took it from slow motion to full speed. Building new terrain is slower |
| Mom Hid My Game! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| Monster Hunter 3 Ultimate | Playable | Reported: Mali-G31 handheld (ArkOS), 0.5.0, H700 (muOS), 0.6.5 | Full speed in places, then 13% in a video, where it ran out of memory. Asks for an SD card that isn't there when you pick Yes, pick No. 0.5.5 should fix the memory and the SD card. Slightly choppy in play on an H700 (0.6.5) |
| Mutant Mudds | Broken | Reported: H700 (muOS), 0.6.5 | Crashes before the menu on an H700 (0.6.5). Another tester gets in, with no sprites for the character, enemies or shots (#95) |
| My Hero Academia: Battle for All | Starts | PC, R36S sim | Japanese version. The opening plays into the first tutorial. About 15 fps in the R36S sim |
| Monster Hunter 4 Ultimate | Slow | PC, reported: RX6H, 0.2 | Starts into Character Creation without errors on the PC. 6 fps on the defaults on 0.2. Its profile now turns on **Real-time GPU**, which a tester found faster. 30 to 98% speed on an RX6H on 0.4.6, which crashed in the Mali driver's shader compiler |
| New Super Mario Bros. 2 | Playable | PC, reported: 0.2.5, RX6H, 0.4.6, RK3326 handheld, 0.5.0 | Close to fully playable on 0.2.5 (European version). The Special Edition crashed on 0.4.0 when turning SpotPass off, fixed in 0.4.3. Close to full speed on an RX6H on 0.4.6, which crashed in the Mali driver's shader compiler after a few minutes. Froze in the first level on an RK3326 handheld on 0.5.0, not seen on the PC: a log from 0.5.5 would help |
| Nintendogs + Cats | Starts | Reported: RG DS (Android), 0.4.3 | The intro runs at about 2 fps |
| One Piece: Romance Dawn | Playable | Reported: RG DS (Android), 0.4.3 | Graphical glitches in some areas |
| One Piece: Unlimited Cruise SP | Playable | Reported: RG DS (Android), 0.4.3 | Characters flicker now and then. 30 to 50 fps depending on the area, sometimes under 20 |
| Paper Mario: Sticker Star | Starts | PC | The opening plays, but it keeps the 3DS's CPU all but fully busy, so expect it to be slow on a handheld |
| Pokémon Emerald 3DS (homebrew) | Slow | Reported: RG DS Plus (BananaOS), 0.6.5 | In v0.5.0 (English), up to Pocket Native 0.6.6, most of Littleroot Town draws black: turn off **Trust cached textures** in the game's advanced settings and restart. In my testing the version after 0.6.6 does not need that. Saving and reloading worked. A short run through loading, the town and saving averaged 56% of console speed |
| Pokémon Omega Ruby and Alpha Sapphire | Plays well | R36S, PC, reported: RG40XXV, RX6H, RG DS (Android), RG DS (ROCKNIX), 0.4.9 | Close to 30 fps in towns, routes and battles on the R36S. On the RG DS, 0.4.7 stutters less than 0.4.6 and runs cooler, and Alpha Sapphire averages 98% speed under ROCKNIX. Options for the outlines, battle shading and the battle menu under **This game** |
| Pokémon Sun and Moon | Playable | R36S, R36S sim, PC, reported: R36S, 0.4.7 | Moon: 25 to 29 fps on Route 1 and in Iki Town in the R36S sim. The first start takes a long time. Keep **Generic lighting** off, as it is by default: on, Moon runs at a fifth of its speed on the R36S. Sun gets through its intro to the name entry on the PC and should match Moon, not played yet |
| Pokémon Ultra Sun and Ultra Moon | Starts | PC | Gets through the intro to the name entry. The same engine as Sun and Moon, not played yet |
| Pokémon X and Y | Playable | R36S, PC, reported: RG DS (Android) | 20 to 30 fps in towns on the R36S. The intro runs heavy, it settles once you're in the game |
| Poochy & Yoshi's Woolly World | Playable | Reported: H700 (muOS), 0.6.5 | Some slowdowns in play |
| Project X Zone | Playable | Reported: H700 (muOS), 0.4.7 | Close to full speed with **Frame skip** at 3. Text in the intro and dialogue glitched up to 0.4.7, fixed in 0.5.0 |
| Project X Zone 2 | Playable | Reported: H700 (muOS), 0.4.7 | Close to the console, with dips in demanding scenes that **Frame skip** at 2 smooths out |
| Radiant Historia: Perfect Chronology | Playable | Reported: RG DS (Android), 0.5.5 | Text and some 3D pieces get black pops and shadows, and the bottom screen clips against the top. With **Clears on the GPU** off only the text keeps its pops |
| Rayman 3D | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Rayman Origins | Playable | Reported: R36S clone, 0.2, RG DS (Android), 0.4.6 | Plays well. The intro stutters, and the picture holds for a second when changing characters or skins |
| Resident Evil: Revelations | Starts | PC, reported: RX6H, 0.4.6, 0.4.9, Mali-G31, 0.6.7 test | The opening runs at full speed, then the RX6H's Mali driver crashed in its shader compiler within a minute, every time, and at the start on 0.4.9. From 0.5.0 the next start should get past that. On the PC it plays into the first episode. On the 0.6.7 tests the top screen could go black outside videos, with **Real-time GPU** on, which should be fixed in 0.6.7 |
| Resident Evil: The Mercenaries 3D | Broken | Reported: R36H (dArkOSen), 0.5.5 | Black screen from the start, with **Most compatible** too. The log has it running at full speed with nothing drawn on the bottom screen |
| Shantae and the Pirate's Curse | Playable | Reported: H700 (muOS), 0.4.7 | Full speed with **Frame skip** on |
| Shin Megami Tensei IV | Playable | Reported: RX6H, 0.2 | Slows down at times |
| Shin Megami Tensei: Strange Journey Redux | Playable | Reported: RX6H, 0.2 | Slows down at times |
| Sonic Generations | Slow | Reported: R36S clone, 0.2 | Very slow |
| Sonic Lost World | Playable | Reported: R36S | A steady frame rate once its shaders are built, tried through Windy Hill's tutorial and first act |
| Star Fox 64 3D | Starts | PC, reported: 0.4.7 | Building it made 22 GB of C on 0.4.7, and it stopped at "Initializing game data". 0.5.0 builds it at a normal size and gets to the title and the training demo. The European release still didn't build until 0.5.5, which also fixes the smeared pause menu. The top screen flashed black on the 0.6.7 tests, fixed in 0.6.7 |
| Super Mario 3D Land | Playable | Reported: several, 0.2, R36S, 0.4.0, 0.4.3, H700 (muOS), 0.4.7, RK3326 handheld, 0.5.0 | About full speed on an H700 on 0.4.7. Coins, blocks and enemies flickered when one of a kind was out of view, fixed in 0.5.0. On the R36S, 0.4.3 froze about 20 seconds in when the GPU driver failed to build a shader, fixed in 0.4.5, and some spots maxed out its GPU on 0.4.0. Sometimes crashed at the start before 0.2.5. Some handhelds went to a white screen on 0.5.0, fixed in 0.5.5. On one RK3326 handheld with Mali's driver, 0.5.0 took about 3 minutes to start, the driver failing to build some of its shaders, and froze at the end of a level, not seen on the PC: a log from 0.5.5 would help |
| Super Monkey Ball 3D | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Super Smash Bros. for Nintendo 3DS | Playable | R36S, PC, reported: RG DS (Android), 0.4.3, R36S clone, RX6H, 0.4.6, H700 (muOS), 0.4.7 | Menus are fine. 25 to 30 fps in matches on an R36S clone on 0.4.6, about three quarters speed on our R36S on a busy stage. Frequent slowdowns on the RG DS on 0.4.3. Crashed once in the Mali driver's shader compiler on an RX6H. 96% speed on average on an H700 on 0.4.7, but crashed about three minutes in: 0.5.0 answers the system calls Smash got nothing back from (the console's country, its save's secure value), likely the cause |
| Tomodachi Life | Plays well | Reported: RG DS (ROCKNIX), 0.5.0 | Full speed through a 6-minute log |
| WRC: FIA World Rally Championship | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Xenoblade Chronicles 3D | Starts | PC | A New 3DS title. Gets into the opening battle. Its top screen was tinted red and its bottom screen wrong up to 0.4.7, fixed in 0.5.0 |
| Yo-kai Watch | Starts | Reported: RG DS (Android), 0.5.5 | European release. The intro plays at about 12 fps and the menu at full speed, then the top screen stays black from the first dialogue |
| Yoshi's New Island | Playable | Reported: 0.2 | Hold L2 and use the right stick for the parts you tilt the console in |

