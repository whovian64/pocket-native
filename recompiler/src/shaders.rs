//! the shader programs a title carries in its code and its RomFS: loose,
//! compressed, or inside archives.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::rom::{DirEntry, FileEntry, Title};

/// one DVLB: its program, its operand descriptors and the shaders that
/// start in it.
pub struct Shbin {
    pub source: String,
    pub code: Vec<u32>,
    pub descriptors: Vec<u32>,
    pub entries: Vec<Entry>,
}

pub struct Entry {
    pub geometry: bool,
    /// where main starts and ends, in words.
    pub main: u32,
    pub end: u32,
    /// the output map: the registers used, how many, and each one's four
    /// semantics, 0x1F where none.
    pub outmap: (u32, u32, [u32; 7]),
}

impl Shbin {
    /// what a title's list knows the binary by, the same in every copy of
    /// the game: FNV-1a over its program and its descriptors.
    pub fn key(&self) -> u64 {
        crate::precache::raw_key(&self.code, &self.descriptors)
    }

    /// what of the program a title uploads: a vertex shader's memory holds
    /// 512 words, and some binaries are longer.
    pub fn uploaded(&self) -> &[u32] {
        &self.code[..self.code.len().min(512)]
    }
}

/// a program and its descriptors as the 3DS's graphics library joins several
/// binaries: one after the other, descriptors numbered when first used, from 16
/// on but for a multiply-add's.
pub fn join(parts: &[&Shbin]) -> Option<(Vec<u32>, Vec<u32>)> {
    let (mut code, mut low, mut high) = (Vec::new(), Vec::new(), Vec::new());
    for part in parts {
        let base = code.len() as u32;
        for &word in &part.code {
            code.push(match word >> 26 {
                // break, nop, end, emit
                0x20..=0x23 | 0x2A | 0x2B => word,
                // calls, branches, loops
                0x24..=0x29 | 0x2C | 0x2D => word & !(0xFFF << 10) | (((word >> 10 & 0xFFF) + base) & 0xFFF) << 10,
                op => {
                    let (table, first, mask): (&mut Vec<u32>, _, _) = if op >= 0x30 { (&mut low, 0, 0x1F) } else { (&mut high, 16, 0x7F) };
                    let descriptor = *part.descriptors.get((word & mask) as usize)?;
                    let at = table.iter().position(|&known| known == descriptor).unwrap_or_else(|| {
                        table.push(descriptor);
                        table.len() - 1
                    });
                    word & !mask | (first + at as u32) & mask
                }
            });
        }
    }
    if code.len() > 4096 || low.len() > 16 || high.len() > 112 {
        return None;
    }
    low.resize(16, 0x8D86_C36F);
    Some((code, [low, high].concat()))
}

/// the binaries a program in memory was joined from, two at least.
pub fn joined<'a>(program: &[u32], descriptors: &[u32], found: &'a [Shbin]) -> Option<Vec<&'a Shbin>> {
    let (mut parts, mut at) = (Vec::new(), 0);
    loop {
        let rest = &program[at..];
        let mut next = found.iter().filter(|shbin| shbin.code.len() <= rest.len() && shbin.code.iter().zip(rest).all(|(a, b)| a >> 26 == b >> 26)).collect::<Vec<_>>();
        next.sort_by_key(|shbin| std::cmp::Reverse(shbin.code.len()));
        let fits = |shbin: &&Shbin| join(&[&parts[..], &[*shbin]].concat()).is_some_and(|(code, _)| program.starts_with(&code));
        let Some(shbin) = next.into_iter().filter(|shbin| !shbin.code.is_empty()).find(fits) else { break };
        at += shbin.code.len();
        parts.push(shbin);
    }
    (parts.len() > 1 && descriptors.starts_with(&join(&parts)?.1)).then_some(parts)
}

/// the output map a game sets for an entry, from its table of outputs, as
/// libctru does.
fn outmap(outputs: &[(u16, u16, u32)]) -> (u32, u32, [u32; 7]) {
    let mut map = [0x1F1F_1F1Fu32; 7];
    let mut mask = 0u32;
    for &(kind, register, components) in outputs {
        let register = register as usize;
        if register >= 7 {
            continue;
        }
        mask |= 1 << register;
        let (mut semantic, mut left) = match kind {
            0 => (0x00, 4),
            1 => (0x04, 4),
            2 => (0x08, 4),
            3 => (0x0C, 2),
            4 => (0x10, 1),
            5 => (0x0E, 2),
            6 => (0x16, 2),
            8 => (0x12, 3),
            _ => continue,
        };
        for component in 0..4 {
            if left > 0 && components & (1 << component) != 0 {
                map[register] = (map[register] & !(0xFF << (component * 8))) | semantic << (component * 8);
                semantic += 1;
                left -= 1;
            }
        }
    }
    (mask, mask.count_ones(), map)
}

/// an output map as a run's lines have it: where the shader leaves each part of
/// position, color, texture coordinates, quaternion and view, register times
/// four plus component. none without a position.
pub fn semantics((mask, total, map): (u32, u32, [u32; 7])) -> Option<[u32; 24]> {
    const ORDER: [u32; 22] = [0, 1, 2, 3, 8, 9, 10, 11, 12, 13, 14, 15, 22, 23, 4, 5, 6, 7, 18, 19, 20, 16];
    let registers: Vec<u32> = (0..16).filter(|register| mask == 0 || mask >> register & 1 != 0).collect();
    let mut out = [u32::MAX; 24];
    // position's from the first where the map has none of it
    (0..4).for_each(|k| out[k as usize] = registers[0] * 4 + k);
    let mut positioned = false;
    for (attribute, word) in map.iter().enumerate().take(total.min(7) as usize) {
        for component in 0..4 {
            let semantic = word >> (component * 8) & 0x1F;
            if let Some(at) = ORDER.iter().position(|&known| known == semantic) {
                out[at] = registers.get(attribute).map_or(u32::MAX - 1, |register| register * 4 + component);
                positioned |= semantic < 4;
            }
        }
    }
    positioned.then_some(out)
}

/// the vertex shaders found, for the engine to build at a start: each
/// binary's program and descriptors as the GPU's shader memory holds them,
/// and a list of where each shader starts and its output map.
pub fn write_vertex_list(found: &[Shbin], dir: &std::path::Path) -> std::io::Result<usize> {
    // none, no list: a build copies the list with its shaders, which an
    // empty one has none of
    if !found.iter().any(|shbin| shbin.entries.iter().any(|entry| !entry.geometry)) {
        return Ok(0);
    }
    std::fs::create_dir_all(dir)?;
    let mut list = String::from("pocket-native vertex 1\n");
    let mut count = 0;
    for (n, shbin) in found.iter().enumerate() {
        write_program(&shbin.code, &shbin.descriptors, dir, n)?;
        for entry in shbin.entries.iter().filter(|entry| !entry.geometry) {
            let (mask, total, map) = entry.outmap;
            list += &format!("{n} {:x} {mask:x} {total} {}\n", entry.main, map.map(|word| format!("{word:x}")).join(" "));
            count += 1;
        }
    }
    std::fs::write(dir.join("vertex.txt"), list)?;
    Ok(count)
}

/// a program and its descriptors as the GPU's shader memory holds them, the
/// n-th file of dir.
pub fn write_program(code: &[u32], descriptors: &[u32], dir: &std::path::Path, n: usize) -> std::io::Result<()> {
    let mut words = vec![0u32; 4096 + 128];
    words[..code.len()].copy_from_slice(code);
    words[4096..4096 + descriptors.len()].copy_from_slice(descriptors);
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(format!("{n}.pica")), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>())
}

/// files up to this size are read whole and searched.
const LARGEST: u64 = 2 << 30;

/// files from this size that are no archive are looked through for zlib
/// streams, each at most MEMBER unpacked.
const PACK: usize = 16 << 20;
const MEMBER: usize = 64 << 20;

/// files from this size are shared out by their parts, which with_romfs maps.
const SHARED: u64 = 32 << 20;
const BLOCK: usize = 1 << 20;
/// video, sound and music, about half of most games, by how their files start.
const MEDIA: [&[u8]; 6] = [b"L2\xAA\xAB", b"CSTM", b"CSAR", b"CWAR", b"NUS3", b"MADP"];

pub fn find(title: &Title) -> Vec<Shbin> {
    once(gather(title, &|_| true, &binaries))
}

/// a file's shader binaries.
pub(crate) fn binaries(data: &[u8], source: &str, found: &mut Vec<Shbin>) {
    let mut at = 0;
    while let Some(next) = word_at(data, at, *b"DVLB", 1) {
        if let Some(shbin) = dvlb(&data[next..], source) {
            found.push(shbin);
        }
        at = next + 4;
    }
    uploads(data, source, found);
}

/// each binary the first time it is there.
pub(crate) fn once(mut found: Vec<Shbin>) -> Vec<Shbin> {
    let mut seen = HashSet::new();
    found.retain(|shbin| seen.insert((shbin.code.clone(), shbin.descriptors.clone())));
    found
}

/// where a word is next, at a multiple of step bytes from at, a block at a
/// time.
fn word_at(data: &[u8], mut at: usize, word: [u8; 4], step: usize) -> Option<usize> {
    const BLOCK: usize = 4096;
    while let Some(block) = data.get(at..at + BLOCK + 3) {
        let is = |k: usize| block[k] == word[0] && block[k + 1] == word[1] && block[k + 2] == word[2] && block[k + 3] == word[3];
        let any = if step == 4 {
            block[..BLOCK].as_chunks::<4>().0.iter().fold(false, |any, chunk| any | (u32::from_le_bytes(*chunk) == u32::from_le_bytes(word)))
        } else {
            let [a, b, c, d] = [&block[..BLOCK], &block[1..BLOCK + 1], &block[2..BLOCK + 2], &block[3..BLOCK + 3]];
            a.iter().zip(b).zip(c).zip(d).fold(0u8, |any, (((a, b), c), d)| any | ((*a == word[0]) & (*b == word[1]) & (*c == word[2]) & (*d == word[3])) as u8) != 0
        };
        if any {
            return (0..BLOCK).step_by(step).find(|&k| is(k)).map(|k| at + k);
        }
        at += BLOCK;
    }
    (at..data.len().saturating_sub(3)).step_by(step).find(|&k| data[k..k + 4] == word)
}

/// the vertex programs command lists upload, as Pokémon and Smash keep some of
/// theirs, each with the entry and the output map set after it.
fn uploads(data: &[u8], source: &str, found: &mut Vec<Shbin>) {
    let mut at = 0;
    while let Some(next) = word_at(data, at + 4, [0xCB, 0x02, 0x0F, 0x00], 4) {
        at = next - 4;
        let (mut code, mut descriptors, mut to, mut descriptor) = (Vec::new(), Vec::new(), 0usize, 0usize);
        let mut regs = HashMap::new();
        while let (Some(param), Some(header)) = (u32_at(data, at), u32_at(data, at + 4)) {
            let (register, extra) = (header & 0xFFFF, header >> 20 & 0xFF);
            // the next program's upload, or no command at all
            if register >= 0x300 || header >> 16 & 0xF == 0 || header >> 28 & 7 != 0 || register == 0x2CB && !code.is_empty() && param == 0 {
                break;
            }
            for k in 0..=extra as usize {
                let Some(value) = (if k == 0 { Some(param) } else { u32_at(data, at + 4 + 4 * k) }) else { break };
                let register = if header >> 31 != 0 { register + k as u32 } else { register };
                let put = |words: &mut Vec<u32>, to: &mut usize, most: usize| {
                    if *to < most {
                        words.resize(words.len().max(*to + 1), 0);
                        words[*to] = value;
                        *to += 1;
                    }
                };
                match register {
                    0x2CB => to = (value & 0xFFF) as usize,
                    0x2CC..=0x2D3 => put(&mut code, &mut to, 4096),
                    0x2D5 => descriptor = (value & 0x7F) as usize,
                    0x2D6..=0x2DD => put(&mut descriptors, &mut descriptor, 128),
                    _ => _ = regs.insert(register, value),
                }
            }
            at += 8 + 4 * (extra + (extra & 1)) as usize;
        }
        if code.len() < 8 || descriptors.is_empty() {
            continue;
        }
        let map = std::array::from_fn(|k| regs.get(&(0x50 + k as u32)).copied().unwrap_or(0x1F1F_1F1F));
        let entries = match (regs.get(&0x2BA), regs.get(&0x2BD), regs.get(&0x4F)) {
            (Some(main), Some(mask), Some(total)) => vec![Entry { geometry: false, main: main & 0xFFFF, end: code.len() as u32, outmap: (*mask, *total, map) }],
            _ => Vec::new(),
        };
        found.push(Shbin { source: source.to_owned(), code, descriptors, entries });
    }
}

/// every file a title has, its code first, each unpacked from the
/// compressions and archives titles keep them in, with where it came from.
pub fn files(title: &Title, file: &mut dyn FnMut(&[u8], &str)) {
    let next = AtomicUsize::new(1);
    let mut share = Share::new(&next, 0, &|_| true);
    share.title(title, &mut |data, source, _| file(data, source));
    for (_, entry, source) in share.without_streams() {
        title.with_romfs(&entry, |data| file(data, &source));
    }
}

/// what file takes from each of a title's files that are wanted, in the files'
/// order, as many looked through at a time as there are cores.
pub fn gather<T: Send>(title: &Title, wanted: &(dyn Fn(&str) -> bool + Sync), file: &(dyn Fn(&[u8], &str, &mut Vec<T>) + Sync)) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut share = Share::new(&next, next.fetch_add(1, Relaxed), wanted);
        let (mut taken, mut some) = (Vec::new(), Vec::new());
        share.title(title, &mut |data, source, at| {
            file(data, source, &mut some);
            taken.extend(some.drain(..).map(|one| (at, one)));
        });
        (taken, share.streams, share.whole)
    };
    let (mut taken, streams, whole) = std::thread::scope(|scope| {
        let others: Vec<_> = (1..std::thread::available_parallelism().map_or(1, |cores| cores.get())).map(|_| scope.spawn(work)).collect();
        let mut all = work();
        for other in others {
            let (taken, streams, whole) = other.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            all.0.extend(taken);
            all.1.extend(streams);
            all.2.extend(whole);
        }
        all
    });
    for (at, entry, source) in (Share { streams, whole, ..Share::new(&next, 0, wanted) }).without_streams() {
        let mut some = Vec::new();
        title.with_romfs(&entry, |data| file(data, &source, &mut some));
        taken.extend(some.into_iter().map(|one| (at, one)));
    }
    taken.sort_by_key(|(at, _)| *at);
    taken.into_iter().map(|(_, one)| one).collect()
}

/// one core's share of a title's files: every core goes over them all the same
/// way, counting, and looks at those whose turn it took.
struct Share<'a> {
    next: &'a AtomicUsize,
    turn: usize,
    at: usize,
    wanted: &'a dyn Fn(&str) -> bool,
    /// the shared files zlib streams were in, and those looked through for
    /// them, with their turn.
    streams: Vec<String>,
    whole: Vec<(usize, FileEntry, String)>,
}

impl<'a> Share<'a> {
    fn new(next: &'a AtomicUsize, turn: usize, wanted: &'a dyn Fn(&str) -> bool) -> Share<'a> {
        Share { next, turn, at: 0, wanted, streams: Vec::new(), whole: Vec::new() }
    }

    fn mine(&mut self) -> bool {
        let mine = self.at == self.turn;
        if mine {
            self.turn = self.next.fetch_add(1, Relaxed);
        }
        self.at += 1;
        mine
    }

    fn title(&mut self, title: &Title, file: &mut dyn FnMut(&[u8], &str, usize)) {
        if (self.wanted)("code") && self.mine() {
            if let Ok(code) = title.code() {
                visit(&code, "code", &mut |data, source| file(data, source, 0), 0);
            }
        }
        if let Some(root) = title.romfs.as_ref().and_then(|romfs| romfs.root().ok()) {
            self.walk(title, &root, String::new(), file);
        }
    }

    fn walk(&mut self, title: &Title, dir: &DirEntry, path: String, file: &mut dyn FnMut(&[u8], &str, usize)) {
        let Some(romfs) = &title.romfs else { return };
        for (_, entry) in romfs.files(dir) {
            let source = format!("{path}/{}", entry.name);
            if entry.data_size > LARGEST || !(self.wanted)(&source) {
                continue;
            } else if entry.data_size >= SHARED {
                let mut large = None;
                title.with_romfs(&entry, |data| large = self.parts(data, &source, file));
                self.whole.extend(large.map(|at| (at, entry, source)));
            } else if self.mine() && !(entry.data_size >= 1 << 16 && title.read_romfs(&entry, 0, 4).is_some_and(|head| MEDIA.contains(&&head[..]))) {
                let at = self.at - 1;
                title.with_romfs(&entry, |data| visit(data, &source, &mut |data, source| file(data, source, at), 0));
            }
        }
        for (_, sub) in romfs.subdirs(dir) {
            let name = format!("{path}/{}", sub.name);
            self.walk(title, &sub, name, file);
        }
    }

    /// a large file as visit goes over it, an archive's files and the places
    /// streams start at shared out. the turn it is looked at whole, if no
    /// streams are in it.
    fn parts(&mut self, data: &[u8], source: &str, file: &mut dyn FnMut(&[u8], &str, usize)) -> Option<usize> {
        if MEDIA.iter().any(|kind| data.starts_with(kind)) {
            return None;
        }
        if matches!(data[0], 0x10 | 0x11 | 0x13) || data.starts_with(b"Yaz0") || data.starts_with(b"0TSR") {
            if self.mine() {
                let at = self.at - 1;
                visit(data, source, &mut |data, source| file(data, source, at), 0);
            }
            return None;
        }
        if let Some(members) = members(data) {
            for (index, (start, end)) in members.into_iter().enumerate() {
                if self.mine() {
                    let at = self.at - 1;
                    member(data, start..end, &format!("{source}#{index}"), &mut |data, source| file(data, source, at), 0);
                }
            }
            return None;
        }
        for from in (0..data.len() - 1).step_by(BLOCK) {
            if self.mine() {
                let at = self.at - 1;
                if packed(data, from..(from + BLOCK).min(data.len() - 1), source, &mut |data, source| file(data, source, at), 0) {
                    self.streams.push(source.to_owned());
                }
            }
        }
        self.mine().then(|| self.at - 1)
    }

    fn without_streams(self) -> impl Iterator<Item = (usize, FileEntry, String)> {
        let streams: HashSet<String> = self.streams.into_iter().collect();
        self.whole.into_iter().filter(move |(.., source)| !streams.contains(source))
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn visit(data: &[u8], source: &str, file: &mut dyn FnMut(&[u8], &str), depth: u32) {
    if depth > 4 || data.len() < 8 {
        return;
    }
    let plain = match data[0] {
        0x10 => lz10(data).map(|plain| (plain, "lz10")),
        0x11 => lz11(data).map(|plain| (plain, "lz11")),
        // Intelligent Systems' .lz, LZ11 after a word of its own
        0x13 if data[4] == 0x11 => lz11(&data[4..]).map(|plain| (plain, "lz13")),
        b'Y' if &data[0..4] == b"Yaz0" => yaz0(data).map(|plain| (plain, "yaz0")),
        _ => None,
    };
    if let Some((plain, how)) = plain {
        visit(&plain, &format!("{source} ({how})"), file, depth + 1);
        return;
    }
    if let Some(members) = members(data) {
        for (index, (start, end)) in members.into_iter().enumerate() {
            member(data, start..end, &format!("{source}#{index}"), file, depth);
        }
        return;
    }
    // Monster Games' resources, packed with QuickLZ
    if data.starts_with(b"0TSR") {
        for at in (0..data.len()).step_by(0x80).filter(|&at| data[at..].starts_with(b"PMCr")) {
            if let Some(plain) = data.get(at + 16..).and_then(quicklz) {
                visit(&plain, &format!("{source}@{at:x}"), file, depth + 1);
            }
        }
    }
    if (data.len() >= PACK || data[0] == 0x78) && packed(data, 0..data.len() - 1, source, file, depth) {
        return;
    }
    file(data, source);
}

/// where an archive's files are in it.
fn members(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    match &data[0..4] {
        b"SARC" => sarc(data),
        b"darc" => darc(data),
        b"CRAG" => garc(data),
        b"NARC" => narc(data),
        b"ARC0" => arc0(data),
        b"XPCK" => xpck(data),
        _ => mini(data),
    }
}

fn member(data: &[u8], at: Range<usize>, source: &str, file: &mut dyn FnMut(&[u8], &str), depth: u32) {
    let Some(member) = data.get(at) else { return };
    visit(member, source, file, depth + 1);
    // Level-5's have no magic to go by
    if let Some(plain) = matches!(&data[0..4], b"ARC0" | b"XPCK").then(|| level5(member)).flatten() {
        visit(&plain, &format!("{source} (level5)"), file, depth + 1);
    }
}

/// the zlib streams that start there in a large file none of the above holds,
/// each a file of its own named by where it starts, as Smash keeps its files
/// in dt. whether there were any.
fn packed(data: &[u8], from: Range<usize>, source: &str, file: &mut dyn FnMut(&[u8], &str), depth: u32) -> bool {
    let mut any = false;
    for at in from.step_by(4) {
        if data[at] != 0x78 || (u16::from(data[at]) << 8 | u16::from(data[at + 1])) % 31 != 0 {
            continue;
        }
        // little room first, all of it is cleared before each try and most
        // of these are no stream
        let mut room = MEMBER >> 10;
        let plain = loop {
            match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data[at..], room) {
                Err(error) if error.status == miniz_oxide::inflate::TINFLStatus::HasMoreOutput && room < MEMBER => room <<= 5,
                tried => break tried,
            }
        };
        if let Ok(plain) = plain {
            visit(&plain, &format!("{source}@{at:x}"), file, depth + 1);
            any = true;
        }
    }
    any
}

pub(crate) fn dvlb(data: &[u8], source: &str) -> Option<Shbin> {
    let count = u32_at(data, 4)? as usize;
    if count == 0 || count > 64 {
        return None;
    }
    let dvlp = 8 + 4 * count;
    if data.get(dvlp..dvlp + 4)? != b"DVLP" {
        return None;
    }
    let (code_at, words) = (dvlp + u32_at(data, dvlp + 8)? as usize, u32_at(data, dvlp + 0xC)? as usize);
    let (descriptors_at, descriptor_count) = (dvlp + u32_at(data, dvlp + 0x10)? as usize, u32_at(data, dvlp + 0x14)? as usize);
    if words == 0 || words > 4096 || descriptor_count > 128 {
        return None;
    }
    let code = (0..words).map(|i| u32_at(data, code_at + i * 4)).collect::<Option<Vec<u32>>>()?;
    let descriptors = (0..descriptor_count).map(|i| u32_at(data, descriptors_at + i * 8)).collect::<Option<Vec<u32>>>()?;
    let mut entries = Vec::new();
    for i in 0..count {
        let dvle = u32_at(data, 8 + 4 * i)? as usize;
        if data.get(dvle..dvle + 4)? != b"DVLE" {
            return None;
        }
        let (outputs_at, output_count) = (dvle + u32_at(data, dvle + 0x28)? as usize, u32_at(data, dvle + 0x2C)? as usize);
        let outputs: Vec<_> = (0..output_count.min(16)).filter_map(|o| Some((u16_at(data, outputs_at + o * 8)?, u16_at(data, outputs_at + o * 8 + 2)?, u32_at(data, outputs_at + o * 8 + 4)?))).collect();
        entries.push(Entry { geometry: *data.get(dvle + 6)? != 0, main: u32_at(data, dvle + 8)?, end: u32_at(data, dvle + 0xC)?, outmap: outmap(&outputs) });
    }
    Some(Shbin { source: source.to_owned(), code, descriptors, entries })
}

/// LZ11 as Nintendo's tools pack it, None for what only starts like it.
fn lz11(data: &[u8]) -> Option<Vec<u8>> {
    let mut size = (u32_at(data, 0)? >> 8) as usize;
    let mut at = 4;
    if size == 0 {
        size = u32_at(data, 4)? as usize;
        at = 8;
    }
    if size == 0 || size > 512 << 20 {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let flags = *data.get(at)?;
        at += 1;
        for bit in (0..8).rev() {
            if out.len() >= size {
                break;
            }
            if flags & (1 << bit) == 0 {
                out.push(*data.get(at)?);
                at += 1;
                continue;
            }
            let first = *data.get(at)? as usize;
            let (length, distance) = match first >> 4 {
                0 => {
                    let (b1, b2) = (*data.get(at + 1)? as usize, *data.get(at + 2)? as usize);
                    at += 3;
                    (((first & 0xF) << 4 | b1 >> 4) + 0x11, ((b1 & 0xF) << 8 | b2) + 1)
                }
                1 => {
                    let (b1, b2, b3) = (*data.get(at + 1)? as usize, *data.get(at + 2)? as usize, *data.get(at + 3)? as usize);
                    at += 4;
                    (((first & 0xF) << 12 | b1 << 4 | b2 >> 4) + 0x111, ((b2 & 0xF) << 8 | b3) + 1)
                }
                high => {
                    let b1 = *data.get(at + 1)? as usize;
                    at += 2;
                    (high + 1, ((first & 0xF) << 8 | b1) + 1)
                }
            };
            if distance > out.len() {
                return None;
            }
            for _ in 0..length {
                out.push(out[out.len() - distance]);
            }
        }
    }
    out.truncate(size);
    Some(out)
}

/// LZ10, the older of the two, None for what only starts like it.
fn lz10(data: &[u8]) -> Option<Vec<u8>> {
    let size = (u32_at(data, 0)? >> 8) as usize;
    if size == 0 || size > 512 << 20 {
        return None;
    }
    let (mut out, mut at) = (Vec::with_capacity(size), 4);
    while out.len() < size {
        let flags = *data.get(at)?;
        at += 1;
        for bit in (0..8).rev() {
            if out.len() >= size {
                break;
            }
            if flags & (1 << bit) == 0 {
                out.push(*data.get(at)?);
                at += 1;
            } else {
                let (b0, b1) = (*data.get(at)? as usize, *data.get(at + 1)? as usize);
                at += 2;
                let (length, distance) = ((b0 >> 4) + 3, ((b0 & 0xF) << 8 | b1) + 1);
                if distance > out.len() {
                    return None;
                }
                for _ in 0..length {
                    out.push(out[out.len() - distance]);
                }
            }
        }
    }
    out.truncate(size);
    Some(out)
}

/// Yaz0, as .szs files are packed.
fn yaz0(data: &[u8]) -> Option<Vec<u8>> {
    let size = u32::from_be_bytes(data.get(4..8)?.try_into().ok()?) as usize;
    if size == 0 || size > 512 << 20 {
        return None;
    }
    let (mut out, mut at) = (Vec::with_capacity(size), 16);
    while out.len() < size {
        let flags = *data.get(at)?;
        at += 1;
        for bit in (0..8).rev() {
            if out.len() >= size {
                break;
            }
            if flags & (1 << bit) != 0 {
                out.push(*data.get(at)?);
                at += 1;
            } else {
                let (b0, b1) = (*data.get(at)? as usize, *data.get(at + 1)? as usize);
                at += 2;
                let distance = ((b0 & 0xF) << 8 | b1) + 1;
                let length = if b0 >> 4 == 0 {
                    at += 1;
                    *data.get(at - 1)? as usize + 0x12
                } else {
                    (b0 >> 4) + 2
                };
                if distance > out.len() {
                    return None;
                }
                for _ in 0..length {
                    out.push(out[out.len() - distance]);
                }
            }
        }
    }
    out.truncate(size);
    Some(out)
}

/// Huffman codes of 4 or 8 bits as the DS and 3DS tools pack them: the tree,
/// then words read from the top bit.
fn huffman(data: &[u8], size: usize, bits: u32) -> Option<Vec<u8>> {
    let mut at = (*data.first()? as usize + 1) * 2;
    let mut out = Vec::with_capacity(size);
    let (mut node, mut low) = (1, None);
    while out.len() < size {
        let word = u32_at(data, at)?;
        at += 4;
        for shift in (0..32).rev() {
            let (bit, here) = (word >> shift & 1, *data.get(node)?);
            node = (node & !1) + (here as usize & 0x3F) * 2 + 2 + bit as usize;
            if here >> (7 - bit) & 1 == 0 {
                continue;
            }
            let leaf = *data.get(node)?;
            node = 1;
            match low.take() {
                _ if bits == 8 => out.push(leaf),
                None => low = Some(leaf),
                Some(low) => out.push(low | leaf << 4),
            }
            if out.len() == size {
                break;
            }
        }
    }
    Some(out)
}

/// what Level-5's tools packed, the size and how in one word, None for what
/// only starts like it.
fn level5(data: &[u8]) -> Option<Vec<u8>> {
    let head = u32_at(data, 0)?;
    let (size, body) = ((head >> 3) as usize, data.get(4..)?);
    if size == 0 || size > 128 * body.len() {
        return None;
    }
    match head & 7 {
        0 if size == body.len() => Some(body.to_vec()),
        // LZ10 but for its first word
        1 => lz10(&[&((size as u32) << 8 | 0x10).to_le_bytes(), body].concat()),
        2 => huffman(body, size, 4),
        3 => huffman(body, size, 8),
        4 => {
            let (mut out, mut at) = (Vec::with_capacity(size), 0);
            while out.len() < size {
                let flag = *body.get(at)? as usize;
                if flag & 0x80 != 0 {
                    out.resize(out.len() + (flag & 0x7F) + 3, *body.get(at + 1)?);
                    at += 2;
                } else {
                    out.extend(body.get(at + 1..at + 2 + flag)?);
                    at += 2 + flag;
                }
            }
            out.truncate(size);
            Some(out)
        }
        _ => None,
    }
}

/// Level-5's ARC0, .fa files: the files' table, packed, says where each is
/// in the data.
fn arc0(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let (table, names, files) = (u32_at(data, 0xC)? as usize, u32_at(data, 0x10)? as usize, u32_at(data, 0x14)? as usize);
    let table = level5(data.get(table..names)?)?;
    let members = table.as_chunks::<16>().0.iter().filter_map(|entry| Some((files + u32_at(entry, 8)? as usize, u32_at(entry, 12)? as usize)));
    Some(members.map(|(start, size)| (start, start + size)).collect())
}

/// Level-5's XPCK, the small archives inside an ARC0.
fn xpck(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let count = (u16_at(data, 4)? & 0xFFF) as usize;
    let (entries, files) = (u16_at(data, 6)? as usize * 4, u16_at(data, 0xA)? as usize * 4);
    let member = |entry: usize| {
        let start = files + (u16_at(data, entry + 6)? as usize | (*data.get(entry + 10)? as usize) << 16) * 4;
        Some((start, start + (u16_at(data, entry + 8)? as usize | (*data.get(entry + 11)? as usize) << 16)))
    };
    (0..count).map(|k| member(entries + 12 * k)).collect()
}

/// QuickLZ at its third level, the only one seen: a word of flags, a bit for
/// each literal or match, the matches in five sizes.
fn quicklz(data: &[u8]) -> Option<Vec<u8>> {
    if data.first()? & 0x4F != 0x4F {
        return None;
    }
    let size = u32_at(data, 5)? as usize;
    if size > MEMBER {
        return None;
    }
    let (mut out, mut at, mut flags) = (Vec::with_capacity(size), 9, 1u32);
    while out.len() < size {
        if flags == 1 {
            flags = u32_at(data, at)?;
            at += 4;
        }
        // the last ten bytes are literals, whatever the flags say
        if flags & 1 != 0 && out.len() + 10 < size {
            let word = (0..4).fold(0, |word, k| word | u32::from(data.get(at + k).copied().unwrap_or(0)) << (8 * k));
            let (distance, length, used) = match word {
                _ if word & 3 == 0 => (word >> 2 & 0x3F, 3, 1),
                _ if word & 2 == 0 => (word >> 2 & 0x3FFF, 3, 2),
                _ if word & 1 == 0 => (word >> 6 & 0x3FF, (word >> 2 & 0xF) + 3, 2),
                _ if word & 0x7F != 3 => (word >> 7 & 0x1FFFF, (word >> 2 & 0x1F) + 2, 3),
                _ => (word >> 15, (word >> 7 & 0xFF) + 3, 4),
            };
            let from = out.len().checked_sub(distance as usize).filter(|_| distance > 0)?;
            (from..from + length as usize).for_each(|k| out.push(out[k]));
            at += used;
        } else {
            out.push(*data.get(at)?);
            at += 1;
        }
        flags >>= 1;
    }
    Some(out)
}

/// a SARC's members, where each starts and ends.
fn sarc(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let header = u16_at(data, 4)? as usize;
    let base = u32_at(data, 0xC)? as usize;
    if data.get(header..header + 4)? != b"SFAT" {
        return None;
    }
    let nodes = u16_at(data, header + 6)? as usize;
    (0..nodes).map(|n| Some((base + u32_at(data, header + 0xC + n * 16 + 8)? as usize, base + u32_at(data, header + 0xC + n * 16 + 12)? as usize))).collect()
}

/// a NARC's files, from its allocation table and where its image starts.
fn narc(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let (mut at, mut table, mut image) = (u16_at(data, 0xC)? as usize, None, None);
    for _ in 0..u16_at(data, 0xE)? {
        match data.get(at..at + 4)? {
            b"BTAF" => table = Some(at),
            b"GMIF" => image = Some(at + 8),
            _ => {}
        }
        at += u32_at(data, at + 4)? as usize;
    }
    let (table, image) = (table?, image?);
    (0..u16_at(data, table + 8)? as usize).map(|n| Some((image + u32_at(data, table + 12 + n * 8)? as usize, image + u32_at(data, table + 16 + n * 8)? as usize))).collect()
}

/// a darc's files, the folders left out.
fn darc(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let table = u32_at(data, 0x10)? as usize;
    // the root's next is how many entries there are
    let count = u32_at(data, table + 8)? as usize;
    let mut members = Vec::new();
    for entry in 0..count.min(100_000) {
        let at = table + entry * 12;
        if u32_at(data, at)? & 0x0100_0000 != 0 {
            continue;
        }
        let (offset, size) = (u32_at(data, at + 4)? as usize, u32_at(data, at + 8)? as usize);
        members.push((offset, offset + size));
    }
    Some(members)
}

/// Game Freak's small packs inside GARCs: two capital letters, a count,
/// and one more offset than files, the last the pack's end.
fn mini(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    if !data[0].is_ascii_uppercase() || !data[1].is_ascii_uppercase() {
        return None;
    }
    let count = u16_at(data, 2)? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    let offsets = (0..=count).map(|i| u32_at(data, 4 + i * 4).map(|o| o as usize)).collect::<Option<Vec<usize>>>()?;
    let sane = offsets[0] >= 4 + (count + 1) * 4 && offsets.windows(2).all(|pair| pair[0] <= pair[1]) && offsets[count] <= data.len();
    sane.then(|| offsets.windows(2).map(|pair| (pair[0], pair[1])).collect())
}

/// a GARC's files: FATO's count, FATB's entries, from the data's start.
fn garc(data: &[u8]) -> Option<Vec<(usize, usize)>> {
    let header = u32_at(data, 4)? as usize;
    let base = u32_at(data, 0x10)? as usize;
    if data.get(header..header + 4)? != b"OTAF" {
        return None;
    }
    let fatb = header + u32_at(data, header + 4)? as usize;
    if data.get(fatb..fatb + 4)? != b"BTAF" {
        return None;
    }
    let files = u32_at(data, fatb + 8)? as usize;
    let mut members = Vec::new();
    let mut at = fatb + 12;
    for _ in 0..files.min(100_000) {
        let mut mask = u32_at(data, at)?;
        at += 4;
        while mask != 0 {
            let (start, end) = (u32_at(data, at)? as usize, u32_at(data, at + 4)? as usize);
            members.push((base + start, base + end));
            at += 12;
            mask &= mask - 1;
        }
    }
    Some(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_shaders_found_leaves_no_list() {
        let dir = std::env::temp_dir().join(format!("pn-vertex-list-{}", std::process::id()));
        assert_eq!(write_vertex_list(&[], &dir).unwrap(), 0);
        // a build copies the list's shaders with it, an empty list has none
        assert!(!dir.join("vertex.txt").exists());
    }

    #[test]
    fn an_entry_maps_its_outputs_as_libctru_does() {
        // position in o0, color in o1, texcoord0 in o2's xy
        assert_eq!(outmap(&[(0, 0, 0xF), (2, 1, 0xF), (3, 2, 0x3)]), (0b111, 3, [0x0302_0100, 0x0B0A_0908, 0x1F1F_0D0C, 0x1F1F_1F1F, 0x1F1F_1F1F, 0x1F1F_1F1F, 0x1F1F_1F1F]));
    }

    #[test]
    fn a_run_s_vertex_program_is_found_by_its_binary() {
        let shbin = |code: Vec<u32>| Shbin { source: String::new(), code, descriptors: vec![7], entries: Vec::new() };
        let found = [shbin(vec![1, 2]), shbin(vec![1, 2, 3])];
        let dir = std::env::temp_dir().join(format!("pn-learn-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("shaders.txt.vertex")).unwrap();
        // the program memory holds the longer binary and what was left after it
        let mut words = vec![0u32; 4096 + 128];
        words[..4].copy_from_slice(&[1, 2, 3, 9]);
        words[4096] = 7;
        std::fs::write(dir.join("shaders.txt.vertex").join("00000000000000ab.pica"), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        // and one the files hold with no DVLB, at 8 in a file called code
        let mut words = vec![0u32; 4096 + 128];
        words[..9].copy_from_slice(&[11, 12, 13, 14, 15, 16, 17, 18, 19]);
        words[4096..4100].copy_from_slice(&[21, 22, 23, 24]);
        std::fs::write(dir.join("shaders.txt.vertex").join("00000000000000ef.pica"), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        std::fs::write(dir.join("shaders.txt"), "zakuro-gles 5\nab:1c:0:1 1 c0=f\ncd:0:0:1 1 c0=e\nef:4:5:6 3 c0=c\n0 2 c0=d\n").unwrap();
        let file: Vec<u8> = [0u32, 0, 11, 12, 13, 14, 15, 16, 17, 18, 19, 99, 21, 22, 23, 24, 98].iter().flat_map(|w| w.to_le_bytes()).collect();
        let (lines, unknown) = crate::precache::learn(&|walk| walk(&file, "code"), &found, &dir.join("shaders.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unknown, 1);
        let raw = crate::precache::raw_key(&[11, 12, 13, 14, 15, 16, 17, 18, 19], &[21, 22, 23, 24]);
        assert_eq!(lines.into_iter().collect::<Vec<_>>(), vec!["0 2 c0=d".to_owned(), format!("{:016x}:1c 1 c0=f", found[1].key()), format!("r{raw:016x}@code@8+9@30+4:4:5:6 3 c0=c")]);
    }

    #[test]
    fn a_command_list_s_vertex_program_is_found() {
        let mut list: Vec<u32> = vec![0x244, 1];
        let mut set = |register: u32, values: &[u32], sequential: bool| {
            list.extend([values[0], register | 0xF_0000 | (values.len() as u32 - 1) << 20 | (sequential as u32) << 31]);
            list.extend(&values[1..]);
            // two words and a pair each, what pads one is no command
            if values.len() % 2 == 0 {
                list.push(0xEAD0_FEAD);
            }
        };
        let code: Vec<u32> = (0..18).map(|k| 0x4C00_0000 + k).collect();
        set(0x2CB, &[0], false);
        set(0x2CC, &code[..10], false);
        set(0x2CC, &code[10..], false);
        set(0x2D5, &[0], false);
        set(0x2D6, &[5, 6, 7], false);
        set(0x2BA, &[0x7FFF_0004], false);
        set(0x2BD, &[3], false);
        set(0x4F, &[2], false);
        set(0x50, &[0x0302_0100, 0x1F1F_0D0C], true);
        // the next program, too short to be one
        set(0x2CB, &[0], false);
        set(0x2CC, &code[..2], false);
        let data: Vec<u8> = list.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut found = Vec::new();
        uploads(&data, "file", &mut found);
        assert_eq!(found.len(), 1);
        assert_eq!((&found[0].code, &found[0].descriptors), (&code, &vec![5, 6, 7]));
        assert_eq!((found[0].entries[0].main, found[0].entries[0].outmap), (4, (3, 2, [0x0302_0100, 0x1F1F_0D0C, 0x1F1F_1F1F, 0x1F1F_1F1F, 0x1F1F_1F1F, 0x1F1F_1F1F, 0x1F1F_1F1F])));
    }

    #[test]
    fn a_program_joined_from_binaries_is_told_by_them() {
        let shbin = |code: Vec<u32>, descriptors: Vec<u32>| Shbin { source: String::new(), code, descriptors, entries: Vec::new() };
        // a multiply-add, a move, a jump, an end
        let found = [shbin(vec![0x4C00_0001, 0x8800_0000], vec![9, 8]), shbin(vec![0xE000_0002, 0x4C00_0000, 0xB000_0000 | 1 << 10, 0x4C00_0001, 0x8800_0000], vec![7, 8, 6])];
        let (code, descriptors) = join(&[&found[0], &found[1]]).unwrap();
        assert_eq!(code, vec![0x4C00_0010, 0x8800_0000, 0xE000_0000, 0x4C00_0011, 0xB000_0000 | 3 << 10, 0x4C00_0010, 0x8800_0000]);
        assert_eq!((descriptors[0], descriptors[1], &descriptors[16..]), (6, 0x8D86_C36F, &[8, 7][..]));
        let (mut memory, mut table) = (code, descriptors);
        memory.resize(4096, 0);
        table.resize(128, 0);
        let keys = |parts: Vec<&Shbin>| parts.iter().map(|part| part.key()).collect::<Vec<_>>();
        assert_eq!(joined(&memory, &table, &found).map(keys), Some(vec![found[0].key(), found[1].key()]));
        table[17] = 5;
        assert!(joined(&memory, &table, &found).is_none());
        assert!(joined(&memory[1..], &table, &found).is_none());
    }

    #[test]
    fn a_word_is_found_anywhere() {
        let mut data = vec![0u8; 3 * 4096 + 7];
        for at in [0, 5, 4094, 4096, 8191, 3 * 4096 + 3] {
            data[at..at + 4].copy_from_slice(b"DVLB");
            assert_eq!(word_at(&data, 0, *b"DVLB", 1), Some(at));
            assert_eq!(word_at(&data, 0, *b"DVLB", 4), (at % 4 == 0).then_some(at));
            assert_eq!(word_at(&data, at + 1, *b"DVLB", 1), None);
            data[at..at + 4].fill(0);
        }
        assert_eq!(word_at(b"DVL", 0, *b"DVLB", 1), None);
    }

    #[test]
    fn packed_files_unpack() {
        // Level-5's four ways, each four bytes over
        assert_eq!(level5(&[&(4u32 << 3).to_le_bytes()[..], b"abcd"].concat()).unwrap(), b"abcd");
        assert_eq!(level5(&[&(8u32 << 3 | 1).to_le_bytes()[..], &[0x40, b'a', 0x40, 0x00]].concat()).unwrap(), b"aaaaaaaa");
        assert_eq!(level5(&[&(6u32 << 3 | 4).to_le_bytes()[..], &[0x81, b'a', 0x01, b'b', b'c']].concat()).unwrap(), b"aaaabc");
        // a tree of two leaves, a for 0 and b for 1
        assert_eq!(level5(&[&(4u32 << 3 | 3).to_le_bytes()[..], &[1, 0xC0, b'a', b'b'], &0x6000_0000u32.to_le_bytes()].concat()).unwrap(), b"abba");
        assert!(level5(&[0xFF; 8]).is_none());
        // QuickLZ: a literal, a match of eleven one back, ten literals
        let mut packed = vec![0x4F, 0, 0, 0, 0];
        packed.extend(22u32.to_le_bytes());
        packed.extend(0x8000_0002u32.to_le_bytes());
        packed.push(b'a');
        packed.extend(((1u32 << 6 | 8 << 2 | 2) as u16).to_le_bytes());
        packed.extend(b"0123456789");
        assert_eq!(quicklz(&packed).unwrap(), b"aaaaaaaaaaaa0123456789");
        assert!(quicklz(&packed[..14]).is_none());
    }

    #[test]
    fn a_run_s_switches_stay_with_its_lines() {
        let shbin = |code: Vec<u32>| Shbin { source: String::new(), code, descriptors: vec![7], entries: Vec::new() };
        let mut found = [shbin(vec![1, 2]), shbin(vec![1, 2, 3])];
        found[0].entries.push(Entry { geometry: false, main: 3, end: 2, outmap: outmap(&[(0, 0, 0xF), (2, 1, 0x7)]) });
        assert_eq!(semantics(found[0].entries[0].outmap).unwrap()[..9], [0, 1, 2, 3, 4, 5, 6, u32::MAX, u32::MAX]);
        let listed = semantics(found[0].entries[0].outmap).unwrap().map(|at| format!("{at:x}")).join(":");
        let dir = std::env::temp_dir().join(format!("pn-learn-switches-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("shaders.txt.vertex")).unwrap();
        let pica = |code: &[u32], descriptors: &[u32]| {
            let mut words = vec![0u32; 4096 + 128];
            words[..code.len()].copy_from_slice(code);
            words[4096..4096 + descriptors.len()].copy_from_slice(descriptors);
            words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()
        };
        std::fs::write(dir.join("shaders.txt.vertex").join("00000000000000ab.pica"), pica(&[1, 2, 3], &[7])).unwrap();
        std::fs::write(dir.join("shaders.txt.vertex").join("00000000000000ef.pica"), pica(&[11, 12, 13, 14, 15, 16, 17, 18, 19], &[21, 22, 23, 24])).unwrap();
        // by the binary in memory, by the one the title uploaded, by where
        // its words are, and one whose switches are no number
        let uploaded = format!("12:3:{listed}:{:x}:s2", found[0].key());
        // one that starts where its binary lists no shader, and one drawn
        // with an output map of the title's own
        let elsewhere = format!("12:4:{}:{:x}:s2", ["0"; 24].join(":"), found[0].key());
        let mapped = format!("12:3:{}:{:x}:s2", ["1"; 24].join(":"), found[0].key());
        std::fs::write(dir.join("shaders.txt"), format!("zakuro-gles 5\nab:1c:0:1:s5 1 c0=a\n{uploaded} 1 c0=9\n{elsewhere} 1 c0=9\n{mapped} 1 c0=9\nef:4:5:6:s1F 3 c0=b\nab:1c:0:1:sz 1 c0=8\n")).unwrap();
        let file: Vec<u8> = [0u32, 0, 11, 12, 13, 14, 15, 16, 17, 18, 19, 99, 21, 22, 23, 24, 98].iter().flat_map(|w| w.to_le_bytes()).collect();
        let (lines, unknown) = crate::precache::learn(&|walk| walk(&file, "code"), &found, &dir.join("shaders.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unknown, 0);
        let raw = crate::precache::raw_key(&[11, 12, 13, 14, 15, 16, 17, 18, 19], &[21, 22, 23, 24]);
        let mut expected = vec![format!("{:016x}:1c:s5 1 c0=a", found[1].key()), format!("{:016x}:3:s2 1 c0=9", found[0].key()), format!("{:016x}:4:{}:s2 1 c0=9", found[0].key(), ["0"; 24].join(":")), format!("{:016x}:3:{}:s2 1 c0=9", found[0].key(), ["1"; 24].join(":")), format!("r{raw:016x}@code@8+9@30+4:4:5:6:s1f 3 c0=b")];
        expected.sort();
        assert_eq!(lines.into_iter().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_narc_gives_its_files() {
        // two files, "ab" and "cde", after a name table with nothing in it
        let mut data = b"NARC\xFE\xFF\x00\x01\0\0\0\0\x10\0\x03\0".to_vec();
        data.extend(b"BTAF\x1C\0\0\0\x02\0\0\0");
        data.extend([0u32, 2, 2, 5].iter().flat_map(|word| word.to_le_bytes()));
        data.extend(b"BTNF\x08\0\0\0GMIF\x0D\0\0\0abcde");
        let image = data.len() - 5;
        assert_eq!(narc(&data), Some(vec![(image, image + 2), (image + 2, image + 5)]));
    }

    #[test]
    fn a_large_file_s_zlib_streams_are_files_of_their_own() {
        // two streams in padding, the second with a shader binary's magic
        let mut data = vec![0xCC; PACK];
        let (one, two) = (miniz_oxide::deflate::compress_to_vec_zlib(b"first file", 6), miniz_oxide::deflate::compress_to_vec_zlib(b"DVLB and more", 6));
        data[0x40..0x40 + one.len()].copy_from_slice(&one);
        data[0x1000..0x1000 + two.len()].copy_from_slice(&two);
        let mut seen = Vec::new();
        visit(&data, "/dt", &mut |file, source| seen.push((source.to_owned(), file.to_vec())), 0);
        assert_eq!(seen, [("/dt@40".to_owned(), b"first file".to_vec()), ("/dt@1000".to_owned(), b"DVLB and more".to_vec())]);
        // as big as the room tried first, bigger, and too big
        for size in [MEMBER >> 10, (MEMBER >> 10) + 1, 3 << 20, MEMBER, MEMBER + 1] {
            let stream = miniz_oxide::deflate::compress_to_vec_zlib(&vec![7; size], 1);
            data[0x1000..0x1000 + stream.len()].copy_from_slice(&stream);
            let mut seen = Vec::new();
            visit(&data, "/dt", &mut |file, _| seen.push(file.len()), 0);
            assert_eq!(seen, [&[10][..], &[size][..(size <= MEMBER) as usize]].concat());
        }
        // smaller, the file as it is
        let mut seen = Vec::new();
        visit(&data[..PACK - 1], "/dt", &mut |_, source| seen.push(source.to_owned()), 0);
        assert_eq!(seen, ["/dt"]);
    }

    /// several cores' shares of a large file are what one finds in it, in its
    /// order, with or without streams, and of an archive.
    #[test]
    fn a_large_file_is_shared_out_whole() {
        let mut streams = vec![0xCC; 3 * BLOCK + 40];
        for (n, at) in [0x40, BLOCK - 8, BLOCK + 40, 3 * BLOCK].into_iter().enumerate() {
            let stream = miniz_oxide::deflate::compress_to_vec_zlib(format!("file {n}, long").as_bytes(), 6);
            streams[at..at + stream.len()].copy_from_slice(&stream);
        }
        let mut narc = b"NARC\xFE\xFF\x00\x01\0\0\0\0\x10\0\x03\0BTAF\x1C\0\0\0\x02\0\0\0".to_vec();
        narc.extend([0u32, 14, 14, 29].into_iter().flat_map(u32::to_le_bytes));
        narc.extend(b"BTNF\x08\0\0\0GMIF\x25\0\0\0the first filethe second file");
        for (name, data) in [("/dt", &streams), ("/none", &vec![0xCC; 2 * BLOCK]), ("/a/0", &narc)] {
            let mut one = Vec::new();
            let mut take = |file: &[u8], source: &str| one.push((source.to_owned(), file.to_vec()));
            // as one of that size is gone over by itself
            if members(data).is_some() || !packed(data, 0..data.len() - 1, name, &mut take, 0) {
                visit(data, name, &mut take, 0);
            }
            let next = AtomicUsize::new(0);
            let shares: Vec<_> = std::thread::scope(|scope| {
                let work = || {
                    let mut share = Share::new(&next, next.fetch_add(1, Relaxed), &|_| true);
                    let mut taken = Vec::new();
                    let whole = share.parts(data, name, &mut |file, source, at| taken.push((at, source.to_owned(), file.to_vec())));
                    (taken, whole, share.streams.len())
                };
                let cores: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
                cores.into_iter().map(|core| core.join().unwrap()).collect()
            });
            let whole: Vec<usize> = shares.iter().filter_map(|(_, whole, _)| *whole).collect();
            let some = shares.iter().any(|(.., streams)| *streams > 0);
            let mut taken: Vec<_> = shares.into_iter().flat_map(|(taken, ..)| taken).collect();
            if !some {
                taken.extend(whole.iter().map(|&at| (at, name.to_owned(), data.clone())));
            }
            taken.sort();
            assert_eq!(whole.len(), members(data).is_none() as usize, "{name}");
            assert_eq!(taken.into_iter().map(|(_, source, file)| (source, file)).collect::<Vec<_>>(), one, "{name}");
            assert_eq!(one.len(), [4, 1, 2][["/dt", "/none", "/a/0"].iter().position(|&each| each == name).unwrap()], "{name}");
        }
    }

    #[test]
    fn lz11_unpacks_literals_and_copies() {
        // "abcabcabc": three literals, then a copy of six from three back
        let packed = [0x11, 9, 0, 0, 0b0001_0000, b'a', b'b', b'c', 0x50, 0x02];
        assert_eq!(lz11(&packed).as_deref(), Some(&b"abcabcabc"[..]));
    }
}

/// the title's shader binaries said one a line, and with a folder each
/// one's words written there with an index and the vertex list, and with
/// lists the shaders its models need to precache.
pub fn extract(rom: &std::path::Path, dir: Option<&std::path::Path>, precache: Option<&[&std::path::Path]>, say: &dyn Fn(String)) -> Result<(), String> {
    let title = Title::load(rom).map_err(|e| format!("{}: {e}", rom.display()))?;
    // the models with the binaries, when there is a list to make of them
    let (found, models) = if precache.is_some() { crate::precache::search(&title) } else { (find(&title), Default::default()) };
    let mut index = String::new();
    for (n, shbin) in found.iter().enumerate() {
        let entries: Vec<String> = shbin.entries.iter().map(|e| format!("{}{:x}-{:x}", if e.geometry { "g" } else { "v" }, e.main, e.end)).collect();
        say(format!("{n:4} {:5} words {:3} descriptors {} {}", shbin.code.len(), shbin.descriptors.len(), entries.join(","), shbin.source));
        index += &format!("{n}\t{}\t{}\t{}\n", shbin.code.len(), entries.join(","), shbin.source);
        if let Some(dir) = dir {
            let words: Vec<u8> = shbin.code.iter().chain(&shbin.descriptors).flat_map(|w| w.to_le_bytes()).collect();
            let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(format!("{n}.bin")), words));
        }
    }
    if let Some(dir) = dir {
        let _ = std::fs::write(dir.join("index.tsv"), index);
        match write_vertex_list(&found, dir) {
            Ok(0) => say("no vertex shaders to list".to_owned()),
            Ok(count) => say(format!("{count} vertex shaders listed in {}", dir.join("vertex.txt").display())),
            Err(error) => say(format!("could not write the vertex list: {error}")),
        }
        if let Some(lists) = precache {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::precache::write(&title, &found, models, dir, lists))) {
                Ok(Ok(0)) => say("no shaders to precache, they get built as the game needs them".to_owned()),
                Ok(Ok(count)) => say(format!("{count} shaders to precache listed in {}", dir.join("precache.txt").display())),
                Ok(Err(error)) => say(format!("could not write the precache list, the shaders get built as the game needs them: {error}")),
                Err(_) => say("could not work out the shaders to precache, they get built as the game needs them".to_owned()),
            }
        } else {
            // empty, for the engine to leave its own lists out too
            let _ = std::fs::write(dir.join("precache.txt"), "pocket-native precache 1\n");
        }
    }
    say(format!("{} shader binaries, {} shaders", found.len(), found.iter().map(|s| s.entries.len()).sum::<usize>()));
    Ok(())
}
