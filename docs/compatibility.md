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

If the Mali driver's own shader compiler crashes on a shader, the game's
`log.txt` names it, and the next start leaves it out and gets past it.

## Handhelds

This data is based on logs testers sent, and tests on my own handhelds.
Speed is the game's own speed: a game can keep full speed and still show
fewer pictures than the console does.

| Handheld | Chip and GPU | Systems | So far |
|---|---|---|---|
| R36S and other RK3326 handhelds | RK3326, Mali-G31 MP2 | ArkOS, dArkOS, ROCKNIX | My main test handheld. 2D and lighter 3D games run at full speed. The big 3D games are held back by the GPU, 20 to 30 fps in Pokémon and Mario Kart 7 |
| RG CubeXX | H700, Mali-G31 MP2 | knulli | Most games tried run at full speed |
| Other H700 handhelds (RG34XX, RG35XX, RG40XX) | H700, Mali-G31 MP2 | knulli, muOS, ROCKNIX | Most games tried run at full speed |
| RG DS | RK3568, Mali-G52 | ArkOS and BananaOS (Panfrost), ROCKNIX, Android | My second test handheld. Most games tried run at full speed on Panfrost. Games draw through Vulkan there |
| RK3566 handhelds | RK3566, Mali-G52 | | The games tried run at full speed |
| Trimui Brick | A133P, PowerVR GE8300 | | New Super Mario Bros. 2 runs at full speed and 30 fps, the only game tried |
| AYN Thor | Adreno, Vulkan through Turnip | Android | My Android test handheld. Games draw through Vulkan |
| Phones | Mali-G68, Mali-G615, PowerVR | Android | Full speed on Mali-G68 and Mali-G615 phones, slower on PowerVR |

## Games

| Game | Status | Tried on | Notes |
|---|---|---|---|
| 1001 Spikes | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | 60 fps at full speed |
| 2048 | Plays well | Reported: RG CubeXX (knulli), 0.6 and 0.6.7 tests | 30 fps, 60 with the frame cap at 60. If one of its two pictures flickers or goes black, turn **Skip right eye** off |
| 6180 the Moon | Slow | Reported: H700 (knulli), 0.6 test | Mostly over 25 fps, dipping to 15 to 20. The level select runs at 10 fps with choppy sound. The bottom screen sometimes disappears for a moment |
| 80's Overdrive | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Ace Combat: Assault Horizon Legacy | Slow | Reported: RG CubeXX (knulli), 0.6.7 test | About 8 fps |
| Adventure Time: Explore the Dungeon Because I DON'T KNOW! | Plays well | Reported: H700 (ROCKNIX), 0.6.5 | 30 fps at full speed. European release |
| Aero Porter | Plays well | Reported: RG CubeXX (knulli), 0.6 tests | 60 fps with the frame cap at 60. The opening video runs at about 15 fps |
| Alien on the Run | Playable | Reported: H700 (knulli), 0.6 test | Low 20s fps. If things look wrong, turn **Speed hacks** off |
| Andro Dunos II | Plays well | Reported: H700 (muOS), 0.4.6 | Full speed. European release |
| The Angry Video Game Nerd Adventures | Plays well | Reported: H700 (knulli), 0.6 test | 30 fps |
| Animal Crossing: New Leaf | Playable | R36S, PC, reported: RG DS (Android), 0.4.6, H700 (knulli), 0.6 test | 30 fps on the RG DS and on an H700. The first visit to town stutters while its shaders build. On a Mali-G31 handheld things may stop drawing after a long session |
| Apollo Justice: Ace Attorney | Playable | Reported: H700 (knulli), 0.6 test, RG CubeXX (knulli), 0.6.7 test | About 30 fps, the intro videos too. Some screen transitions flash white |
| Art of Balance TOUCH! | Slow | Reported: H700 (knulli), 0.6 test, RG CubeXX (knulli), 0.6.7 test | 10 to 15 fps, with choppy sound |
| Attack of the Friday Monsters! A Tokyo Tale | Plays well | Reported: RG CubeXX (knulli), 0.6 tests | 60 fps. The opening video runs at about 15 fps. With **Hide scenery out of view** on, a train in the distance pops in and out |
| Azure Striker Gunvolt: Striker Pack | Plays well | Reported: RX6H, 0.2, H700 (knulli), 0.6 test | Full speed |
| Banana Bliss: Jungle Puzzles | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| The Battle Cats POP! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| Ben 10: Omniverse 2 | Slow | Reported: RG DS (Android), 0.4.6 | Runs slowly, and textures flicker all the time |
| Beyond the Labyrinth | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed. Japanese release |
| Blaster Master Zero | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Bloodstained: Curse of the Moon | Slow | Reported: H700 (knulli), 0.6 test | 12 fps, with choppy sound |
| BoxBoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| BoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test, H700 (muOS), 0.6.5 | Full speed |
| Bravely Default | Playable | Reported: RX6H, 0.2, H700 (knulli), 0.6 test, RK3326 handheld, RG CubeXX (knulli), 0.6.4 | RK3326 handheld: full speed. RG CubeXX: 96% speed, about 10 fps. The intro videos run at about 6 fps on an H700 |
| Bravely Second: End Layer | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps at full speed |
| Bye-Bye BoxBoy! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| Captain Toad: Treasure Tracker | Slow | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 10 to 15 fps |
| Castlevania: Lords of Shadow – Mirror of Fate | Playable | Reported: H700 (muOS), 0.4.7, RG CubeXX (knulli), 0.6.5 | RG CubeXX: about 24 fps at full speed. H700: about 80% speed |
| Cave Story 3D | Playable | Reported: RG CubeXX, 0.6.7 test | Slows down in the first town. Some flicker in the flower area |
| Chicken Wiggle | Broken | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | Full speed, but only the backgrounds draw: the main character and most of the game are missing |
| Club Nintendo Picross Plus | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | 60 fps at full speed. Japanese release |
| Club Nintendo Picross | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| Color Zen | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| Corpse Party | Playable | Reported: H700 (knulli), 0.6 test | Full speed. The opening video runs at 8 to 9 fps with choppy sound |
| Crashmo | Plays well | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 60 fps |
| Crazy Construction | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| Crimson Shroud | Playable | Reported: H700 (knulli), 0.6 test, RG CubeXX, 0.6.7 test | 55 fps and up. The opening video and the menu run at 25 to 26 fps |
| Crush 3D | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| Culdcept Revolt | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | About 28 fps at full speed |
| Cursed Castilla | Plays well | Reported: RG CubeXX, 0.6.7 test | 55 to 60 fps |
| Dead or Alive: Dimensions | Slow | Reported: RG CubeXX (knulli), 0.6.1 | About 80% speed, 15 fps |
| Detective Pikachu | Playable | Reported: RG CubeXX (knulli), 0.6.1 | About 15 fps at full speed |
| Digimon World Re:Digitize Decode | Plays well | Reported: RG CubeXX (knulli), 0.6.1, 0.6.4 | 30 fps at full speed. Japanese release |
| Disney Art Academy | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | About 30 fps at full speed |
| Donkey Kong Country Returns 3D | Playable | Reported: RX6H, 0.4.6, RG CubeXX, 0.4.7, 0.6.4, H700 (muOS), 0.6.5, RK3326 handheld (ArkOS), 0.6.4 | RG CubeXX: 20 to 30 fps at full speed. H700: full speed, a little choppy, with small glitches now and then. RK3326 handheld: about 6 fps |
| DOOORS | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| DopaMix | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | About 28 fps at full speed. Japanese release |
| Dragon Ball Fusions | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed |
| Dragon Ball Z: Extreme Butoden | Plays well | Reported: H700 (muOS), 0.4.7 | About 95% speed |
| Dragon Fantasy: The Black Tome of Ice | Plays well | Reported: RG CubeXX, 0.6.5 | 60 fps, battles included, with **Real-time GPU** on |
| Dragon Quest Heroes: Rocket Slime 3 | Broken | Reported: RG CubeXX (knulli), 0.6.1 | About 5 fps, then it crashes. Japanese release |
| Dragon Quest Monsters: Joker 3 | Playable | Reported: RG CubeXX, 0.6.5 | About 30 fps. The opening videos run at 20 to 30 fps |
| Dragon Quest Monsters: Terry's Wonderland 3D | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed. Japanese release |
| Dragon Quest VII: Fragments of the Forgotten Past | Playable | Reported: RG CubeXX (knulli), 0.6.4, RK3326 handheld (ArkOS), 0.6.6 | RG CubeXX: about 24 fps at full speed. RK3326 handheld: about 20 fps, with dips |
| Dragon Quest VIII: Journey of the Cursed King | Playable | Reported: RK3326 handheld (ArkOS), 0.6.0, RG CubeXX (knulli), 0.6.1, RK3326 handheld (ArkOS), 0.6.6 | RG CubeXX: 30 fps at full speed. RK3326 handheld: about 90% speed, 30 fps with dips |
| E.X. Troopers | Plays well | Reported: RG CubeXX (knulli), 0.6.1, 0.6.4 | About 25 fps, close to full speed. Japanese release |
| escapeVektor | Playable | Reported: RG CubeXX (knulli), 0.6.6 | About 85% speed |
| Etrian Mystery Dungeon | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | About 25 fps at full speed |
| Etrian Odyssey 2 Untold: The Fafnir Knight | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | 30 fps at full speed |
| Etrian Odyssey Untold | Playable | Reported: RG DS (Android), 0.5.0, RG CubeXX (knulli), 0.6.4 | RG DS: 60 fps at full speed. RG CubeXX: about 30 fps at full speed. Menus, portraits and some text flicker every few seconds |
| Etrian Odyssey V: Beyond the Myth | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | About 36 fps at full speed |
| Ever Oasis | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | 30 fps at full speed |
| FabStyle | Plays well | Reported: RG CubeXX (knulli), 0.6.1 | 30 fps at full speed. Japanese release |
| Fantasy Life | Playable | Reported: RG DS (ROCKNIX), 0.5.0, RG CubeXX, 0.6.6 | RG DS: full speed. RG CubeXX: 60 fps indoors, about 30 outdoors. The colours to pick from in the character maker show as white squares. If you see other glitches, turn **Speed hacks** off |
| Final Fantasy Explorers | Plays well | Reported: RG DS (ROCKNIX), 0.5.0 | Full speed |
| Fire Emblem Echoes: Shadows of Valentia | Slow | Reported: RG CubeXX, 0.6.6 | The opening video runs at about 10 fps and the title screen at about 5, both with choppy sound |
| Fire Emblem Fates | Slow | Reported: Logitech G Cloud (Android), 0.4.0, 0.4.6, RG CubeXX (knulli), 0.6.6 | Battles and cutscenes run at 10 to 15 fps, the opening video at about 14 and the character maker at about 8. From chapter 2 most character sprites on the map show as grey boxes. Turn **Speed hacks** off, or the menus flicker. It doesn't start with **Most compatible** on. US Special Edition |
| Fire Emblem: Awakening | Playable | PC, reported: H700 (muOS), RG DS, 0.5.0 | H700: about 25 fps, close to full speed. RG DS: about 77% speed. If it stutters, turn **Frame skip** off in the advanced settings |
| Fluidity: Spin Cycle | Playable | Reported: RG CubeXX, 0.6.6 | Close to 60 fps. The videos run at about 14 fps, with small sound skips. Tilting is L2 and the right stick |
| Fractured Soul | Broken | Reported: RG CubeXX, 0.6.6 | Stays on "Accessing save game data..." |
| Futuridium EP Deluxe | Slow | Reported: RG CubeXX, 0.6.6 | About 15 fps, with choppy sound |
| Go! Go! Kokopolo 3D: Space Recipe for Disaster | Plays well | Reported: RG CubeXX, 0.6.6 | 60 fps |
| Go! Go! Kokopolo: Harmonious Forest Revenge | Broken | Reported: RG CubeXX, 0.6.6 | A black screen with sound |
| Gotta Protectors | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps. When it asks you to blow into the microphone, START skips it |
| Gunman Clive 2 | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps |
| Gunman Clive | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps |
| Gurumin 3D: A Monstrous Adventure | Plays well | Reported: RG CubeXX (knulli), 0.6.7 test | 60 fps indoors and about 30 in town, so a frame cap of 30 suits it. The opening video runs at 14 to 15 fps. Faint rectangles in the background here and there |
| Hatsune Miku: Project Mirai DX | Plays well | Reported: RG DS (ArkOS), 0.6.1 | 30 fps at full speed |
| Hyrule Warriors Legends | Starts | PC | Gets through its opening on a PC, not tried on a handheld. It's heavy on the CPU, so expect it to be slow |
| Ikachan | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Inazuma Eleven 3: Team Ogre Attacks! | Playable | Reported: RG DS (Android), 0.5.5 | 16 to 18 fps. European release with an undub patch |
| Kid Icarus: Uprising | Starts | PC | Gets into the first chapter on a PC, not measured on a handheld |
| Kingdom Hearts 3D: Dream Drop Distance | Slow | PC, R36S sim, reported: H700 (muOS), 0.4.7 | H700: about 75% speed, dropping to a fifth in places. R36S sim: about 60% speed |
| Kirby Battle Royale | Plays well | PC, R36S sim | R36S sim: 30 fps at full speed |
| Kirby's Blowout Blast | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Kirby's Extra Epic Yarn | Playable | Reported: R36S clone, 0.4.7, H700 (muOS), 0.6.5 | Cutscenes up to 30 fps, levels around 12. Backgrounds can glitch, flash or go black while the camera moves |
| Kirby: Planet Robobot | Slow | PC, reported: H700 (muOS), 0.6.5 | Low 20s fps on an H700 |
| Kirby: Triple Deluxe | Playable | PC, reported: H700 (muOS), 0.6.5 | Some slowdowns and texture glitches on an H700 |
| The Legend of Zelda: A Link Between Worlds | Playable | PC, reported: RX6H, 0.2, RG DS (Android), 0.4.3, H700 (muOS), 0.4.7 | RG DS: about 40 fps, with glitches during transitions. H700: good speed with **Frame skip** at 2, grass popping in and out. Some effects glitch. If it runs slower than it should, turn **Compressed alpha textures** off in the advanced settings |
| The Legend of Zelda: Majora's Mask 3D | Plays well | Reported: Mali-G68 phone (Android), 0.6.6 | About 36 fps at full speed |
| The Legend of Zelda: Ocarina of Time 3D | Playable | PC, R36S sim, reported: RG DS (Android), 0.5.0 | RG DS: 60 fps at full speed. R36S sim: full speed in Link's house, about half in the Kokiri Forest fly-in. The bottom screen's menu slips out of place for a second or two when Link gets a new item |
| LEGO City Undercover: The Chase Begins | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Luigi's Mansion | Playable | PC, R36S sim, reported: H700 (muOS), RK3326 handheld (ArkOS), 0.6.5 | H700: full speed. RK3326 handheld and R36S sim: about 20 fps, with dips |
| Luigi's Mansion: Dark Moon | Broken | Reported: H700 (muOS), 0.6.5, Redmi 10 (Android), 0.6.6 | 3 to 4 fps on an H700 and on a Redmi 10 phone (Mali-G52). On the H700 nothing shows while the sound plays. Also called Luigi's Mansion 2 |
| Mario & Luigi: Bowser's Inside Story + Bowser Jr.'s Journey | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario & Luigi: Dream Team | Plays well | Reported: 0.2, H700 (muOS), 0.6.5 | Full speed |
| Mario & Luigi: Paper Jam | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario & Luigi: Superstar Saga + Bowser's Minions | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Mario Kart 7 | Playable | R36S, PC, reported: H700 (muOS), 0.6.5 | R36S: about 30 fps at full speed in races, dipping at the countdown. H700: full speed. The first race on each track stutters while its shaders build. Miis get their faces once you add the console's Mii parts, see [START_HERE](../START_HERE.md) |
| Mario Tennis Open | Plays well | Reported: Mali-G57, 0.6.7 test | Runs well |
| Metroid Prime: Federation Force | Slow | PC, R36S sim | R36S sim: about 6 fps, held back by the GPU |
| Metroid: Samus Returns | Playable | R36S, PC, reported: RK3326 handheld (ArkOS), 0.4.5 | RK3326 handheld: about 86% speed, 21 fps. R36S: about 60% speed. The black frames between its intro pictures are the game's own fades |
| Mighty Gunvolt Burst | Playable | Reported: RK3566 handheld, 0.6.6 | About 80% speed |
| Minecraft: New Nintendo 3DS Edition | Playable | R36S, PC, S25 (Android) | R36S: full speed in a world, about 14 fps. Building new terrain is slower. A New 3DS title |
| Mom Hid My Game! | Plays well | Reported: H700 (knulli), 0.6 test | Full speed |
| Monster Hunter 3 Ultimate | Playable | Reported: Mali-G31 handheld (ArkOS), 0.5.0, H700 (muOS), 0.6.5 | Slightly choppy on an H700 |
| Monster Hunter 4 Ultimate | Slow | PC, reported: RX6H, 0.2 | 30 to 98% speed on an RX6H |
| Monster Hunter Stories | Slow | Reported: PowerVR phone (Android), 0.6.6 | About 80% speed, dipping to a third. Japanese release |
| Mutant Mudds | Broken | Reported: H700 (muOS), 0.6.5 | Crashes before the menu on an H700. On another handheld it gets in, but the character, enemies and shots don't draw |
| My Hero Academia: Battle for All | Slow | PC, R36S sim | R36S sim: about 15 fps. Japanese release |
| Naruto Powerful Shippuden | Plays well | Reported: RK3566 handheld, 0.6.5 | 30 fps at full speed |
| New Super Mario Bros. 2 | Plays well | PC, reported: Trimui Brick, 0.6.5, 0.2.5, RX6H, 0.4.6, RK3326 handheld, 0.5.0 | Trimui Brick: 30 fps at full speed. RX6H: close to full speed |
| Nintendogs + Cats | Slow | Reported: RG DS (Android), 0.4.3 | The intro runs at about 2 fps |
| One Piece: Romance Dawn | Playable | Reported: RG DS (Android), 0.4.3 | Graphics glitch in some areas |
| One Piece: Unlimited Cruise SP | Playable | Reported: RG DS (Android), 0.4.3 | 30 to 50 fps depending on the area, sometimes under 20. Characters flicker now and then |
| Paper Mario: Sticker Star | Starts | PC | Gets through its opening on a PC, not tried on a handheld. It's heavy on the CPU, so expect it to be slow |
| PICROSS e9 | Plays well | Reported: RG CubeXX (knulli), 0.6.4 | 60 fps at full speed. Japanese release |
| Pokémon Emerald 3DS (homebrew) | Slow | Reported: RG DS Plus (BananaOS), 0.6.5 | About 56% speed. Saving and loading work. Tried with v0.5.0 (English) of the homebrew |
| Pokémon Omega Ruby and Alpha Sapphire | Plays well | R36S, PC, reported: RG40XXV, RX6H, RG DS (Android), RG DS (ROCKNIX), 0.4.9, Mali-G68 phone (Android), 0.6.6 | R36S: close to 30 fps in towns, routes and battles. RG DS (ROCKNIX): 98% speed. Mali-G68 phone: about 60 fps at full speed. Options for the outlines, battle shading and the battle menu are under **This game** |
| Pokémon Sun and Moon | Playable | R36S, R36S sim, PC, reported: R36S, 0.4.7, RG DS (ArkOS), 0.6.1 | RG DS (Panfrost): 30 fps at full speed (Sun). R36S sim: 25 to 29 fps on Route 1 and in Iki Town (Moon). Keep **Generic lighting** off, as it is by default: with it on, Moon runs at a fifth of its speed on the R36S |
| Pokémon Super Mystery Dungeon | Plays well | Reported: RG DS, 0.4.9 | About 50 fps at full speed |
| Pokémon Ultra Sun and Ultra Moon | Starts | PC | Gets through the intro to the name entry on a PC, not played yet |
| Pokémon X and Y | Playable | R36S, PC, reported: RG DS (Android) | R36S: 20 to 30 fps in towns. The intro is heavier, it runs better once you're in the game |
| Poochy & Yoshi's Woolly World | Playable | Reported: H700 (muOS), 0.6.5 | Some slowdowns |
| Project X Zone 2 | Playable | Reported: H700 (muOS), 0.4.7 | Close to full speed, with dips in busy scenes that **Frame skip** at 2 smooths out |
| Project X Zone | Playable | Reported: H700 (muOS), 0.4.7 | Close to full speed with **Frame skip** at 3 |
| Pushmo | Plays well | Reported: H700 (muOS), 0.4.7 | 30 fps at full speed |
| Radiant Historia: Perfect Chronology | Playable | Reported: RG DS (Android), 0.5.5 | Text and some 3D pieces get black pops and shadows, and the bottom screen clips into the top. With **Clears on the GPU** off, only the text keeps its pops |
| Rayman 3D | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Rayman Origins | Playable | Reported: R36S clone, 0.2, RG DS (Android), 0.4.6 | The intro stutters, and the picture holds for a second when changing characters or skins |
| Resident Evil: Revelations | Starts | PC, reported: RX6H, 0.4.6, 0.4.9, Mali-G31, 0.6.7 test | Full speed in the opening on an RX6H. Plays into the first episode on a PC |
| Resident Evil: The Mercenaries 3D | Broken | Reported: R36H (dArkOSen), 0.5.5 | A black screen from the start, with **Most compatible** on too. The game runs at full speed, but nothing is drawn |
| Shantae and the Pirate's Curse | Playable | Reported: H700 (muOS), 0.4.7 | Full speed with **Frame skip** on |
| Shin Megami Tensei IV | Playable | Reported: RX6H, 0.2 | Slows down at times |
| Shin Megami Tensei: Devil Summoner: Soul Hackers | Playable | Reported: RG DS (ArkOS), 0.6.6 | About 20 fps at full speed |
| Shin Megami Tensei: Strange Journey Redux | Playable | Reported: RX6H, 0.2 | Slows down at times |
| Sonic Generations | Slow | Reported: R36S clone, 0.2 | Very slow |
| Sonic Lost World | Plays well | Reported: R36S | A steady frame rate once its shaders are built |
| Star Fox 64 3D | Playable | RG DS, PC, reported: 0.4.7 | RG DS: full speed |
| Super Mario 3D Land | Plays well | Reported: several, 0.2, R36S, 0.4.0, 0.4.3, H700 (muOS), 0.4.7, RK3326 handheld, 0.5.0 | About full speed on an H700 |
| Super Monkey Ball 3D | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Super Smash Bros. for Nintendo 3DS | Playable | R36S, PC, reported: RG DS (Android), 0.4.3, R36S clone, RX6H, 0.4.6, H700 (muOS), 0.4.7, RG CubeXX (knulli), 0.6.7 test | RG CubeXX: 60 fps at full speed. H700: 96% speed. R36S clone: 25 to 30 fps. R36S: about 75% speed on a busy stage. RG DS (Android): frequent slowdowns |
| Super Street Fighter IV: 3D Edition | Playable | Reported: Mali-G57 handheld, 0.6.1, RG CubeXX (knulli), 0.6.4 | RG CubeXX: about 24 fps at full speed. Mali-G57 handheld: 60 fps, with dips |
| Tomodachi Life | Plays well | Reported: RG DS (ROCKNIX), 0.5.0 | Full speed |
| VectorRacing | Broken | Reported: H700 (muOS), 0.4.7 | Stops with an error from the game |
| WRC: FIA World Rally Championship | Plays well | Reported: H700 (muOS), 0.6.5 | Full speed |
| Xenoblade Chronicles 3D | Slow | PC, reported: RK3326 handheld (ArkOS), 0.6.4 | RK3326 handheld: about 15 fps, close to full speed with dips to half. A New 3DS title |
| Yo-kai Watch 2: Fleshy Souls | Plays well | Reported: RK3326 handheld (ArkOS), 0.4.0 | Full speed. European release |
| Yo-kai Watch 2: Psychic Specters | Plays well | Reported: H700 (muOS), 0.5.0 | 30 fps at full speed |
| Yo-kai Watch | Playable | Reported: H700 (muOS), 0.5.0, RG DS (Android), 0.5.5 | H700: about 23 fps at full speed (US release). On the European release the top screen stays black from the first dialogue (RG DS) |
| Yoshi's New Island | Playable | Reported: 0.2 | For the parts where you tilt the console, hold L2 and use the right stick |

