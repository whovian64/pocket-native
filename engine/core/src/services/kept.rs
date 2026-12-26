//! a whole copy of each save beside it. a power cut can leave the save with
//! files of two times, or with empty ones; the next start then goes back to
//! the copy. an app that only crashed lost nothing, and its save stays.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Error, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// what a save is made of, by path beside it, folders with no data.
type Tree = Vec<(String, Option<Vec<u8>>)>;

const COPIES: [&str; 2] = ["kept0", "kept1"];

/// the saves this run opened.
static OPENED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// one at a time writes copies: the saves thread, or the title that opens or ends.
static WRITING: Mutex<()> = Mutex::new(());

fn opened() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    OPENED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// changes with every start of the device; None where that can't be told,
/// and saves are left alone there.
fn start_of_device() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|id| id.trim().to_owned())
}

/// to be called before the title changes the save in root. whether this is
/// the first time.
pub fn open(root: &Path) -> bool {
    let Some(start) = start_of_device() else { return false };
    if !opened().insert(root.to_owned()) {
        return false;
    }
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(error) = begin(root, &start) {
        log::error!("fs: no copy of {root:?} is kept: {error}");
        opened().remove(root);
        return false;
    }
    true
}

/// to be called before the title changes its saves, which all are on the card.
pub fn changing() {
    let Some(start) = start_of_device() else { return };
    for root in opened().iter() {
        if let Err(error) = mark(root, &start).and_then(|mark| mark.sync_all()) {
            log::error!("fs: a power cut could leave {root:?} half written: {error}");
        }
    }
}

/// the saves are whole on the card, so whatever ends the app now, they stay.
pub fn whole() {
    for root in opened().iter() {
        let _ = mark(root, "");
    }
}

/// renews the copies from the saves on the card. unchanged says that the
/// title has not written since they reached it.
pub fn keep(unchanged: impl Fn() -> bool) {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let roots = opened().clone();
    for root in roots {
        let kept = read(&root).and_then(|save| if unchanged() { store(&root, &save) } else { Ok(()) });
        if let Err(error) = kept {
            log::error!("fs: the copy of {root:?} was not renewed: {error}");
        }
    }
}

/// the start of the device while the title writes, else nothing. the file is
/// made once and written over in one piece: a new name can get lost on fat.
fn mark(root: &Path, start: &str) -> io::Result<fs::File> {
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(false).open(beside(root, "writing"))?;
    file.write_all(format!("{start:36}").as_bytes())?;
    Ok(file)
}

fn marked(root: &Path) -> String {
    fs::read_to_string(beside(root, "writing")).unwrap_or_default().trim().to_owned()
}

fn begin(root: &Path, start: &str) -> io::Result<()> {
    fs::create_dir_all(folder(root))?;
    let mut save = read(root)?;
    let last = marked(root);
    if !last.is_empty() {
        if let Some(copy) = load(root).filter(|copy| last != start && *copy != save) {
            log::warn!("fs: the power went while {root:?} was written, it goes back to the save before");
            put_back(root, &copy)?;
            save = copy;
        }
        super::host_archive::reach_card(folder(root));
    }
    store(root, &save)?;
    mark(root, "")?;
    super::host_archive::reach_card(folder(root));
    Ok(())
}

/// the save that was cut stays beside, as .cut.
fn put_back(root: &Path, copy: &Tree) -> io::Result<()> {
    let (new, cut) = (beside(root, "new"), beside(root, "cut"));
    if new.exists() {
        fs::remove_dir_all(&new)?;
    }
    fs::create_dir(&new)?;
    for (name, data) in copy {
        match data {
            Some(data) => fs::write(new.join(name), data)?,
            None => fs::create_dir(new.join(name))?,
        }
    }
    super::host_archive::reach_card(&new);
    if root.exists() {
        if cut.exists() {
            fs::remove_dir_all(&cut)?;
        }
        fs::rename(root, &cut)?;
    }
    for place in [root.to_owned(), beside(root, "format")] {
        let from = new.join(place.file_name().unwrap_or_default());
        if from.exists() {
            fs::rename(from, place)?;
        } else if place.is_file() {
            fs::remove_file(place)?;
        }
    }
    fs::remove_dir_all(&new)?;
    super::host_archive::reach_card(folder(root));
    Ok(())
}

/// two copies in turn, so one is whole while the other is written. fat has no
/// rename that is the old file or the new when the power goes.
fn store(root: &Path, save: &Tree) -> io::Result<()> {
    let newest = newest(root);
    if newest.as_ref().is_some_and(|(_, copy)| copy == save) {
        return Ok(());
    }
    let number = newest.map_or(0, |(number, _)| number + 1);
    written(&beside(root, COPIES[number as usize % 2]), &encode(number, save))?;
    sync(folder(root))
}

fn load(root: &Path) -> Option<Tree> {
    newest(root).map(|(_, save)| save)
}

fn newest(root: &Path) -> Option<(u64, Tree)> {
    let copies = COPIES.iter().filter_map(|copy| decode(&fs::read(beside(root, copy)).ok()?));
    copies.max_by_key(|(number, _)| *number)
}

fn read(root: &Path) -> io::Result<Tree> {
    fn into(folder: &Path, name: String, tree: &mut Tree) -> io::Result<()> {
        let at = folder.join(&name);
        if at.is_file() {
            tree.push((name, Some(fs::read(at)?)));
        } else if at.is_dir() {
            let mut names = fs::read_dir(at)?
                .map(|entry| entry?.file_name().into_string().map_err(|_| Error::from(ErrorKind::InvalidData)))
                .collect::<io::Result<Vec<_>>>()?;
            names.sort();
            tree.push((name.clone(), None));
            for inside in names {
                into(folder, format!("{name}/{inside}"), tree)?;
            }
        }
        Ok(())
    }
    let mut tree = Tree::new();
    for place in [root, &beside(root, "format")] {
        into(folder(root), place.file_name().unwrap_or_default().to_string_lossy().into_owned(), &mut tree)?;
    }
    Ok(tree)
}

fn encode(number: u64, tree: &Tree) -> Vec<u8> {
    let mut out = number.to_le_bytes().to_vec();
    for (name, data) in tree {
        out.extend((name.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.push(data.is_some() as u8);
        let data = data.as_deref().unwrap_or_default();
        out.extend((data.len() as u64).to_le_bytes());
        out.extend(data);
    }
    out.extend(sum(&out).to_le_bytes());
    out
}

/// None for a copy that is not whole.
fn decode(from: &[u8]) -> Option<(u64, Tree)> {
    let (mut from, end) = from.split_last_chunk::<4>()?;
    if sum(from) != u32::from_le_bytes(*end) {
        return None;
    }
    let number = u64::from_le_bytes(from.split_off(..8)?.try_into().ok()?);
    let mut tree = Tree::new();
    while !from.is_empty() {
        let length = u32::from_le_bytes(from.split_off(..4)?.try_into().ok()?);
        let name = String::from_utf8(from.split_off(..length as usize)?.to_vec()).ok()?;
        let file = *from.split_off_first()? != 0;
        let length = u64::from_le_bytes(from.split_off(..8)?.try_into().ok()?);
        let data = from.split_off(..usize::try_from(length).ok()?)?;
        tree.push((name, file.then(|| data.to_vec())));
    }
    Some((number, tree))
}

fn sum(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

fn beside(root: &Path, what: &str) -> PathBuf {
    let mut name = root.as_os_str().to_owned();
    name.push(".");
    name.push(what);
    PathBuf::from(name)
}

fn folder(root: &Path) -> &Path {
    root.parent().unwrap_or(root)
}

fn written(path: &Path, data: &[u8]) -> io::Result<()> {
    fs::write(path, data)?;
    sync(path)
}

fn sync(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zakuro-kept-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("savedata/1");
        fs::create_dir_all(root.join("sub/none")).unwrap();
        fs::write(root.join("a"), "old a").unwrap();
        fs::write(root.join("sub/b"), "old b").unwrap();
        fs::write(beside(&root, "format"), "old").unwrap();
        root
    }

    fn half_changed(root: &Path) {
        fs::write(root.join("a"), "new a").unwrap();
        fs::write(root.join("sub/b"), "").unwrap();
        fs::remove_dir(root.join("sub/none")).unwrap();
    }

    fn done(root: &Path) {
        fs::remove_dir_all(root.ancestors().nth(2).unwrap()).unwrap();
    }

    #[test]
    fn a_save_the_power_cut_goes_back_to_the_one_before() {
        let root = saved("cut");
        let old = read(&root).unwrap();
        begin(&root, "monday").unwrap();
        mark(&root, "monday").unwrap();
        half_changed(&root);
        let half = fs::read(root.join("a")).unwrap();
        begin(&root, "tuesday").unwrap();
        assert_eq!(read(&root).unwrap(), old);
        assert_eq!(fs::read(beside(&root, "cut").join("a")).unwrap(), half);
        done(&root);
    }

    #[test]
    fn a_save_that_never_was_whole_is_not_there() {
        let root = saved("first");
        fs::remove_dir_all(&root).unwrap();
        fs::remove_file(beside(&root, "format")).unwrap();
        begin(&root, "monday").unwrap();
        mark(&root, "monday").unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a"), "").unwrap();
        fs::write(beside(&root, "format"), "new").unwrap();
        begin(&root, "tuesday").unwrap();
        assert_eq!(read(&root).unwrap(), Tree::new());
        done(&root);
    }

    #[test]
    fn a_crash_or_a_save_put_there_by_hand_changes_nothing() {
        let root = saved("crash");
        begin(&root, "monday").unwrap();
        mark(&root, "monday").unwrap();
        half_changed(&root);
        let crashed = read(&root).unwrap();
        begin(&root, "monday").unwrap();
        assert_eq!(read(&root).unwrap(), crashed);
        assert_eq!(marked(&root), "", "nothing is being written");
        fs::write(root.join("a"), "from another device").unwrap();
        begin(&root, "tuesday").unwrap();
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "from another device");
        assert_eq!(load(&root), Some(read(&root).unwrap()));
        done(&root);
    }

    #[test]
    fn a_copy_cut_short_leaves_the_one_before() {
        let root = saved("copy");
        let old = read(&root).unwrap();
        store(&root, &old).unwrap();
        half_changed(&root);
        store(&root, &read(&root).unwrap()).unwrap();
        assert_eq!(load(&root), Some(read(&root).unwrap()));
        let last = beside(&root, "kept1");
        let bytes = fs::read(&last).unwrap();
        for length in [0, 3, bytes.len() / 2, bytes.len() - 1] {
            fs::write(&last, &bytes[..length]).unwrap();
            assert_eq!(load(&root).as_ref(), Some(&old), "{length} bytes");
        }
        done(&root);
    }
}
