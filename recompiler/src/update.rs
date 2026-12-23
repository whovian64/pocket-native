//! a game built again on the handheld it is played on, from its ROM on the
//! card: only the functions this version makes otherwise than the library
//! there are compiled, and linked with the objects kept in parts. the old
//! library plays till the new one is whole on the card, and a build stopped
//! goes on where it was.

use std::path::Path;
use std::process::Command;

use crate::abi::folders::{Folders, WORK};
use crate::build::{self, Event};
use crate::parts::{self, Parts};
use crate::{compile, kit, swap};

/// the share of a whole build from which all of it is built anew: what the
/// new functions take the place of stays in the library, unused.
const MOST: f64 = 0.7;
/// the branches of a function too big for a handheld's compiler: 2,060 took
/// clang 362 MB and 7,505 took it 3.4 GB and two minutes of a fast PC.
const BRANCHES: usize = 3000;

/// what a build cut short left in a game's folder put right.
pub fn recover(game: &Path) -> Result<(), String> {
    for name in ["title.so", "vertex", "parts"] {
        swap::recover(&game.join(name))?;
    }
    swap::recover(&game.join("parts").join(parts::LIST))
}

/// builds the game id with this version, its titles in titles.
pub fn update(folders: &Folders, id: &str, titles: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<(), String> {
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
    let mut made = generate(before.as_ref())?;
    if before.is_some() && made.changed.1 > MOST {
        before = None;
        made = generate(None)?;
    }
    if made.branches > BRANCHES {
        let _ = std::fs::remove_dir_all(&work);
        return Err("a function too big to compile here, update on a PC".to_owned());
    }
    let whole = std::fs::read(&library).is_ok_and(|bytes| before.as_ref().is_some_and(|before| before.library == parts::hash(&bytes)));
    if whole && made.sources.is_empty() && before.as_ref().is_some_and(|before| before.files.len() == made.parts.files.len()) {
        say("the game's code is the same".to_owned());
    } else {
        say(format!("compiling {} functions in {} files", made.changed.0, made.sources.len()));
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
                // without its list all of the game is built, once
                Err(error) if error.ends_with(parts::DAMAGED) => {
                    say(error);
                    std::fs::remove_file(kept.join(parts::LIST)).map_err(|e| format!("{}, {e}", kept.display()))?;
                    return update(folders, id, titles, events);
                }
                Err(error) => return Err(error),
            }
            parts.packs = before.packs.clone();
        }
        let linked = work.join("title.so");
        compile::shared_over(&objects, &linked)?;
        let _ = std::fs::remove_dir_all(&link);
        parts.library = parts::hash(&swap::checked(&linked)?);
        // the library first: with the list from before it, the next update
        // makes the same again, where a list alone would pass the old one
        // for the new
        std::fs::create_dir_all(&game).map_err(|e| format!("{}, {e}", game.display()))?;
        swap::put(&linked, &library)?;
        if !made.sources.is_empty() {
            let pack = parts.next_pack();
            parts::pack(&dir, &made.sources, &kept.join(&pack))?;
            parts.packs.push(pack);
        }
        parts.save(&kept)?;
        events(Event::Built { library: library.clone(), took: std::time::Duration::ZERO });
    }

    // a program of its own: one game's files took a gigabyte, and killed for
    // it the list there stays, with the new library
    let shaders = std::env::current_exe().and_then(|own| Command::new(own).arg("update-shaders").arg(folders.root()).arg(id).arg("--titles").arg(titles).status());
    if !shaders.is_ok_and(|status| status.success()) {
        say("the shader list stays as it was".to_owned());
    }
    let stamp = work.join(kit::BUILT);
    std::fs::write(&stamp, concat!(env!("CARGO_PKG_VERSION"), "\n")).map_err(|e| format!("{}, {e}", stamp.display()))?;
    swap::put(&stamp, &game.join(kit::BUILT))?;
    let _ = std::fs::remove_dir_all(&work);
    say("== done".to_owned());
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
