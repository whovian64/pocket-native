//! a folder from before 0.7.0 put in the layout of now, as engine/run does a
//! card's and the Android app its own storage: Pocket Native/pocket-native/
//! held the engine, and games/<id>/ the game's ROM, its data/, mods/ and
//! cheats/ with its build. Everything moves by rename, nothing is written
//! over, and what can't move stays where it was, said in migration.txt.

use std::io::Read;
use std::path::{Path, PathBuf};

use recomp_abi::folders::{self, Folders};

/// the folder everything was in, beside the launchers.
pub const OLD: &str = "pocket-native";

/// what a build put in a game's folder, which a newer build there has again.
/// title.hints isn't one of them, the handheld wrote it.
fn built(name: &str) -> bool {
    ["title.so", "vertex", "sysdata", "name.txt", "icon.png", "built.txt", ".temporary"].contains(&name) || name.starts_with("banner.")
}

/// the engine's own files in the old folder, which go once nothing else is
/// left in it.
const ENGINE: &[&str] = &["pocket-native", "run.sh", "power.sh", "3ds.sh", "titles", "LICENSE", "CREDITS.md", "OFL.txt", "THIRD_PARTY_LICENSES.txt"];

/// the moves said, each line in migration.txt once.
struct Log<'a> {
    file: PathBuf,
    said: std::cell::RefCell<std::collections::HashSet<String>>,
    say: &'a dyn Fn(String),
}

impl Log<'_> {
    fn line(&self, text: String) {
        use std::io::Write;
        if self.said.borrow_mut().insert(text.clone()) {
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&self.file) {
                let _ = writeln!(file, "{text}");
            }
        }
        (self.say)(text);
    }
}

/// the old folder in root moved into the layout, when there is one.
pub fn migrate(root: &Path, say: &dyn Fn(String)) {
    migrate_from(root, &root.join(OLD), say);
}

/// an old folder moved into the layout at root, the launchers beside it
/// changed.
pub fn migrate_from(root: &Path, old: &Path, say: &dyn Fn(String)) {
    let games = old.join(folders::GAMES);
    if !games.is_dir() && !old.join("run.sh").is_file() {
        return;
    }
    let file = root.join("migration.txt");
    let said = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_owned).collect();
    let log = Log { file, said: std::cell::RefCell::new(said), say };
    let folders = Folders::new(root);
    log.line(format!("== moving {} into the layout of 0.7.0", old.display()));
    let download_play = games.join(folders::DOWNLOAD_PLAY);
    for (dir, children) in [(&download_play, true), (&games, false)] {
        for (name, path) in entries(dir) {
            if path.is_dir() && !name.starts_with('.') && name != folders::DOWNLOAD_PLAY && (folders::is_child(&name) == children) {
                game(&folders, &path, &name, &log);
            }
        }
    }
    game(&folders, &download_play, folders::DOWNLOAD_PLAY, &log);
    let _ = std::fs::remove_dir(&games);
    for name in [folders::AMIIBO, folders::FILTERS, folders::CONFIG] {
        place(&old.join(name), &root.join(name), &log);
    }
    cheats(&old.join(folders::CHEATS), &folders.cheats_folder(), &log);
    launchers(old.parent().unwrap_or(root), &log);
    let left: Vec<String> = entries(old).into_iter().map(|(name, _)| name).filter(|name| !ENGINE.contains(&name.as_str())).collect();
    if left.is_empty() {
        // the engine's files by name, and the profiles in titles/ two deep
        for (_, path) in entries(old).into_iter().filter(|(name, _)| name != "titles") {
            let _ = std::fs::remove_file(&path);
        }
        for (_, title) in entries(&old.join("titles")) {
            for (_, path) in entries(&title) {
                for (_, file) in entries(&path) {
                    let _ = std::fs::remove_file(file);
                }
                let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path));
            }
            let _ = std::fs::remove_dir(&title);
        }
        let _ = std::fs::remove_dir(old.join("titles"));
        match std::fs::remove_dir(old) {
            Ok(()) => log.line(format!("{} is gone, the engine is in {} now", old.display(), folders.engine().display())),
            Err(_) => {
                let left: Vec<String> = entries(old).into_iter().map(|(name, _)| name).collect();
                log.line(format!("{} stays, it still has {}", old.display(), left.join(", ")));
            }
        }
    } else {
        log.line(format!("{} stays, it still has {}", old.display(), left.join(", ")));
    }
}

/// a folder's entries by name, in order.
fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path())).collect();
    found.sort();
    found
}

/// a game's folder from before: what playing made and its ROM to their
/// places, its build into games/, or gone where a newer build is there.
fn game(folders: &Folders, folder: &Path, id: &str, log: &Log) {
    if !folder.is_dir() {
        return;
    }
    let data = folder.join("data");
    place(&data.join(folders::TEXTURES), &folders.textures(id), log);
    place(&data, &folders.saves(id), log);
    place(&folder.join("cheats.txt"), &folders.saves(id).join("cheats.txt"), log);
    place(&folder.join(folders::MODS), &folders.mods(id), log);
    cheats(&folder.join(folders::CHEATS), &folders.cheats_folder(), log);
    if id != folders::DOWNLOAD_PLAY {
        // a copy from a host whose ROM in roms was there before keeps it
        // when the copy goes
        let there = folders.rom(id).exists();
        place(&folder.join("game.3ds"), &folders.rom(id), log);
        if there && folder.join(".temporary").is_file() {
            let _ = std::fs::write(folder.join(".temporary"), b"kept\n");
        }
    }
    let target = folders.game(id);
    let newer = target.join("title.so").is_file();
    // the code last, so that a move cut short finds the rest still to do
    let mut rest = entries(folder);
    rest.sort_by_key(|(name, _)| name == "title.so");
    for (name, path) in rest {
        // what playing made, or the ROM, that could not move stays
        if ["data", "cheats.txt", folders::MODS, folders::CHEATS, "game.3ds"].contains(&name.as_str()) || (id == folders::DOWNLOAD_PLAY && path.is_dir()) {
            continue;
        }
        if newer && built(&name) {
            drop_built(&path);
        } else {
            place(&path, &target.join(&name), log);
        }
    }
    if std::fs::remove_dir(folder).is_err() && id != folders::DOWNLOAD_PLAY {
        let left: Vec<String> = entries(folder).into_iter().map(|(name, _)| name).collect();
        log.line(format!("{} stays, it still has {}", folder.display(), left.join(", ")));
    }
}

/// a file or folder a build made, a newer one having its own: its files go,
/// and the folder once nothing else is in it.
fn drop_built(path: &Path) {
    if path.is_dir() {
        for (_, file) in entries(path).into_iter().filter(|(_, file)| file.is_file()) {
            let _ = std::fs::remove_file(file);
        }
        let _ = std::fs::remove_dir(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// from moved to to when nothing is there; a folder into the one there,
/// entry by entry; a file that is there the same goes, one that differs
/// stays where it was.
fn place(from: &Path, to: &Path, log: &Log) {
    let Ok(meta) = std::fs::symlink_metadata(from) else { return };
    if std::fs::symlink_metadata(to).is_err() {
        let moved = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(from, to));
        match moved {
            Ok(()) => log.line(format!("moved {} to {}", from.display(), to.display())),
            Err(error) => log.line(format!("could not move {} to {}, {error}", from.display(), to.display())),
        }
    } else if meta.is_dir() && to.is_dir() {
        for (name, path) in entries(from) {
            place(&path, &to.join(name), log);
        }
        let _ = std::fs::remove_dir(from);
    } else if meta.is_file() && to.is_file() && same(from, to) {
        if std::fs::remove_file(from).is_ok() {
            log.line(format!("{} was in {} already", from.display(), to.display()));
        }
    } else {
        log.line(format!("left {}: {} is there already", from.display(), to.display()));
    }
}

/// whether two files hold the same bytes.
fn same(a: &Path, b: &Path) -> bool {
    let size = |path: &Path| std::fs::metadata(path).map(|meta| meta.len()).ok();
    if size(a).is_none() || size(a) != size(b) {
        return false;
    }
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut one, mut two) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let read = a.read(&mut one).unwrap_or(0);
        if read == 0 {
            return true;
        }
        if b.read_exact(&mut two[..read]).is_err() || one[..read] != two[..read] {
            return false;
        }
    }
}

/// cheat files into the cheats folder. One already there takes the cheats
/// of the old file it doesn't have, by name, as Import adds them, and the old
/// file stays.
fn cheats(from: &Path, to: &Path, log: &Log) {
    if !from.is_dir() {
        return;
    }
    for (name, path) in entries(from) {
        let there = to.join(&name);
        if path.is_file() && there.is_file() && name.to_ascii_lowercase().ends_with(".txt") && !same(&path, &there) {
            let (Ok(old), Ok(new)) = (std::fs::read(&path), std::fs::read(&there)) else { continue };
            let added = missing_cheats(&old, &new);
            if !added.is_empty() {
                let mut merged = new.clone();
                if !merged.is_empty() && !merged.ends_with(b"\n") {
                    merged.push(b'\n');
                }
                merged.extend(&added);
                let part = there.with_extension("txt.part");
                if std::fs::write(&part, &merged).and_then(|()| std::fs::rename(&part, &there)).is_err() {
                    let _ = std::fs::remove_file(&part);
                }
            }
            log.line(format!("left {}: its cheats {} doesn't have went into it", path.display(), there.display()));
        } else {
            place(&path, &there, log);
        }
    }
    let _ = std::fs::remove_dir(from);
}

/// a cheat's name from its "[name]" line.
fn cheat_name(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    (text.len() >= 2 && text.starts_with('[')).then(|| text[1..].strip_suffix(']').unwrap_or(&text[1..]).trim().to_owned())
}

/// the cheats of old whose names new lacks, as old has them.
fn missing_cheats(old: &[u8], new: &[u8]) -> Vec<u8> {
    let have: Vec<String> = new.split(|&byte| byte == b'\n').filter_map(cheat_name).collect();
    let mut out = Vec::new();
    let mut keep = false;
    for line in old.split_inclusive(|&byte| byte == b'\n') {
        if let Some(name) = cheat_name(line) {
            keep = !have.contains(&name);
            if keep && !out.is_empty() && !out.ends_with(b"\n\n") {
                out.push(b'\n');
            }
        }
        if keep {
            out.extend(line);
            if !line.ends_with(b"\n") {
                out.push(b'\n');
            }
        }
    }
    out
}

/// the launchers that started the old folder's run.sh, as a build wrote
/// them, start the engine where it is now.
fn launchers(root: &Path, log: &Log) {
    for (name, path) in entries(root) {
        let Some(target) = name.strip_suffix(".sh") else { continue };
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Some(id) = text.strip_prefix(&format!("#!/bin/bash\nexec \"$(dirname \"$0\")/{OLD}/run.sh\" ")).map(|rest| rest.trim_end_matches('\n')) else { continue };
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
            continue;
        }
        let part = path.with_extension("sh.part");
        let written = std::fs::write(&part, folders::launcher(id)).and_then(|()| {
            if let Ok(meta) = std::fs::metadata(&path) {
                let _ = std::fs::set_permissions(&part, meta.permissions());
            }
            std::fs::rename(&part, &path)
        });
        match written {
            Ok(()) => log.line(format!("{target}.sh starts the engine in {} now", folders::ENGINE)),
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                log.line(format!("could not change {}, {error}", path.display()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MK7: &str = "0004000000030800";
    const CHILD: &str = "0004000100030800";

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pn-migrate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// a card as 0.6.6 left it, MK7 played, with its child.
    fn old_card(root: &Path) {
        let old = root.join(OLD);
        for (path, bytes) in [
            ("pocket-native", &b"engine"[..]),
            ("run.sh", b"run"),
            ("titles/0004000000030800/profile.toml", b"name = \"Mario Kart 7\"\n"),
            ("LICENSE", b"MIT"),
            ("config/settings.toml", b"name = \"Me\"\n"),
            ("amiibo/Mario.bin", &[1; 540]),
            ("cheats/0004000000030800.txt", b"[Moon jump]\n00100000 00000001\n[Fast]\n*citra_enabled\n00100004 00000002\n"),
            ("cheats/00040000000EC300.txt", b"[Rupees]\n00100000 00000999\n"),
            ("filters/crt.glsl", b"void main() {}"),
            ("games/download-play/name.txt", b"Download Play\n"),
            ("games/download-play/data/settings.toml", b"[options]\n"),
            ("games/0004000000030800/game.3ds", b"NCSD mk7"),
            ("games/0004000000030800/title.so", b"code"),
            ("games/0004000000030800/title.hints", b"hints"),
            ("games/0004000000030800/sysdata/shared_font.bin", b"font"),
            ("games/0004000000030800/vertex/vertex.txt", b"v"),
            ("games/0004000000030800/name.txt", b"Mario Kart 7"),
            ("games/0004000000030800/data/user/save.bin", b"precious"),
            ("games/0004000000030800/data/settings.toml", b"[options]\n"),
            ("games/0004000000030800/data/textures/a.png", b"png"),
            ("games/0004000000030800/mods/Fast karts/romfs/a.bin", b"mod"),
            ("games/0004000000030800/cheats/0004000000030800.txt", b"[Fast]\n00100004 00000002\n[Mine]\n00100008 00000003\n"),
            ("games/0004000000030800/cheats.txt", b"[Older]\n00100010 00000004\n"),
            ("games/download-play/0004000100030800/game.3ds", b"NCSD child"),
            ("games/download-play/0004000100030800/title.so", b"child code"),
            ("games/download-play/0004000100030800/data/log.txt", b"child log"),
        ] {
            write(&old.join(path), bytes);
        }
        write(&root.join("Mario Kart 7.sh"), format!("#!/bin/bash\nexec \"$(dirname \"$0\")/pocket-native/run.sh\" {MK7}\n").as_bytes());
        write(&root.join("Download Play.sh"), b"#!/bin/bash\nexec \"$(dirname \"$0\")/pocket-native/run.sh\" download-play\n");
        write(&root.join("Mine.sh"), b"#!/bin/bash\necho my own\n");
    }

    #[test]
    fn an_old_card_moves_into_the_layout_whole() {
        let root = dir("whole");
        old_card(&root);
        let folders = Folders::new(&root);
        migrate(&root, &|_| {});
        let read = |path: PathBuf| std::fs::read(&path).unwrap_or_else(|error| panic!("{}, {error}", path.display()));
        assert_eq!(read(folders.saves(MK7).join("user").join("save.bin")), b"precious");
        assert_eq!(read(folders.saves(MK7).join("settings.toml")), b"[options]\n");
        assert_eq!(read(folders.saves(MK7).join("cheats.txt")), b"[Older]\n00100010 00000004\n");
        assert_eq!(read(folders.textures(MK7).join("a.png")), b"png");
        assert_eq!(read(folders.mods(MK7).join("Fast karts").join("romfs").join("a.bin")), b"mod");
        assert_eq!(read(folders.rom(MK7)), b"NCSD mk7");
        assert_eq!(read(folders.game(MK7).join("title.so")), b"code");
        assert_eq!(read(folders.game(MK7).join("title.hints")), b"hints");
        assert_eq!(read(folders.game(MK7).join("sysdata").join("shared_font.bin")), b"font");
        assert_eq!(read(folders.rom(CHILD)), b"NCSD child");
        assert_eq!(read(folders.game(CHILD).join("title.so")), b"child code");
        assert_eq!(read(folders.saves(CHILD).join("log.txt")), b"child log");
        assert_eq!(read(folders.saves(folders::DOWNLOAD_PLAY).join("settings.toml")), b"[options]\n");
        assert_eq!(read(folders.download_play().join("name.txt")), b"Download Play\n");
        assert_eq!(read(folders.amiibo().join("Mario.bin")), [1; 540]);
        assert_eq!(read(folders.filters().join("crt.glsl")), b"void main() {}");
        assert_eq!(read(folders.config().join("settings.toml")), b"name = \"Me\"\n");
        // the game's own cheats keep their switches, the collection's file
        // gives it those it lacks and stays
        let cheats = String::from_utf8(read(folders.cheats(MK7))).unwrap();
        assert!(cheats.starts_with("[Fast]\n00100004 00000002\n[Mine]\n00100008 00000003\n"), "{cheats}");
        assert!(cheats.contains("[Moon jump]\n00100000 00000001\n") && cheats.matches("[Fast]").count() == 1, "{cheats}");
        assert_eq!(read(folders.cheats("00040000000EC300")), b"[Rupees]\n00100000 00000999\n");
        assert!(root.join(OLD).join("cheats").join("0004000000030800.txt").is_file());
        // what's left is said, the engine's files with it
        assert!(!root.join(OLD).join("games").exists() && !root.join(OLD).join("config").exists());
        assert!(root.join(OLD).join("pocket-native").is_file());
        assert_eq!(read(root.join("Mario Kart 7.sh")), folders::launcher(MK7).as_bytes());
        assert_eq!(read(root.join("Download Play.sh")), folders::launcher(folders::DOWNLOAD_PLAY).as_bytes());
        assert_eq!(read(root.join("Mine.sh")), b"#!/bin/bash\necho my own\n");
        let said = String::from_utf8(read(root.join("migration.txt"))).unwrap();
        assert!(said.contains("stays, it still has cheats"), "{said}");
        // again: nothing moves, nothing is lost, the old cheats aren't added twice
        migrate(&root, &|_| {});
        assert_eq!(read(folders.saves(MK7).join("user").join("save.bin")), b"precious");
        assert_eq!(String::from_utf8(read(folders.cheats(MK7))).unwrap(), cheats);
        // what kept the old folder gone, the engine there goes too
        std::fs::remove_dir_all(root.join(OLD).join("cheats")).unwrap();
        migrate(&root, &|_| {});
        assert!(!root.join(OLD).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn with_nothing_else_left_the_old_folder_goes() {
        let root = dir("gone");
        old_card(&root);
        std::fs::remove_dir_all(root.join(OLD).join("cheats")).unwrap();
        migrate(&root, &|_| {});
        assert!(!root.join(OLD).exists());
        assert!(Folders::new(&root).saves(MK7).join("user").join("save.bin").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// a card the new engine and games were copied over: the old build goes,
    /// a ROM the same as the new one goes, one that differs stays.
    #[test]
    fn a_newer_build_copied_over_replaces_the_old() {
        let root = dir("newer");
        old_card(&root);
        let folders = Folders::new(&root);
        write(&folders.game(MK7).join("title.so"), b"new code");
        write(&folders.game(MK7).join("vertex").join("vertex.txt"), b"new v");
        write(&folders.rom(MK7), b"NCSD mk7");
        write(&folders.rom(CHILD), b"NCSD newer child");
        write(&folders.game(CHILD).join("title.so"), b"new child code");
        write(&folders.saves(MK7).join("settings.toml"), b"[options]\n");
        migrate(&root, &|_| {});
        let old = root.join(OLD).join("games");
        assert_eq!(std::fs::read(folders.game(MK7).join("title.so")).unwrap(), b"new code");
        assert_eq!(std::fs::read(folders.game(MK7).join("vertex").join("vertex.txt")).unwrap(), b"new v");
        // the hints the handheld wrote come along, the build had none
        assert_eq!(std::fs::read(folders.game(MK7).join("title.hints")).unwrap(), b"hints");
        assert!(!old.join(MK7).exists(), "{:?}", entries(&old.join(MK7)));
        assert_eq!(std::fs::read(folders.saves(MK7).join("user").join("save.bin")).unwrap(), b"precious");
        assert_eq!(std::fs::read(old.join("download-play").join(CHILD).join("game.3ds")).unwrap(), b"NCSD child");
        assert_eq!(std::fs::read(folders.rom(CHILD)).unwrap(), b"NCSD newer child");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// a move cut short, its saves half in place, goes on where it stopped,
    /// and a save on both sides that differs isn't written over.
    #[test]
    fn a_move_cut_short_goes_on_and_writes_nothing_over() {
        let root = dir("half");
        old_card(&root);
        let folders = Folders::new(&root);
        let old = root.join(OLD).join("games").join(MK7);
        write(&folders.saves(MK7).join("user").join("other.bin"), b"moved before");
        write(&folders.saves(MK7).join("settings.toml"), b"[options]\nscale = 2\n");
        std::fs::create_dir_all(folders.game(MK7)).unwrap();
        std::fs::rename(old.join("vertex"), folders.game(MK7).join("vertex")).unwrap();
        migrate(&root, &|_| {});
        assert_eq!(std::fs::read(folders.game(MK7).join("vertex").join("vertex.txt")).unwrap(), b"v");
        assert_eq!(std::fs::read(folders.game(MK7).join("name.txt")).unwrap(), b"Mario Kart 7");
        assert_eq!(std::fs::read(folders.saves(MK7).join("user").join("save.bin")).unwrap(), b"precious");
        assert_eq!(std::fs::read(folders.saves(MK7).join("user").join("other.bin")).unwrap(), b"moved before");
        assert_eq!(std::fs::read(folders.saves(MK7).join("settings.toml")).unwrap(), b"[options]\nscale = 2\n");
        assert_eq!(std::fs::read(old.join("data").join("settings.toml")).unwrap(), b"[options]\n");
        assert!(std::fs::read_to_string(root.join("migration.txt")).unwrap().contains("left "));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// an old folder moved up beside its launchers, as ArkOS's ports list
    /// had it, goes into the Pocket Native folder beside it.
    #[test]
    fn an_old_folder_moved_up_goes_into_the_one_beside() {
        let dir = dir("up");
        old_card(&dir);
        let root = dir.join(folders::FOLDER);
        migrate_from(&root, &dir.join(OLD), &|_| {});
        let folders = Folders::new(&root);
        assert_eq!(std::fs::read(folders.saves(MK7).join("user").join("save.bin")).unwrap(), b"precious");
        assert_eq!(std::fs::read(dir.join("Mario Kart 7.sh")).unwrap(), folders::launcher(MK7).as_bytes());
        assert!(root.join("migration.txt").is_file() && !dir.join(OLD).join("games").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a copy from a host whose ROM in roms was there before is marked to
    /// keep it.
    #[test]
    fn a_hosts_copy_keeps_a_rom_that_was_there() {
        let root = dir("kept");
        let old = root.join(OLD).join("games").join("download-play").join(CHILD);
        write(&old.join("game.3ds"), b"NCSD child");
        write(&old.join(".temporary"), b"");
        write(&old.join("title.so"), b"child code");
        let folders = Folders::new(&root);
        write(&folders.rom(CHILD), b"NCSD mine");
        migrate(&root, &|_| {});
        assert_eq!(std::fs::read(folders.game(CHILD).join(".temporary")).unwrap(), b"kept\n");
        assert_eq!(std::fs::read(folders.rom(CHILD)).unwrap(), b"NCSD mine");
        assert_eq!(std::fs::read(old.join("game.3ds")).unwrap(), b"NCSD child");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_cheats_by_new_names_are_added() {
        let old = b"[A]\n*citra_enabled\n1 2\n\n[B]\n3 4\n[C]\n5 6";
        assert_eq!(missing_cheats(old, b"[A]\n1 2\n"), b"[B]\n3 4\n\n[C]\n5 6\n");
        assert!(missing_cheats(old, b"[A]\n[B]\n[ C ]\n").is_empty());
    }
}
