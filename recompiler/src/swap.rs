//! putting a file or a folder in the place of another on a card: the old one is
//! there whole till the new one is.

use std::path::{Path, PathBuf};

use recomp_abi::pieces;
use crate::parts::hash_file;

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(ending);
    path.with_file_name(name)
}

/// where the old one waits till the new one is in its place.
pub fn old(path: &Path) -> PathBuf {
    beside(path, ".old")
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// written out to the card, a folder's files with it.
pub(crate) fn sync(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            sync(&entry?.path())?;
        }
    }
    // a folder opens for its names on Linux alone
    match opened(path).and_then(|file| file.sync_all()) {
        Err(_) if path.is_dir() => Ok(()),
        done => done,
    }
}

/// opened for sync_all, which Windows refuses on a file opened to read.
fn opened(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::options().read(true).write(cfg!(windows)).open(path)
}

/// a file moved onto another file system, as a phone's own storage and the
/// games' folder are.
fn across(made: &Path, path: &Path) -> std::io::Result<()> {
    let fresh = beside(path, ".new");
    std::fs::copy(made, &fresh)?;
    sync(&fresh)?;
    std::fs::rename(&fresh, path)?;
    let _ = std::fs::remove_file(made);
    Ok(())
}

/// puts made in the place of path.
pub fn put(made: &Path, path: &Path) -> Result<(), String> {
    let at = |path: &Path, error: std::io::Error| format!("{}, {error}", path.display());
    let folder = path.parent().unwrap_or(Path::new("."));
    recover(path)?;
    sync(made).map_err(|e| at(made, e))?;
    let old = old(path);
    if path.exists() {
        std::fs::rename(path, &old).map_err(|e| at(path, e))?;
        sync_names(folder);
    }
    let moved = std::fs::rename(made, path).or_else(|error| if error.kind() == std::io::ErrorKind::CrossesDevices && made.is_file() { across(made, path) } else { Err(error) });
    if let Err(error) = moved {
        let _ = std::fs::rename(&old, path);
        return Err(at(made, error));
    }
    sync_names(folder);
    let _ = remove(&old);
    Ok(())
}

/// a library in pieces put in the place of another, its first piece last: the
/// old one plays till then.
pub fn put_pieces(made: &Path, library: &Path) -> Result<(), String> {
    let count = (0..).take_while(|&n| pieces::path(made, n).is_file()).count();
    remove_pieces(library, count.max(1));
    let whole = (pieces::whole(made), pieces::whole(library));
    remove(&whole.1).map_err(|e| format!("{}, {e}", whole.1.display()))?;
    let code = (made.with_extension("code"), library.with_extension("code"));
    if code.0.is_file() {
        put(&code.0, &code.1)?;
    } else {
        remove(&code.1).map_err(|e| format!("{}, {e}", code.1.display()))?;
    }
    (0..count).rev().try_for_each(|n| put(&pieces::path(made, n), &pieces::path(library, n)))?;
    if whole.0.is_file() { put(&whole.0, &whole.1) } else { Ok(()) }
}

/// the pieces of a library from the one on, which one of fewer has no use for.
pub fn remove_pieces(library: &Path, from: usize) {
    let _ = (from..).try_for_each(|n| std::fs::remove_file(pieces::path(library, n)));
}

/// a file as the card has it, read again once written out: one that isn't
/// what was written never takes another's place. gives its hash.
pub fn checked(path: &Path) -> Result<u64, String> {
    let at = |error: std::io::Error| format!("{}, {error}", path.display());
    let written = hash_file(path).map_err(at)?;
    let file = opened(path).map_err(at)?;
    file.sync_all().map_err(at)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn posix_fadvise(fd: i32, offset: i64, len: i64, advice: i32) -> i32;
        }
        // SAFETY: a plain call on an open file, POSIX_FADV_DONTNEED
        unsafe { posix_fadvise(file.as_raw_fd(), 0, 0, 4) };
    }
    if hash_file(path).map_err(at)? != written {
        return Err(format!("{} didn't come back from the card as it was written", path.display()));
    }
    Ok(written)
}

pub(crate) fn sync_names(folder: &Path) {
    let _ = std::fs::File::open(folder).and_then(|file| file.sync_all());
}

/// what a put cut short left: the old one back where there is no new one, else
/// gone.
pub fn recover(path: &Path) -> Result<(), String> {
    let old = old(path);
    if !old.exists() {
        return Ok(());
    }
    let done = if path.exists() { remove(&old) } else { std::fs::rename(&old, path) };
    done.map_err(|error| format!("{}, {error}", old.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_library_made_on_another_disk_takes_the_old_ones_place() {
        let name = format!("pn-across-{}", std::process::id());
        let (made, games) = (Path::new("/dev/shm").join(&name), std::env::temp_dir().join(&name));
        for dir in [&made, &games] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let library = games.join("title.so");
        std::fs::write(&library, "old").unwrap();
        std::fs::write(made.join("title.so"), "new").unwrap();
        std::fs::write(made.join("title.whole"), "").unwrap();
        put_pieces(&made.join("title.so"), &library).unwrap();
        assert_eq!(std::fs::read(&library).unwrap(), b"new");
        assert!(games.join("title.whole").is_file());
        assert_eq!((std::fs::read_dir(&games).unwrap().count(), std::fs::read_dir(&made).unwrap().count()), (2, 0));
        for dir in [&made, &games] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// wherever the power goes, the one in its place after is the whole old
    /// one or the whole new one.
    #[test]
    fn a_swap_cut_short_leaves_the_old_or_the_new() {
        let dir = std::env::temp_dir().join(format!("pn-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (file, made) = (dir.join("title.so"), dir.join("title.so.new"));
        let write = |path: &Path, text: &str| std::fs::write(path, text).unwrap();
        let read = || std::fs::read_to_string(&file).unwrap();
        // the first there is
        write(&made, "one");
        put(&made, &file).unwrap();
        assert_eq!((read().as_str(), made.exists(), old(&file).exists()), ("one", false, false));
        // cut short after the old one moved
        write(&made, "two");
        std::fs::rename(&file, old(&file)).unwrap();
        recover(&file).unwrap();
        assert_eq!(read(), "one");
        // cut short after the new one is in
        std::fs::rename(&file, old(&file)).unwrap();
        std::fs::rename(&made, &file).unwrap();
        recover(&file).unwrap();
        assert_eq!((read().as_str(), old(&file).exists()), ("two", false));
        // one not there to put in leaves the old one
        assert!(put(&made, &file).is_err());
        assert_eq!((read().as_str(), old(&file).exists()), ("two", false));

        // and folders
        let (folder, made) = (dir.join("vertex"), dir.join("vertex.new"));
        for (dir, text) in [(&folder, "old"), (&made, "new")] {
            std::fs::create_dir_all(dir).unwrap();
            write(&dir.join("vertex.txt"), text);
        }
        put(&made, &folder).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("vertex.txt")).unwrap(), "new");
        assert!(!old(&folder).exists() && !made.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
