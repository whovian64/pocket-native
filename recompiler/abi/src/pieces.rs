use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::{Code, Library};

pub fn path(library: &Path, n: usize) -> PathBuf {
    if n == 0 {
        return library.to_owned();
    }
    let mut name = library.as_os_str().to_owned();
    name.push(format!(".{n}"));
    name.into()
}

/// the file beside a library in pieces that has all of its game: the stamp
/// and count of its pieces.
pub fn whole(library: &Path) -> PathBuf {
    library.with_extension("whole")
}

pub fn whole_text(stamp: u64, count: usize) -> String {
    format!("{stamp:016X} {count}\n")
}

const MAGIC: u64 = u64::from_le_bytes(*b"3DSPIECE");
const VERSION: u64 = 8 | (crate::ABI as u64) << 32;
const HEADER: usize = 12;
const CHECKED_FROM: usize = 3 * 8;
const PAGE: usize = 1 << 14;

pub fn data_after(words: usize) -> u32 {
    (words * 4).next_multiple_of(PAGE) as u32
}

pub fn table_place(unit: u32) -> u32 {
    unit * 8
}

pub const BASE_FROM_TABLE: i32 = -4;

/// how many ways taken last are kept in the page before a table, from its
/// start: the offset in a word's low half, the way from the table above it.
pub const LATEST: u32 = 1024;
const _: () = assert!(LATEST as usize * 16 == PAGE);

pub fn span(base: u32, size: usize, unit: usize) -> (u32, u32) {
    if unit == 0 { (base, size as u32) } else { (0, base + size as u32) }
}

pub fn table_bits(size: u32) -> u32 {
    size.div_ceil(4).max(4).next_power_of_two().trailing_zeros()
}

pub const NO_WAY: u32 = u32::MAX;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unit {
    pub name: String,
    pub base: u32,
    pub size: u32,
    pub enter: u32,
    pub blocks: Vec<[u32; 2]>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contents {
    pub stamp: u64,
    pub title: u64,
    /// it reaches the game's memory from its base, wherever it is.
    pub far: bool,
    pub code: Vec<u32>,
    pub units: Vec<Unit>,
    pub wants: Vec<[u32; 2]>,
    pub hashes: String,
}

pub fn check(bytes: &[u8]) -> u64 {
    const BY: u64 = 0x9E37_79B9_7F4A_7C15;
    let mix = |sum: u64, word: u64| (sum ^ word).wrapping_mul(BY).rotate_left(29);
    let mut lanes = [1u64, 2, 3, 4];
    let mut blocks = bytes.chunks_exact(32);
    for block in &mut blocks {
        for (lane, word) in lanes.iter_mut().zip(block.chunks_exact(8)) {
            *lane = mix(*lane, u64::from_le_bytes(word.try_into().expect("eight bytes")));
        }
    }
    let mut last = [0; 32];
    last[..blocks.remainder().len()].copy_from_slice(blocks.remainder());
    let words = last.chunks_exact(8).map(|word| u64::from_le_bytes(word.try_into().expect("eight bytes")));
    let sum = lanes.into_iter().chain(words).fold(bytes.len() as u64, mix);
    sum ^ sum >> 32
}

impl Contents {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0; HEADER * 8];
        let mut put = |words: &[u32]| words.iter().for_each(|word| out.extend(word.to_le_bytes()));
        self.wants.iter().for_each(|want| put(want));
        for unit in &self.units {
            put(&[unit.base, unit.size, unit.enter, unit.blocks.len() as u32, unit.name.len() as u32]);
            unit.blocks.iter().for_each(|block| put(block));
            let mut name = unit.name.clone().into_bytes();
            name.resize(name.len().next_multiple_of(4), 0);
            put(&name.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().expect("four bytes"))).collect::<Vec<_>>());
        }
        out.extend(self.hashes.as_bytes());
        out.resize(out.len().next_multiple_of(PAGE), 0);
        let code = out.len();
        out.reserve_exact(self.code.len() * 4);
        self.code.iter().for_each(|word| out.extend(word.to_le_bytes()));
        let header = [MAGIC, VERSION, 0, self.stamp, out.len() as u64, code as u64, self.code.len() as u64 * 4, self.wants.len() as u64, self.units.len() as u64, self.hashes.len() as u64, self.title, self.far as u64];
        for (place, word) in out.chunks_exact_mut(8).zip(header) {
            place.copy_from_slice(&word.to_le_bytes());
        }
        let sum = check(&out[CHECKED_FROM..]);
        out[16..24].copy_from_slice(&sum.to_le_bytes());
        out
    }
}

fn tables(bytes: &[u8]) -> Result<(Contents, std::ops::Range<usize>), String> {
    let word = |i: usize| bytes.get(i * 8..i * 8 + 8).map(|word| u64::from_le_bytes(word.try_into().expect("eight bytes")));
    if word(0) != Some(MAGIC) {
        return Err("it is no piece".to_owned());
    }
    if word(1) != Some(VERSION) {
        return Err("it is of another version".to_owned());
    }
    let cut = || "it is cut short".to_owned();
    let header = |i: usize| word(i).map(|word| word as usize).ok_or_else(cut);
    if header(4)? != bytes.len() {
        return Err(cut());
    }
    if word(2) != Some(check(&bytes[CHECKED_FROM..])) {
        return Err("it is damaged".to_owned());
    }
    let mut at = HEADER * 8;
    let mut take = |count: usize| {
        let words = bytes.get(at..at + count * 4).ok_or_else(cut)?;
        at += count * 4;
        Ok::<_, String>(words.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().expect("four bytes"))).collect::<Vec<u32>>())
    };
    let pairs = |words: Vec<u32>| -> Vec<[u32; 2]> { words.chunks_exact(2).map(|pair| [pair[0], pair[1]]).collect() };
    let mut contents = Contents { stamp: header(3)? as u64, title: header(10)? as u64, far: header(11)? != 0, wants: pairs(take(header(7)? * 2)?), ..Contents::default() };
    for _ in 0..header(8)? {
        let [base, size, enter, count, length] = take(5)?[..] else { return Err(cut()) };
        let blocks = pairs(take(count as usize * 2)?);
        let mut name: Vec<u8> = take((length as usize).div_ceil(4))?.into_iter().flat_map(u32::to_le_bytes).collect();
        name.truncate(length as usize);
        contents.units.push(Unit { name: String::from_utf8_lossy(&name).into_owned(), base, size, enter, blocks });
    }
    contents.hashes = String::from_utf8_lossy(bytes.get(at..at + header(9)?).ok_or_else(cut)?).into_owned();
    Ok((contents, header(5)?..header(5)? + header(6)?))
}

pub fn keep(library: &Path, stamp: u64) -> std::io::Result<Vec<Contents>> {
    let mut kept = Vec::new();
    while let Some(tables) = std::fs::read(path(library, kept.len())).ok().and_then(|bytes| tables(&bytes).ok()).filter(|(contents, _)| contents.stamp == stamp) {
        kept.push(tables.0);
    }
    let left: Vec<PathBuf> = (kept.len()..).map(|n| path(library, n)).take_while(|path| path.exists()).collect();
    left.iter().rev().try_for_each(std::fs::remove_file)?;
    Ok(kept)
}

#[cfg(all(unix, feature = "load"))]
struct Stretch {
    at: usize,
    used: BTreeMap<usize, usize>,
}

#[cfg(all(unix, feature = "load"))]
static STRETCH: Mutex<Option<Stretch>> = Mutex::new(None);

#[cfg(all(unix, feature = "load"))]
impl Stretch {
    const SIZE: usize = 1 << 30;

    fn new() -> std::io::Result<Stretch> {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
        let at = unsafe { libc::mmap(std::ptr::null_mut(), Stretch::SIZE, libc::PROT_NONE, flags, -1, 0) };
        if at == libc::MAP_FAILED { Err(std::io::Error::last_os_error()) } else { Ok(Stretch { at: at as usize, used: BTreeMap::new() }) }
    }

    fn take(&mut self, size: usize) -> Option<usize> {
        let mut from = self.at.next_multiple_of(PAGE);
        for (&start, &length) in &self.used {
            if start - from >= size {
                break;
            }
            from = start + length;
        }
        (from + size <= self.at + Stretch::SIZE).then(|| {
            self.used.insert(from, size);
            from
        })
    }
}

#[cfg(all(unix, feature = "load"))]
struct Map {
    at: *mut u8,
    size: usize,
}

#[cfg(all(unix, feature = "load"))]
impl Map {
    fn empty(size: usize) -> std::io::Result<Map> {
        let size = size.next_multiple_of(PAGE);
        let mut stretch = STRETCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if stretch.is_none() {
            *stretch = Some(Stretch::new()?);
        }
        let at = stretch.as_mut().and_then(|stretch| stretch.take(size)).ok_or(std::io::ErrorKind::OutOfMemory)?;
        let map = Map { at: at as *mut u8, size };
        drop(stretch);
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED;
        let got = unsafe { libc::mmap(map.at.cast(), size, libc::PROT_READ | libc::PROT_WRITE, flags, -1, 0) };
        if got == libc::MAP_FAILED { Err(std::io::Error::last_os_error()) } else { Ok(map) }
    }

    fn put(&self, file: &std::fs::File, size: usize) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let at = unsafe { libc::mmap(self.at as *mut libc::c_void, size, libc::PROT_READ, libc::MAP_PRIVATE | libc::MAP_FIXED, file.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    fn run(&self, part: &std::ops::Range<usize>) -> std::io::Result<()> {
        let done = part.is_empty() || unsafe { libc::mprotect(self.at.add(part.start) as *mut libc::c_void, part.len(), libc::PROT_READ | libc::PROT_EXEC) } == 0;
        if done { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}

#[cfg(all(unix, feature = "load"))]
impl Drop for Map {
    fn drop(&mut self) {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED;
        unsafe { libc::mmap(self.at.cast(), self.size, libc::PROT_NONE, flags, -1, 0) };
        let mut stretch = STRETCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(stretch) = stretch.as_mut() {
            stretch.used.remove(&(self.at as usize));
        }
    }
}

#[cfg(all(unix, feature = "load"))]
struct Table {
    words: Map,
    base: u32,
    bits: u32,
    enter: AtomicUsize,
    count: AtomicUsize,
}

#[cfg(all(unix, feature = "load"))]
impl Table {
    fn new(unit: &Unit) -> std::io::Result<Table> {
        let bits = table_bits(unit.size);
        let words = Map::empty(PAGE + (3 << bits) * 4)?;
        // an empty one is no way to the first address
        unsafe { words.at.cast::<u64>().write(u64::MAX) };
        Ok(Table { words, base: unit.base, bits, enter: AtomicUsize::new(0), count: AtomicUsize::new(0) })
    }

    fn at(&self) -> usize {
        self.words.at as usize + PAGE
    }

    fn place(&self, base: u32) {
        unsafe { &*((self.at() as isize + BASE_FROM_TABLE as isize) as *const AtomicU32) }.store(base, Ordering::Release);
    }

    fn addresses(&self) -> impl Iterator<Item = u32> + '_ {
        let words = 1u32 << self.bits;
        (0..words).map(|word| self.base + 4 * word).chain((0..2 * words).map(|half| self.base + 2 * half + 1))
    }

    fn word(&self, address: u32) -> Option<&AtomicU32> {
        let (from, words) = (address.wrapping_sub(self.base) as usize, 1 << self.bits);
        let index = match address & 3 {
            0 => Some(from / 4).filter(|&index| index < words),
            2 => None,
            _ => Some(from / 2).filter(|&index| index < 2 * words).map(|index| words + index),
        }?;
        Some(unsafe { &*(self.at() as *const AtomicU32).add(index) })
    }

    fn has(&self, address: u32) -> bool {
        self.word(address).is_some_and(|word| word.load(Ordering::Acquire) != 0)
    }

    fn put(&self, address: u32, code: usize) {
        let Some(word) = self.word(address) else { return };
        let way = i32::try_from(code as isize - self.at() as isize).expect("both are in the stretch");
        if word.compare_exchange(0, way as u32, Ordering::Release, Ordering::Relaxed).is_ok() {
            self.count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub(crate) struct Piece {
    pub(crate) stamp: u64,
    pub(crate) title: u64,
    pub(crate) far: bool,
    code: std::ops::Range<usize>,
    units: Mutex<Vec<Unit>>,
    data: usize,
    added: AtomicBool,
    #[cfg(all(unix, feature = "load"))]
    tables: OnceLock<Arc<Vec<Table>>>,
    _modules: Vec<crate::Module>,
    _names: Vec<std::ffi::CString>,
    #[cfg(all(unix, feature = "load"))]
    _watched: crate::low::Watched,
    #[cfg(all(unix, feature = "load"))]
    _map: Map,
}

impl Piece {
    pub(crate) fn code(&self) -> std::ops::Range<usize> {
        self.code.clone()
    }
}

#[cfg(feature = "load")]
/// whether the file is a library in pieces.
pub fn is(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0; 8];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)).is_ok() && u64::from_le_bytes(magic) == MAGIC
}

#[cfg(all(feature = "load", not(unix)))]
pub(crate) fn open(_path: &Path) -> Result<Library, String> {
    Err("pieces are for Linux".to_owned())
}

#[cfg(all(unix, feature = "load"))]
pub(crate) fn open(path: &Path) -> Result<Library, String> {
    let error = |error: std::io::Error| error.to_string();
    let file = std::fs::File::open(path).map_err(error)?;
    let size = file.metadata().map_err(error)?.len() as usize;
    if size == 0 {
        return Err("it is empty".to_owned());
    }
    let own = size.next_multiple_of(PAGE);
    let map = Map::empty(own + (1 << 16)).map_err(error)?;
    map.put(&file, size).map_err(error)?;
    let (contents, code) = tables(unsafe { std::slice::from_raw_parts(map.at, size) })?;
    if contents.units.is_empty() || table_place(contents.units.len() as u32) as usize > 1 << 16 {
        return Err("it has no units, or too many".to_owned());
    }
    map.run(&code).map_err(|error| format!("its code may not run, {error}: is its folder mounted noexec?"))?;
    let (at, data) = (map.at as usize + code.start, map.at as usize + own);
    let names: Vec<_> = contents.units[1..].iter().map(|unit| std::ffi::CString::new(unit.name.replace('\0', "")).unwrap_or_default()).collect();
    let none: &'static [crate::Entry] = &[];
    let modules: Vec<crate::Module> = contents.units[1..].iter().zip(&names).map(|(unit, name)| crate::Module {
        name: name.as_ptr(),
        base: std::ptr::null_mut(),
        size: unit.size,
        count: 0,
        entries: none.as_ptr(),
    }).collect();
    let linked = crate::Linked { program_id: 0, abi: crate::ABI, entries: none.as_ptr() as *const _, count: 0, modules: modules.as_ptr() as *const _, module_count: modules.len() as u32 };
    let mut library = Library::linked(&linked)?;
    library.fastmem = true;
    library.module_hashes = Some(contents.hashes.lines().filter_map(|line| {
        let (name, hash) = line.rsplit_once(' ')?;
        Some((name.to_owned(), u64::from_str_radix(hash, 16).ok()?))
    }).collect());
    let code = at..at + code.len();
    let watched = crate::low::Watched::new(code.clone()).ok_or("there are too many pieces")?;
    library.piece = Some(Piece { stamp: contents.stamp, title: contents.title, far: contents.far, units: Mutex::new(contents.units), data, added: AtomicBool::new(false), tables: OnceLock::new(), _modules: modules, _names: names, _watched: watched, code, _map: map });
    Ok(library)
}

pub(crate) struct Joined {
    pub(crate) parts: Vec<Arc<Library>>,
    #[cfg(all(unix, feature = "load"))]
    tables: Arc<Vec<Table>>,
    pub(crate) trouble: Option<String>,
}

#[cfg(not(all(unix, feature = "load")))]
impl Joined {
    pub(crate) fn new(parts: Vec<Arc<Library>>) -> Joined {
        Joined { parts, trouble: None }
    }

    pub(crate) fn lookup(&self, _unit: usize, _address: u32) -> Option<Code> {
        None
    }

    pub(crate) fn place(&self, _unit: usize, _base: u32) {}

    pub(crate) fn starts(&self, _unit: usize) -> Vec<u32> {
        Vec::new()
    }

    pub(crate) fn count(&self) -> usize {
        0
    }
}

#[cfg(all(unix, feature = "load"))]
impl Joined {
    pub(crate) fn new(parts: Vec<Arc<Library>>) -> Joined {
        let pieces = || parts.iter().filter_map(|part| part.piece.as_ref());
        let first = pieces().next();
        let made = first.map(|first| match first.tables.get() {
            Some(tables) => Ok(tables.clone()),
            None => first.units.lock().unwrap().iter().map(Table::new).collect::<Result<Vec<_>, _>>().map(|tables| first.tables.get_or_init(|| Arc::new(tables)).clone()),
        });
        let (tables, trouble) = match made {
            Some(Ok(tables)) => (tables, None),
            Some(Err(error)) => (Arc::default(), Some(format!("there is no room for the tables of its {} pieces, {error}: the interpreter runs all of it", parts.len()))),
            None => (Arc::default(), None),
        };
        for piece in pieces().filter(|piece| !tables.is_empty() && !piece.added.swap(true, Ordering::AcqRel)) {
            for (number, (table, unit)) in tables.iter().zip(std::mem::take(&mut *piece.units.lock().unwrap())).enumerate() {
                unsafe { &*((piece.data + table_place(number as u32) as usize) as *const AtomicUsize) }.store(table.at(), Ordering::Relaxed);
                for [address, place] in unit.blocks {
                    table.put(address, piece.code.start + place as usize);
                }
                if unit.enter != NO_WAY {
                    let _ = table.enter.compare_exchange(0, piece.code.start + unit.enter as usize, Ordering::Release, Ordering::Relaxed);
                }
            }
        }
        Joined { parts, tables, trouble }
    }

    pub(crate) fn lookup(&self, unit: usize, address: u32) -> Option<Code> {
        let table = self.tables.get(unit).filter(|table| table.has(address))?;
        let enter = table.enter.load(Ordering::Acquire);
        (enter != 0).then(|| unsafe { std::mem::transmute::<usize, Code>(enter) })
    }

    pub(crate) fn place(&self, unit: usize, base: u32) {
        if let Some(table) = self.tables.get(unit) {
            table.place(base);
        }
    }

    pub(crate) fn starts(&self, unit: usize) -> Vec<u32> {
        let Some(table) = self.tables.get(unit) else { return Vec::new() };
        table.addresses().filter(|&address| table.has(address)).collect()
    }

    pub(crate) fn count(&self) -> usize {
        self.tables.iter().map(|table| table.count.load(Ordering::Relaxed)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents() -> Contents {
        let unit = |name: &str, base: u32, blocks: Vec<[u32; 2]>| Unit { name: name.to_owned(), base, size: 0x4000, enter: 0, blocks };
        Contents {
            stamp: 7,
            title: 9,
            far: true,
            code: (0..5000).collect(),
            units: vec![unit("executable", 0x1000, vec![[0x1000, 16], [0x1004, 32]]), unit("a\"b", 0, vec![[0x40, 48]])],
            wants: vec![[0x2000, 0], [0x2004, 1]],
            hashes: "a\"b 0123456789ABCDEF\n".to_owned(),
        }
    }

    #[test]
    fn a_piece_reads_back_as_it_was_written() {
        let (whole, bytes) = (contents(), contents().to_bytes());
        let (read, code) = tables(&bytes).unwrap();
        assert_eq!(read, Contents { code: Vec::new(), ..whole.clone() });
        assert_eq!(bytes[code.clone()], whole.code.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>());
        assert_eq!(code.start % PAGE, 0);
    }

    #[test]
    fn a_torn_or_old_piece_is_refused() {
        let bytes = contents().to_bytes();
        let refused = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = bytes.clone();
            change(&mut bytes);
            tables(&bytes).err().unwrap_or_default()
        };
        assert_eq!(refused(&|bytes| bytes[8] += 1), "it is of another version");
        assert_eq!(refused(&|bytes| bytes.truncate(bytes.len() - 1)), "it is cut short");
        assert_eq!(refused(&|bytes| bytes.truncate(100)), "it is cut short");
        assert_eq!(refused(&|bytes| bytes[PAGE..][..4096].fill(0)), "it is damaged");
        for at in (CHECKED_FROM..bytes.len()).step_by(61).filter(|at| !(32..40).contains(at)) {
            assert_eq!(refused(&|bytes| bytes[at] ^= 1 << (at % 8)), "it is damaged", "at {at}");
        }
    }

    #[cfg(all(unix, feature = "load"))]
    #[test]
    fn a_table_there_is_no_room_for_is_told_of() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-room-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut large = contents();
        large.units[0].size = 1 << 30;
        std::fs::write(dir.join("title.so"), large.to_bytes()).unwrap();
        let library = Library::open(&dir.join("title.so")).unwrap();
        assert!(library.starts(0).is_empty() && library.trouble().is_some_and(|trouble| trouble.contains("no room")), "{:?}", library.trouble());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "64", feature = "load"))]
    #[test]
    fn every_block_is_found_however_far_apart_things_go() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-far-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut large = contents();
        large.units[0].size = 64 << 20;
        std::fs::write(dir.join("title.so"), large.to_bytes()).unwrap();
        let first = Arc::new(open(&dir.join("title.so")).unwrap());
        let size = 3 << 30;
        let far = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0) };
        assert_ne!(far, libc::MAP_FAILED);
        let joined = Library::join(vec![first]);
        assert_eq!((joined.starts(0), joined.starts(1)), (vec![0x1000, 0x1004], vec![0x40]));
        unsafe { libc::munmap(far, size) };
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pieces_are_kept_up_to_the_first_that_is_not_right() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let library = dir.join("title.so");
        let write = || (0..4).for_each(|n| std::fs::write(path(&library, n), contents().to_bytes()).unwrap());
        let there = || (0..4).filter(|&n| path(&library, n).exists()).count();
        write();
        assert_eq!((keep(&library, 7).unwrap().len(), there()), (4, 4));
        std::fs::write(path(&library, 2), &contents().to_bytes()[..20_000]).unwrap();
        let left = Contents { code: Vec::new(), ..contents() };
        assert_eq!((keep(&library, 7).unwrap(), there()), (vec![left; 2], 2));
        assert_eq!((keep(&library, 8).unwrap().len(), there()), (0, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64", feature = "load"))]
    #[test]
    fn a_piece_joined_later_is_found_by_those_before() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-pieces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let title = dir.join("title.so");
        let piece = |own: u32| {
            let page = (PAGE / 4096) as u32;
            let mut code = vec![
                0x9000_0010 | (page & 3) << 29 | (page >> 2) << 5,
                0xF940_0210,
                0xB940_3C11,
                0x5140_0631,
                0xB871_4A11,
                0x8B31_C210,
                0xD61F_0200,
                0,
            ];
            code.extend([0x5280_0001 | own << 5, 0xB900_0001, 0xD65F_03C0]);
            let unit = Unit { name: String::new(), base: 0x1000, size: 0x4000, enter: 0, blocks: vec![[own, 32]] };
            Contents { code, units: vec![unit], ..Contents::default() }.to_bytes()
        };
        let runs = |library: &Library, address: u32| {
            let mut ctx: crate::Context = unsafe { std::mem::zeroed() };
            ctx.r[15] = address;
            unsafe { library.lookup(address).unwrap()(&mut ctx) };
            ctx.r[0]
        };
        std::fs::write(&title, piece(0x1000)).unwrap();
        let first = Library::open(&title).unwrap();
        assert_eq!((runs(&first, 0x1000), first.parts().len()), (0x1000, 1));
        assert!(first.lookup(0x2000).is_none() && Library::open_piece(&title, 1).unwrap().is_none());
        std::fs::write(path(&title, 1), piece(0x2000)).unwrap();
        let mut parts = first.parts().to_vec();
        parts.push(Arc::new(Library::open_piece(&title, 1).unwrap().unwrap()));
        let both = Library::join(parts);
        assert_eq!((runs(&both, 0x1000), runs(&both, 0x2000), both.starts(0)), (0x1000, 0x2000, vec![0x1000, 0x2000]));
        assert_eq!(runs(&first, 0x2000), 0x2000);
        assert_eq!(Library::open(&title).unwrap().parts().len(), 2);
        std::fs::write(path(&title, 1), &piece(0x2000)[..9000]).unwrap();
        let torn = Library::open(&title).unwrap();
        assert_eq!((torn.parts().len(), torn.trouble()), (1, Some("piece 1 and those after it are left out, it is cut short")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
