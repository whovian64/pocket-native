//! where Pocket Native keeps what in its folder, on a card, in the kit's
//! output or in the Android app's storage, split by how long each lives: an
//! update replaces engine/ and games/ whole and leaves the games' ROMs and
//! everything playing made alone.
//!
//! ```text
//! <root>/engine/                      the program, run, migrate, power, 3ds, titles/, the licences
//! <root>/games/<id>/                  a game's build: title.so, title.hints, vertex/, sysdata/, name.txt, icon.png, banner.*
//! <root>/games/<id>/parts/            what title.so is linked from, for an update on the handheld
//! <root>/games/download-play/<id>/    Download Play's children, built the same
//! <root>/roms/<id>.3ds                the game decrypted and trimmed, a child's too
//! <root>/saves/<id>/                  its saves, settings, log.txt, shaders.txt: never written by a build
//! <root>/mods/<id>/<mod>/
//! <root>/cheats/<id>.txt              as Citra and Azahar keep them
//! <root>/textures/<id>/               a texture pack
//! <root>/amiibo/, filters/, config/
//! ```
//!
//! scripts/device/run.sh, the kit's scripts and the Android app keep the
//! same names. The engine's scripts go without .sh, which BananaOS's shelf
//! and the ports lists take for games: run.sh is engine/run.

use std::path::{Path, PathBuf};

pub const ENGINE: &str = "engine";
pub const GAMES: &str = "games";
pub const ROMS: &str = "roms";
pub const SAVES: &str = "saves";
pub const MODS: &str = "mods";
pub const CHEATS: &str = "cheats";
pub const TEXTURES: &str = "textures";
pub const AMIIBO: &str = "amiibo";
pub const FILTERS: &str = "filters";
pub const CONFIG: &str = "config";
/// Download Play's folder among the games, its children built in it.
pub const DOWNLOAD_PLAY: &str = "download-play";
/// what the launcher of the screen that updates and removes games asks
/// engine/run for in place of a game.
pub const MANAGE: &str = "manage";
/// the engine's folder of what an update is built with: 3dsrecomp, llvm and
/// its include.
pub const TOOLS: &str = "tools";
/// where an update on the handheld works, gone after it.
pub const WORK: &str = ".build";
/// the folder the kit puts together in its output folder, the root.
pub const FOLDER: &str = "Pocket Native";

/// a title Download Play hands out.
pub fn is_child(id: &str) -> bool {
    id.starts_with("00040001")
}

/// a handheld's launcher for a game, or for Download Play: the engine
/// beside it, or in the Pocket Native folder beside it where only the
/// launchers were moved up, as ArkOS lists them. Through bash, as a copy over
/// USB leaves nothing in it marked executable (ROCKNIX).
pub fn launcher(id: &str) -> String {
    format!("#!/bin/bash\nd=\"$(dirname \"$0\")\"; [ -f \"$d/{ENGINE}/run\" ] || d=\"$d/{FOLDER}\"\nexec bash \"$d/{ENGINE}/run\" {id}\n")
}

/// a title id as the folders and files go by it.
pub fn id(program_id: u64) -> String {
    format!("{program_id:016X}")
}

/// the folder everything is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    root: PathBuf,
}

impl Folders {
    pub fn new(root: impl Into<PathBuf>) -> Folders {
        Folders { root: root.into() }
    }

    /// ZAKURO_ROOT, which engine/run and the Android app give the engine.
    pub fn from_env() -> Option<Folders> {
        std::env::var_os("ZAKURO_ROOT").filter(|root| !root.is_empty()).map(Folders::new)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn engine(&self) -> PathBuf {
        self.root.join(ENGINE)
    }

    pub fn games(&self) -> PathBuf {
        self.root.join(GAMES)
    }

    pub fn download_play(&self) -> PathBuf {
        self.games().join(DOWNLOAD_PLAY)
    }

    /// a game's build, a child's in Download Play's folder, and Download
    /// Play's own folder for its name.
    pub fn game(&self, id: &str) -> PathBuf {
        if id == DOWNLOAD_PLAY {
            self.download_play()
        } else if is_child(id) {
            self.download_play().join(id)
        } else {
            self.games().join(id)
        }
    }

    pub fn roms(&self) -> PathBuf {
        self.root.join(ROMS)
    }

    pub fn rom(&self, id: &str) -> PathBuf {
        self.roms().join(format!("{id}.3ds"))
    }

    pub fn saves(&self, id: &str) -> PathBuf {
        self.root.join(SAVES).join(id)
    }

    pub fn mods(&self, id: &str) -> PathBuf {
        self.root.join(MODS).join(id)
    }

    pub fn cheats_folder(&self) -> PathBuf {
        self.root.join(CHEATS)
    }

    pub fn cheats(&self, id: &str) -> PathBuf {
        self.cheats_folder().join(format!("{id}.txt"))
    }

    pub fn textures(&self, id: &str) -> PathBuf {
        self.root.join(TEXTURES).join(id)
    }

    pub fn amiibo(&self) -> PathBuf {
        self.root.join(AMIIBO)
    }

    pub fn filters(&self) -> PathBuf {
        self.root.join(FILTERS)
    }

    pub fn config(&self) -> PathBuf {
        self.root.join(CONFIG)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thing_has_its_folder() {
        let folders = Folders::new("/card/Pocket Native");
        let at = |path: PathBuf| path.to_string_lossy().into_owned();
        assert_eq!(at(folders.engine()), "/card/Pocket Native/engine");
        assert_eq!(at(folders.game("0004000000030800")), "/card/Pocket Native/games/0004000000030800");
        assert_eq!(at(folders.game("0004000100030800")), "/card/Pocket Native/games/download-play/0004000100030800");
        assert_eq!(at(folders.game(DOWNLOAD_PLAY)), "/card/Pocket Native/games/download-play");
        assert_eq!(at(folders.rom("0004000000030800")), "/card/Pocket Native/roms/0004000000030800.3ds");
        assert_eq!(at(folders.rom("0004000100030800")), "/card/Pocket Native/roms/0004000100030800.3ds");
        assert_eq!(at(folders.saves("0004000000030800")), "/card/Pocket Native/saves/0004000000030800");
        assert_eq!(at(folders.saves(DOWNLOAD_PLAY)), "/card/Pocket Native/saves/download-play");
        assert_eq!(at(folders.mods("0004000000030800")), "/card/Pocket Native/mods/0004000000030800");
        assert_eq!(at(folders.cheats("0004000000030800")), "/card/Pocket Native/cheats/0004000000030800.txt");
        assert_eq!(at(folders.textures("0004000000030800")), "/card/Pocket Native/textures/0004000000030800");
        assert_eq!(at(folders.amiibo()), "/card/Pocket Native/amiibo");
        assert_eq!(at(folders.filters()), "/card/Pocket Native/filters");
        assert_eq!(at(folders.config()), "/card/Pocket Native/config");
        assert_eq!(id(0x0004_0000_0003_0800), "0004000000030800");
        assert!(is_child("0004000100030800") && !is_child("0004000000030800"));
        assert_eq!(launcher("0004000000030800"), "#!/bin/bash\nd=\"$(dirname \"$0\")\"; [ -f \"$d/engine/run\" ] || d=\"$d/Pocket Native\"\nexec bash \"$d/engine/run\" 0004000000030800\n");
    }
}
