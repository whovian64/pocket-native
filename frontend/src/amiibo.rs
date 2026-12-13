//! the amiibo dumps in pocket-native/amiibo, beside games, and the one the
//! menu put on the reader.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use zakuro_core::services::nfc;
use zakuro_core::System;

#[derive(Default)]
struct Shelf {
    folder: Option<PathBuf>,
    /// the dump on the reader.
    on: Option<PathBuf>,
    /// the game has yet to see it.
    changed: bool,
}

static SHELF: Mutex<Shelf> = Mutex::new(Shelf { folder: None, on: None, changed: false });

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(PoisonError::into_inner)
}

/// the amiibo folder of the game whose data folder this is,
/// pocket-native/games/<title id>/data.
pub fn load(data: &Path) {
    let data = std::path::absolute(data).unwrap_or_else(|_| data.to_path_buf());
    shelf().folder = data.ancestors().nth(3).map(|root| root.join("amiibo"));
}

/// the dumps in a folder, by name.
fn dumps(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut dumps: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("bin")))
        .filter(|path| std::fs::metadata(path).is_ok_and(|file| file.is_file() && nfc::DUMP_SIZES.contains(&(file.len() as usize))))
        .collect();
    dumps.sort();
    dumps
}

/// the next dump in the folder, or the one before, None among them.
pub fn step(by: isize) {
    let mut shelf = shelf();
    let mut choices = vec![None];
    choices.extend(shelf.folder.as_deref().map(dumps).unwrap_or_default().into_iter().map(Some));
    let at = choices.iter().position(|choice| *choice == shelf.on).unwrap_or(0) as isize;
    let next = choices[(at + by).rem_euclid(choices.len() as isize) as usize].clone();
    if next != shelf.on {
        (shelf.on, shelf.changed) = (next, true);
    }
}

/// what the menu shows, the dump's name or None.
pub fn label() -> String {
    shelf().on.as_deref().and_then(Path::file_stem).map_or_else(|| "None".into(), |name| name.to_string_lossy().into_owned())
}

/// the dump picked on the reader, once.
pub fn apply(system: &mut System) {
    let mut shelf = shelf();
    if !std::mem::take(&mut shelf.changed) {
        return;
    }
    let amiibo = shelf.on.as_deref().and_then(nfc::Amiibo::open);
    if shelf.on.is_some() && amiibo.is_none() {
        log::warn!("could not read the amiibo {}", shelf.on.as_deref().unwrap_or(Path::new("")).display());
        shelf.on = None;
    }
    nfc::place(system, amiibo);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the menu goes through the dumps beside games, by name, and None,
    /// leaving out files that are not dumps.
    #[test]
    fn the_menu_goes_through_the_folders_dumps() {
        let root = std::env::temp_dir().join(format!("pn-amiibo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("games").join("0004000000055D00").join("data");
        std::fs::create_dir_all(&data).unwrap();
        let folder = root.join("amiibo");
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::write(folder.join("Mario.bin"), [0u8; 540]).unwrap();
        std::fs::write(folder.join("Link.BIN"), [0u8; 572]).unwrap();
        std::fs::write(folder.join("notes.txt"), [0u8; 540]).unwrap();
        std::fs::write(folder.join("half.bin"), [0u8; 100]).unwrap();

        load(&data);
        assert_eq!(label(), "None");
        let mut seen = Vec::new();
        for _ in 0..3 {
            step(1);
            seen.push(label());
        }
        assert_eq!(seen, ["Link", "Mario", "None"]);
        step(-1);
        assert_eq!(label(), "Mario");
        let _ = std::fs::remove_dir_all(&root);
    }
}
