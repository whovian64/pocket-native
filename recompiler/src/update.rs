//! a game built again on the handheld from its ROM on the card: only what
//! changed is compiled and linked with the objects in parts. the old library
//! plays till the new one is whole, a build stopped goes on where it was.

use std::path::Path;
use std::process::Command;

use crate::abi::folders::{Folders, TOOLS, WORK};
use crate::build::{self, Event};
use crate::parts::{self, Parts};
#[cfg(target_os = "linux")]
use crate::kit::Kit;
use crate::{compile, kit, swap};

/// the share of a whole build from which all of it is built anew, as what is
/// replaced stays in the library.
const MOST: f64 = 0.7;
/// the branches of a function too big for a handheld's compiler: 7,505 took
/// clang 3.4 GB and two minutes of a fast PC.
const BRANCHES: usize = 3000;

/// the most branches a function may have for the memory there is, which
/// goes by their square: 2,060 took 362 MB.
fn most_branches(available_kib: Option<usize>) -> usize {
    available_kib.map_or(BRANCHES, |kib| BRANCHES.min((2060.0 * (kib as f64 * 0.8 / (362.0 * 1024.0)).sqrt()) as usize))
}

/// held while a game builds, by the program however it ends: another one
/// would work in the same folder.
#[cfg(unix)]
fn alone(root: &Path) -> Result<std::fs::File, String> {
    held(root, false)
}

/// a folder no other 3dsrecomp works in while the file is there, waited for
/// or not: a game's while its library is written, also beside the game.
#[cfg(unix)]
pub fn held(folder: &Path, wait: bool) -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    let folder = std::fs::File::open(folder).map_err(|e| format!("{}, {e}", folder.display()))?;
    // SAFETY: a plain call on an open file, LOCK_EX and LOCK_NB
    let taken = unsafe { flock(folder.as_raw_fd(), if wait { 2 } else { 2 | 4 }) } != 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock;
    if taken { Err("another update is still running".to_owned()) } else { Ok(folder) }
}

#[cfg(not(unix))]
fn alone(_: &Path) -> Result<(), String> {
    Ok(())
}

/// what a build cut short left in a game's folder put right.
pub fn recover(game: &Path) -> Result<(), String> {
    for name in ["title.so", "vertex", "parts"] {
        swap::recover(&game.join(name))?;
    }
    swap::recover(&game.join("parts").join(parts::LIST))
}

/// the compiler in its place, which a download has packed: a third the size.
fn unpack(tools: &Path) -> Result<(), String> {
    let (packed, made) = (tools.join("llvm.zst"), tools.join("llvm.new"));
    let Ok(file) = std::fs::File::open(&packed) else { return Ok(()) };
    let failed = |error: &dyn std::fmt::Display| format!("{}, {error}", packed.display());
    let mut frame = ruzstd::decoding::StreamingDecoder::new(std::io::BufReader::new(file)).map_err(|e| failed(&e))?;
    std::fs::File::create(&made).and_then(|mut out| std::io::copy(&mut frame, &mut out)).map_err(|e| failed(&e))?;
    if frame.decoder.get_checksum_from_data() != frame.decoder.get_calculated_checksum() {
        return Err(failed(&parts::DAMAGED));
    }
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&made, std::os::unix::fs::PermissionsExt::from_mode(0o755));
    swap::put(&made, &tools.join("llvm"))?;
    std::fs::remove_file(&packed).map_err(|e| failed(&e))
}

/// builds the game id with this version, its titles in titles.
pub fn update(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let _alone = alone(folders.root())?;
    if let Some(own) = std::env::var_os("RECOMP_ROMS") {
        kit::beside_too(folders, id, Path::new(&own), &|text| events(Event::Note(text)))?;
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("RECOMP_DIRECT").is_some() {
        return translated(folders, id, titles, events);
    }
    unpack(&folders.engine().join(TOOLS))?;
    if !built(folders, id, titles, events)? {
        // its parts are no use, and without their list all of it is built
        let list = folders.game(id).join("parts").join(parts::LIST);
        std::fs::remove_file(&list).map_err(|e| format!("{}, {e}", list.display()))?;
        built(folders, id, titles, events)?;
    }
    Ok(())
}

/// a game new to the card, its ROM moved into roms or copied.
#[cfg(target_os = "linux")]
pub fn add(folders: &Folders, rom: &Path, moves: bool, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let _alone = alone(folders.root())?;
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    let (engine, work) = (folders.engine(), folders.root().join(WORK));
    // a copy cut short, up to a card's size
    for entry in std::fs::read_dir(folders.roms()).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|ending| ending == "part") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let keys = [rom.with_file_name("aes_keys.txt"), folders.root().join("aes_keys.txt")].into_iter().find(|keys| keys.is_file());
    let id = kit::translated(&Kit { rom, out: folders.root(), kit: &engine, work: &work, precache: true, keys: keys.as_deref(), game_only: true, fetch: None, extras: None, on_card: true, moves }, events)?;
    // one it unpacked is in roms like that, its own file left
    if let (true, Ok(from), Ok(to)) = (moves, std::fs::metadata(rom), std::fs::metadata(folders.rom(&id))) {
        use std::os::unix::fs::MetadataExt;
        if (from.dev(), from.ino()) != (to.dev(), to.ino()) {
            let _ = std::fs::remove_file(rom);
        }
    }
    for id in std::iter::once(id).chain(std::fs::read_dir(folders.download_play()).into_iter().flatten().flatten().map(|child| child.file_name().to_string_lossy().into_owned())) {
        let game = folders.game(&id);
        if !game.join("vertex").is_dir() && folders.rom(&id).is_file() {
            // stopped in the middle, it's one to update
            let built = game.join(kit::BUILT);
            let version = std::fs::read(&built);
            let _ = std::fs::remove_file(&built);
            list_shaders(folders, &id, titles, events);
            let _ = version.and_then(|version| std::fs::write(&built, version));
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    events(Event::Note("== done".to_owned()));
    Ok(())
}

/// the game's code in this version, translated without a compiler.
#[cfg(target_os = "linux")]
fn translated(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let (game, rom, work) = (folders.game(id), folders.rom(id), folders.root().join(WORK));
    recover(&game)?;
    if !rom.is_file() {
        return Err(format!("no ROM at roms/{id}.3ds"));
    }
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    events(Event::Note(format!("== {id} {}", std::fs::read_to_string(game.join("name.txt")).unwrap_or_default().trim())));
    events(Event::Note("== recompiling the game".to_owned()));
    std::env::set_var("RECOMP_HINTS", game.join("title.hints"));
    let dir = work.join("recomp").join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}, {e}", dir.display()))?;
    let its_update = Some(rom.with_extension("update.3ds")).filter(|update| update.is_file());
    let made = dir.join("title.so");
    drop(crate::bare::on_card(&rom, its_update.as_deref(), folders, titles, &made, events)?);
    std::fs::create_dir_all(&game).map_err(|e| format!("{}, {e}", game.display()))?;
    let _held = held(&game, true)?;
    swap::put_pieces(&made, &game.join("title.so"))?;
    // what a compiled library is linked from
    let _ = std::fs::remove_dir_all(game.join("parts"));
    done(folders, id, titles, events)
}

/// false when the parts there are don't make the game.
fn built(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<bool, String> {
    let say = |text: String| events(Event::Note(text));
    let (game, rom, work) = (folders.game(id), folders.rom(id), folders.root().join(WORK));
    let library = game.join("title.so");
    recover(&game)?;
    if !rom.is_file() {
        return Err(format!("no ROM at roms/{id}.3ds"));
    }
    // short of memory it goes, with its compilers, before the player's system
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    compile::check()?;
    say(format!("== {id} {}", std::fs::read_to_string(game.join("name.txt")).unwrap_or_default().trim()));
    // what a build of another game left, this one's kept for it to go on
    let recomp = work.join("recomp");
    for entry in std::fs::read_dir(&recomp).into_iter().flatten().flatten() {
        if entry.file_name() != id {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    say("== recompiling the game for the handheld".to_owned());
    std::env::set_var("RECOMP_HINTS", game.join("title.hints"));
    let (dir, kept) = (recomp.join(id), game.join("parts"));
    let its_update = Some(rom.with_extension("update.3ds")).filter(|update| update.is_file());
    let generate = |since: Option<&Parts>| build::generate_since(&rom, |_| dir.clone(), None, Some(folders), Some(titles), its_update.as_deref(), since, events);
    let mut before = Parts::load(&kept);
    parts::tidy(&kept, before.as_ref().map_or(&[], |before| &before.packs));
    let mut made = generate(before.as_ref())?;
    if before.is_some() && made.changed.1 > MOST {
        before = None;
        made = generate(None)?;
    }
    drop(made.title);
    if made.branches > most_branches(compile::available_kib()) {
        let _ = std::fs::remove_dir_all(&work);
        return Err("a function too big to compile here, update on a PC".to_owned());
    }
    let whole = before.as_ref().is_some_and(|before| parts::hash_file(&library).is_ok_and(|hash| hash == before.library));
    if whole && made.sources.is_empty() && before.as_ref().is_some_and(|before| before.files.len() == made.parts.files.len()) {
        say("the game's code is the same".to_owned());
    } else {
        say(format!("compiling {} functions in {} files", made.changed.0, made.sources.len()));
        let start = std::time::Instant::now();
        let progress = |done, total| {
            events(Event::Compiled { done, total });
            true
        };
        let mut objects = compile::objects(&dir, &made.sources, &progress, &say)?;
        say("== linking".to_owned());
        let link = work.join("link");
        let mut parts = made.parts;
        if let Some(before) = &before {
            match parts::objects(&kept, before, &parts, &made.sources, &link) {
                Ok(kept) => objects.extend(kept),
                Err(error) if error.ends_with(parts::DAMAGED) => {
                    say(error);
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
            parts.packs = before.packs.clone();
        }
        let linked = work.join("title.so");
        match compile::shared_over(&objects, &linked) {
            Err(error) if before.is_some() && error.contains("undefined symbol") => {
                say(error);
                return Ok(false);
            }
            linked => linked?,
        }
        let _ = std::fs::remove_dir_all(&link);
        parts.library = swap::checked(&linked)?;
        // the library first: the list alone would pass the old one for the new
        std::fs::create_dir_all(&game).map_err(|e| format!("{}, {e}", game.display()))?;
        swap::put(&linked, &library)?;
        if !made.sources.is_empty() {
            parts.packs.push(parts::pack(&dir, &made.sources, &kept)?);
        }
        parts.save(&kept)?;
        events(Event::Built { library: library.clone(), took: start.elapsed() });
    }

    done(folders, id, titles, events)?;
    Ok(true)
}

/// lists the game's shaders in a program of its own: one game's files took a
/// gigabyte, and killed for it the list there stays, with the new library.
fn list_shaders(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) {
    let shaders = std::env::current_exe().and_then(|own| Command::new(own).arg("update-shaders").arg(folders.root()).arg(id).arg("--titles").arg(titles).status());
    if !shaders.is_ok_and(|status| status.success()) {
        events(Event::Note("the shader list stays as it was".to_owned()));
    }
}

/// the last of an update.
fn done(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let (game, work) = (folders.game(id), folders.root().join(WORK));
    list_shaders(folders, id, titles, events);
    let stamp = work.join(kit::BUILT);
    std::fs::write(&stamp, concat!(env!("CARGO_PKG_VERSION"), "\n")).map_err(|e| format!("{}, {e}", stamp.display()))?;
    swap::put(&stamp, &game.join(kit::BUILT))?;
    let _ = std::fs::remove_dir_all(&work);
    events(Event::Note("== done".to_owned()));
    Ok(())
}

/// lists the game's shaders again with this version.
pub fn shaders(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
    let (vertex, work) = (folders.game(id).join("vertex"), folders.root().join(WORK));
    // none listed where the kit was told to list none
    let precache = std::fs::metadata(vertex.join("precache.txt")).map_or(true, |meta| meta.len() > 0);
    let found = kit::shaders(&folders.rom(id), id, titles, folders, &work, precache, &|text| events(Event::Note(text)))?;
    let fresh = work.join("vertex.new");
    let _ = std::fs::remove_dir_all(&fresh);
    kit::keep_shaders(&found, &fresh)?;
    if fresh.is_dir() {
        swap::put(&fresh, &vertex)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_may_be_as_big_as_the_memory_there_is() {
        assert_eq!(most_branches(None), BRANCHES);
        assert_eq!(most_branches(Some(1_500_000)), BRANCHES);
        assert!((2000..2500).contains(&most_branches(Some(550_000))));
    }

    #[test]
    fn the_compiler_unpacks_once_and_whole() {
        let dir = std::env::temp_dir().join(format!("pn-tools-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program: Vec<u8> = (0..300_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect();
        let packed = ruzstd::encoding::compress_to_vec(&program[..], ruzstd::encoding::CompressionLevel::Fastest);
        let (llvm, zst) = (dir.join("llvm"), dir.join("llvm.zst"));
        let mut wrong = packed.clone();
        *wrong.last_mut().unwrap() ^= 1;
        for bytes in [&packed[..packed.len() / 2], &wrong] {
            std::fs::write(&zst, bytes).unwrap();
            assert!(unpack(&dir).is_err() && !llvm.exists() && zst.exists());
        }
        std::fs::write(&zst, &packed).unwrap();
        unpack(&dir).unwrap();
        assert!(std::fs::read(&llvm).unwrap() == program && !zst.exists());
        unpack(&dir).unwrap();
        assert!(llvm.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn two_never_build_at_once() {
        let dir = std::env::temp_dir().join(format!("pn-alone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = alone(&dir).unwrap();
        assert!(alone(&dir).is_err());
        drop(first);
        assert!(alone(&dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
