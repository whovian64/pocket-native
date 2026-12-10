//! the game's cheats as Citra and Azahar keep them: one file a title,
//! cheats/<title id>.txt, Gateway codes with "*citra_enabled" on the ones
//! that are on, in the game's folder. Import adds the ones it doesn't have
//! from the same file in the cheats folder beside the games folder, where
//! Citra's whole cheats folder can go, and from a cheats.txt in the game's
//! folder, the file before, which a start takes in too.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use zakuro_core::cheats::{self, Cheat, Space};

/// what the last import did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Imported {
    /// no file to take them from.
    Nothing,
    Added(usize),
    /// cheats added that could not be saved.
    Unsaved(usize),
}

pub struct Cheats {
    /// the game's file, none where it could not be read.
    file: Option<PathBuf>,
    /// the files import takes cheats from, the last the one before.
    imports: Vec<PathBuf>,
    /// the file's bytes were not UTF-8, each kept as a character.
    latin1: bool,
    /// the game's code, which cheats written into do nothing.
    code: Range<u32>,
    pub list: Vec<Cheat>,
    pub imported: Option<Imported>,
}

/// a file's text, each byte a character where it isn't UTF-8, which bytes
/// gives back as they were: Azahar keeps a name's bytes whatever they are.
fn text(bytes: Vec<u8>) -> (String, bool) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(error) => (error.into_bytes().into_iter().map(char::from).collect(), true),
    }
}

fn bytes(text: &str, latin1: bool) -> Vec<u8> {
    if !latin1 {
        return text.as_bytes().to_vec();
    }
    let mut bytes = Vec::with_capacity(text.len());
    for char in text.chars() {
        match u8::try_from(char) {
            Ok(byte) => bytes.push(byte),
            Err(_) => bytes.extend_from_slice(char.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    bytes
}

/// the cheats in a file, none for one that isn't there.
fn read(path: &Path) -> std::io::Result<(Vec<Cheat>, bool)> {
    match std::fs::read(path) {
        Ok(contents) => {
            let (text, latin1) = text(contents);
            Ok((cheats::parse(&text), latin1))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), false)),
        Err(error) => Err(error),
    }
}

impl Cheats {
    pub const NONE: Cheats = Cheats { file: None, imports: Vec::new(), latin1: false, code: 0..0, list: Vec::new(), imported: None };

    /// the cheats of the game whose data folder this is. the cheats.txt
    /// before is taken in, and the switches the menu kept in the game's
    /// settings, which go from there once the file has them: true when
    /// those changed.
    pub fn load(data: &Path, title_id: u64, code: Range<u32>, switched: &mut BTreeMap<String, bool>) -> (Cheats, bool) {
        let data = std::path::absolute(data).unwrap_or_else(|_| data.to_path_buf());
        let folder = data.parent().unwrap_or(&data);
        let name = format!("{title_id:016X}.txt");
        let file = folder.join("cheats").join(&name);
        let before = folder.join("cheats.txt");
        let mut imports = Vec::new();
        if let Some(dir) = folder.parent().and_then(Path::parent).map(|root| root.join("cheats")) {
            imports.push(dir.join(&name));
            if name.to_lowercase() != name {
                imports.push(dir.join(name.to_lowercase()));
            }
        }
        imports.push(before.clone());
        let mut cheats = Cheats { file: Some(file.clone()), imports, latin1: false, code, list: Vec::new(), imported: None };
        match read(&file) {
            Ok((list, latin1)) => (cheats.list, cheats.latin1) = (list, latin1),
            Err(error) => {
                log::warn!("could not read {}, {error}, its cheats are left as they are", file.display());
                cheats.file = None;
            }
        }
        let mut changed = false;
        let taken = match read(&before) {
            Ok((list, _)) if !list.is_empty() => {
                if cheats.file.as_ref().is_some_and(|file| !file.exists()) {
                    cheats.list = list.clone();
                    changed = true;
                } else {
                    changed |= cheats::merge(&mut cheats.list, list.clone()) > 0;
                }
                Some(list)
            }
            _ => None,
        };
        for cheat in &mut cheats.list {
            if let Some(&on) = switched.get(&cheat.name) {
                changed |= cheat.enabled != on;
                cheat.enabled = on;
            }
        }
        if changed {
            if let Err(error) = cheats.save() {
                log::warn!("could not save {}, {error}", file.display());
                return (cheats, false);
            }
        }
        if let Some(list) = taken {
            cheats.forget(&before, &list);
        }
        let had = !switched.is_empty();
        switched.clear();
        (cheats, had)
    }

    /// the file a cheats.txt went into goes once each cheat in it is there,
    /// as it was.
    fn forget(&self, before: &Path, list: &[Cheat]) {
        if self.file.as_ref().is_some_and(|file| file.exists()) && list.iter().all(|cheat| self.list.iter().any(|have| have.same(cheat))) {
            if std::fs::remove_file(before).is_ok() {
                log::info!("{} went into {}", before.display(), self.file_name());
            }
        } else {
            log::warn!("{} stays, not all of its cheats are in {}", before.display(), self.file_name());
        }
    }

    /// the file written whole or not at all.
    fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Err(std::io::Error::other("its file could not be read")) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::settings::write_safely(file, &bytes(&cheats::file(&self.list), self.latin1))
    }

    /// the game's file's name, its title id.
    pub fn file_name(&self) -> String {
        self.file.as_ref().or(self.imports.first()).and_then(|file| file.file_name()).map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    /// the folder import takes the game's file from, from the folder games
    /// are in.
    pub fn folder(&self) -> String {
        let dir = self.imports.first().and_then(|file| file.parent()).filter(|dir| dir.file_name().is_some_and(|name| name == "cheats"));
        let root = dir.and_then(Path::parent).and_then(Path::file_name);
        root.map_or_else(|| "cheats".into(), |root| format!("{}/cheats", root.to_string_lossy()))
    }

    /// whether a cheat writes into the game's code, which does nothing.
    pub fn writes_code(&self, index: usize) -> bool {
        self.list.get(index).is_some_and(|cheat| cheats::writes_into(&cheat.lines, &self.code))
    }

    /// a cheat on or off, in its file at once.
    pub fn switch(&mut self, index: usize) {
        let Some(cheat) = self.list.get_mut(index) else { return };
        cheat.enabled = !cheat.enabled;
        if let Err(error) = self.save() {
            log::warn!("could not save {}, {error}", self.file_name());
        }
    }

    /// the cheats the import files have that the game's file doesn't.
    pub fn import(&mut self) -> Imported {
        let mut found = false;
        let mut added = 0;
        let mut before = None;
        for path in self.imports.clone() {
            let Ok((list, _)) = read(&path).inspect_err(|error| log::warn!("could not read {}, {error}", path.display())) else { continue };
            if !path.is_file() {
                continue;
            }
            found = true;
            added += cheats::merge(&mut self.list, list.clone());
            if path.file_name().is_some_and(|name| name == "cheats.txt") {
                before = Some((path, list));
            }
        }
        let imported = match (found, added) {
            (false, _) => Imported::Nothing,
            (true, 0) => Imported::Added(0),
            (true, added) => match self.save() {
                Ok(()) => Imported::Added(added),
                Err(error) => {
                    log::warn!("could not save {}, {error}", self.file_name());
                    Imported::Unsaved(added)
                }
            },
        };
        if let (Some((path, list)), Imported::Added(_)) = (before, imported) {
            self.forget(&path, &list);
        }
        log::info!("cheats imported, {imported:?}, {} now", self.list.len());
        self.imported = Some(imported);
        imported
    }
}

static CHEATS: Mutex<Cheats> = Mutex::new(Cheats::NONE);

/// the game's cheats, for the menu and the frames.
pub fn lock() -> MutexGuard<'static, Cheats> {
    CHEATS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn set(cheats: Cheats) {
    *lock() = cheats;
}

/// the cheats that are on, run once, pad the buttons held as HID gives them.
pub fn run(space: &mut dyn Space, pad: u32) {
    for cheat in lock().list.iter().filter(|cheat| cheat.enabled) {
        cheats::run(&cheat.lines, space, pad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TITLE: u64 = 0x0004_0000_0005_5D00;

    /// a card's folders: pocket-native/games/<title id>/data, and the
    /// cheats folder beside games.
    fn card(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("pn-cheats-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("games").join(format!("{TITLE:016X}")).join("data");
        std::fs::create_dir_all(&data).unwrap();
        (root, data)
    }

    fn file(data: &Path) -> PathBuf {
        data.parent().unwrap().join("cheats").join(format!("{TITLE:016X}.txt"))
    }

    /// cheats.txt and the switches in the game's settings go into the
    /// title's file, the switches over the file's, and the file kept the
    /// way Azahar writes it.
    #[test]
    fn cheats_txt_and_the_switches_move_into_the_titles_file() {
        let (root, data) = card("move");
        let before = data.parent().unwrap().join("cheats.txt");
        std::fs::write(&before, "[Max money]\r\n*citra_enabled\r\n*a note\r\n00123456 0098967F\r\n\r\n[Moon jump]\r\nDD000000 00000002\r\n10001000 0000FFFF\r\nD0000000 00000000\r\n").unwrap();
        let mut switched = BTreeMap::from([("Max money".to_owned(), false), ("Moon jump".to_owned(), true), ("Gone".to_owned(), true)]);
        let (cheats, changed) = Cheats::load(&data, TITLE, 0..0, &mut switched);
        assert!(changed && switched.is_empty());
        assert_eq!(cheats.list.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled)).collect::<Vec<_>>(), [("Max money", false), ("Moon jump", true)]);
        assert!(!before.exists());
        assert_eq!(std::fs::read_to_string(file(&data)).unwrap(), "[Max money]\n*a note\n00123456 0098967F\n\n[Moon jump]\n*citra_enabled\nDD000000 00000002\n10001000 0000FFFF\nD0000000 00000000\n\n");
        // and again, nothing left to take in
        let (again, changed) = Cheats::load(&data, TITLE, 0..0, &mut switched);
        assert!(!changed && again.list == cheats.list);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// a cheats.txt beside a title's file adds the names that file lacks,
    /// and stays while one of its cheats is named as another there.
    #[test]
    fn a_cheats_txt_beside_the_file_merges_and_stays_when_names_clash() {
        let (root, data) = card("clash");
        std::fs::create_dir_all(file(&data).parent().unwrap()).unwrap();
        std::fs::write(file(&data), "[Max money]\n*citra_enabled\n00123456 0098967F\n").unwrap();
        let before = data.parent().unwrap().join("cheats.txt");
        std::fs::write(&before, "[Max money]\n00123456 00000001\n[All items]\n00200000 00000063\n").unwrap();
        let (cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        assert_eq!(cheats.list.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled)).collect::<Vec<_>>(), [("Max money", true), ("All items", false)]);
        assert_eq!(cheats.list[0].lines, [(0x0012_3456, 0x0098_967F)]);
        assert!(before.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// import takes the title's file from the cheats folder beside games,
    /// adding new names only, switches kept, and says when there is none.
    #[test]
    fn import_adds_new_names_from_the_cheats_folder() {
        let (root, data) = card("import");
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0x0010_0000..0x0020_0000, &mut BTreeMap::new());
        assert!(cheats.list.is_empty());
        assert_eq!(cheats.import(), Imported::Nothing);
        std::fs::create_dir_all(root.join("cheats")).unwrap();
        let collection = root.join("cheats").join(cheats.file_name());
        std::fs::write(&collection, "[Max money]\n08123456 0098967F\n[Code patch]\n00101000 E3A00001\n").unwrap();
        assert_eq!(cheats.import(), Imported::Added(2));
        cheats.switch(0);
        std::fs::write(&collection, "[Max money]\n08123456 00000000\n[Code patch]\n00101000 E3A00001\n[All items]\n*citra_enabled\n00200000 00000063\n").unwrap();
        assert_eq!(cheats.import(), Imported::Added(1));
        assert_eq!(cheats.import(), Imported::Added(0));
        assert!(collection.exists());
        let (loaded, _) = Cheats::load(&data, TITLE, 0x0010_0000..0x0020_0000, &mut BTreeMap::new());
        assert_eq!(loaded.list.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled)).collect::<Vec<_>>(), [("Max money", true), ("Code patch", false), ("All items", true)]);
        assert_eq!(loaded.list[0].lines, [(0x0812_3456, 0x0098_967F)]);
        assert_eq!((0..3).map(|index| loaded.writes_code(index)).collect::<Vec<_>>(), [false, true, false]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// a file whose bytes aren't UTF-8 is written back with them as they
    /// were, and one that can't be read is never written over.
    #[test]
    fn a_file_is_never_written_over_wrongly() {
        let (root, data) = card("bytes");
        std::fs::create_dir_all(file(&data).parent().unwrap()).unwrap();
        let shift_jis = b"[\x83\x82\x83\x93\x83X\x83^\x81[]\n00123456 0098967F\n\n".to_vec();
        std::fs::write(file(&data), &shift_jis).unwrap();
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        cheats.switch(0);
        cheats.switch(0);
        assert_eq!(std::fs::read(file(&data)).unwrap(), shift_jis);

        // a folder where the file goes: unreadable, so nothing is saved
        let (other, data) = card("unreadable");
        std::fs::create_dir_all(file(&data)).unwrap();
        std::fs::write(data.parent().unwrap().join("cheats.txt"), "[Max money]\n00123456 0098967F\n").unwrap();
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        cheats.switch(0);
        assert!(file(&data).is_dir() && data.parent().unwrap().join("cheats.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    /// a save replaces the file whole, through a temporary beside it that
    /// does not stay, and one that fails leaves the file as it was.
    #[test]
    fn saving_replaces_the_file_whole_or_not_at_all() {
        let (root, data) = card("atomic");
        std::fs::create_dir_all(file(&data).parent().unwrap()).unwrap();
        std::fs::write(file(&data), "[Max money]\n00123456 0098967F\n").unwrap();
        let temporary = file(&data).with_extension("new");
        std::fs::write(&temporary, "half a file from before").unwrap();
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        cheats.switch(0);
        assert_eq!(std::fs::read_to_string(file(&data)).unwrap(), "[Max money]\n*citra_enabled\n00123456 0098967F\n\n");
        assert!(!temporary.exists());
        // the temporary can't be made: the file stays as it was
        std::fs::create_dir(&temporary).unwrap();
        cheats.switch(0);
        assert_eq!(std::fs::read_to_string(file(&data)).unwrap(), "[Max money]\n*citra_enabled\n00123456 0098967F\n\n");
        std::fs::remove_dir_all(root).unwrap();
    }
}
