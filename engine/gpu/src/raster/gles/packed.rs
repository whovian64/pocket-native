//! a folder's saved shaders in one file, and where each is in another: a big
//! exFAT card gives every file 128 KB and looks through the whole folder for
//! a name. files older builds saved one by one are still found, and move in.

use rustc_hash::FxHashMap;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::fnv;

pub(super) fn fnv_bytes(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3))
}

/// where a file is, as the index keeps it in 32 bytes: the name's hash, the
/// offset, the length, the day it was last used and the contents' hash
#[derive(Clone, Copy)]
struct Entry {
    at: u64,
    len: u32,
    day: u32,
    hash: u64,
}

struct Pack {
    data: Arc<File>,
    index: File,
    entries: FxHashMap<u64, Entry>,
    /// the folder still has files saved one by one
    loose: bool,
}

fn today() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| (since.as_secs() / 86400) as u32)
}

fn is_loose(path: &Path) -> bool {
    path.extension().is_some_and(|kind| kind == "bin" || kind == "refused")
}

pub(super) fn name_of(path: &Path) -> Option<u64> {
    Some(fnv(&[path.file_name()?.to_str()?]))
}

/// a folder's pack, opened the first time
fn pack(path: &Path) -> Option<Arc<Mutex<Pack>>> {
    static PACKS: Mutex<Option<FxHashMap<PathBuf, Arc<Mutex<Pack>>>>> = Mutex::new(None);
    let dir = path.parent()?;
    let mut packs = PACKS.lock().unwrap_or_else(PoisonError::into_inner);
    let packs = packs.get_or_insert_with(Default::default);
    if let Some(pack) = packs.get(dir) {
        return Some(pack.clone());
    }
    let pack = Pack::open(dir).map_err(|error| log::warn!("could not open the saved shaders in {}, {error}", dir.display())).ok()?;
    Some(packs.entry(dir.to_owned()).or_insert(Arc::new(Mutex::new(pack))).clone())
}

fn lock(pack: &Mutex<Pack>) -> MutexGuard<'_, Pack> {
    pack.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pack {
    fn open(dir: &Path) -> std::io::Result<Pack> {
        std::fs::create_dir_all(dir)?;
        let open = |name| File::options().create(true).read(true).append(true).open(dir.join(name));
        let (data, index) = (open("saved.data")?, open("saved.index")?);
        let mut entries = FxHashMap::default();
        for entry in std::fs::read(dir.join("saved.index"))?.chunks_exact(32) {
            let word = |at: usize| u64::from_le_bytes(entry[at..at + 8].try_into().unwrap());
            entries.insert(word(0), Entry { at: word(8), len: word(16) as u32, day: (word(16) >> 32) as u32, hash: word(24) });
        }
        let loose = std::fs::read_dir(dir)?.flatten().any(|entry| is_loose(&entry.path()));
        Ok(Pack { data: Arc::new(data), index, entries, loose })
    }

    fn note(&mut self, name: u64, entry: Entry) -> std::io::Result<()> {
        use std::io::Write;
        let words = [name, entry.at, entry.len as u64 | (entry.day as u64) << 32, entry.hash];
        self.index.write_all(&words.map(u64::to_le_bytes).concat())?;
        self.entries.insert(name, entry);
        Ok(())
    }

    fn add(&mut self, name: u64, bytes: &[u8], day: u32) -> std::io::Result<()> {
        use std::io::Write;
        // another game's engine may be adding to the same ones
        // SAFETY: the file is open
        unsafe { libc::flock(self.index.as_raw_fd(), libc::LOCK_EX) };
        let added = self.data.metadata().and_then(|about| {
            // an index cut short in a write would put the ones after it off
            let whole = self.index.metadata()?.len();
            if whole % 32 != 0 {
                self.index.set_len(whole / 32 * 32)?;
            }
            (&*self.data).write_all(bytes)?;
            self.note(name, Entry { at: about.len(), len: bytes.len() as u32, day, hash: fnv_bytes(bytes) })
        });
        // SAFETY: as above
        unsafe { libc::flock(self.index.as_raw_fd(), libc::LOCK_UN) };
        added
    }
}

/// a file's bytes as they were saved
pub(super) fn read(path: &Path) -> Option<Vec<u8>> {
    let (name, pack) = (name_of(path)?, pack(path)?);
    let (data, entry, loose) = {
        let pack = lock(&pack);
        (pack.data.clone(), pack.entries.get(&name).copied(), pack.loose)
    };
    let Some(entry) = entry else { return loose.then(|| std::fs::read(path).ok()).flatten() };
    let mut bytes = vec![0; entry.len as usize];
    data.read_exact_at(&mut bytes, entry.at).ok()?;
    if fnv_bytes(&bytes) != entry.hash {
        lock(&pack).entries.remove(&name);
        return None;
    }
    // for trim to go by
    if today() > entry.day + 7 {
        let _ = lock(&pack).note(name, Entry { day: today(), ..entry });
    }
    Some(bytes)
}

pub(super) fn write(path: &Path, bytes: &[u8]) {
    if let (Some(name), Some(pack)) = (name_of(path), pack(path)) {
        if let Err(error) = lock(&pack).add(name, bytes, today()) {
            if crate::raster::first_time("no saved shaders") {
                log::warn!("could not save a shader beside {}, {error}", path.display());
            }
        }
    }
}

pub(super) fn holds(path: &Path) -> bool {
    let (Some(name), Some(pack)) = (name_of(path), pack(path)) else { return false };
    let pack = lock(&pack);
    pack.entries.contains_key(&name) || pack.loose && path.exists()
}

/// notes in path which of these names its folder has saved, for
/// `still_holds` at the next start: trim lets them go, and one the driver
/// turned down never was.
pub(super) fn note_held(path: &Path, names: &rustc_hash::FxHashSet<u64>) -> std::io::Result<()> {
    let held: Vec<u8> = pack(path).map_or(Vec::new(), |pack| {
        let pack = lock(&pack);
        names.iter().filter(|name| pack.entries.contains_key(name)).flat_map(|name| name.to_le_bytes()).collect()
    });
    std::fs::write(path, held)
}

/// whether all that was noted there is still saved, no when nothing was.
pub(super) fn still_holds(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    let (Ok(names), Some(pack)) = (std::fs::read(path), pack(path)) else { return false };
    let pack = lock(&pack);
    names.as_chunks::<8>().0.iter().all(|name| pack.entries.contains_key(&u64::from_le_bytes(*name)))
}

/// the files saved one by one into the pack, a few at a time beside the game
pub(super) fn gather(dir: &Path, pause: std::time::Duration) {
    let Some(pack) = pack(&dir.join("saved.data")) else { return };
    if !lock(&pack).loose {
        return;
    }
    let (mut moved, mut left) = (0, 0);
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| is_loose(path)) {
        let about = std::fs::metadata(&path).and_then(|about| about.modified()).ok();
        let day = about.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |since| (since.as_secs() / 86400) as u32);
        let Some(name) = name_of(&path) else { continue };
        let kept = lock(&pack).entries.contains_key(&name) || std::fs::read(&path).is_ok_and(|bytes| lock(&pack).add(name, &bytes, day).is_ok());
        if kept && std::fs::remove_file(&path).is_ok() {
            moved += 1;
        } else {
            left += 1;
        }
        std::thread::sleep(pause);
    }
    lock(&pack).loose = left != 0;
    log::info!("{moved} saved shaders moved into one file, {left} left");
}

/// keeps a folder's pack to what `most` says of its size, the ones used
/// longest ago going first. copied with the pack let go of: the game may
/// ask for a shader meanwhile
pub(super) fn trim(dir: &Path, most: impl Fn(u64) -> u64) {
    let Some(pack) = pack(&dir.join("saved.data")) else { return };
    let (data, mut kept) = {
        let pack = lock(&pack);
        (pack.data.clone(), pack.entries.iter().map(|(&name, &entry)| (name, entry)).collect::<Vec<_>>())
    };
    let Ok(total) = data.metadata().map(|about| about.len()) else { return };
    let most = most(total);
    if total <= most {
        return;
    }
    kept.sort_by_key(|(_, entry)| std::cmp::Reverse((entry.day, entry.at)));
    let copy = |smaller: &mut Pack, (name, entry): (u64, Entry)| {
        let mut bytes = vec![0; entry.len as usize];
        if data.read_exact_at(&mut bytes, entry.at).is_ok() && fnv_bytes(&bytes) == entry.hash { smaller.add(name, &bytes, entry.day) } else { Ok(()) }
    };
    let trimmed = (|| {
        let (new_data, new_index) = (dir.join("trimmed.data"), dir.join("trimmed.index"));
        let open = |path: &Path| File::options().create(true).write(true).truncate(true).open(path).and_then(|_| File::options().read(true).append(true).open(path));
        let mut smaller = Pack { data: Arc::new(open(&new_data)?), index: open(&new_index)?, entries: Default::default(), loose: false };
        let mut room = most / 4 * 3;
        for (name, entry) in kept {
            let Some(left) = room.checked_sub(entry.len as u64) else { break };
            copy(&mut smaller, (name, entry))?;
            room = left;
        }
        smaller.data.sync_all()?;
        // those saved meanwhile
        let mut pack = lock(&pack);
        for (&name, &entry) in pack.entries.iter().filter(|(_, entry)| entry.at >= total) {
            copy(&mut smaller, (name, entry))?;
        }
        std::fs::rename(new_data, dir.join("saved.data"))?;
        std::fs::rename(new_index, dir.join("saved.index"))?;
        smaller.loose = pack.loose;
        *pack = smaller;
        pack.data.metadata().map(|about| about.len())
    })();
    match trimmed {
        Ok(left) => log::info!("saved shaders took {} MB, the ones used longest ago let go to {} MB", total >> 20, left >> 20),
        Err(error) => log::warn!("could not let go of old saved shaders, {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zakuro-packed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// saved by one start, found by the next, whatever was cut short
    #[test]
    fn saved_shaders_are_found_again() {
        let dir = folder("again");
        let mut pack = Pack::open(&dir).unwrap();
        pack.add(1, b"one", 5).unwrap();
        pack.add(2, b"two two", 5).unwrap();
        drop(pack);
        // a power cut in the middle of an index entry
        use std::io::Write;
        File::options().append(true).open(dir.join("saved.index")).unwrap().write_all(&[9; 11]).unwrap();
        let mut pack = Pack::open(&dir).unwrap();
        assert_eq!(pack.entries.len(), 2);
        pack.add(3, b"three", 5).unwrap();
        let pack = Pack::open(&dir).unwrap();
        assert_eq!(pack.entries.len(), 3);
        for (name, bytes) in [(1, &b"one"[..]), (2, b"two two"), (3, b"three")] {
            let entry = pack.entries[&name];
            let mut found = vec![0; entry.len as usize];
            pack.data.read_exact_at(&mut found, entry.at).unwrap();
            assert_eq!((&found[..], entry.hash), (bytes, fnv_bytes(bytes)));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_saved_one_by_one_are_found_and_move_in() {
        let dir = folder("loose");
        for name in ["1.bin", "2.refused"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        std::fs::write(dir.join("4.precached"), "").unwrap();
        assert_eq!(read(&dir.join("1.bin")).unwrap(), b"1.bin");
        assert!(holds(&dir.join("2.refused")) && !holds(&dir.join("5.bin")));
        gather(&dir, std::time::Duration::ZERO);
        assert!(!dir.join("1.bin").exists() && dir.join("4.precached").exists());
        for name in ["1.bin", "2.refused"] {
            assert_eq!(read(&dir.join(name)).unwrap(), name.as_bytes());
        }
        write(&dir.join("1.bin"), b"newer");
        assert_eq!(read(&dir.join("1.bin")).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_one_is_not_handed_out() {
        let dir = folder("damaged");
        write(&dir.join("1.bin"), b"right");
        File::options().write(true).open(dir.join("saved.data")).unwrap().write_all_at(b"W", 0).unwrap();
        assert_eq!(read(&dir.join("1.bin")), None);
        assert!(!holds(&dir.join("1.bin")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trim_lets_go_of_the_oldest() {
        let dir = folder("trim");
        let path = |n: u32| dir.join(format!("{n}.bin"));
        let pack = pack(&path(0)).unwrap();
        for n in 0..8 {
            lock(&pack).add(name_of(&path(n)).unwrap(), &[n as u8; 100], today() - n * 30).unwrap();
        }
        let left = || (0..8).filter(|&n| holds(&path(n))).collect::<Vec<_>>();
        trim(&dir, |_| 800);
        assert_eq!(left().len(), 8);
        // two lists', the second with one the driver turned down
        let [recent, old] = [[0, 1], [6, 9]].map(|names| names.iter().filter_map(|&n| name_of(&path(n))).collect());
        assert!(!still_holds(&dir.join("recent.precached")));
        note_held(&dir.join("recent.precached"), &recent).unwrap();
        note_held(&dir.join("old.precached"), &old).unwrap();
        assert!(still_holds(&dir.join("recent.precached")) && still_holds(&dir.join("old.precached")));
        // one loaded counts as used now
        assert_eq!(read(&path(7)).unwrap(), [7; 100]);
        trim(&dir, |_| 400);
        assert_eq!(left(), [0, 1, 7]);
        assert!(still_holds(&dir.join("recent.precached")) && !still_holds(&dir.join("old.precached")));
        assert_eq!(read(&path(1)).unwrap(), [1; 100]);
        assert_eq!(Pack::open(&dir).unwrap().entries.len(), 3);
        let _ = std::fs::remove_dir_all(dir.clone());
    }
}
