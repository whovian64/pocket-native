//! the filters over the screens: the ones built in, and the player's own in
//! a filters folder beside games or in the configuration folder, RetroArch's
//! presets and shaders and Dolphin's, Citra's and Azahar's, in folders as
//! their packs come.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zakuro_gpu::preset::{Preset, EXTENSIONS};

const BUILT_IN: [(&str, &str); 2] = [("LCD grid", include_str!("filters/LCD grid.glsl")), ("Scanlines", include_str!("filters/Scanlines.glsl"))];

/// a row of the menu's page: a filter by its path in the folder, empty for
/// none, or a folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Filter(String),
    Folder(String),
}

impl Row {
    /// a file's or a folder's own name.
    pub fn name(&self) -> String {
        match self {
            Row::Filter(path) => title(path),
            Row::Folder(path) => path.rsplit('/').next().unwrap_or_default().to_owned(),
        }
    }
}

#[derive(Default)]
pub struct Shelf {
    roots: Vec<PathBuf>,
    /// the folder the page shows, its path in the filters folder.
    at: String,
    /// its folders and then its filters.
    pub rows: Vec<Row>,
    /// the filter over the screens, and the pictures one of the player's
    /// own has yet to last for.
    on: String,
    trying: u32,
}

static SHELF: Mutex<Shelf> = Mutex::new(Shelf { roots: Vec::new(), at: String::new(), rows: Vec::new(), on: String::new(), trying: 0 });

pub fn lock() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(PoisonError::into_inner)
}

/// the ones built in, none first.
pub fn built_in() -> impl Iterator<Item = &'static str> {
    std::iter::once("").chain(BUILT_IN.map(|(name, _)| name))
}

/// a filter's name as the menu shows it.
pub fn title(filter: &str) -> String {
    let name = filter.rsplit('/').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((name, end)) if EXTENSIONS.contains(&end.to_ascii_lowercase().as_str()) => name.to_owned(),
        _ if name.is_empty() => "Off".to_owned(),
        _ => name.to_owned(),
    }
}

fn is_filter(path: &Path) -> bool {
    path.extension().and_then(|end| end.to_str()).is_some_and(|end| EXTENSIONS.contains(&end.to_ascii_lowercase().as_str()))
}

/// what is in a folder that isn't hidden, by name, as whether each is a
/// folder too.
fn inside(folder: &Path) -> Vec<(String, bool)> {
    let mut found: Vec<(String, bool)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path().is_dir())))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    found.sort_by_key(|(name, _)| name.to_lowercase());
    found
}

impl Shelf {
    /// the page on a folder, empty for the first.
    pub fn open(&mut self, at: String) {
        let (mut folders, mut filters) = (Vec::new(), Vec::new());
        for root in &self.roots {
            let here = root.join(&at);
            for (name, folder) in inside(&here) {
                let path = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
                // a folder with nothing to pick, as a pack's pictures, is left out
                if folder && inside(&here.join(&name)).iter().any(|(name, folder)| *folder || is_filter(Path::new(name))) {
                    folders.push(Row::Folder(path));
                } else if !folder && is_filter(Path::new(&name)) {
                    filters.push(Row::Filter(path));
                }
            }
        }
        folders.dedup();
        filters.dedup();
        (self.at, self.rows) = (at, folders.into_iter().chain(filters).collect());
    }

    pub fn at(&self) -> &str {
        &self.at
    }

    /// the folder the one shown is in, none from the first.
    pub fn above(&self) -> Option<String> {
        (!self.at.is_empty()).then(|| self.at.rsplit_once('/').map_or_else(String::new, |(above, _)| above.to_owned()))
    }
}

fn marker() -> PathBuf {
    crate::settings::config_dir().join("filter.starting")
}

/// the folders own filters are in, the filters folder among the folders
/// and the config's.
pub fn look(folders: &zakuro_core::folders::Folders) {
    let mut shelf = lock();
    shelf.roots = vec![std::path::absolute(folders.filters()).unwrap_or_else(|_| folders.filters()), crate::settings::config_dir().join("filters")];
    shelf.roots.dedup();
}

/// the same, and the filter the last start ended under before it was up for
/// long.
pub fn load(folders: &zakuro_core::folders::Folders) -> Option<String> {
    look(folders);
    let left = std::fs::read_to_string(marker()).ok()?;
    let _ = std::fs::remove_file(marker());
    Some(left)
}

/// the filter over the screens from now on. One of the player's own is
/// noted first, for a start after one that takes the game or the GPU down.
pub fn apply(filter: &str) {
    if lock().on == filter {
        return;
    }
    let own = !filter.is_empty() && BUILT_IN.iter().all(|(name, _)| *name != filter);
    let preset = match BUILT_IN.iter().find(|(name, _)| *name == filter) {
        Some((_, source)) => Ok(Preset::of_source(source)),
        None => {
            let path = lock().roots.iter().map(|root| root.join(filter)).find(|path| path.is_file());
            path.ok_or_else(|| "it is not there any more".to_owned()).and_then(|path| Preset::load(&path))
        }
    };
    let mut shelf = lock();
    shelf.on = filter.to_owned();
    if filter.is_empty() {
        zakuro_gpu::set_filter(None);
    } else {
        match preset {
            Ok(preset) => {
                if own {
                    if let Err(error) = crate::settings::write_safely(&marker(), filter.as_bytes()) {
                        log::warn!("could not note the filter, {error}");
                    }
                    shelf.trying = 120;
                }
                zakuro_gpu::set_filter(Some((filter.to_owned(), Arc::new(preset))));
                return;
            }
            Err(error) => {
                zakuro_gpu::set_filter_failed(filter, Some(&error));
                zakuro_gpu::set_filter(None);
            }
        }
    }
    drop(shelf);
    ended();
}

/// the game ending as it should, the filter not what ended it.
pub fn ended() {
    let trying = std::mem::take(&mut lock().trying);
    if trying > 0 {
        let _ = std::fs::remove_file(marker());
    }
}

/// a picture shown, after enough of which the filter is one that works.
pub fn lasted() {
    let mut shelf = lock();
    match shelf.trying {
        0 => {}
        1 => {
            drop(shelf);
            ended();
        }
        _ => shelf.trying -= 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packs_folders_are_gone_through() {
        let root = std::env::temp_dir().join(format!("pn-filters-{}", std::process::id()));
        for folder in ["crt/shaders", "crt/pictures", ".git"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["mine.GLSL", "notes.txt", "crt/Easy.slangp", "crt/shaders/easy.slang", "crt/pictures/mask.png", ".git/x.glsl"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let mut shelf = Shelf { roots: vec![root.clone(), root.join("missing")], ..Shelf::default() };
        shelf.open(String::new());
        assert_eq!(shelf.rows, [Row::Folder("crt".into()), Row::Filter("mine.GLSL".into())]);
        assert_eq!((shelf.above(), shelf.rows[1].name()), (None, "mine".to_owned()));
        shelf.open("crt".into());
        assert_eq!(shelf.rows, [Row::Folder("crt/shaders".into()), Row::Filter("crt/Easy.slangp".into())]);
        assert_eq!((shelf.above(), shelf.rows[0].name()), (Some(String::new()), "shaders".to_owned()));
        shelf.open("crt/shaders".into());
        assert_eq!((shelf.above(), title("crt/shaders/easy.slang"), title("")), (Some("crt".into()), "easy".to_owned(), "Off".to_owned()));
        let _ = std::fs::remove_dir_all(root);
    }
}
