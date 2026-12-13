//! mods in games/<title id>/mods/, a folder each: its romfs folder laid over
//! the game's, its code.ips patched in when the kit builds the game. A file
//! named off in a mod's folder turns it off.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub struct Mod {
    pub name: String,
    pub path: PathBuf,
    pub on: bool,
}

pub struct Mods {
    /// where the game's mods go, as the menu shows it.
    pub folder: String,
    pub list: Vec<Mod>,
}

/// dir's entry of that name whatever its case.
fn child(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path()).find(|path| path.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// where a mod's romfs folder and code.ips are: the mod's folder, or the
/// folder inside it a Luma or Citra mod keeps them in, luma/titles/<title id>.
pub fn root(dir: &Path) -> Option<PathBuf> {
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..5 {
        if let Some(found) = level.iter().find(|dir| child(dir, "romfs").is_some_and(|path| path.is_dir()) || child(dir, "code.ips").is_some() || child(dir, "exefs").and_then(|exefs| child(&exefs, "code.ips")).is_some()) {
            return Some(found.clone());
        }
        level = level.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flat_map(|read| read.flatten().map(|entry| entry.path())).filter(|path| path.is_dir()).collect();
    }
    None
}

impl Mods {
    /// the mods in a game's mods folder, in name order.
    pub fn load(folder: &Path) -> Mods {
        let mut list: Vec<Mod> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) && root(path).is_some())
            .map(|path| Mod { name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), on: !path.join("off").exists(), path })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Mods { folder: folder.to_string_lossy().into_owned(), list }
    }

    /// the romfs folders of the mods that are on, in order.
    pub fn romfs(&self) -> Vec<PathBuf> {
        self.list.iter().filter(|m| m.on).filter_map(|m| child(&root(&m.path)?, "romfs")).filter(|path| path.is_dir()).collect()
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

static MODS: Mutex<Mods> = Mutex::new(Mods { folder: String::new(), list: Vec::new() });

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
        let folder = std::env::temp_dir().join(format!("pn-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("b translation").join("RomFS")).unwrap();
        std::fs::create_dir_all(folder.join("a luma").join("luma").join("titles").join("0004000000055D00").join("romfs")).unwrap();
        std::fs::create_dir_all(folder.join("c code only")).unwrap();
        std::fs::write(folder.join("c code only").join("code.ips"), b"PATCHEOF").unwrap();
        std::fs::create_dir_all(folder.join("not a mod").join("readme")).unwrap();

        let mut mods = Mods::load(&folder);
        assert_eq!(mods.list.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["a luma", "b translation", "c code only"]);
        let romfs = mods.romfs();
        assert_eq!(romfs.len(), 2);
        assert!(romfs[0].ends_with("luma/titles/0004000000055D00/romfs") && romfs[1].ends_with("b translation/RomFS"));

        mods.switch(0);
        assert_eq!(mods.on(), 2);
        assert!(!Mods::load(&folder).list[0].on);
        assert_eq!(Mods::load(&folder).romfs().len(), 1);
        mods.switch(0);
        assert!(Mods::load(&folder).list[0].on);
        let _ = std::fs::remove_dir_all(folder);
    }
}
