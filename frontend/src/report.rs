//! report.txt, what a bug report needs in one file beside the games: the
//! game's last two logs, its shader list and the code its build missed.
//! Nothing of the game itself, nor of its saves.

use std::io::Write;
use std::path::Path;
use zakuro_core::folders::Folders;

/// the end of a longer file, where a crash is.
const MOST: usize = 2 << 20;

/// gathers the game's report into the Pocket Native folder, over the last
/// one, from the folder its saves are in and its build's.
pub fn save(folders: &Folders, id: &str, saves: &Path) -> std::io::Result<()> {
    let game = folders.game(id);
    let mut text = format!("Pocket Native {}, report for {id}\n", env!("CARGO_PKG_VERSION")).into_bytes();
    let kept = ["log.txt", "log.prev.txt", "child-log.txt", "shaders.txt"].map(|name| saves.join(name));
    for path in kept.into_iter().chain([game.join("title.hints"), game.join("built.txt")]) {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        text.extend(format!("\n== {}\n", path.file_name().unwrap_or_default().to_string_lossy()).into_bytes());
        text.extend(&bytes[bytes.len().saturating_sub(MOST)..]);
    }
    let mut file = std::fs::File::create(folders.root().join("report.txt"))?;
    file.write_all(&text)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// the logs and lists are in it, a save and the shaders' own code not.
    #[test]
    fn a_report_has_the_logs_and_nothing_of_the_game() {
        let root = std::env::temp_dir().join(format!("pn-report-{}", std::process::id()));
        let (folders, id) = (Folders::new(&root), "0004000000AA0100");
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(folders.saves(id).join("log.txt"), "this run");
        write(folders.saves(id).join("log.prev.txt"), &format!("{}the crash", "x".repeat(MOST)));
        write(folders.saves(id).join("shaders.txt"), "a list");
        write(folders.saves(id).join("shaders.txt.vertex/ab.pica"), "the game's shader");
        write(folders.saves(id).join("user/save.bin"), "a save");
        write(folders.game(id).join("title.hints"), "00100000");
        save(&folders, id, &folders.saves(id)).unwrap();
        let text = std::fs::read_to_string(root.join("report.txt")).unwrap();
        for kept in ["== log.txt\nthis run", "the crash", "== shaders.txt\na list", "== title.hints\n00100000"] {
            assert!(text.contains(kept), "{kept}");
        }
        assert!(!text.contains("a save") && !text.contains("the game's shader") && text.len() < MOST + 1000);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
