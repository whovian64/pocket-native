//! the games built on the card, for the app: what each takes up, the version
//! it was built with, taking one off, and what the player puts in for one.

use std::path::{Path, PathBuf};

use zakuro_core::folders::{self, Folders};

pub struct Installed {
    pub id: String,
    pub name: String,
    /// the version it was built with, empty where a kit from before 0.7.2
    /// built it.
    pub built: String,
    /// bytes of its build, its ROM and its saves.
    pub build: u64,
    pub rom: u64,
    pub saves: u64,
    /// bytes free it takes to update it, about.
    pub needs: u64,
    /// its shaders are built.
    pub shaders: bool,
    pub icon: Option<(u32, u32, Vec<u8>)>,
}

impl Installed {
    pub fn outdated(&self) -> bool {
        self.rom > 0 && self.built != env!("CARGO_PKG_VERSION")
    }

    /// whether it starts from here, which a Download Play child doesn't.
    pub fn plays(&self) -> bool {
        self.rom > 0 && !folders::is_child(&self.id)
    }
}

/// a title id, all a path here is ever made of.
fn is_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::read_dir(path).into_iter().flatten().flatten().map(|entry| size(&entry.path())).sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// a game's ROM and the update and DLC beside it.
fn roms(folders: &Folders, id: &str) -> [PathBuf; 3] {
    [folders.rom(id), folders.rom(id).with_extension("update.3ds"), folders.rom(id).with_extension("dlc.cia")]
}

/// every game built on the card, Download Play's children too, by name, with
/// the shaders built for what draws now.
pub fn list(folders: &Folders, draws: &str) -> Vec<Installed> {
    let mut games = Vec::new();
    for folder in [folders.games(), folders.download_play()] {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let (id, dir) = (entry.file_name().to_string_lossy().into_owned(), entry.path());
            if !is_id(&id) || !dir.is_dir() {
                continue;
            }
            let text = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default().trim().to_owned();
            let name = Some(text("name.txt")).filter(|name| !name.is_empty()).or_else(|| zakuro_core::loader::name(folders.rom(&id))).unwrap_or_else(|| id.clone());
            let library = size(&dir.join("title.so")).max(1 << 20);
            // all of a game's C takes four or five times its library, an
            // update's little beside the objects it is linked from
            let needs = if dir.join("parts").join("list").is_file() { library * 3 + (64 << 20) } else { library * 8 };
            games.push(Installed {
                name: if folders::is_child(&id) { format!("{name} (Download Play)") } else { name },
                built: text("built.txt"),
                build: size(&dir),
                rom: roms(folders, &id).iter().map(|rom| size(rom)).sum(),
                saves: size(&folders.saves(&id)),
                needs,
                shaders: crate::settings::shaders_built(&folders.saves(&id), draws),
                icon: zakuro_gpu::pack::read_png(&dir.join("icon.png"), false, 64).ok().map(|picture| (picture.width, picture.height, picture.texels[..(picture.width * picture.height * 4) as usize].to_vec())),
                id,
            });
        }
    }
    games.sort_by_key(|game| (game.name.to_lowercase(), game.id.clone()));
    games
}

/// a game's file on the card that isn't built.
pub struct Found {
    pub path: PathBuf,
    /// none for a compressed one, which doesn't say.
    pub id: Option<String>,
    pub name: String,
    pub size: u64,
    /// 48 by 48 pixels.
    pub icon: Option<Vec<u8>>,
}

/// where the player's own games are: the 3DS folder beside the one Pocket
/// Native's is in, else that one.
pub fn own_roms(folders: &Folders) -> PathBuf {
    let above = folders.root().parent().unwrap_or(folders.root());
    let beside = above.parent().into_iter().flat_map(|roms| ["3ds", "n3ds"].map(|name| roms.join(name)));
    beside.into_iter().find(|place| place.is_dir()).unwrap_or_else(|| above.to_owned())
}

/// the games in roms, around Pocket Native's folder and in the player's own
/// that aren't built, by name.
pub fn found(folders: &Folders, own: &Path) -> Vec<Found> {
    let places = [folders.roms(), folders.root().to_owned(), own.to_owned()].into_iter().chain(folders.root().parent().map(Path::to_owned));
    let places: std::collections::BTreeSet<PathBuf> = places.filter_map(|place| place.canonicalize().ok()).collect();
    let mut found = Vec::new();
    for entry in places.iter().flat_map(std::fs::read_dir).flatten().flatten() {
        let path = entry.path();
        let ending = path.extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default();
        // a compressed one doesn't say what it is
        let packed = matches!(ending.as_str(), "zcci" | "zcia");
        if !path.is_file() || !packed && !matches!(ending.as_str(), "3ds" | "cci" | "cia" | "cxi") {
            continue;
        }
        let id = zakuro_core::loader::title_id(&path);
        let built = |id: &str| folders.game(id).join("title.so").is_file() && folders.rom(id).is_file();
        if !packed && id.is_none_or(|id| id >> 32 != 0x0004_0000 || built(&format!("{id:016X}"))) {
            continue;
        }
        let (name, icon) = zakuro_core::loader::name_and_icon(&path).unwrap_or_default();
        let name = name.or_else(|| Some(path.file_stem()?.to_string_lossy().into_owned())).unwrap_or_default();
        found.push(Found { name, icon, id: id.map(folders::id), size: std::fs::metadata(&path).map_or(0, |meta| meta.len()), path });
    }
    found.sort_by_key(|game| (game.name.to_lowercase(), game.path.clone()));
    found
}

/// whether text is the launcher the kit writes for the game, of now or from
/// before it went through bash.
fn launches(text: &str, id: &str) -> bool {
    let now = folders::launcher(id);
    text == now || text == now.replace("\nexec bash ", "\nexec ")
}

/// takes a game off the card: launchers, ROM, then its build. its saves and
/// what the player put in stay, the saves unless told otherwise.
pub fn remove(folders: &Folders, id: &str, saves: bool) -> std::io::Result<()> {
    if !is_id(id) {
        return Err(std::io::Error::other(format!("{id:?} is no title id")));
    }
    let gone = |done: std::io::Result<()>| match done {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    for top in std::iter::once(folders.root()).chain(folders.root().parent()) {
        for entry in std::fs::read_dir(top).into_iter().flatten().flatten() {
            let path = entry.path();
            let ours = path.extension().is_some_and(|extension| extension == "sh") && std::fs::read_to_string(&path).is_ok_and(|text| launches(&text, id));
            if ours {
                gone(std::fs::remove_file(&path))?;
            }
        }
    }
    for rom in roms(folders, id) {
        gone(std::fs::remove_file(rom))?;
    }
    if saves {
        gone(std::fs::remove_dir_all(folders.saves(id)))?;
    }
    gone(std::fs::remove_dir_all(folders.game(id)))
}

/// what the player puts in for a game from a folder on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Import {
    Save,
    Textures,
    Mod,
}

impl Import {
    /// what the screen says of it.
    pub fn name(self) -> &'static str {
        match self {
            Import::Save => "Save",
            Import::Textures => "Texture pack",
            Import::Mod => "Mod",
        }
    }
}

/// the files under a folder, by their path in it.
fn files(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let (mut found, mut left) = (Vec::new(), vec![PathBuf::new()]);
    while let Some(at) = left.pop() {
        for entry in std::fs::read_dir(folder.join(&at))? {
            let entry = entry?;
            let (name, kind) = (entry.file_name(), entry.file_type()?);
            // what a Mac leaves beside each file on a card
            if name.to_string_lossy().starts_with("._") {
                continue;
            }
            if kind.is_dir() {
                left.push(at.join(name));
            } else if kind.is_file() {
                found.push(at.join(name));
            }
        }
    }
    Ok(found)
}

/// a picked folder's files put in for the game, whole or not at all. say hears
/// how far along it is and stops it with false. What was there goes with the
/// new in its place, but for a save, which is kept.
pub fn import(folders: &Folders, id: &str, what: Import, from: &Path, say: &dyn Fn(String) -> bool) -> Result<(), String> {
    if folders.root().starts_with(from) {
        return Err("Pick its own folder".to_owned());
    }
    let mut files = files(from).map_err(|error| error.to_string())?;
    let mut base = from.to_owned();
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let named = |path: &Path, names: &[&str]| path.file_name().is_some_and(|name| names.contains(&name.to_string_lossy().to_lowercase().as_str()));
    let target = match what {
        Import::Save => {
            // Citra's 00000001, or the folder holding it
            let inner = Path::new("00000001");
            if files.iter().any(|file| file.starts_with(inner)) {
                files = files.iter().filter_map(|file| file.strip_prefix(inner).ok()).map(Path::to_owned).collect();
                base = base.join(inner);
            }
            let saves = folders.saves(id).join("user").join("savedata");
            // the game makes it on its first start, the save needs it beside
            if !saves.join(format!("{id}.format")).is_file() {
                return Err("Start the game once and save, then import".to_owned());
            }
            if files.is_empty() {
                return Err("No save in that folder".to_owned());
            }
            saves.join(id)
        }
        Import::Textures => {
            if !files.iter().any(|file| [".png", ".dds", ".ktx"].iter().any(|ending| lower(file).ends_with(ending))) {
                return Err("No textures in that folder".to_owned());
            }
            folders.textures(id)
        }
        Import::Mod => {
            let romfs = |file: &Path| file.parent().is_some_and(|above| above.iter().any(|part| part.eq_ignore_ascii_case("romfs")));
            if !files.iter().any(|file| romfs(file) || named(file, &["code.ips", "code.bps", "code.bin"])) {
                let pack = files.iter().any(|file| file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("tex1_")));
                return Err(if pack { "That is a texture pack" } else { "No mod in that folder" }.to_owned());
            }
            // one of the same name stays, the new one beside it
            let name = from.file_name().map_or("Mod".to_owned(), |name| name.to_string_lossy().trim_start_matches('.').to_owned());
            (1..).map(|n| folders.mods(id).join(if n == 1 { name.clone() } else { format!("{name} {n}") })).find(|path| !path.exists()).unwrap_or_default()
        }
    };
    let above = target.parent().unwrap_or(folders.root());
    let size: u64 = files.iter().filter_map(|file| std::fs::metadata(base.join(file)).ok()).map(|meta| meta.len()).sum();
    std::fs::create_dir_all(above).map_err(|error| error.to_string())?;
    if free(above).is_some_and(|free| free < size + (32 << 20)) {
        return Err(format!("Needs {} free", size_text(size + (32 << 20))));
    }
    let part = above.join(format!(".{}.part", target.file_name().unwrap_or_default().to_string_lossy()));
    let gone = |path: &Path| match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let put = || -> std::io::Result<bool> {
        gone(&part)?;
        for (done, file) in files.iter().enumerate() {
            let to = part.join(file);
            std::fs::create_dir_all(to.parent().unwrap_or(&part))?;
            std::fs::copy(base.join(file), to)?;
            if !say(format!("copied {} of {}", done + 1, files.len())) {
                return Ok(false);
            }
        }
        // SAFETY: a plain call
        unsafe { libc::sync() };
        // every save one replaced is kept, a wrong folder picked twice loses none
        let old = match what {
            Import::Save => (1..).map(|n| folders.saves(id).join(if n == 1 { "save-before-import".to_owned() } else { format!("save-before-import-{n}") })).find(|kept| !kept.exists()).unwrap_or_default(),
            _ => above.join(format!(".{}.old", target.file_name().unwrap_or_default().to_string_lossy())),
        };
        if what != Import::Save {
            gone(&old)?;
        }
        let had = target.exists();
        if had {
            std::fs::rename(&target, &old)?;
        }
        if let Err(error) = std::fs::rename(&part, &target) {
            if had {
                std::fs::rename(&old, &target)?;
            }
            return Err(error);
        }
        if what != Import::Save {
            gone(&old)?;
        }
        Ok(true)
    };
    let ended = put();
    if !matches!(ended, Ok(true)) {
        let _ = gone(&part);
    }
    ended.map(|_| ()).map_err(|error| error.to_string())
}

/// bytes free on the card the folder is on.
pub fn free(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills one of this function's
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }
}

pub fn size_text(size: u64) -> String {
    if size >= 1 << 30 {
        format!("{:.1} GB", size as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} MB", size.div_ceil(1 << 20))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const ONE: &str = "0004000000AA0100";
    pub const TWO: &str = "0004000000AA0200";

    /// as much of a card image as says which game it is.
    pub fn image(id: &str) -> Vec<u8> {
        let mut image = vec![0u8; 0x600];
        image[0x100..0x104].copy_from_slice(b"NCSD");
        image[0x120] = 2;
        image[0x500..0x504].copy_from_slice(b"NCCH");
        image[0x518..0x520].copy_from_slice(&u64::from_str_radix(id, 16).unwrap().to_le_bytes());
        image
    }

    /// a card with two games and Download Play, in a folder of the test's.
    pub fn card(test: &str) -> (PathBuf, Folders) {
        let dir = std::env::temp_dir().join(format!("pn-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folders = Folders::new(dir.join("Pocket Native"));
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for (id, name) in [(ONE, "Zebra"), (TWO, "apple")] {
            write(folders.game(id).join("name.txt"), name);
            write(folders.game(id).join("title.so"), "library");
            write(folders.rom(id), "game");
            write(folders.saves(id).join("save.bin"), "saved");
            write(folders.mods(id).join("mod").join("code.ips"), "mod");
            write(folders.root().join(format!("{name}.sh")), &folders::launcher(id));
        }
        write(folders.download_play().join("name.txt"), "Download Play\n");
        write(folders.root().join("Download Play.sh"), &folders::launcher(folders::DOWNLOAD_PLAY));
        write(folders.engine().join("run"), "engine");
        write(dir.join("Other port.sh"), "#!/bin/bash\nexec something\n");
        (dir, folders)
    }

    #[test]
    fn the_games_on_a_card_by_name_with_their_version() {
        let (dir, folders) = card("list");
        std::fs::write(folders.game(ONE).join("built.txt"), concat!(env!("CARGO_PKG_VERSION"), "\n")).unwrap();
        std::fs::remove_file(folders.rom(ONE)).unwrap();
        std::fs::create_dir_all(folders.game("0004000100AA0100")).unwrap();
        std::fs::write(folders.game("0004000100AA0100").join("name.txt"), "Kid").unwrap();
        std::fs::create_dir_all(folders.games().join(".temporary")).unwrap();
        let games = list(&folders, "");
        assert_eq!(games.iter().map(|game| game.name.as_str()).collect::<Vec<_>>(), ["apple", "Kid (Download Play)", "Zebra"]);
        assert!(games[0].outdated() && games[0].built.is_empty(), "built before versions were noted");
        assert!(!games[2].outdated() && games[2].rom == 0);
        assert_eq!((games[0].rom, games[0].saves), (4, 5));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// what is taken off is the game's own and nothing beside it.
    #[test]
    fn a_game_goes_and_its_saves_stay() {
        let (dir, folders) = card("remove");
        // moved up beside the folder, as ArkOS lists them, and an old form
        std::fs::write(dir.join("Zebra.sh"), folders::launcher(ONE).replace("exec bash ", "exec ")).unwrap();
        std::fs::write(folders.rom(ONE).with_extension("update.3ds"), "update").unwrap();
        std::fs::write(folders.rom(ONE).with_extension("dlc.cia"), "dlc").unwrap();
        remove(&folders, ONE, false).unwrap();
        assert!(!folders.game(ONE).exists() && !folders.rom(ONE).exists() && !folders.rom(ONE).with_extension("update.3ds").exists() && !folders.rom(ONE).with_extension("dlc.cia").exists());
        assert!(!folders.root().join("Zebra.sh").exists() && !dir.join("Zebra.sh").exists());
        assert!(folders.saves(ONE).join("save.bin").exists() && folders.mods(ONE).join("mod").exists());
        for kept in [folders.game(TWO).join("title.so"), folders.rom(TWO), folders.saves(TWO).join("save.bin"), folders.root().join("apple.sh"), folders.root().join("Download Play.sh"), folders.download_play().join("name.txt"), folders.engine().join("run"), dir.join("Other port.sh")] {
            assert!(kept.exists(), "{}", kept.display());
        }
        // again, with nothing of it left, and the other with its saves
        remove(&folders, ONE, false).unwrap();
        remove(&folders, TWO, true).unwrap();
        assert!(!folders.saves(TWO).exists() && folders.saves(ONE).exists() && folders.games().exists() && folders.roms().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// a save goes in whole with the one before kept, a pack in place of the
    /// old one, a mod beside another of its name, and nothing half.
    #[test]
    fn what_the_player_picks_goes_in_whole() {
        let (dir, folders) = card("import");
        let write = |path: &str, text: &str| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
        let all = |_: String| true;
        let put = |what, from: &str| import(&folders, ONE, what, &dir.join(from), &all);
        write("backup/00000001/main", "new");
        write("backup/00000001.metadata", "not part of it");
        assert_eq!(put(Import::Save, "backup").unwrap_err(), "Start the game once and save, then import");
        let saves = folders.saves(ONE).join("user/savedata");
        std::fs::create_dir_all(saves.join(ONE)).unwrap();
        std::fs::write(saves.join(ONE).join("main"), "old").unwrap();
        std::fs::write(saves.join(format!("{ONE}.format")), "format").unwrap();
        put(Import::Save, "backup").unwrap();
        put(Import::Save, "backup/00000001").unwrap();
        assert_eq!((read(saves.join(ONE).join("main")), read(folders.saves(ONE).join("save-before-import/main")), read(folders.saves(ONE).join("save-before-import-2/main"))), ("new".into(), "old".into(), "new".into()));
        assert!(!saves.join(ONE).join("00000001.metadata").exists());

        write("pack/tex1_8x8_0.png", "one");
        write("other/deep/two.PNG", "two");
        put(Import::Textures, "pack").unwrap();
        put(Import::Textures, "other").unwrap();
        assert!(!folders.textures(ONE).join("tex1_8x8_0.png").exists() && folders.textures(ONE).join("deep/two.PNG").exists());
        assert_eq!(import(&folders, ONE, Import::Textures, &dir.join("pack"), &|_| false), Ok(()));
        assert!(folders.textures(ONE).join("deep/two.PNG").exists(), "stopped, the old one stays");

        write("Skin/RomFS/a.bin", "a");
        assert_eq!(put(Import::Mod, "pack").unwrap_err(), "That is a texture pack");
        assert_eq!(put(Import::Mod, "backup").unwrap_err(), "No mod in that folder");
        put(Import::Mod, "Skin").unwrap();
        put(Import::Mod, "Skin").unwrap();
        assert!(folders.mods(ONE).join("Skin/RomFS/a.bin").exists() && folders.mods(ONE).join("Skin 2/RomFS/a.bin").exists());
        assert_eq!(put(Import::Mod, "").unwrap_err(), "Pick its own folder");
        assert!([folders.textures(""), folders.mods(ONE), saves].iter().all(|at| std::fs::read_dir(at).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with('.'))), "nothing half left");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// nothing but a title id names a game: an empty one would be all of them.
    #[test]
    fn only_a_title_id_is_ever_removed() {
        let (dir, folders) = card("ids");
        for id in ["", ".", "..", "/", "download-play", "../saves", "0004000000AA010", "0004000000AA01000", "0004000000AA010/"] {
            assert!(remove(&folders, id, true).is_err(), "{id:?}");
        }
        assert_eq!(list(&folders, "").len(), 2);
        assert!(folders.saves(ONE).exists() && folders.saves(TWO).exists() && folders.rom(ONE).exists() && folders.engine().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
