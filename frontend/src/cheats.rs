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
use zakuro_core::found;
use zakuro_core::mods::{self, CodeMods};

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
    /// the game's code, which cheats written into do nothing but what a
    /// build puts there, unless the engine can change the code as it runs.
    pub(crate) code: Range<u32>,
    pub(crate) live: bool,
    /// the mods' patches the game started with, and whether the cheats that
    /// write into its code may have changed since it last had them.
    patches: Vec<(String, Vec<u8>)>,
    changed: bool,
    pub list: Vec<Cheat>,
    pub imported: Option<Imported>,
    /// cheats typed in, waiting for a name or to be added, and what the
    /// last add did.
    pub adding: Option<Adding>,
    pub added: Option<Imported>,
}

/// cheats typed or pasted in: the text, the cheats in it, off, and the
/// lines that aren't codes, which are left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Adding {
    pub text: String,
    pub list: Vec<Cheat>,
    pub not_codes: Vec<String>,
}

/// a line typed as a code, two words of eight hex digits, as Citra writes
/// it: upper case, a space apart.
fn code(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let (first, second) = (words.next()?, words.next()?);
    let hex = |word: &str| word.len() == 8 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
    (words.next().is_none() && hex(first) && hex(second)).then(|| format!("{} {}", first.to_ascii_uppercase(), second.to_ascii_uppercase()))
}

/// cheats typed or pasted: a cheat file's text, or codes alone, which make
/// one with no name yet. each comes off, and a line that isn't a name, a
/// note or a code is given back rather than kept.
pub fn typed(text: &str) -> (Vec<Cheat>, Vec<String>) {
    let (mut kept, mut not_codes) = (String::new(), Vec::new());
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.replace('\0', "");
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') || (line.len() >= 2 && line.starts_with('[')) {
            kept.push_str(line);
        } else if let Some(code) = code(line) {
            kept.push_str(&code);
        } else {
            not_codes.push(line.to_owned());
            continue;
        }
        kept.push('\n');
    }
    let mut list = cheats::parse(&kept);
    for cheat in &mut list {
        cheat.enabled = false;
    }
    (list, not_codes)
}

/// a count and its noun, "1 line", "7 lines".
fn count(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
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
    pub const NONE: Cheats = Cheats { file: None, imports: Vec::new(), latin1: false, code: 0..0, live: false, patches: Vec::new(), changed: false, list: Vec::new(), imported: None, adding: None, added: None };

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
        let mut cheats = Cheats { file: Some(file.clone()), imports, latin1: false, code, live: false, patches: Vec::new(), changed: false, list: Vec::new(), imported: None, adding: None, added: None };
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

    /// whether a cheat writes into the game's code where a build can't put
    /// it, under a condition or after an offset, which does nothing.
    pub fn writes_code(&self, index: usize) -> bool {
        !self.live && self.list.get(index).is_some_and(|cheat| {
            let built: Vec<usize> = cheats::fixed_writes(&cheat.lines).into_iter().filter(|(_, address, _)| self.code.contains(address)).map(|(line, ..)| line).collect();
            let rest: Vec<(u32, u32)> = cheat.lines.iter().enumerate().filter(|(line, _)| !built.contains(line)).map(|(_, &line)| line).collect();
            cheats::writes_into(&rest, &self.code)
        })
    }

    /// whether a cheat writes into the game's code where only a build puts
    /// it.
    pub fn builds_code(&self, index: usize) -> bool {
        !self.live && self.list.get(index).is_some_and(|cheat| !mods::writes(cheat, &self.code).is_empty())
    }

    /// the shipped patches found in the game's code, a cheat
    /// each, off unless tested on the game, and those found before as the code has them now, gone
    /// where it has no place for them. patches of one name are one cheat,
    /// the first that fits the code.
    pub fn found(&mut self, shipped: &[(String, String)], on: &[String], code: &[u8], rate: u32) {
        let before = self.list.clone();
        for cheat in self.list.iter_mut().filter(|cheat| found::patch_of(cheat).is_some()) {
            let named = shipped.iter().filter(|(name, _)| *name == cheat.name);
            if let Some((_, patch)) = named.clone().find(|(_, patch)| found::find(patch, code, self.code.start, rate).is_some()).or(named.clone().next()) {
                cheat.notes.retain(|note| !note.starts_with(found::NOTE));
                cheat.notes.push(format!("{}{patch}", found::NOTE));
            }
        }
        for name in found::refresh(&mut self.list, code, self.code.start, rate) {
            log::info!("the cheat {name} doesn't fit this version of the game, it is left out");
        }
        for (name, patch) in shipped {
            if !self.list.iter().any(|cheat| &cheat.name == name) {
                if let Some(codes) = found::find(patch, code, self.code.start, rate) {
                    self.list.push(Cheat { enabled: on.contains(name), ..found::cheat(name, patch, &codes) });
                }
            }
        }
        if self.list != before {
            if let Err(error) = self.save() {
                log::warn!("could not save {}, {error}", self.file_name());
            }
        }
    }

    /// the code mods and code cheats on in the game's folder, as it starts.
    pub fn code_mods(&mut self, folder: &Path) -> Result<CodeMods, String> {
        self.patches = mods::patches(folder)?;
        Ok(CodeMods::new(self.patches.clone(), &self.list, &self.code).with_modules(mods::modules(folder)?))
    }

    /// the same with the cheats on now, the mods those it started with, if
    /// a cheat was switched since the last time.
    pub fn changed_code(&mut self) -> Option<CodeMods> {
        (std::mem::take(&mut self.changed) && self.live).then(|| CodeMods::new(self.patches.clone(), &self.list, &self.code))
    }

    /// the cheats that are on, run once. what they put in the code is left
    /// to the build where the engine can't change it: the game started with
    /// what its build has, and the rest would go in half, its words read as
    /// data and not as code.
    fn run(&self, space: &mut dyn Space, pad: u32) {
        for cheat in self.list.iter().filter(|cheat| cheat.enabled) {
            if self.live {
                cheats::run(&cheat.lines, space, pad);
                continue;
            }
            let built: Vec<usize> = cheats::fixed_writes(&cheat.lines).into_iter().filter(|(_, address, _)| self.code.contains(address)).map(|(line, ..)| line).collect();
            let rest: Vec<(u32, u32)> = cheat.lines.iter().enumerate().filter(|(line, _)| !built.contains(line)).map(|(_, &line)| line).collect();
            cheats::run(&rest, space, pad);
        }
    }

    /// whether a cheat on lets the game make as many pictures as the cap.
    pub fn follows_rate(&self) -> bool {
        self.live && self.list.iter().any(|cheat| cheat.enabled && found::patch_of(cheat).is_some_and(found::follows_rate))
    }

    /// a cheat on or off, in its file at once.
    pub fn switch(&mut self, index: usize) {
        let Some(cheat) = self.list.get_mut(index) else { return };
        cheat.enabled = !cheat.enabled;
        self.changed |= !mods::writes(cheat, &self.code).is_empty();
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
        self.changed |= added > 0;
        log::info!("cheats imported, {imported:?}, {} now", self.list.len());
        self.imported = Some(imported);
        imported
    }

    /// the text typed before and not added yet, to go on with.
    pub fn draft(&self) -> String {
        self.adding.as_ref().map_or_else(String::new, |adding| adding.text.clone())
    }

    /// cheats typed in, to add once they're named: true while some have no
    /// name, codes typed alone.
    pub fn type_in(&mut self, text: String) -> bool {
        let (list, not_codes) = typed(&text);
        let unnamed = list.iter().any(|cheat| cheat.name.is_empty());
        self.adding = Some(Adding { text, list, not_codes });
        unnamed
    }

    /// whether a cheat here, or one typed in, has this name.
    pub fn taken(&self, name: &str) -> bool {
        self.list.iter().chain(self.adding.iter().flat_map(|adding| &adding.list)).any(|cheat| cheat.name == name)
    }

    /// the name a cheat typed with none gets when none is given: Cheat 1,
    /// or the first number free.
    pub fn free_name(&self) -> String {
        (1..).map(|number| format!("Cheat {number}")).find(|name| !self.taken(name)).unwrap_or_default()
    }

    /// names the cheats typed with none, the first as given, Cheat N where
    /// that is empty, and any more Cheat N too.
    pub fn name(&mut self, name: &str) {
        let mut given = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        while let Some(index) = self.adding.as_ref().and_then(|adding| adding.list.iter().position(|cheat| cheat.name.is_empty())) {
            let name = given.take().unwrap_or_else(|| self.free_name());
            if let Some(adding) = &mut self.adding {
                adding.list[index].name = name;
            }
        }
    }

    /// whether a cheat typed in goes in: not when one here, or one typed
    /// before it, has its name.
    pub fn goes_in(&self, index: usize) -> bool {
        let Some(adding) = &self.adding else { return false };
        let Some(cheat) = adding.list.get(index) else { return false };
        !self.list.iter().chain(&adding.list[..index]).any(|have| have.name == cheat.name)
    }

    /// the names here and typed in, for a name typed to be none of.
    pub fn names(&self) -> Vec<String> {
        self.list.iter().chain(self.adding.iter().flat_map(|adding| &adding.list)).map(|cheat| cheat.name.clone()).filter(|name| !name.is_empty()).collect()
    }

    /// what adding them does, "2 cheats, 7 lines".
    pub fn summary(&self) -> String {
        let Some(adding) = &self.adding else { return "No new cheats".into() };
        let going: Vec<&Cheat> = (0..adding.list.len()).filter(|&index| self.goes_in(index)).map(|index| &adding.list[index]).collect();
        let said = match going.len() {
            0 => vec!["No new cheats".to_owned()],
            cheats => vec![count(cheats, "cheat", "cheats"), count(going.iter().map(|cheat| cheat.codes.len()).sum(), "line", "lines")],
        };
        said.join(", ")
    }

    /// the cheats typed in added after the others, off, the ones whose
    /// names are here left as they are: where the first went, none when
    /// none did.
    pub fn add(&mut self) -> Option<usize> {
        let adding = self.adding.take()?;
        let first = self.list.len();
        let added = cheats::merge(&mut self.list, adding.list);
        let result = match added {
            0 => Imported::Added(0),
            added => match self.save() {
                Ok(()) => Imported::Added(added),
                Err(error) => {
                    log::warn!("could not save {}, {error}", self.file_name());
                    Imported::Unsaved(added)
                }
            },
        };
        log::info!("cheats typed in, {result:?}, {} lines not codes, {} now", adding.not_codes.len(), self.list.len());
        self.added = Some(result);
        (added > 0).then_some(first)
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
    lock().run(space, pad);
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

    /// the title's patches go in as cheats, off unless tested on it, where the code has them, a
    /// found one takes the patch shipped now, and one the code has no place
    /// for goes.
    #[test]
    fn found_cheats_come_off_follow_the_shipped_patch_and_go_where_they_dont_fit() {
        let (root, data) = card("found");
        let base = 0x0010_0000;
        let code: Vec<u8> = [0x3F80_0000u32, 0xE92D_4010, 0xE1A0_0004, 0xE8BD_8010].iter().flat_map(|word| word.to_le_bytes()).collect();
        let hash = [0xE92D_4010u64, 0xE1A0_0004, 0xE8BD_8010].iter().fold(0u64, |sum, &word| sum.wrapping_mul(0x0000_0100_0000_01B3).wrapping_add(word));
        let patch = format!("3:{hash:x} -4:3F800000:00000000");
        std::fs::create_dir_all(file(&data).parent().unwrap()).unwrap();
        std::fs::write(file(&data), format!("[Old]\n*citra_enabled\n*{}{patch} -8:0:0\n00100000 00000000\n\n[Mine]\n00100000 00000001\n", found::NOTE)).unwrap();
        let (mut cheats, _) = Cheats::load(&data, TITLE, base..base + 0x1000, &mut BTreeMap::new());
        cheats.found(&[("No outlines".to_owned(), patch.clone()), ("Old".to_owned(), "3:1 -4:0:0".to_owned()), ("Old".to_owned(), patch.clone()), ("Nowhere".to_owned(), "3:1 -4:0:0".to_owned())], &["No outlines".to_owned()], &code, 60);
        assert_eq!(cheats.list.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled, cheat.codes.join(","))).collect::<Vec<_>>(), [("Old", true, "00100000 00000000".to_owned()), ("Mine", false, "00100000 00000001".to_owned()), ("No outlines", true, "00100000 00000000".to_owned())]);
        assert_eq!(found::patch_of(&cheats.list[0]), Some(patch.as_str()));
        let (again, _) = Cheats::load(&data, TITLE, base..base + 0x1000, &mut BTreeMap::new());
        assert_eq!(again.list, cheats.list);
        // another version, which has no place for them
        let mut other = Cheats { list: again.list.clone(), ..Cheats::load(&data, TITLE, base..base + 0x1000, &mut BTreeMap::new()).0 };
        other.found(&[], &[], &code[4..], 60);
        assert_eq!(other.list.iter().map(|cheat| cheat.name.as_str()).collect::<Vec<_>>(), ["Mine"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// a build the engine can't change the code of keeps what the build put
    /// in it, the cheat's other writes still go in; one it can takes both.
    #[test]
    fn code_writes_are_left_to_the_build_unless_the_code_changes_live() {
        struct Flat(Vec<u8>);
        impl Space for Flat {
            fn read(&mut self, addr: u32, out: &mut [u8]) {
                let at = addr as usize - 0x0010_0000;
                out.copy_from_slice(&self.0[at..at + out.len()]);
            }
            fn write(&mut self, addr: u32, data: &[u8]) {
                let at = addr as usize - 0x0010_0000;
                self.0[at..at + data.len()].copy_from_slice(data);
            }
        }
        let cheat = Cheat { name: "both".into(), enabled: true, lines: vec![(0x0010_0000, 1), (0x0010_1000, 2)], ..Cheat::default() };
        for live in [false, true] {
            let cheats = Cheats { live, code: 0x0010_0000..0x0010_1000, list: vec![cheat.clone()], ..Cheats::NONE };
            let mut space = Flat(vec![0; 0x2000]);
            cheats.run(&mut space, 0);
            assert_eq!((space.0[0], space.0[0x1000]), (live as u8, 2));
        }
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
        assert_eq!((0..3).map(|index| (loaded.writes_code(index), loaded.builds_code(index))).collect::<Vec<_>>(), [(false, false), (false, true), (false, false)]);
        // in an engine that changes the code as it runs, switching one that
        // writes there has it do so, once
        let mut live = Cheats { live: true, ..loaded };
        assert!(!live.builds_code(1));
        live.switch(0);
        assert_eq!(live.changed_code(), None);
        live.switch(1);
        assert_eq!(live.changed_code().unwrap().cheats, [("Code patch".to_owned(), vec![(0x0010_1000, vec![0x01, 0x00, 0xA0, 0xE3])])]);
        assert_eq!(live.changed_code(), None);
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

    /// typed text gives its cheats off, codes as Citra writes them whatever
    /// the case, spaces or line ends, and the lines that aren't codes.
    #[test]
    fn typed_text_gives_cheats_off_and_the_lines_that_are_not_codes() {
        let (list, not_codes) = typed("\u{feff}[Max money]\r\n*citra_enabled\r\n*a note\r\n  00123456   0098967f \r\n\r\nnot a code\r\n[ Moon jump ]\r\ndd000000 00000002\r\n10001000\t0000FFFF\r\n123 456\r\nD0000000 00000000 00000000\r\nD0000000 00000000");
        assert_eq!(cheats::file(&list), "[Max money]\n*a note\n00123456 0098967F\n\n[Moon jump]\nDD000000 00000002\n10001000 0000FFFF\nD0000000 00000000\n\n");
        assert_eq!(not_codes, ["not a code", "123 456", "D0000000 00000000 00000000"]);
        // codes alone make one with no name yet, as do codes before a name
        let (list, not_codes) = typed("0012345G 00000000\n08123456 0098967f\n\n  08123460   00000001  \n");
        assert_eq!((list.len(), list[0].name.as_str(), list[0].codes.as_slice()), (1, "", &["08123456 0098967F".to_owned(), "08123460 00000001".to_owned()][..]));
        assert_eq!(not_codes, ["0012345G 00000000"]);
        let (list, _) = typed("08123456 0098967F\n[Named]\n08200000 00000001\n");
        assert_eq!(list.iter().map(|cheat| cheat.name.as_str()).collect::<Vec<_>>(), ["", "Named"]);
        // nothing but lines that aren't codes, a name left with none
        let (list, not_codes) = typed("hello\n[Empty]\nworld\n0x123456 0x98967F\n");
        assert!(list.is_empty());
        assert_eq!(not_codes, ["hello", "world", "0x123456 0x98967F"]);
    }

    /// codes typed alone take the name given, trimmed, or Cheat N, the
    /// first number free, and a second with no name the next.
    #[test]
    fn codes_typed_alone_get_the_name_given_or_the_next_cheat_n() {
        let (root, data) = card("name");
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        assert!(cheats.type_in("08123456 0098967F\n".into()));
        assert_eq!(cheats.free_name(), "Cheat 1");
        cheats.name("   ");
        assert_eq!(cheats.adding.as_ref().unwrap().list[0].name, "Cheat 1");
        assert_eq!(cheats.add(), Some(0));
        assert!(cheats.type_in("08200000 00000001\n[]\n08300000 00000002\n[Named]\n08400000 00000003\n".into()));
        assert!(cheats.taken("Cheat 1") && cheats.taken("Named") && !cheats.taken("Cheat 2"));
        cheats.name(" Max money ");
        assert_eq!(cheats.adding.as_ref().unwrap().list.iter().map(|cheat| cheat.name.as_str()).collect::<Vec<_>>(), ["Max money", "Cheat 2", "Named"]);
        assert!(!cheats.type_in("[Named]\n08400000 00000003\n".into()));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// typed cheats merge by name as an import does, off, into the file,
    /// and the summary says what goes in and what doesn't.
    #[test]
    fn typed_cheats_merge_by_name_off_and_say_what_goes_in() {
        let (root, data) = card("typed");
        std::fs::create_dir_all(file(&data).parent().unwrap()).unwrap();
        std::fs::write(file(&data), "[Max money]\n*citra_enabled\n00123456 0098967F\n").unwrap();
        let (mut cheats, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        let text = "[Max money]\n00123456 00000001\n[Moon jump]\n*citra_enabled\nDD000000 00000002\n10001000 0000FFFF\nD0000000 00000000\n[All items]\n00200000 00000063\n00200004 00000063\nnot a code\n00200008 00000063\n00200010 00000063\n[Moon jump]\n00000000 00000000\n";
        assert!(!cheats.type_in(text.into()));
        assert_eq!(cheats.summary(), "2 cheats, 7 lines");
        assert_eq!((0..4).map(|index| cheats.goes_in(index)).collect::<Vec<_>>(), [false, true, true, false]);
        assert_eq!(cheats.draft(), text);
        assert_eq!(cheats.add(), Some(1));
        assert_eq!((cheats.added, cheats.draft()), (Some(Imported::Added(2)), String::new()));
        assert_eq!(
            std::fs::read_to_string(file(&data)).unwrap(),
            "[Max money]\n*citra_enabled\n00123456 0098967F\n\n[Moon jump]\nDD000000 00000002\n10001000 0000FFFF\nD0000000 00000000\n\n[All items]\n00200000 00000063\n00200004 00000063\n00200008 00000063\n00200010 00000063\n\n"
        );
        cheats.type_in("[All items]\n00200000 00000001\nnope\nnor this\n".into());
        assert_eq!(cheats.summary(), "No new cheats");
        assert_eq!(cheats.names(), ["Max money", "Moon jump", "All items", "All items"]);
        assert_eq!((cheats.add(), cheats.added), (None, Some(Imported::Added(0))));
        assert_eq!(cheats.summary(), "No new cheats");
        let (loaded, _) = Cheats::load(&data, TITLE, 0..0, &mut BTreeMap::new());
        assert_eq!(loaded.list.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled)).collect::<Vec<_>>(), [("Max money", true), ("Moon jump", false), ("All items", false)]);
        std::fs::remove_dir_all(root).unwrap();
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
