//! the kit's build of a game for the handhelds without a container, what
//! scripts/container/inside.sh does: the game unpacked when it is a Z3DS
//! one, recompiled, its shaders found, and Pocket Native put together
//! around it in the output folder from the kit's own files.

use std::path::{Path, PathBuf};

use crate::abi::folders::{self, Folders, DOWNLOAD_PLAY, MANAGE, TOOLS};
use crate::build::{self, Event};
use crate::decrypt::{self, Keys};
use crate::parts::{self, Parts};
use crate::swap;
use zakuro_fs::extras::{self as beside, Extra, Kind};

/// where the system font and the Mii placeholder come from, Azahar's
/// open-source archives as C headers.
const FONT_URL: &str = "https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/shared_font.app.romfs.h";
const MII_URL: &str = "https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/mii.app.romfs.h";

/// the version a game was built with, in its folder.
pub const BUILT: &str = "built.txt";

pub struct Kit<'a> {
    pub rom: &'a Path,
    /// the folder the card's "Pocket Native" folder goes in, whose layout
    /// from before is moved into today's first.
    pub out: &'a Path,
    /// the kit's files: titles, scripts/device, the licences, and the
    /// handheld's engine at bin/aarch64/pocket-native.
    pub kit: &'a Path,
    /// where the build keeps what it makes along the way.
    pub work: &'a Path,
    pub precache: bool,
    /// the console's aes_keys.txt, for a game still encrypted and its Mii
    /// parts.
    pub keys: Option<&'a Path>,
    /// only the game's own folder, as the Android app takes it, without
    /// the handheld's engine, scripts and titles around it.
    pub game_only: bool,
    /// how to download a file, where curl isn't there to: an app's or a
    /// page's own way.
    pub fetch: Option<&'a (dyn Fn(&str) -> Result<Vec<u8>, String> + Sync)>,
    /// the updates and mods picked for the games, or none given to take the
    /// ones beside the ROM that start ticked.
    pub extras: Option<&'a [Extra]>,
    /// out is the Pocket Native folder on the card, the shaders left to
    /// update-shaders.
    pub on_card: bool,
    /// the game's file is moved into it, not copied.
    pub moves: bool,
}

impl Kit<'_> {
    /// the file at url, or a copy put in the work folder beforehand under
    /// its last name, as a web page does, having no curl.
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        if let Ok(kept) = std::fs::read(self.work.join(url.rsplit('/').next().unwrap_or_default())) {
            return Ok(kept);
        }
        let download = |url: &str| self.fetch.map_or_else(|| fetch(url), |fetch| fetch(url));
        download(url).or_else(|error| {
            // a network that can't reach GitHub's raw files often reaches
            // jsDelivr's copy of the same commit
            let mut parts = url.strip_prefix("https://raw.githubusercontent.com/").map(|rest| rest.splitn(4, '/'));
            let Some((Some(owner), Some(repo), Some(commit), Some(path))) = parts.as_mut().map(|parts| (parts.next(), parts.next(), parts.next(), parts.next())) else {
                return Err(error);
            };
            download(&format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{commit}/{path}")).map_err(|mirror| format!("{error}, and from jsDelivr, {mirror}"))
        })
    }
}

/// the build, saying how it goes through events as build::build does.
pub fn run(kit: &Kit, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    if std::env::var_os("RECOMP_DIRECT").is_some() {
        // one file any device runs, a phone's low addresses are taken
        for (name, value) in [("RECOMP_FAR", "1".to_owned()), ("RECOMP_PIECE", usize::MAX.to_string())] {
            if std::env::var_os(name).is_none() {
                std::env::set_var(name, value);
            }
        }
        migrate(kit.out, &|line| events(Event::Note(line)));
        return translated(kit, events).map(drop);
    }
    crate::compile::check()?;
    migrate(kit.out, &|line| events(Event::Note(line)));
    build(kit, events)
}

fn build(kit: &Kit, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let prepared = prepare(kit, events)?;
    let start = std::time::Instant::now();
    events(Event::Note(format!("compiling {} files, {} at a time, the longest part", prepared.sources.len(), crate::compile::jobs())));
    let progress = |done, total| {
        events(Event::Compiled { done, total });
        true
    };
    crate::compile::compile(&prepared.dir, &prepared.sources, &prepared.library, &progress, &|text| events(Event::Note(text)))?;
    let (most, gave_way) = (crate::compile::MOST_AT_ONCE.load(std::sync::atomic::Ordering::Relaxed), crate::compile::GAVE_WAY.load(std::sync::atomic::Ordering::Relaxed));
    events(Event::Note(format!("compiled in {} s, at most {most} at once, {gave_way} gave way for memory", start.elapsed().as_secs())));
    events(Event::Built { library: prepared.library.clone(), took: start.elapsed() });
    // what the game hands out through Download Play, built after it as a
    // game of its own
    let keys = kit.keys.map(decrypt::load_keys).transpose()?;
    let child = if folders::is_child(&prepared.id) { Ok(None) } else { child_of(&prepared.game, kit.work, keys.as_ref()) };
    finish(kit, &prepared, events)?;
    match child {
        Ok(Some(child)) => {
            let built = build(&Kit { rom: &child, game_only: true, ..*kit }, events);
            let _ = std::fs::remove_file(&child);
            if let Err(error) = built {
                events(Event::Note(format!("== its Download Play child didn't build: {error}")));
            }
        }
        Ok(None) => {}
        Err(error) => events(Event::Note(format!("== its Download Play child is left out: {error}"))),
    }
    Ok(())
}

/// an output folder's Pocket Native folder from before 0.7.0 moved into
/// the layout of now.
pub fn migrate(out: &Path, say: &dyn Fn(String)) {
    crate::migrate::migrate(&out.join(folders::FOLDER), say);
}

impl Kit<'_> {
    /// the card's Pocket Native folder in the output folder.
    pub fn folders(&self) -> Folders {
        if self.on_card { Folders::new(self.out) } else { Folders::new(self.out.join(folders::FOLDER)) }
    }
}

/// the child a card hands out through Download Play, decrypted into the
/// work folder.
pub fn child_of(game: &Path, work: &Path, keys: Option<&Keys>) -> Result<Option<PathBuf>, String> {
    let Some(cia) = child_cia(game)? else { return Ok(None) };
    let (packed, child) = (work.join("child.cia"), work.join("child.cci"));
    std::fs::write(&packed, cia).map_err(|e| format!("{}, {e}", packed.display()))?;
    let decrypted = decrypt::decrypt(&packed, &child, keys);
    let _ = std::fs::remove_file(&packed);
    if decrypted.is_err() {
        let _ = std::fs::remove_file(&child);
    }
    decrypted.map(|()| Some(child))
}

/// the .cia in the RomFS of a card's third partition, Download Play's child.
fn child_cia(game: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let at = |error: std::io::Error| format!("{}, {error}", game.display());
    let mut file = std::fs::File::open(game).map_err(at)?;
    let mut read = |offset: u64, size: usize| -> Result<Vec<u8>, String> {
        let mut bytes = vec![0u8; size];
        file.seek(SeekFrom::Start(offset)).and_then(|_| file.read_exact(&mut bytes)).map_err(at)?;
        Ok(bytes)
    };
    let word = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as u64;
    let card = read(0, 0x200)?;
    if &card[0x100..0x104] != b"NCSD" || word(&card, 0x134) == 0 {
        return Ok(None);
    }
    let unit = 0x200u64 << card[0x18E];
    let partition = word(&card, 0x130) * unit;
    let ncch = read(partition, 0x200)?;
    if &ncch[0x100..0x104] != b"NCCH" || ncch[0x18F] & 4 == 0 {
        return Err("its Download Play child is still encrypted".to_owned());
    }
    let (romfs, size) = (partition + word(&ncch, 0x1B0) * unit, (word(&ncch, 0x1B4) * unit) as usize);
    let ivfc = read(romfs, 0x60)?;
    if &ivfc[..4] != b"IVFC" {
        return Ok(None);
    }
    let block = 1u64 << word(&ivfc, 0x4C);
    let level3 = (0x60 + word(&ivfc, 8)).div_ceil(block) * block;
    let data = read(romfs + level3, size.saturating_sub(level3 as usize))?;
    Ok(romfs_files(&data).into_iter().find(|(name, _)| name.to_ascii_lowercase().ends_with(".cia")).map(|(_, cia)| cia.to_vec()))
}

/// what prepare leaves for the compile and finish: the game unpacked, its
/// title id, and its C, in dir, with the library it compiles to.
pub struct Prepared {
    pub game: PathBuf,
    /// the game's update, decrypted, the code built from it.
    pub update: Option<PathBuf>,
    pub id: String,
    pub dir: PathBuf,
    pub sources: Vec<String>,
    pub library: PathBuf,
}

impl Prepared {
    /// kept in the work folder, for a host that compiles between two runs.
    fn path(work: &Path) -> PathBuf {
        work.join("prepared.txt")
    }

    pub fn save(&self, work: &Path) -> Result<(), String> {
        let mut text = format!("game\t{}\nid\t{}\ndir\t{}\nlibrary\t{}\n", self.game.display(), self.id, self.dir.display(), self.library.display());
        if let Some(update) = &self.update {
            text += &format!("update\t{}\n", update.display());
        }
        self.sources.iter().for_each(|source| text += &format!("source\t{source}\n"));
        std::fs::write(Self::path(work), text).map_err(|e| format!("{}, {e}", Self::path(work).display()))
    }

    pub fn load(work: &Path) -> Result<Prepared, String> {
        let text = std::fs::read_to_string(Self::path(work)).map_err(|e| format!("{}, {e}, the game isn't prepared", Self::path(work).display()))?;
        let mut prepared = Prepared { game: PathBuf::new(), update: None, id: String::new(), dir: PathBuf::new(), sources: Vec::new(), library: PathBuf::new() };
        for (key, value) in text.lines().filter_map(|line| line.split_once('\t')) {
            match key {
                "game" => prepared.game = value.into(),
                "update" => prepared.update = Some(value.into()),
                "id" => prepared.id = value.into(),
                "dir" => prepared.dir = value.into(),
                "library" => prepared.library = value.into(),
                "source" => prepared.sources.push(value.into()),
                _ => {}
            }
        }
        Ok(prepared)
    }
}

/// what an error starts with where a compiler might still build the game.
pub const UNTRANSLATED: &str = "could not translate the game";

/// a game translated without a compiler, on the card by the handheld itself
/// or as the kit builds one. gives its title id.
pub fn translated(kit: &Kit, events: &(dyn Fn(Event) + Sync)) -> Result<String, String> {
    let (game, id, update, keys) = unpack(kit, events)?;
    // one in roms already goes with it
    let update = update.or_else(|| Some(kit.folders().rom(&id).with_extension("update.3ds")).filter(|update| update.is_file()));
    let dir = kit.work.join("recomp").join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}, {e}", dir.display()))?;
    events(Event::Note("== recompiling the game".to_owned()));
    let library = dir.join("title.so");
    std::env::set_var("RECOMP_HINTS", kit.folders().game(&id).join("title.hints"));
    let title = crate::bare::on_card(&game, update.as_deref(), &kit.folders(), &kit.kit.join("titles"), &library, events).map_err(|error| format!("{UNTRANSLATED}, {error}"))?;
    if let Some(parts) = title.mii_parts() {
        std::fs::write(dir.join("CFL_Res.dat"), parts).map_err(|error| format!("could not write the Mii parts, {error}"))?;
    }
    let child = if folders::is_child(&id) { Ok(None) } else { child_of(&game, kit.work, keys.as_ref()) };
    finish(kit, &Prepared { game, update, id: id.clone(), dir, sources: Vec::new(), library }, events)?;
    match child {
        Ok(Some(child)) => {
            let made = translated(&Kit { rom: &child, ..*kit }, events);
            let _ = std::fs::remove_file(&child);
            if let Err(error) = made {
                events(Event::Note(format!("== its Download Play child didn't build: {error}")));
            }
        }
        Ok(None) => {}
        Err(error) => events(Event::Note(format!("== its Download Play child is left out: {error}"))),
    }
    Ok(id)
}

/// the game unpacked, its title id, its update and the keys.
fn unpack(kit: &Kit, events: &(dyn Fn(Event) + Sync)) -> Result<(PathBuf, String, Option<PathBuf>, Option<Keys>), String> {
    let say = |text: String| events(Event::Note(text));
    std::fs::create_dir_all(kit.work).map_err(|e| format!("{}, {e}", kit.work.display()))?;
    let keys = kit.keys.map(decrypt::load_keys).transpose()?;
    let game = unpacked(kit.rom, kit.work, keys.as_ref(), &say)?;
    let id = title_id(&game)?;
    let name = std::fs::read_to_string(kit.kit.join("titles").join(&id).join("profile.toml"))
        .ok()
        .and_then(|profile| profile.lines().find_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"').map(str::to_owned)));
    let unnamed = if folders::is_child(&id) { "Download Play" } else { "(no profile yet)" };
    say(format!("== {id} {}", name.as_deref().unwrap_or(unnamed)));

    let update = extras(kit, &id, &kit.folders(), keys.as_ref(), &say)?;
    Ok((game, id, update, keys))
}

/// the game unpacked and recompiled to C, up to its compile.
pub fn prepare(kit: &Kit, events: &(dyn Fn(Event) + Sync)) -> Result<Prepared, String> {
    let say = |text: String| events(Event::Note(text));
    // zig's cache in work, cleared for each game rather than growing
    let cache = kit.work.join("zig-cache");
    let _ = std::fs::remove_dir_all(&cache);
    std::env::set_var("ZIG_GLOBAL_CACHE_DIR", &cache);
    std::env::set_var("ZIG_LOCAL_CACHE_DIR", &cache);
    let (game, id, update, _) = unpack(kit, events)?;
    let root = kit.folders();

    say("== recompiling the game for the handheld".to_owned());
    // the places the handheld ran the interpreter at, for the build to take,
    // and none of this PC's own
    let played = root.game(&id).join("title.hints");
    std::env::set_var("RECOMP_HINTS", &played);
    if std::fs::metadata(&played).is_ok_and(|meta| meta.len() > 0) {
        say("== with the places the handheld interpreted".to_owned());
    }
    // what a build of another game cut short left, this game's kept for it
    for entry in std::fs::read_dir(kit.work.join("recomp")).into_iter().flatten().flatten() {
        if entry.file_name() != id.as_str() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let recomp = kit.work.join("recomp").join(&id);
    let generated = build::generate(&game, |_| recomp.clone(), None, Some(&root), Some(&kit.kit.join("titles")), update.as_deref(), events)?;
    if let Some(parts) = generated.title.mii_parts() {
        std::fs::write(generated.dir.join("CFL_Res.dat"), parts).map_err(|error| format!("could not write the Mii parts, {error}"))?;
        say("the game carries the console's Mii parts, kept for Mii heads (experimental)".to_owned());
    }
    let library = generated.dir.join(recomp_abi::library_name(generated.title.program_id()));
    let prepared = Prepared { game, update, id, dir: generated.dir, sources: generated.sources, library };
    prepared.save(kit.work)?;
    Ok(prepared)
}

/// the updates and mods step alone, for the container's build, which does
/// the rest itself: the update decrypted, when there is one.
pub fn take(kit: &Kit, id: &str, say: &dyn Fn(String)) -> Result<Option<PathBuf>, String> {
    let keys = kit.keys.map(decrypt::load_keys).transpose()?;
    extras(kit, id, &kit.folders(), keys.as_ref(), say)
}

/// the game's update, DLC and mods picked, or without a pick the ones beside
/// its ROM that start ticked: the mods put in its mods folder, on, the DLC
/// beside its ROM, and the update decrypted for the build, the newest of them.
fn extras(kit: &Kit, id: &str, root: &Folders, keys: Option<&Keys>, say: &dyn Fn(String)) -> Result<Option<PathBuf>, String> {
    let number = u64::from_str_radix(id, 16).map_err(|_| format!("{id} is no title id"))?;
    let picked: Vec<Extra> = match kit.extras {
        Some(list) => list.iter().filter(|extra| extra.games.contains(&number)).cloned().collect(),
        None => beside::scan(&[(number, kit.rom.to_path_buf())]).into_iter().filter(Extra::ticked).collect(),
    };
    for extra in picked.iter().filter(|extra| extra.kind == Kind::Mod) {
        let name = extra.name.replace(['/', '\\', ':'], "-");
        let into = root.mods(id).join(name.trim());
        if into.exists() {
            let _ = std::fs::remove_file(into.join("off"));
            say(format!("== the mod {} is in mods already, on", extra.name));
        } else {
            say(format!("== putting in the mod {}", extra.name));
            // hidden from the engine till it's all there
            let part = root.mods(id).join(format!(".{}.part", name.trim()));
            let _ = std::fs::remove_dir_all(&part);
            beside::install(extra, &part)?;
            std::fs::rename(&part, &into).map_err(|e| format!("{}, {e}", into.display()))?;
        }
    }
    let dlc = picked.iter().filter_map(|extra| match extra.kind {
        Kind::Dlc { version } => Some((version, extra)),
        _ => None,
    });
    let beside = root.rom(id).with_extension("dlc.cia");
    match dlc.max_by_key(|(version, _)| *version) {
        Some((_, dlc)) if dlc.path == beside => {}
        Some((version, dlc)) => {
            say(format!("== with its DLC, {}", Extra::version_text(version)));
            let part = root.rom(id).with_extension("dlc.cia.part");
            std::fs::create_dir_all(root.roms()).map_err(|e| format!("{}, {e}", root.roms().display()))?;
            // the game runs without it
            if let Err(error) = decrypt::dlc(&dlc.path, &part, keys) {
                say(format!("== its DLC is left out, {error}"));
                let _ = std::fs::remove_file(&part);
            } else {
                std::fs::rename(&part, &beside).map_err(|e| format!("{}, {e}", beside.display()))?;
            }
        }
        None if beside.exists() => {
            say("== its DLC taken out of roms, it wasn't picked".to_owned());
            std::fs::remove_file(&beside).map_err(|e| format!("{}, {e}", beside.display()))?;
        }
        None => {}
    }
    let newest = picked.iter().filter_map(|extra| match extra.kind {
        Kind::Update { version } => Some((version, extra)),
        _ => None,
    });
    let Some((version, update)) = newest.max_by_key(|(version, _)| *version) else {
        return Ok(None);
    };
    say(format!("== with its update, {}", Extra::version_text(version)));
    let work = kit.work.join("update");
    std::fs::create_dir_all(&work).map_err(|e| format!("{}, {e}", work.display()))?;
    unpacked(&update.path, &work, keys, say).map(Some)
}

/// an update or DLC the player put with their games in own since the game went
/// on the card, beside its ROM there. one that doesn't open is left out.
pub fn beside_too(folders: &Folders, id: &str, own: &Path, say: &dyn Fn(String)) -> Result<(), String> {
    let number = u64::from_str_radix(id, 16).map_err(|_| format!("{id} is no title id"))?;
    let rom = folders.rom(id);
    let found = beside::scan(&[(number, rom.clone()), (number, own.join(id))]).into_iter().filter(Extra::ticked);
    let (mut list, more): (Vec<Extra>, Vec<Extra>) = found.partition(|extra| extra.path.starts_with(folders.roms()));
    let more: Vec<Extra> = more.into_iter().filter(|extra| !list.iter().any(|had| had.kind == extra.kind)).collect();
    if more.is_empty() {
        return Ok(());
    }
    list.extend(more);
    let (engine, work) = (folders.engine(), folders.root().join(folders::WORK));
    let keys = [own, folders.root()].map(|place| place.join("aes_keys.txt")).into_iter().find(|keys| keys.is_file());
    let kit = Kit { rom: &rom, out: folders.root(), kit: &engine, work: &work, precache: true, keys: keys.as_deref(), game_only: true, fetch: None, extras: Some(&list), on_card: true, moves: false };
    if let Err(error) = take(&kit, id, say).and_then(|update| update.map_or(Ok(()), |update| put_update(&update, &rom, say))) {
        say(format!("== its update is left out, {error}"));
        let _ = std::fs::remove_file(rom.with_extension("update.3ds.part"));
    }
    Ok(())
}

/// the update beside the game's ROM, unless it's the one there.
fn put_update(update: &Path, rom: &Path, say: &dyn Fn(String)) -> Result<(), String> {
    let (beside, part) = (rom.with_extension("update.3ds"), rom.with_extension("update.3ds.part"));
    if update != beside {
        say("== copying its update".to_owned());
        std::fs::copy(update, &part).map_err(|e| format!("{}, {e}", part.display()))?;
        std::fs::rename(&part, &beside).map_err(|e| format!("{}, {e}", beside.display()))?;
    }
    Ok(())
}

/// where a launcher goes: where the player has it, else beside the folder on
/// a card with the app's there.
fn launchers_in(top: &Path, on_card: bool, target: &str) -> PathBuf {
    let has = |place: &Path, target: &str| {
        let ending = format!("/{}/run\" {target}\n", folders::ENGINE);
        std::fs::read_dir(place).into_iter().flatten().flatten().any(|entry| {
            let path = entry.path();
            path.extension().is_some_and(|extension| extension == "sh") && std::fs::read(path).is_ok_and(|text| text.ends_with(ending.as_bytes()))
        })
    };
    let above = top.parent().filter(|_| on_card && top.ends_with(folders::FOLDER));
    above.filter(|above| !has(top, target) && !has(top, MANAGE) && has(above, MANAGE)).unwrap_or(top).to_owned()
}

/// what comes after the compile: the shaders, the font, and Pocket Native
/// put together around the game.
pub fn finish(kit: &Kit, prepared: &Prepared, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let at = |path: &Path, error: std::io::Error| format!("{}, {error}", path.display());
    let say = |text: String| events(Event::Note(text));
    let (game, id) = (&prepared.game, &prepared.id);
    let keys = kit.keys.map(decrypt::load_keys).transpose()?;
    let root = kit.folders();
    let top = root.root();
    let engine = root.engine();
    let games = root.game(id);

    let vertex = (!kit.on_card).then(|| shaders(game, id, &kit.kit.join("titles"), &root, kit.work, kit.precache, &say)).transpose()?;

    let font = kit.work.join("shared_font.bin");
    // another game's on the card, which may have no network
    let others = std::fs::read_dir(root.games()).into_iter().flatten().flatten().map(|game| game.path().join("sysdata").join("shared_font.bin"));
    if let Some(other) = others.filter(|other| kit.on_card && other.is_file()).next() {
        copy(&other, &font)?;
    }
    // the one with the handheld's tools, there or in the kit
    let shipped = [kit.kit.join(TOOLS), kit.kit.join("bin").join("aarch64").join(TOOLS)].map(|tools| tools.join("shared_font.bin"));
    if let Some(shipped) = shipped.iter().find(|shipped| !font.is_file() && shipped.is_file()) {
        copy(shipped, &font)?;
    }
    if !font.is_file() {
        say("== making the system font".to_owned());
        std::fs::write(&font, shared_font(&kit.get(FONT_URL)?)?).map_err(|e| at(&font, e))?;
    }

    say("== putting Pocket Native together".to_owned());
    let sysdata = games.join("sysdata");
    std::fs::create_dir_all(&sysdata).map_err(|e| at(&sysdata, e))?;
    if !kit.game_only {
        copy(&kit.kit.join("bin").join("aarch64").join("pocket-native"), &engine.join("pocket-native"))?;
        let titles = engine.join("titles");
        let _ = std::fs::remove_dir_all(&titles);
        copy_tree(&kit.kit.join("titles"), &titles)?;
        // what engine/run checks the engine against after a crash
        let sum = kit.kit.join("bin").join("aarch64").join("pocket-native.sha256");
        let _ = std::fs::remove_file(engine.join("pocket-native.sha256"));
        if sum.is_file() {
            copy(&sum, &engine.join("pocket-native.sha256"))?;
        }
        for name in ["drivers", TOOLS] {
            let from = kit.kit.join("bin").join("aarch64").join(name);
            if from.is_dir() {
                let _ = std::fs::remove_dir_all(engine.join(name));
                copy_tree(&from, &engine.join(name))?;
            }
        }
        for script in ["run", "migrate", "power", "3ds"] {
            copy(&kit.kit.join("scripts").join("device").join(format!("{script}.sh")), &engine.join(script))?;
        }
        copy(&kit.kit.join("assets").join("logo").join("pocket-native.png"), &engine.join("icon.png"))?;
        for licence in ["LICENSE", "CREDITS.md", "assets/fonts/OFL.txt", "bin/aarch64/THIRD_PARTY_LICENSES.txt"] {
            let from = kit.kit.join(licence);
            copy(&from, &engine.join(from.file_name().unwrap_or_default()))?;
        }
    }
    if !kit.on_card {
        let library = games.join("title.so");
        if crate::abi::pieces::whole(&prepared.library).is_file() {
            swap::put_pieces(&prepared.library, &library)?;
        } else {
            swap::remove_pieces(&library, 1);
            for left in [crate::abi::pieces::whole(&library), library.with_extension("code")] {
                let _ = std::fs::remove_file(left);
            }
            stripped(&prepared.library, &library)?;
        }
    }
    copy(&font, &sysdata.join("shared_font.bin"))?;
    mii_parts_everywhere(kit, keys.as_ref(), &prepared.dir, &root, &say)?;

    if home_menu(game, &games).is_err() {
        say("== no icon or banner taken from the game".to_owned());
    }

    // the handheld's ports list shows the game by its launcher, named as its
    // profile, else its HOME Menu name, without what FAT cards, Windows or a
    // frontend's quoting trip on.
    let name = std::fs::read_to_string(kit.kit.join("titles").join(id).join("profile.toml"))
        .ok()
        .and_then(|profile| profile.lines().find_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"').map(str::to_owned)))
        .or_else(|| std::fs::read_to_string(games.join("name.txt")).ok())
        .unwrap_or_default();
    let named: String = name.replace(": ", " - ").chars().filter(|c| !"\\/:*?\"<>|'!$`".contains(*c)).collect();
    let named = if named.trim().is_empty() { id.clone() } else { named.trim().to_owned() };
    // a child has no launcher of its own, Download Play starts it, which every
    // build puts beside the games: a host hands its child to one with none
    let shown = root.download_play();
    std::fs::create_dir_all(&shown).and_then(|()| std::fs::write(shown.join("name.txt"), "Download Play\n")).map_err(|e| at(&shown, e))?;
    let mut launchers = vec![("Download Play".to_owned(), DOWNLOAD_PLAY.to_owned())];
    if engine.join(TOOLS).is_dir() {
        launchers.push(("Pocket Native".to_owned(), MANAGE.to_owned()));
    }
    if !folders::is_child(id) {
        launchers.insert(0, (named, id.clone()));
    }
    for (named, target) in launchers {
        let top = launchers_in(top, kit.on_card, &target);
        let script = folders::launcher(&target);
        // two games of one name, a USA and a European copy, each keep their own
        let mut launcher = top.join(format!("{named}.sh"));
        if std::fs::read(&launcher).is_ok_and(|other| !String::from_utf8_lossy(&other).contains(&format!("\" {target}\n"))) {
            launcher = top.join(format!("{named} ({target}).sh"));
        }
        std::fs::write(&launcher, &script).map_err(|e| at(&launcher, e))?;
        // the one an earlier build named by the title id, and the app's in 0.7.2
        for old in [format!("{id}.sh"), "Manage Games.sh".to_owned()].map(|name| top.join(name)) {
            if old != launcher && std::fs::read(&old).is_ok_and(|old| old == script.as_bytes()) {
                let _ = std::fs::remove_file(&old);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755));
        }
    }

    let size = trimmed_size(&game).map_err(|e| at(&game, e))?;
    let target = root.rom(id);
    // one the same as before is left as it is, its time with it, for a copy
    // to the card to skip
    if std::fs::metadata(&target).is_ok_and(|meta| meta.len() == size) && same_start(&game, &target, size) {
        say("== the game is in roms already".to_owned());
    } else if (kit.moves || kit.on_card && game != kit.rom) && std::fs::create_dir_all(root.roms()).and_then(|()| std::fs::rename(game, &target)).is_ok() {
        say("== the game is in roms now".to_owned());
        // without the card's padding
        let _ = std::fs::File::options().write(true).open(&target).and_then(|file| file.set_len(size));
    } else {
        say("== copying the game".to_owned());
        let mut from = std::fs::File::open(&game).map_err(|e| at(&game, e))?;
        // beside it first, a build from the copy in roms reading it whole
        let part = target.with_extension("3ds.part");
        std::fs::create_dir_all(root.roms()).map_err(|e| at(&root.roms(), e))?;
        {
            let mut to = std::fs::File::create(&part).map_err(|e| at(&part, e))?;
            std::io::copy(&mut std::io::Read::take(&mut from, size), &mut to).map_err(|e| at(&part, e))?;
        }
        drop(from);
        std::fs::rename(&part, &target).map_err(|e| at(&target, e))?;
    }
    // the update beside the game, which the engine takes when it's there:
    // gone with the game built without one
    let beside = target.with_extension("update.3ds");
    match &prepared.update {
        Some(update) => put_update(update, &target, &say)?,
        None if beside.exists() => {
            say("== its update taken out of roms, it wasn't picked".to_owned());
            std::fs::remove_file(&beside).map_err(|e| at(&beside, e))?;
        }
        None => {}
    }
    // the unpacked and decrypted copies, up to a card's size each
    for name in ["game.cci", "game.cia", "game.3ds", "game.decrypted.3ds"] {
        let _ = std::fs::remove_file(kit.work.join(name));
    }
    let _ = std::fs::remove_dir_all(kit.work.join("update"));
    let kept = games.join("vertex");
    if let Some(vertex) = vertex {
        let _ = std::fs::remove_dir_all(&kept);
        keep_shaders(&vertex, &kept)?;
    }
    if kit.on_card {
        // a game cut short here is one to add again: its library comes last
        swap::sync(&target).map_err(|e| at(&target, e))?;
        swap::sync_names(&root.roms());
        #[cfg(unix)]
        let _held = crate::update::held(&games, true)?;
        swap::put_pieces(&prepared.library, &games.join("title.so"))?;
    }
    // the version, and what the library is linked from, for a handheld to
    // compile only what changes
    std::fs::write(games.join(BUILT), concat!(env!("CARGO_PKG_VERSION"), "\n")).map_err(|e| at(&games, e))?;
    let parts = games.join("parts");
    let _ = std::fs::remove_dir_all(&parts);
    // a phone builds whole games itself
    if let Some(mut made) = Parts::made(&prepared.dir).filter(|_| cfg!(not(target_os = "android"))) {
        made.library = parts::hash_file(&games.join("title.so")).map_err(|e| at(&games, e))?;
        made.packs = vec![parts::pack(&prepared.dir, &prepared.sources, &parts)?];
        made.save(&parts)?;
    }
    let _ = std::fs::remove_dir_all(kit.work.join("zig-cache"));
    // the game's sources, objects and unstripped library, never read again:
    // 2.2 GB of them for smash
    let _ = std::fs::remove_dir_all(kit.work.join("recomp").join(id));
    Ok(())
}

/// the game's shaders found and the list of those to build before it
/// starts, in a folder of work.
pub fn shaders(game: &Path, id: &str, titles: &Path, root: &Folders, work: &Path, precache: bool, say: &(dyn Fn(String) + Sync)) -> Result<PathBuf, String> {
    let at = |path: &Path, error: std::io::Error| format!("{}, {error}", path.display());
    say("== finding the game's shaders".to_owned());
    // the title's own list first, with what the handheld built, then every
    // other title's
    let mut lists = Vec::new();
    if precache {
        let mut own = titles.join(&id).join("shaders.txt");
        let played = root.saves(id).join("shaders.txt");
        let learned = work.join(format!("played-{id}.txt"));
        let _ = std::fs::remove_file(&learned);
        let learning = played.is_file().then(|| std::panic::catch_unwind(|| crate::precache::learn_into(&game, &played, &learned)));
        if let Some(Ok(Ok(summary))) = learning {
            say(summary);
            copy(&learned, &root.root().join("shaders to share").join(format!("{id}.txt")))?;
            let text = std::fs::read_to_string(&learned).unwrap_or_default();
            let ours = std::fs::read_to_string(&own).unwrap_or_default();
            let mut lines: Vec<&str> = text.lines().skip(1).chain(ours.lines().skip(1)).collect();
            lines.sort_unstable();
            lines.dedup();
            own = work.join(format!("own-{id}.txt"));
            let header = text.lines().next().unwrap_or_default();
            std::fs::write(&own, std::iter::once(header).chain(lines).map(|line| format!("{line}\n")).collect::<String>()).map_err(|e| at(&own, e))?;
        }
        lists.push(own);
        let others = std::fs::read_dir(&titles).into_iter().flatten().flatten().map(|entry| entry.path().join("shaders.txt"));
        lists.extend(others.filter(|list| list.is_file() && *list != titles.join(&id).join("shaders.txt")));
    }
    let vertex = work.join("vertex");
    let _ = std::fs::remove_dir_all(&vertex);
    let lists: Vec<&Path> = lists.iter().map(PathBuf::as_path).collect();
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::shaders::extract(&game, Some(&vertex), precache.then_some(lists.as_slice()), &say)));
    if !matches!(found, Ok(Ok(()))) {
        say("== none found, they get built as the game needs them".to_owned());
    }
    Ok(vertex)
}

/// what the engine takes of the shaders found, put in kept, a new folder.
pub fn keep_shaders(vertex: &Path, kept: &Path) -> Result<(), String> {
    if vertex.join("vertex.txt").is_file() {
        for entry in std::fs::read_dir(vertex).map_err(|e| format!("{}, {e}", vertex.display()))?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "vertex.txt" || name == "precache.txt" || name.ends_with(".pica") {
                copy(&entry.path(), &kept.join(&*name))?;
            }
        }
    }
    Ok(())
}

/// whether the first size bytes of a are all of b.
fn same_start(a: &Path, b: &Path, size: u64) -> bool {
    use std::io::Read;
    if a == b {
        return true;
    }
    let (Ok(a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let mut a = a.take(size);
    let (mut one, mut two) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let read = a.read(&mut one).unwrap_or(0);
        if read == 0 {
            return b.read(&mut two[..1]).is_ok_and(|more| more == 0);
        }
        if b.read_exact(&mut two[..read]).is_err() || one[..read] != two[..read] {
            return false;
        }
    }
}

/// the game's HOME Menu look beside its build for frontends, as
/// tools/banner.py puts it: icon.png and name.txt from its SMDH, and from
/// its banner banner.bin as it is, the 3D models as .cgfx and the jingle as
/// banner.bcwav and banner.wav.
fn home_menu(game: &Path, folder: &Path) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(game)?;
    let mut read = |at: u64, size: usize| -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; size];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    let word = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let header = read(0, 0x200)?;
    if &header[0x100..0x104] != b"NCSD" {
        return Err(invalid());
    }
    let first = word(&header, 0x120) as u64 * 0x200;
    let ncch = read(first, 0x200)?;
    if &ncch[0x100..0x104] != b"NCCH" {
        return Err(invalid());
    }
    let exefs = first + word(&ncch, 0x1A0) as u64 * 0x200;
    let table = read(exefs, 0x200)?;
    for entry in table[..160].chunks_exact(16) {
        let (offset, size) = (word(entry, 8) as u64, word(entry, 12) as usize);
        match &entry[..8] {
            b"icon\0\0\0\0" if size > 0 => icon(&read(exefs + 0x200 + offset, size)?, folder)?,
            b"banner\0\0" if size > 0 => banner(&read(exefs + 0x200 + offset, size)?, folder)?,
            _ => {}
        }
    }
    Ok(())
}

/// name.txt, the English name, else the Japanese one, the long name where
/// the short one is cut off, and the large icon as icon.png.
fn icon(smdh: &[u8], folder: &Path) -> std::io::Result<()> {
    if smdh.len() < 0x36C0 || &smdh[..4] != b"SMDH" {
        return Ok(());
    }
    let text = |at: usize, len: usize| {
        let units: Vec<u16> = smdh[at..at + len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        String::from_utf16_lossy(&units).split_whitespace().collect::<Vec<_>>().join(" ")
    };
    for language in [1, 0] {
        let at = 0x8 + language * 0x200;
        let (short, long) = (text(at, 0x80), text(at + 0x80, 0x100));
        let name = if long.len() > short.len() && long.starts_with(short.trim_end_matches('…')) { long } else { short };
        if !name.is_empty() {
            std::fs::write(folder.join("name.txt"), name)?;
            break;
        }
    }
    // 48x48 RGB565, in 8x8 tiles, each in Morton order
    let mut rgb = vec![0u8; 48 * 48 * 3];
    for (index, color) in smdh[0x24C0..0x24C0 + 48 * 48 * 2].chunks_exact(2).enumerate() {
        let (tile, inside) = (index / 64, index % 64);
        let (mut x, mut y) = (tile % 6 * 8, tile / 6 * 8);
        for bit in 0..3 {
            x += (inside >> (2 * bit) & 1) << bit;
            y += (inside >> (2 * bit + 1) & 1) << bit;
        }
        let value = u16::from_le_bytes([color[0], color[1]]);
        let (r, g, b) = ((value >> 11 & 31) as u8, (value >> 5 & 63) as u8, (value & 31) as u8);
        rgb[(y * 48 + x) * 3..][..3].copy_from_slice(&[r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]);
    }
    std::fs::write(folder.join("icon.png"), png(48, &rgb))
}

/// an RGB picture as a PNG, width pixels a line.
fn png(width: usize, rgb: &[u8]) -> Vec<u8> {
    let crc32 = |bytes: &[u8]| !bytes.iter().fold(!0u32, |crc, &byte| (0..8).fold(crc ^ byte as u32, |crc, _| crc >> 1 ^ (crc & 1) * 0xEDB8_8320));
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind.iter().chain(data));
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    };
    let height = rgb.len() / (width * 3);
    let header: Vec<u8> = [(width as u32).to_be_bytes(), (height as u32).to_be_bytes()].concat().into_iter().chain([8, 2, 0, 0, 0]).collect();
    let lines: Vec<u8> = rgb.chunks(width * 3).flat_map(|line| std::iter::once(0).chain(line.iter().copied())).collect();
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&lines, 9));
    chunk(b"IEND", &[]);
    out
}

const REGIONS: [&str; 13] = ["eur-english", "eur-french", "eur-german", "eur-italian", "eur-spanish", "eur-dutch", "eur-portuguese",
    "eur-russian", "jpn-japanese", "usa-english", "usa-french", "usa-spanish", "usa-portuguese"];

/// banner.bin, the 3D models in it, the common one and each region's, and
/// its jingle.
fn banner(cbmd: &[u8], folder: &Path) -> std::io::Result<()> {
    std::fs::write(folder.join("banner.bin"), cbmd)?;
    if cbmd.get(..4) != Some(b"CBMD") {
        return Ok(());
    }
    let word = |at: usize| cbmd.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let models = std::iter::once(("banner.cgfx".to_owned(), word(0x8)))
        .chain(REGIONS.iter().enumerate().map(|(index, region)| (format!("banner.{region}.cgfx"), word(0xC + index * 4))));
    for (name, offset) in models {
        if let Some(model) = cbmd.get(offset..).filter(|_| offset != 0).and_then(lz11).filter(|model| !model.is_empty()) {
            std::fs::write(folder.join(name), model)?;
        }
    }
    let at = word(0x84);
    if at != 0 && cbmd.get(at..at + 4) == Some(b"CWAV") {
        let cwav = &cbmd[at..(at + word(at + 0xC)).min(cbmd.len())];
        std::fs::write(folder.join("banner.bcwav"), cwav)?;
        if let Some(wav) = wav(cwav) {
            std::fs::write(folder.join("banner.wav"), wav)?;
        }
    }
    Ok(())
}

/// the jingle as 16-bit PCM: DSP-ADPCM, PCM16 or PCM8.
fn wav(cwav: &[u8]) -> Option<Vec<u8>> {
    let half = |at: usize| cwav.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let word = |at: usize| cwav.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let (mut info, mut data) = (None, None);
    for entry in 0..half(0x10)?.min(4) as usize {
        let (kind, offset, size) = (half(0x14 + entry * 12)?, word(0x18 + entry * 12)?, word(0x1C + entry * 12)?);
        match kind {
            0x7000 => info = Some(offset + 8),
            0x7001 => data = Some((offset + 8, offset + size)),
            _ => {}
        }
    }
    let (info, (first, end)) = (info?, data?);
    let (encoding, rate, count, table) = (*cwav.get(info)?, word(info + 4)?, word(info + 12)?, info + 0x14);
    let channels = word(table)?;
    if encoding > 2 || !(1..=2).contains(&channels) || rate == 0 || count == 0 {
        return None;
    }
    let mut decoded = Vec::new();
    for channel in 0..channels {
        let about = table + word(table + 8 + channel * 8)?;
        let samples = cwav.get(first + word(about + 4)?..end.min(cwav.len())).unwrap_or_default();
        decoded.push(match encoding {
            2 => {
                let at = about + word(about + 0xC)?;
                let coefficients = (0..16).map(|i| half(at + i * 2).map(|c| c as i16 as i64)).collect::<Option<Vec<_>>>()?;
                adpcm(samples, &coefficients, count)
            }
            1 => samples.chunks_exact(2).take(count).map(|b| i16::from_le_bytes([b[0], b[1]])).collect(),
            _ => samples.iter().take(count).map(|&b| b as i8 as i16 * 256).collect(),
        });
    }
    let frames = decoded.iter().map(Vec::len).min()?;
    let pcm: Vec<u8> = (0..frames).flat_map(|i| decoded.iter().map(move |samples| samples[i])).flat_map(i16::to_le_bytes).collect();
    let (channels, rate) = (channels as u32, rate as u32);
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend(b"RIFF".iter().copied().chain((36 + pcm.len() as u32).to_le_bytes()).chain(*b"WAVEfmt ").chain(16u32.to_le_bytes()));
    out.extend(1u16.to_le_bytes().into_iter().chain((channels as u16).to_le_bytes()).chain(rate.to_le_bytes()).chain((rate * channels * 2).to_le_bytes()));
    out.extend(((channels * 2) as u16).to_le_bytes().into_iter().chain(16u16.to_le_bytes()).chain(*b"data").chain((pcm.len() as u32).to_le_bytes()));
    out.extend(pcm);
    Some(out)
}

fn adpcm(data: &[u8], coefficients: &[i64], count: usize) -> Vec<i16> {
    let mut samples = Vec::with_capacity(count.min(data.len() * 2));
    let (mut old, mut older) = (0i64, 0i64);
    for frame in data.chunks(8) {
        let scale = 1i64 << (frame[0] & 0xF);
        let index = (frame[0] >> 4 & 7) as usize;
        let (first, second) = (coefficients[index * 2], coefficients[index * 2 + 1]);
        for &byte in &frame[1..] {
            for nibble in [byte >> 4, byte & 0xF] {
                if samples.len() == count {
                    return samples;
                }
                let nibble = nibble as i64 - if nibble >= 8 { 16 } else { 0 };
                let sample = ((nibble * scale * 2048 + first * old + second * older) >> 11).clamp(-32768, 32767);
                (older, old) = (old, sample);
                samples.push(sample as i16);
            }
        }
    }
    samples
}

/// the library without its symbol table, through zig's objcopy or the
/// llvm-strip beside the compiler, which keep the symbols the engine looks up.
fn stripped(from: &Path, to: &Path) -> Result<(), String> {
    let compiler = PathBuf::from(std::env::var_os("CC").unwrap_or_default());
    let llvm = compiler.with_file_name(if cfg!(windows) { "llvm-strip.exe" } else { "llvm-strip" });
    let mut strip = crate::compile::program(&compiler);
    if compiler.file_stem().is_some_and(|stem| stem == "zig") {
        // zig builds its objcopy first, which newer macOS can't link
        strip.args(["objcopy", "--strip-all"]).args([from, to]).stderr(std::process::Stdio::null());
    } else if llvm.is_file() {
        strip = crate::compile::program(&llvm);
        strip.arg("-o").args([to, from]);
    } else {
        return copy(from, to);
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}, {e}", parent.display()))?;
    }
    if strip.status().is_ok_and(|s| s.success()) { Ok(()) } else { copy(from, to) }
}

/// the game itself, decrypted into work when it is a .cia or still
/// encrypted, and unpacked first when it is a Z3DS one.
fn unpacked(rom: &Path, work: &Path, keys: Option<&Keys>, say: &dyn Fn(String)) -> Result<PathBuf, String> {
    let extension = rom.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let mut game = rom.to_path_buf();
    if extension == "zcci" || extension == "zcia" {
        say(format!("== decompressing the .{extension} (Z3DS)"));
        // read as it goes, a game being up to 4 GiB and a phone or a page
        // not having that to spare
        use std::io::{BufRead, Read, Seek};
        use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
        let mut data = std::fs::File::open(rom).map_err(|e| format!("{}, {e}", rom.display()))?;
        let mut head = [0u8; 32];
        data.read_exact(&mut head).map_err(|_| "the Z3DS header is cut short")?;
        let skip = u16::from_le_bytes([head[10], head[11]]) as u64 + u32::from_le_bytes(head[12..16].try_into().unwrap()) as u64;
        let size = u64::from_le_bytes(head[24..32].try_into().unwrap());
        data.seek(std::io::SeekFrom::Start(skip)).map_err(|e| format!("{}, {e}", rom.display()))?;
        let mut data = std::io::BufReader::new(data);
        game = work.join(format!("game.{}", &extension[1..]));
        let mut file = std::fs::File::create(&game).map_err(|e| format!("{}, {e}", game.display()))?;
        let failed = |e: std::io::Error| format!("decompressing, {e}");
        // zstd's seekable format: a frame for each piece, the seek table in a frame to skip
        let mut written = 0;
        while !data.fill_buf().map_err(failed)?.is_empty() {
            let skipped = match ruzstd::decoding::StreamingDecoder::new(&mut data) {
                Ok(mut frame) => {
                    written += std::io::copy(&mut frame, &mut file).map_err(failed)?;
                    0
                }
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => length as u64,
                Err(e) => return Err(format!("the Z3DS data, {e}")),
            };
            std::io::copy(&mut (&mut data).take(skipped), &mut std::io::sink()).map_err(failed)?;
        }
        if size != 0 && written != size {
            return Err(format!("the Z3DS game came out {written} bytes, its header says {size}"));
        }
    }
    if cia(&game)? {
        say("== decrypting the .cia".to_owned());
        let out = work.join("game.3ds");
        decrypt::decrypt(&game, &out, keys)?;
        return Ok(out);
    }
    if encrypted(&game)? {
        say("== decrypting the game".to_owned());
        let out = work.join("game.decrypted.3ds");
        decrypt::decrypt(&game, &out, keys)?;
        return Ok(out);
    }
    Ok(game)
}

/// whether a file is a .cia, whatever its name says.
fn cia(game: &Path) -> Result<bool, String> {
    use std::io::Read;
    let mut size = [0u8; 4];
    let mut file = std::fs::File::open(game).map_err(|e| format!("{}, {e}", game.display()))?;
    Ok(file.read_exact(&mut size).is_ok() && u32::from_le_bytes(size) == crate::rom::CIA_HEADER_SIZE)
}

/// whether a card image's first partition lacks the no-crypto flag, as one
/// encrypted or decrypted by an older tool that left the flag set.
fn encrypted(game: &Path) -> Result<bool, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(game).map_err(|e| format!("{}, {e}", game.display()))?;
    let mut header = [0u8; 0x200];
    if file.read_exact(&mut header).is_err() || &header[0x100..0x104] != b"NCSD" {
        return Ok(false);
    }
    let first = u32::from_le_bytes(header[0x120..0x124].try_into().unwrap()) as u64 * 0x200;
    let mut flags = [0u8];
    file.seek(SeekFrom::Start(first + 0x18F)).and_then(|_| file.read_exact(&mut flags)).map_err(|_| "the image's first partition is cut short")?;
    Ok(flags[0] & 4 == 0)
}

/// the image's title id, refusing one still encrypted.
fn title_id(game: &Path) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(game).map_err(|e| format!("{}, {e}", game.display()))?;
    let mut header = [0u8; 0x200];
    file.read_exact(&mut header).map_err(|_| format!("{} is not a .3ds/.cci image", game.display()))?;
    if &header[0x100..0x104] != b"NCSD" {
        return Err(format!("{} is not a .3ds/.cci image", game.display()));
    }
    let id = u64::from_le_bytes(header[0x108..0x110].try_into().unwrap());
    // an update or DLC alone has the code but little of the game's files:
    // white screens and nothing on the bottom one
    match id >> 32 {
        0x0004_000E => return Err(format!("{id:016X} is an update, not the game: build from the game's own .3ds/.cia")),
        0x0004_008C => return Err(format!("{id:016X} is DLC, not the game: build from the game's own .3ds/.cia")),
        _ => {}
    }
    let first = u32::from_le_bytes(header[0x120..0x124].try_into().unwrap()) as u64 * 0x200;
    let mut ncch = [0u8; 0x200];
    file.seek(SeekFrom::Start(first)).and_then(|_| file.read_exact(&mut ncch)).map_err(|_| "the image's first partition is cut short")?;
    if &ncch[0x100..0x104] != b"NCCH" {
        return Err("the image's first partition is not an NCCH".into());
    }
    if ncch[0x18F] & 4 == 0 {
        return Err("the image is still encrypted after decrypting it".into());
    }
    Ok(format!("{id:016X}"))
}

/// the image without the card's padding: up to the end of its last
/// partition, as the card's table gives them.
fn trimmed_size(game: &Path) -> std::io::Result<u64> {
    use std::io::Read;
    let size = std::fs::metadata(game)?.len();
    let mut header = [0u8; 0x200];
    std::fs::File::open(game)?.read_exact(&mut header)?;
    let unit = 0x200u64 << header[0x18E];
    let end = (0..8)
        .map(|i| {
            let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap()) as u64;
            word(0x120 + 8 * i) + word(0x124 + 8 * i)
        })
        .max()
        .unwrap_or(0);
    Ok(if end > 0 && end * unit < size { end * unit } else { size })
}

/// the file at url, through curl, which Windows and Linux both have.
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let output = std::process::Command::new("curl").args(["-sSfL", "--connect-timeout", "30", url]).output().map_err(|e| format!("could not run curl, {e}"))?;
    if !output.status.success() {
        return Err(format!("could not download {url}, {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(output.stdout)
}

/// the bytes of an archive written out as a C header.
fn header_bytes(text: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(text);
    text.split("0x").skip(1).filter_map(|hex| u8::from_str_radix(hex.get(..2)?, 16).ok()).collect()
}

/// the files of a level 3 RomFS, by name.
fn romfs_files(data: &[u8]) -> Vec<(String, &[u8])> {
    let word = |at: usize| data.get(at..at + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) as usize);
    let quad = |at: usize| data.get(at..at + 8).map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()) as usize);
    let (Some(0x28), Some(files_at), Some(files_size), Some(data_at)) = (word(0), word(0x1C), word(0x20), word(0x24)) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    let mut at = 0;
    while at + 0x20 <= files_size {
        let entry = files_at + at;
        let (Some(offset), Some(size), Some(name_size)) = (quad(entry + 8), quad(entry + 16), word(entry + 0x1C)) else { break };
        let name: Vec<u16> = data.get(entry + 0x20..entry + 0x20 + name_size).unwrap_or_default().chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        if let Some(bytes) = data.get(data_at + offset..data_at + offset + size) {
            files.push((String::from_utf16_lossy(&name), bytes));
        }
        at += 0x20 + (name_size + 3 & !3);
    }
    files
}

/// LZ11, as the system archives keep their files.
fn lz11(source: &[u8]) -> Option<Vec<u8>> {
    if source.first() != Some(&0x11) {
        return None;
    }
    let size = source.get(1..4).map(|bytes| bytes[0] as usize | (bytes[1] as usize) << 8 | (bytes[2] as usize) << 16)?;
    let mut out: Vec<u8> = Vec::with_capacity(size);
    let mut i = 4;
    while out.len() < size {
        let flags = *source.get(i)?;
        i += 1;
        for bit in 0..8 {
            if out.len() >= size {
                break;
            }
            if flags & (0x80 >> bit) == 0 {
                out.push(*source.get(i)?);
                i += 1;
                continue;
            }
            let byte = |k: usize| source.get(i + k).map(|&b| b as usize);
            let (count, distance) = match byte(0)? >> 4 {
                0 => {
                    let found = ((byte(0)? & 0xF) << 4 | byte(1)? >> 4) + 0x11;
                    let distance = (byte(1)? & 0xF) << 8 | byte(2)?;
                    i += 3;
                    (found, distance)
                }
                1 => {
                    let found = ((byte(0)? & 0xF) << 12 | byte(1)? << 4 | byte(2)? >> 4) + 0x111;
                    let distance = (byte(2)? & 0xF) << 8 | byte(3)?;
                    i += 4;
                    (found, distance)
                }
                short => {
                    let distance = (byte(0)? & 0xF) << 8 | byte(1)?;
                    i += 2;
                    (short + 1, distance)
                }
            };
            for _ in 0..count {
                let from = out.len().checked_sub(distance + 1)?;
                out.push(out[from]);
            }
        }
    }
    Some(out)
}

/// shared_font.bin, the 0x80-byte APT header and the BCFNT unrelocated,
/// from Azahar's open-source font archive.
fn shared_font(archive_header: &[u8]) -> Result<Vec<u8>, String> {
    let romfs = header_bytes(archive_header);
    let compressed = romfs_files(&romfs).into_iter().find(|(name, _)| name == "cbf_std.bcfnt.lz").ok_or("the font archive has no cbf_std.bcfnt.lz")?.1;
    let mut font = lz11(compressed).filter(|font| font.starts_with(b"CFNT")).ok_or("the font archive's font is not LZ11 BCFNT")?;
    font[3] = b'U';
    let mut out = vec![0u8; 0x80];
    out[..12].copy_from_slice(&[2u32, 1, font.len() as u32].map(u32::to_le_bytes).concat());
    out.extend(font);
    Ok(out)
}

/// whether data is the console's Mii parts: their version, then the twenty
/// parts' offsets in order, the first just past them, inside the file.
fn is_mii_parts(data: &[u8]) -> bool {
    let words: Vec<u32> = data.chunks_exact(4).take(21).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())).collect();
    words.len() == 21 && words[0] == 0x0509_0014 && words[1] == 0x54 && words[1..].windows(2).all(|pair| pair[0] <= pair[1]) && (words[20] as usize) < data.len()
}

/// the Mii parts in data, itself or a file of its RomFS.
fn mii_parts(data: &[u8]) -> Option<Vec<u8>> {
    std::iter::once(data).chain(romfs_files(data).into_iter().map(|(_, file)| file)).find(|found| is_mii_parts(found)).map(<[u8]>::to_vec)
}

/// the console's Mii parts in every game's sysdata, from the kit's folder,
/// a game that carries them (Animal Crossing: New Leaf does) or Nintendo's
/// servers with the keys' common key, kept in work for the builds after,
/// else Azahar's placeholder.
fn mii_parts_everywhere(kit: &Kit, keys: Option<&Keys>, recomp: &Path, root: &Folders, say: &dyn Fn(String)) -> Result<(), String> {
    let write = |path: &Path, data: &[u8]| std::fs::write(path, data).map_err(|e| format!("{}, {e}", path.display()));
    let kept = kit.work.join("mii_parts.dat");
    let own = ["CFL_Res.dat", "00000000.app.romfs"].iter().filter_map(|name| std::fs::read(kit.kit.join(name)).ok()).find_map(|data| mii_parts(&data));
    if let Some(parts) = own {
        write(&kept, &parts)?;
    } else if !kept.is_file() {
        if let Some(parts) = std::fs::read(recomp.join("CFL_Res.dat")).ok().or_else(|| keys.and_then(|keys| mii_parts_from_nintendo(kit, keys, say))) {
            write(&kept, &parts)?;
        }
    }
    let placeholder = kit.work.join("mii_placeholder.dat");
    if !kept.is_file() && !placeholder.is_file() {
        match kit.get(MII_URL).map(|header| mii_parts(&header_bytes(&header))) {
            Ok(Some(parts)) => write(&placeholder, &parts)?,
            _ => say("== no Mii placeholder, Mii heads stay blank".to_owned()),
        }
    }
    let (parts, placeholder) = (std::fs::read(&kept).ok(), std::fs::read(&placeholder).ok());
    // Download Play's children draw the console's Miis too
    let folders = [root.download_play(), root.games()];
    for sysdata in folders.iter().flat_map(std::fs::read_dir).flatten().flatten().map(|entry| entry.path().join("sysdata")).filter(|dir| dir.is_dir()) {
        if let Some(parts) = &parts {
            write(&sysdata.join("CFL_Res.dat"), parts)?;
            let _ = std::fs::remove_file(sysdata.join("CFL_Res.placeholder.dat"));
        } else if let Some(parts) = &placeholder {
            write(&sysdata.join("CFL_Res.placeholder.dat"), parts)?;
        }
    }
    Ok(())
}

/// the console's Mii parts from Nintendo's update servers, the way a 3DS gets
/// its system data: the Mii data title's ticket, metadata and content, the
/// title key opened with the keys' common key.
fn mii_parts_from_nintendo(kit: &Kit, keys: &Keys, say: &dyn Fn(String)) -> Option<Vec<u8>> {
    const CDN: &str = "http://nus.cdn.c.shop.nintendowifi.net/ccs/download/0004009b00010202/";
    let (ticket, tmd) = match kit.get(&format!("{CDN}cetk")).and_then(|ticket| Ok((ticket, kit.get(&format!("{CDN}tmd"))?))) {
        Ok(both) => both,
        Err(error) => {
            say(format!("== Nintendo's servers can't be reached for the Mii parts, {error}"));
            return None;
        }
    };
    let Ok(key) = decrypt::title_key(&ticket, Some(keys)) else {
        say("== the aes_keys.txt has no common key, no Mii parts from Nintendo's servers".to_owned());
        return None;
    };
    for (id, index, kind, size) in decrypt::contents(&tmd).ok()? {
        let mut content = kit.get(&format!("{CDN}{id:08x}")).ok()?;
        content.truncate(size as usize);
        if kind & 1 != 0 {
            decrypt::cbc(&key, decrypt::content_iv(index), &mut content);
        }
        let mut plain = std::io::Cursor::new(Vec::new());
        decrypt::ncch(&mut std::io::Cursor::new(&content), 0, &mut plain, 0, content.len() as u64, Some(keys), true).ok()?;
        let ncch = plain.into_inner();
        let word = |at: usize| ncch.get(at..at + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) as usize);
        // the RomFS's level 3, past the IVFC header and master hash, on a
        // block of its own
        let romfs = word(0x1B0)? * 0x200;
        let block = 1usize.checked_shl(word(romfs + 0x4C)? as u32)?;
        let level3 = ncch.get(romfs + (0x60 + word(romfs + 0x08)?).div_ceil(block) * block..)?;
        if let Some((_, parts)) = romfs_files(level3).into_iter().find(|(_, file)| is_mii_parts(file)) {
            say("== the console's Mii parts from Nintendo's servers, for Mii heads (experimental)".to_owned());
            return Some(parts.to_vec());
        }
    }
    None
}

/// copies a file, its permissions with it, the folder it goes in made.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}, {e}", parent.display()))?;
    }
    // the bytes, then the permissions where the file system takes them: an
    // SD card under Android refuses them, which fails std's copy whole
    let failed = |e: std::io::Error| format!("copying {} to {}, {e}", from.display(), to.display());
    std::io::copy(&mut std::fs::File::open(from).map_err(failed)?, &mut std::fs::File::create(to).map_err(failed)?).map_err(failed)?;
    if let Ok(metadata) = std::fs::metadata(from) {
        let _ = std::fs::set_permissions(to, metadata.permissions());
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}, {e}", from.display()))?.flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            copy(&entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_goes_where_the_player_has_them() {
        let ports = std::env::temp_dir().join(format!("pocket-native-launchers-{}", std::process::id()));
        let top = ports.join(folders::FOLDER);
        std::fs::create_dir_all(&top).unwrap();
        let (one, two) = ("0004000000AA0100", "0004000000AA0200");
        assert_eq!(launchers_in(&top, true, one), top);
        std::fs::write(ports.join("Pocket Native.sh"), folders::launcher(MANAGE)).unwrap();
        std::fs::write(top.join("One.sh"), folders::launcher(one)).unwrap();
        assert_eq!((launchers_in(&top, true, one), launchers_in(&top, true, two)), (top.clone(), ports.clone()));
        assert_eq!(launchers_in(&top, false, two), top, "the kit's own folder");
        // a folder of another name isn't found from beside it
        let other = ports.join("Mine");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(launchers_in(&other, true, two), other);
        std::fs::write(top.join("Pocket Native.sh"), folders::launcher(MANAGE)).unwrap();
        assert_eq!(launchers_in(&top, true, two), top);
        std::fs::remove_dir_all(&ports).unwrap();
    }

    #[test]
    fn an_update_put_with_the_games_later_goes_in_once() {
        let root = std::env::temp_dir().join(format!("pn-later-{}", std::process::id()));
        let (folders, own, id) = (Folders::new(root.join("Pocket Native")), root.join("3ds"), "0004000000AA0100");
        std::fs::create_dir_all(folders.roms()).unwrap();
        std::fs::create_dir_all(own.join("updates")).unwrap();
        std::fs::write(folders.rom(id), b"the game").unwrap();
        // an update's image, decrypted, its title version in it
        let image = |version: u16| {
            let mut image = vec![0u8; 0x4200];
            image[0x100..0x104].copy_from_slice(b"NCSD");
            image[0x120] = 0x20;
            image[0x310..0x312].copy_from_slice(&version.to_le_bytes());
            image[0x4100..0x4104].copy_from_slice(b"NCCH");
            image[0x4118..0x4120].copy_from_slice(&0x0004_000E_00AA_0100u64.to_le_bytes());
            image[0x418F] = 4;
            image
        };
        let said = std::cell::RefCell::new(Vec::new());
        let again = || {
            said.borrow_mut().clear();
            beside_too(&folders, id, &own, &|line| said.borrow_mut().push(line)).unwrap();
            (std::fs::read(folders.rom(id).with_extension("update.3ds")).ok(), said.borrow().len())
        };
        assert_eq!(again(), (None, 0));
        std::fs::write(own.join("updates").join("one.3ds"), image(16)).unwrap();
        assert_eq!(again(), (Some(image(16)), 2));
        assert_eq!(again(), (Some(image(16)), 0), "it's in already");
        std::fs::write(own.join("two.3ds"), image(32)).unwrap();
        assert_eq!(again(), (Some(image(32)), 2));
        // the older one still there and a broken one leave the newest
        std::fs::remove_file(own.join("two.3ds")).unwrap();
        assert_eq!(again().0, Some(image(32)));
        std::fs::write(own.join("three.3ds"), &image(48)[..0x4190]).unwrap();
        assert_eq!(again().0, Some(image(32)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_github_file_comes_from_jsdelivr_when_github_is_out_of_reach() {
        let asked = std::sync::Mutex::new(Vec::new());
        let fetch = |url: &str| {
            asked.lock().unwrap().push(url.to_owned());
            if url.starts_with("https://cdn.jsdelivr.net/") { Ok(b"font".to_vec()) } else { Err("blocked".to_owned()) }
        };
        let none = Path::new("/nonexistent-pocket-native-test");
        let kit = Kit { rom: none, out: none, kit: none, work: none, precache: false, keys: None, game_only: true, fetch: Some(&fetch), extras: None, on_card: false, moves: false };
        assert_eq!(kit.get(FONT_URL).unwrap(), b"font");
        assert_eq!(asked.lock().unwrap()[1], "https://cdn.jsdelivr.net/gh/azahar-emu/azahar@c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/shared_font.app.romfs.h");
    }

    /// a card's Download Play child is the .cia in its third partition's
    /// RomFS, and a child goes in Download Play's folder.
    #[test]
    fn a_cards_child_comes_out_of_its_third_partition() {
        let dir = std::env::temp_dir().join(format!("child-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |image: &mut Vec<u8>, at: usize, bytes: &[u8]| image[at..at + bytes.len()].copy_from_slice(bytes);
        let mut image = vec![0u8; 0x3000];
        put(&mut image, 0x100, b"NCSD");
        put(&mut image, 0x130, &[2, 0, 0, 0, 0x16, 0, 0, 0]);
        put(&mut image, 0x500, b"NCCH");
        image[0x58F] = 4;
        put(&mut image, 0x5B0, &[1, 0, 0, 0, 0x14, 0, 0, 0]);
        put(&mut image, 0x600, b"IVFC");
        put(&mut image, 0x608, &0x20u32.to_le_bytes());
        put(&mut image, 0x64C, &12u32.to_le_bytes());
        let level3 = 0x1600;
        put(&mut image, level3, &0x28u32.to_le_bytes());
        put(&mut image, level3 + 0x1C, &[0x28, 0, 0, 0, 0x48, 0, 0, 0, 0x70, 0, 0, 0]);
        let name: Vec<u8> = "0004000100012300.cia".encode_utf16().flat_map(u16::to_le_bytes).collect();
        put(&mut image, level3 + 0x28 + 16, &4u64.to_le_bytes());
        put(&mut image, level3 + 0x28 + 0x1C, &(name.len() as u32).to_le_bytes());
        put(&mut image, level3 + 0x48, &name);
        put(&mut image, level3 + 0x70, b"cia!");
        std::fs::write(dir.join("game.3ds"), &image).unwrap();
        assert_eq!(child_cia(&dir.join("game.3ds")).unwrap().as_deref(), Some(&b"cia!"[..]));
        std::fs::remove_dir_all(&dir).unwrap();
        let none = Path::new("/out");
        let kit = Kit { rom: none, out: none, kit: none, work: none, precache: false, keys: None, game_only: true, fetch: None, extras: None, on_card: false, moves: false };
        assert_eq!(kit.folders().game("0004000100012300"), Path::new("/out/Pocket Native/games/download-play/0004000100012300"));
        assert_eq!(kit.folders().game("0004000000012300"), Path::new("/out/Pocket Native/games/0004000000012300"));
    }

    /// the console's Mii parts go to every game's sysdata, Download Play's
    /// children's too.
    #[test]
    fn mii_parts_go_to_the_children_too() {
        let dir = std::env::temp_dir().join(format!("mii-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let games = dir.join("out").join("Pocket Native").join("games");
        let (game, child) = (games.join("0004000000012300").join("sysdata"), games.join(DOWNLOAD_PLAY).join("0004000100012300").join("sysdata"));
        for path in [&game, &child, &dir.join("kit"), &dir.join("work")] {
            std::fs::create_dir_all(path).unwrap();
        }
        let mut parts: Vec<u8> = [0x0509_0014u32].into_iter().chain([0x54; 20]).flat_map(u32::to_le_bytes).collect();
        parts.resize(0x100, 7);
        std::fs::write(dir.join("kit").join("CFL_Res.dat"), &parts).unwrap();
        let kit = Kit { rom: &dir, out: &dir.join("out"), kit: &dir.join("kit"), work: &dir.join("work"), precache: false, keys: None, game_only: false, fetch: None, extras: None, on_card: false, moves: false };
        mii_parts_everywhere(&kit, None, &dir, &kit.folders(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(game.join("CFL_Res.dat")).unwrap(), parts);
        assert_eq!(std::fs::read(child.join("CFL_Res.dat")).unwrap(), parts);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lz11_takes_literals_and_back_references() {
        // "ab", then three bytes from two back: "ababa"
        assert_eq!(lz11(&[0x11, 5, 0, 0, 0b0010_0000, b'a', b'b', 0x20, 0x01]).unwrap(), b"ababa");
    }

    #[test]
    fn a_z3ds_game_is_its_zstd_stream_after_the_header_and_metadata() {
        let dir = std::env::temp_dir().join(format!("z3ds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let game: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut file = vec![0u8; 0x20];
        file[10..12].copy_from_slice(&0x20u16.to_le_bytes());
        file[12..16].copy_from_slice(&8u32.to_le_bytes());
        file[24..32].copy_from_slice(&(game.len() as u64).to_le_bytes());
        file.extend([0xAA; 8]);
        for piece in game.chunks(40_000) {
            file.extend(ruzstd::encoding::compress_to_vec(piece, ruzstd::encoding::CompressionLevel::Fastest));
        }
        file.extend(0x184D2A5Eu32.to_le_bytes());
        file.extend(4u32.to_le_bytes());
        file.extend([1, 2, 3, 4]);
        std::fs::write(dir.join("game.zcci"), &file).unwrap();
        let unpacked = unpacked(&dir.join("game.zcci"), &dir, None, &|_| {}).unwrap();
        assert_eq!(std::fs::read(unpacked).unwrap(), game);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_card_image_is_trimmed_to_its_last_partition() {
        let dir = std::env::temp_dir().join(format!("trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut image = vec![0u8; 0x4000];
        image[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
        image[0x124..0x128].copy_from_slice(&3u32.to_le_bytes());
        std::fs::write(dir.join("game.3ds"), &image).unwrap();
        assert_eq!(trimmed_size(&dir.join("game.3ds")).unwrap(), 4 * 0x200);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
