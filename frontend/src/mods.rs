//! mods in mods/<title id>/, a folder each: its romfs folder laid over
//! the game's, its code.bin, code.ips or code.bps put in the code. A file
//! named off in a mod's folder turns it off.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use zakuro_core::folders::{self, Folders};
use zakuro_core::mods::{child, code_patch, root};

pub struct Mod {
    pub name: String,
    pub path: PathBuf,
    pub on: bool,
    /// it has a code.bin, code.ips or code.bps, which goes in the game's code.
    pub code: bool,
}

pub struct Mods {
    /// where the game's mods go, as the menu shows it.
    pub folder: String,
    pub list: Vec<Mod>,
    program_id: u64,
}

impl Mods {
    /// the title's mods, in name order.
    pub fn load(folders: &Folders, program_id: u64) -> Mods {
        let folder = &folders.mods(&folders::id(program_id));
        let mut list: Vec<Mod> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')))
            .filter(|path| root(path, program_id).is_some() || { log::warn!("mods: {} left out, there is no romfs folder, code.bin, code.ips or code.bps in it", path.display()); false })
            .map(|path| Mod { name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), on: !path.join("off").exists(), code: root(&path, program_id).and_then(|root| code_patch(&root)).is_some(), path })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        // from Pocket Native's folder on
        let folder = folders.root().parent().and_then(|above| folder.strip_prefix(above).ok()).unwrap_or(folder);
        Mods { folder: folder.to_string_lossy().into_owned(), list, program_id }
    }

    /// the romfs folders of the mods that are on, in order.
    pub fn romfs(&self) -> Vec<PathBuf> {
        self.list.iter().filter(|m| m.on).filter_map(|m| child(&root(&m.path, self.program_id)?, "romfs")).filter(|path| path.is_dir()).collect()
    }

    pub fn switch(&mut self, index: usize) {
        let Some(m) = self.list.get_mut(index) else { return };
        let off = m.path.join("off");
        let done = if m.on { std::fs::write(&off, b"") } else { std::fs::remove_file(&off) };
        match done {
            Ok(()) => m.on = !m.on,
            Err(error) => log::warn!("mods: can't switch {}: {error}", m.name),
        }
    }

    pub fn on(&self) -> usize {
        self.list.iter().filter(|m| m.on).count()
    }
}

static MODS: Mutex<Mods> = Mutex::new(Mods { folder: String::new(), list: Vec::new(), program_id: 0 });

/// the game's mods, for the menu.
pub fn lock() -> MutexGuard<'static, Mods> {
    MODS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn set(mods: Mods) {
    *lock() = mods;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_are_found_switched_and_laid_in_order() {
        let top = Folders::new(std::env::temp_dir().join(format!("pn-mods-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(top.root());
        let folder = top.mods("0004000000055D00");
        std::fs::create_dir_all(folder.join("b translation").join("RomFS")).unwrap();
        std::fs::create_dir_all(folder.join("a luma").join("luma").join("titles").join("0004000000055D00").join("romfs")).unwrap();
        std::fs::create_dir_all(folder.join("c code only")).unwrap();
        std::fs::write(folder.join("c code only").join("code.ips"), b"PATCHEOF").unwrap();
        std::fs::create_dir_all(folder.join("not a mod").join("readme")).unwrap();

        let mut mods = Mods::load(&top, 0x0004_0000_0005_5D00);
        assert_eq!(mods.list.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["a luma", "b translation", "c code only"]);
        assert_eq!(mods.list.iter().map(|m| m.code).collect::<Vec<_>>(), [false, false, true]);
        let romfs = mods.romfs();
        assert_eq!(romfs.len(), 2);
        assert!(romfs[0].ends_with("luma/titles/0004000000055D00/romfs") && romfs[1].ends_with("b translation/RomFS"));

        mods.switch(0);
        assert_eq!(mods.on(), 2);
        assert!(!Mods::load(&top, 0x0004_0000_0005_5D00).list[0].on);
        assert_eq!(Mods::load(&top, 0x0004_0000_0005_5D00).romfs().len(), 1);
        mods.switch(0);
        assert!(Mods::load(&top, 0x0004_0000_0005_5D00).list[0].on);
        let _ = std::fs::remove_dir_all(top.root());
    }
}
