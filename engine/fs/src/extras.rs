//! updates, DLC and mods found beside a game's ROM: in its folder and in the
//! folders in that, a mod as a folder or a .zip, for the kit to show under
//! the game and build with the ones picked.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::{Cia, NcchHeader, Title};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// a game's update, at its title version.
    Update { version: u16 },
    /// its DLC, a .cia.
    Dlc { version: u16 },
    Mod,
}

#[derive(Debug, Clone)]
pub struct Extra {
    pub kind: Kind,
    /// the update's or DLC's file, or the mod's folder or .zip.
    pub path: PathBuf,
    /// where the mod is inside its folder or .zip, "" at the top.
    pub inner: String,
    pub name: String,
    /// the games it is for, more than one when only its file names said.
    pub games: Vec<u64>,
    /// found by a title id, not by matching file names.
    pub by_id: bool,
    /// its files are the RomFS's own, with no romfs folder around them.
    pub loose: bool,
}

impl Extra {
    /// whether it starts ticked: an update or DLC, never a mod.
    pub fn ticked(&self) -> bool {
        self.kind != Kind::Mod && self.by_id
    }

    /// a title version as the console's title list shows it, v2.2.0: a
    /// game's own version number isn't in it.
    pub fn version_text(version: u16) -> String {
        format!("v{}.{}.{}", version >> 10, version >> 4 & 0x3F, version & 0xF)
    }
}

/// the picks for a build as lines of text, a game's id, then what, the
/// file and where in it, and the name, between tabs.
pub fn lines(picks: &[(u64, &Extra)]) -> String {
    picks
        .iter()
        .map(|(game, extra)| {
            let kind = match extra.kind {
                Kind::Update { version } => format!("update {version}"),
                Kind::Dlc { version } => format!("dlc {version}"),
                Kind::Mod if extra.loose => "romfs".to_owned(),
                Kind::Mod => "mod".to_owned(),
            };
            format!("{game:016X}\t{kind}\t{}\t{}\t{}\n", extra.path.display(), extra.inner, extra.name)
        })
        .collect()
}

/// the picks lines gave.
pub fn from_lines(text: &str) -> Vec<Extra> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let (game, kind, path, inner, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            let (kind, loose) = match kind.split_once(' ') {
                Some(("update", version)) => (Kind::Update { version: version.parse().ok()? }, false),
                Some(("dlc", version)) => (Kind::Dlc { version: version.parse().ok()? }, false),
                _ if kind == "mod" => (Kind::Mod, false),
                _ if kind == "romfs" => (Kind::Mod, true),
                _ => return None,
            };
            Some(Extra { kind, path: path.into(), inner: inner.into(), name: name.into(), games: vec![u64::from_str_radix(game, 16).ok()?], by_id: true, loose })
        })
        .collect()
}

/// folders a kit or a console card keeps its own things in, never a mod.
const SKIPPED: [&str; 4] = ["pocket native", "pocket-native", ".work", "toolchain"];

/// the game a title id is the game, update or DLC of.
fn game_of(id: u64) -> Option<u64> {
    matches!(id >> 32, 0x0004_0000 | 0x0004_000E | 0x0004_008C).then_some(id & 0xFFFF_FFFF | 0x0004_0000_0000_0000)
}

fn hex_id(name: &str) -> Option<u64> {
    (name.len() == 16).then(|| u64::from_str_radix(name, 16).ok()).flatten().and_then(game_of)
}

/// the title id and version of a ROM file, a .cia, card image or .cxi.
pub fn title_of(path: &Path) -> Option<(u64, u16)> {
    let mut file = std::fs::File::open(path).ok()?;
    // the header, certificates and ticket come first, a CIA's TMD in the
    // first 16 KiB in every CIA there is
    let mut head = Vec::new();
    (&mut file).take(0x4000).read_to_end(&mut head).ok()?;
    let ncch = |file: &mut std::fs::File, at: u64| -> Option<(u64, u16)> {
        let mut header = vec![0u8; 0x200];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut header).ok()?;
        let header = NcchHeader::parse(&header).ok()?;
        Some((header.program_id, header.version))
    };
    match head.get(0x100..0x104)? {
        b"NCSD" => {
            let at = u32::from_le_bytes(head[0x120..0x124].try_into().ok()?) as u64 * 0x200;
            let (id, version) = ncch(&mut file, at)?;
            // the title version, where whoever made the image put it
            let title = head.get(0x310..0x312).filter(|_| at >= 0x400).map_or(0, |bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
            Some((id, if title != 0 { title } else { version }))
        }
        b"NCCH" => ncch(&mut file, 0),
        _ if Cia::detect(&head) => Cia::title(&head).ok(),
        _ => None,
    }
}

/// the updates and mods in the folders the games' ROMs are in and the
/// folders in those, for the games given as their title id and ROM.
pub fn scan(games: &[(u64, PathBuf)]) -> Vec<Extra> {
    scan_in(Tree::Disk, games)
}

/// the folders and files a scan reads where it can't read the disk, as
/// Android's picked folders: each by its path, a file with what opens it if
/// it can be opened.
pub struct Listing {
    children: BTreeMap<PathBuf, Vec<PathBuf>>,
    files: HashMap<PathBuf, Option<PathBuf>>,
}

impl Listing {
    /// the entries, a folder with no opener, a file with one or none.
    pub fn new(entries: impl IntoIterator<Item = (PathBuf, bool, Option<PathBuf>)>) -> Listing {
        let mut listing = Listing { children: BTreeMap::new(), files: HashMap::new() };
        for (path, folder, opener) in entries {
            if let Some(parent) = path.parent() {
                listing.children.entry(parent.to_path_buf()).or_default().push(path.clone());
            }
            if folder {
                listing.children.entry(path).or_default();
            } else {
                listing.files.insert(path, opener);
            }
        }
        listing.children.values_mut().for_each(|children| children.sort());
        listing
    }
}

/// a scan of a listing, the games by their paths in it.
pub fn scan_listed(games: &[(u64, PathBuf)], listing: &Listing) -> Vec<Extra> {
    scan_in(Tree::Listed(listing), games)
}

#[derive(Clone, Copy)]
enum Tree<'a> {
    Disk,
    Listed(&'a Listing),
}

impl Tree<'_> {
    fn children(self, dir: &Path) -> Vec<PathBuf> {
        match self {
            Tree::Disk => {
                let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).map(|read| read.flatten().map(|entry| entry.path()).collect()).unwrap_or_default();
                entries.sort();
                entries
            }
            Tree::Listed(listing) => listing.children.get(dir).cloned().unwrap_or_default(),
        }
    }

    fn is_dir(self, path: &Path) -> bool {
        match self {
            Tree::Disk => path.is_dir(),
            Tree::Listed(listing) => listing.children.contains_key(path),
        }
    }

    /// a path a file reads from.
    fn open(self, path: &Path) -> Option<PathBuf> {
        match self {
            Tree::Disk => Some(path.to_path_buf()),
            Tree::Listed(listing) => listing.files.get(path).cloned().flatten(),
        }
    }
}

fn scan_in(tree: Tree, games: &[(u64, PathBuf)]) -> Vec<Extra> {
    let mut folders: Vec<PathBuf> = games.iter().filter_map(|(_, rom)| rom.parent().map(Path::to_path_buf)).collect();
    folders.sort();
    folders.dedup();
    let roms: HashSet<PathBuf> = games.iter().map(|(_, rom)| rom.clone()).collect();
    let ids: HashSet<u64> = games.iter().map(|(id, _)| *id).collect();
    let mut found = Vec::new();
    for folder in &folders {
        for entry in tree.children(folder) {
            look(tree, &entry, &roms, &mut found, true);
        }
    }
    // a mod without a title id goes under each game whose files it fits,
    // one with only the game's files from where they line up with its
    let names: Vec<(u64, Names)> = match found.iter().any(|extra| !extra.by_id) {
        true => games.iter().filter_map(|(id, rom)| Some((*id, Names::of(&tree.open(rom)?)?))).collect(),
        false => Vec::new(),
    };
    let mut placed = Vec::new();
    for mut extra in found {
        if extra.by_id {
            placed.push(extra);
        } else if extra.loose {
            let files = if tree.is_dir(&extra.path) { walk(tree, &extra.path) } else { tree.open(&extra.path).and_then(|path| zip_names(&path)).unwrap_or_default() };
            let lined = line_up(&files, &names);
            let many = lined.len() > 1;
            for (inner, games) in lined {
                let part = inner.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
                let name = if many { format!("{} / {part}", extra.name) } else { extra.name.clone() };
                placed.push(Extra { inner, name, games, ..extra.clone() });
            }
        } else {
            let files = romfs_files(tree, &extra.path, &extra.inner);
            extra.games.extend(names.iter().filter(|(_, game)| game.fits(&files)).map(|(id, _)| *id));
            placed.push(extra);
        }
    }
    placed.retain(|extra| extra.games.iter().any(|id| ids.contains(id)));
    placed.sort_by(|a, b| (&a.path, &a.inner).cmp(&(&b.path, &b.inner)));
    placed.dedup_by(|a, b| (&a.path, &a.inner) == (&b.path, &b.inner));
    placed
}

/// where in a mod's files, at the top or up to three folders down, they
/// are a game's RomFS's, the shallowest, with the games they fit.
fn line_up(files: &[String], names: &[(u64, Names)]) -> Vec<(String, Vec<u64>)> {
    if files.len() > 50_000 || names.is_empty() {
        return Vec::new();
    }
    let mut prefixes: Vec<String> = vec![String::new()];
    let mut seen = HashSet::new();
    for file in files {
        let parts: Vec<&str> = file.split('/').collect();
        for depth in 1..parts.len().min(4) {
            let prefix: String = parts[..depth].iter().map(|part| format!("{part}/")).collect();
            if seen.insert(prefix.to_ascii_lowercase()) {
                prefixes.push(prefix);
            }
        }
    }
    prefixes.sort_by_key(|prefix| (prefix.matches('/').count(), prefix.clone()));
    let lower: Vec<String> = files.iter().map(|file| file.to_ascii_lowercase()).collect();
    let mut found: Vec<(String, Vec<u64>)> = Vec::new();
    for prefix in prefixes {
        let key = prefix.to_ascii_lowercase();
        if found.iter().any(|(kept, _)| key.starts_with(&kept.to_ascii_lowercase())) {
            continue;
        }
        let under: Vec<String> = lower.iter().filter_map(|file| file.strip_prefix(&key)).map(str::to_owned).collect();
        let games: Vec<u64> = names.iter().filter(|(_, game)| game.fits(&under)).map(|(id, _)| *id).collect();
        if !games.is_empty() {
            found.push((prefix, games));
        }
    }
    found
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// what an entry of a ROM folder is: an update, a mod, or at the top a
/// folder of those.
fn look(tree: Tree, path: &Path, roms: &HashSet<PathBuf>, found: &mut Vec<Extra>, top: bool) {
    let name = name_of(path);
    let lower = name.to_ascii_lowercase();
    if tree.is_dir(path) {
        if SKIPPED.contains(&lower.as_str()) {
            return;
        }
        let files = walk(tree, path);
        let roots = roots(&files);
        // a mod's own folder, or a Luma layout under a title id; else, at
        // the top, a folder of mods and updates, as mods/ or updates/
        let own = |root: &str| {
            let first = root.split('/').next().unwrap_or_default().to_ascii_lowercase();
            root.is_empty() || first == "luma" || first == "titles" || hex_id(&first).is_some()
        };
        if roots.iter().any(|(root, _)| own(root)) {
            push_mods(path, &name, &roots, found);
        } else if top {
            // the mods in it with a romfs folder each, else the whole of it
            // lined up with the games; the .zips and updates in it either way
            for child in tree.children(path) {
                if !roots.is_empty() || !tree.is_dir(&child) {
                    look(tree, &child, roms, found, false);
                }
            }
            if roots.is_empty() {
                found.push(loose(path, &name));
            }
        } else if roots.is_empty() {
            found.push(loose(path, &name));
        } else {
            push_mods(path, &name, &roots, found);
        }
    } else if lower.ends_with(".zip") {
        if let Some(files) = tree.open(path).and_then(|opened| zip_names(&opened)) {
            let stem = name[..name.len() - 4].to_owned();
            match roots(&files) {
                roots if roots.is_empty() => found.push(loose(path, &stem)),
                roots => push_mods(path, &stem, &roots, found),
            }
        }
    } else if [".cia", ".3ds", ".cci", ".cxi"].iter().any(|ext| lower.ends_with(ext)) && !roms.contains(path) {
        let Some((id, version)) = tree.open(path).and_then(|opened| title_of(&opened)) else { return };
        let kind = match id >> 32 {
            0x0004_000E => Some((Kind::Update { version }, "Update")),
            // a game opens its DLC by the numbers of its contents, which
            // only the .cia has
            0x0004_008C if lower.ends_with(".cia") => Some((Kind::Dlc { version }, "DLC")),
            _ => None,
        };
        if let Some((kind, what)) = kind {
            found.push(Extra {
                kind,
                path: path.to_path_buf(),
                inner: String::new(),
                name: format!("{what} {}", Extra::version_text(version)),
                games: game_of(id).into_iter().collect(),
                by_id: true,
                loose: false,
            });
        }
    }
}

/// a folder or .zip with no romfs folder in it, which may be a game's
/// files as they are.
fn loose(path: &Path, name: &str) -> Extra {
    Extra { kind: Kind::Mod, path: path.to_path_buf(), inner: String::new(), name: name.to_owned(), games: Vec::new(), by_id: false, loose: true }
}

fn push_mods(path: &Path, name: &str, roots: &[(String, Option<u64>)], found: &mut Vec<Extra>) {
    for (root, id) in roots {
        let inner = root.trim_end_matches('/');
        // a mod in more than one form, one a version of the game say, by
        // the folder each is in
        let shown = match inner.rsplit('/').find(|part| hex_id(part).is_none() && !["luma", "titles"].contains(&part.to_ascii_lowercase().as_str())) {
            Some(part) if roots.len() > 1 => format!("{name} / {part}"),
            _ => name.to_owned(),
        };
        found.push(Extra { kind: Kind::Mod, path: path.to_path_buf(), inner: root.clone(), name: shown, games: id.iter().copied().collect(), by_id: id.is_some(), loose: false });
    }
}

/// a folder's files, by their paths in it with / between, 8 deep at most
/// and no more than a mod has.
fn walk(tree: Tree, dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut level = vec![(dir.to_path_buf(), String::new())];
    for _ in 0..8 {
        let mut next = Vec::new();
        for (dir, prefix) in level {
            for child in tree.children(&dir) {
                let path = format!("{prefix}{}", name_of(&child));
                if tree.is_dir(&child) {
                    next.push((child, format!("{path}/")));
                } else {
                    files.push(path);
                }
                if files.len() > 200_000 {
                    return files;
                }
            }
        }
        level = next;
    }
    files
}

/// where in a set of files mods start, each with the title id it is under:
/// the folders a romfs or exefs folder or a code patch is in, the shallowest.
fn roots(files: &[String]) -> Vec<(String, Option<u64>)> {
    let mut roots: Vec<String> = Vec::new();
    for file in files {
        let lower = file.to_ascii_lowercase();
        let parts: Vec<&str> = lower.split('/').collect();
        let at = parts.iter().enumerate().position(|(i, part)| {
            let last = i + 1 == parts.len();
            (!last && ["romfs", "exefs"].contains(part)) || (last && ["code.ips", "code.bps", "code.bin"].contains(part))
        });
        if let Some(at) = at {
            let root: String = file.split('/').take(at).map(|part| format!("{part}/")).collect();
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    roots.sort_by_key(|root| root.len());
    let mut kept: Vec<String> = Vec::new();
    for root in roots {
        if !kept.iter().any(|shallow| root.starts_with(shallow.as_str())) {
            kept.push(root);
        }
    }
    kept.sort();
    kept.into_iter().map(|root| {
        let id = root.split('/').filter_map(hex_id).last();
        (root, id)
    }).collect()
}

/// a mod's RomFS files, lowercased, by their paths in its romfs folder.
fn romfs_files(tree: Tree, path: &Path, inner: &str) -> Vec<String> {
    let prefix = format!("{}romfs/", inner.to_ascii_lowercase());
    let all = if tree.is_dir(path) { walk(tree, path) } else { tree.open(path).and_then(|opened| zip_names(&opened)).unwrap_or_default() };
    all.iter().map(|file| file.to_ascii_lowercase()).filter_map(|file| file.strip_prefix(&prefix).map(str::to_owned)).filter(|file| !file.is_empty()).collect()
}

/// a game's RomFS by its files' and folders' paths, lowercased.
struct Names {
    files: HashSet<String>,
    dirs: HashSet<String>,
}

impl Names {
    fn of(rom: &Path) -> Option<Names> {
        let title = Title::load(rom).ok()?;
        let romfs = title.romfs.as_ref()?;
        let (mut files, mut dirs) = (HashSet::new(), HashSet::new());
        let mut level = vec![(romfs.root().ok()?, String::new())];
        dirs.insert(String::new());
        while let Some((dir, prefix)) = level.pop() {
            for (_, file) in romfs.files(&dir) {
                files.insert(format!("{prefix}{}", file.name.to_lowercase()));
            }
            for (_, sub) in romfs.subdirs(&dir) {
                let path = format!("{prefix}{}/", sub.name.to_lowercase());
                dirs.insert(path.clone());
                level.push((sub, path));
            }
        }
        Some(Names { files, dirs })
    }

    /// whether a mod's files go in this game: one at least over a file of
    /// its, and half in folders it has, the rest an update's say.
    fn fits(&self, files: &[String]) -> bool {
        let folder = |file: &str| file.rfind('/').map_or(String::new(), |at| file[..=at].to_owned());
        let placed = files.iter().filter(|file| self.dirs.contains(&folder(file))).count();
        !files.is_empty() && files.iter().any(|file| self.files.contains(file)) && placed * 2 >= files.len()
    }
}

/// a .zip's entries: their names, the method, sizes and where each starts.
struct ZipEntry {
    name: String,
    method: u16,
    packed: u64,
    size: u64,
    at: u64,
}

fn zip_entries(path: &Path) -> Option<Vec<ZipEntry>> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    // the end of central directory record, in the last 64 KiB with its comment
    let tail_len = len.min(0x10000 + 22);
    let mut tail = vec![0u8; tail_len as usize];
    file.seek(SeekFrom::Start(len - tail_len)).ok()?;
    file.read_exact(&mut tail).ok()?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..i + 4] == [0x50, 0x4B, 0x05, 0x06])?;
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (mut count, mut size, mut offset) = (u16_at(&tail, end + 10) as u64, u32_at(&tail, end + 12) as u64, u32_at(&tail, end + 16) as u64);
    // a zip64 one past 65535 entries or 4 GiB, its locator just before
    if (count == 0xFFFF || offset == 0xFFFF_FFFF) && end >= 20 && tail[end - 20..end - 16] == [0x50, 0x4B, 0x06, 0x07] {
        let mut record = vec![0u8; 56];
        file.seek(SeekFrom::Start(u64_at(&tail, end - 12))).ok()?;
        file.read_exact(&mut record).ok()?;
        if record[..4] != [0x50, 0x4B, 0x06, 0x06] {
            return None;
        }
        (count, size, offset) = (u64_at(&record, 32), u64_at(&record, 40), u64_at(&record, 48));
    }
    if size > 256 << 20 {
        return None;
    }
    let mut directory = vec![0u8; size as usize];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut directory).ok()?;
    let mut entries = Vec::new();
    let mut i = 0usize;
    for _ in 0..count {
        if directory.get(i..i + 46)?[..4] != [0x50, 0x4B, 0x01, 0x02] {
            return None;
        }
        let (name_len, extra_len, comment_len) = (u16_at(&directory, i + 28) as usize, u16_at(&directory, i + 30) as usize, u16_at(&directory, i + 32) as usize);
        let name = String::from_utf8_lossy(directory.get(i + 46..i + 46 + name_len)?).replace('\\', "/");
        let (mut packed, mut size, mut at) = (u32_at(&directory, i + 20) as u64, u32_at(&directory, i + 24) as u64, u32_at(&directory, i + 42) as u64);
        // zip64 sizes and offset in the extra field, the ones that overflowed
        let mut extra = directory.get(i + 46 + name_len..i + 46 + name_len + extra_len)?;
        while extra.len() >= 4 {
            let (tag, length) = (u16_at(extra, 0), u16_at(extra, 2) as usize);
            let body = extra.get(4..4 + length)?;
            if tag == 1 {
                let mut values = body.chunks_exact(8).map(|chunk| u64_at(chunk, 0));
                for field in [&mut size, &mut packed, &mut at] {
                    if *field == 0xFFFF_FFFF {
                        *field = values.next()?;
                    }
                }
            }
            extra = &extra[4 + length..];
        }
        entries.push(ZipEntry { name, method: u16_at(&directory, i + 10), packed, size, at });
        i += 46 + name_len + extra_len + comment_len;
    }
    Some(entries)
}

/// a .zip's files by their paths in it.
fn zip_names(path: &Path) -> Option<Vec<String>> {
    Some(zip_entries(path)?.into_iter().filter(|entry| !entry.name.ends_with('/')).map(|entry| entry.name).collect())
}

/// a mod put into a folder: a folder's copied, a .zip's unpacked, from
/// where the mod is in it.
pub fn install(extra: &Extra, into: &Path) -> Result<(), String> {
    let fail = |what: &dyn std::fmt::Display| format!("{}: {what}", extra.path.display());
    let into = &if extra.loose { into.join("romfs") } else { into.to_path_buf() };
    std::fs::create_dir_all(into).map_err(|e| fail(&e))?;
    if extra.path.is_dir() {
        let from = extra.path.join(&extra.inner);
        for file in walk(Tree::Disk, &from) {
            let to = into.join(&file);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| fail(&e))?;
            }
            std::fs::copy(from.join(&file), &to).map_err(|e| fail(&e))?;
        }
        return Ok(());
    }
    let entries = zip_entries(&extra.path).ok_or_else(|| fail(&"not a zip this can read"))?;
    let mut file = std::fs::File::open(&extra.path).map_err(|e| fail(&e))?;
    let lower = extra.inner.to_ascii_lowercase();
    for entry in entries.iter().filter(|entry| !entry.name.ends_with('/')) {
        let Some(inside) = entry.name.get(lower.len()..).filter(|_| entry.name.to_ascii_lowercase().starts_with(&lower)) else { continue };
        // nothing out of the folder it goes in
        if inside.split('/').any(|part| part == ".." || part.contains(':')) || inside.starts_with('/') {
            return Err(fail(&format!("{} points out of the folder", entry.name)));
        }
        let mut local = [0u8; 30];
        file.seek(SeekFrom::Start(entry.at)).and_then(|_| file.read_exact(&mut local)).map_err(|e| fail(&e))?;
        let skip = 30 + u16::from_le_bytes([local[26], local[27]]) as u64 + u16::from_le_bytes([local[28], local[29]]) as u64;
        let mut packed = vec![0u8; entry.packed as usize];
        file.seek(SeekFrom::Start(entry.at + skip)).and_then(|_| file.read_exact(&mut packed)).map_err(|e| fail(&e))?;
        let data = match entry.method {
            0 => packed,
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, entry.size as usize).map_err(|_| fail(&format!("{} won't unpack", entry.name)))?,
            other => return Err(fail(&format!("{} is packed in a way this can't unpack ({other})", entry.name))),
        };
        let to = into.join(inside);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| fail(&e))?;
        }
        std::fs::write(&to, &data).map_err(|e| fail(&e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> Vec<String> {
        list.iter().map(|file| file.to_string()).collect()
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pn-extras-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// a .zip of stored files.
    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, data) in entries {
            let at = out.len() as u32;
            let sizes = [(data.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes()].concat();
            out.extend(b"PK\x03\x04");
            out.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend(&sizes);
            out.extend((name.len() as u16).to_le_bytes());
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(*data);
            central.extend(b"PK\x01\x02");
            central.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend(&sizes);
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0; 12]);
            central.extend(at.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend(&central);
        out.extend(b"PK\x05\x06");
        out.extend([0; 4]);
        out.extend([(entries.len() as u16).to_le_bytes(), (entries.len() as u16).to_le_bytes()].concat());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        put(path, &out);
    }

    /// a card image whose partition is title id at version, headers only.
    fn card(path: &Path, id: u64, version: u16) {
        let mut image = vec![0u8; 0x400];
        image[0x100..0x104].copy_from_slice(b"NCSD");
        image[0x120] = 1;
        image[0x300..0x304].copy_from_slice(b"NCCH");
        image[0x312..0x314].copy_from_slice(&version.to_le_bytes());
        image[0x318..0x320].copy_from_slice(&id.to_le_bytes());
        put(path, &image);
    }

    #[test]
    fn mods_start_where_their_romfs_or_patch_is() {
        assert_eq!(roots(&files(&["romfs/a.bin", "romfs/b/c.bin", "readme.txt"])), vec![(String::new(), None)]);
        let luma = roots(&files(&["Mod/luma/titles/0004000000030800/romfs/x", "Mod/luma/titles/0004000000030800/code.ips"]));
        assert_eq!(luma, vec![("Mod/luma/titles/0004000000030800/".to_owned(), Some(0x0004_0000_0003_0800))]);
        assert_eq!(roots(&files(&["v1.0/romfs/x", "v1.2/exefs/code.ips"])).len(), 2);
        assert_eq!(roots(&files(&["romfs/romfs/x"])).len(), 1);
        assert!(roots(&files(&["notes/readme.txt"])).is_empty());
    }

    #[test]
    fn a_rom_folder_shows_its_updates_and_mods() {
        let dir = folder("scan");
        let mk7 = 0x0004_0000_0003_0800u64;
        card(&dir.join("Mario Kart 7.3ds"), mk7, 0);
        card(&dir.join("updates/mk7 v1.2.3ds"), 0x0004_000E_0003_0800, 0x0820);
        card(&dir.join("updates/another game.3ds"), 0x0004_000E_0005_5D00, 0x0400);
        put(&dir.join("mods/MKW3DS/luma/titles/0004000000030800/romfs/Course/x.szs"), b"x");
        put(&dir.join("Pocket Native/mods/0004000000030800/old/romfs/y"), b"y");
        zip(&dir.join("Tails.zip"), &[("Tails/romfs/a.bin", b"a")]);
        let found = scan(&[(mk7, dir.join("Mario Kart 7.3ds"))]);
        let shown: Vec<(&str, bool)> = found.iter().map(|extra| (extra.name.as_str(), extra.ticked())).collect();
        assert_eq!(shown, [("MKW3DS", false), ("Update v2.2.0", true)]);
        assert_eq!((found[1].kind.clone(), found[1].games.clone()), (Kind::Update { version: 0x0820 }, vec![mk7]));
        // the same folder listed, as Android gives it, by other names, its
        // files opened by their real ones
        let mut entries = Vec::new();
        let mut level = vec![dir.clone()];
        while let Some(at) = level.pop() {
            for entry in std::fs::read_dir(&at).unwrap().flatten() {
                let listed = Path::new("/picked").join(entry.path().strip_prefix(&dir).unwrap());
                let folder = entry.path().is_dir();
                entries.push((listed, folder, (!folder).then(|| entry.path())));
                if folder {
                    level.push(entry.path());
                }
            }
        }
        let listed = scan_listed(&[(mk7, "/picked/Mario Kart 7.3ds".into())], &Listing::new(entries));
        let names: Vec<(&str, &Path)> = listed.iter().map(|extra| (extra.name.as_str(), extra.path.as_path())).collect();
        assert_eq!(names, [("MKW3DS", Path::new("/picked/mods/MKW3DS")), ("Update v2.2.0", Path::new("/picked/updates/mk7 v1.2.3ds"))]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_update_cia_is_known_by_its_tmd() {
        let dir = folder("cia");
        let tmd = 0x2040 + 0xA00 + 0x380;
        let mut cia = vec![0u8; tmd + 0x140 + 0xA0];
        cia[..4].copy_from_slice(&0x2020u32.to_le_bytes());
        cia[0x08..0x0C].copy_from_slice(&0xA00u32.to_le_bytes());
        cia[0x0C..0x10].copy_from_slice(&0x350u32.to_le_bytes());
        cia[0x10..0x14].copy_from_slice(&0x1E0u32.to_le_bytes());
        cia[tmd..tmd + 4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        cia[tmd + 0x140 + 0x4C..][..8].copy_from_slice(&0x0004_000E_0003_0800u64.to_be_bytes());
        cia[tmd + 0x140 + 0x9C..][..2].copy_from_slice(&3152u16.to_be_bytes());
        put(&dir.join("mk7 v1.2.cia"), &cia);
        assert_eq!(title_of(&dir.join("mk7 v1.2.cia")), Some((0x0004_000E_0003_0800, 3152)));
        // DLC the same way, a card image of it left out
        cia[tmd + 0x140 + 0x4C..][..8].copy_from_slice(&0x0004_008C_0003_0800u64.to_be_bytes());
        put(&dir.join("dlc/courses.CIA"), &cia);
        card(&dir.join("dlc/repacked.3ds"), 0x0004_008C_0003_0800, 1);
        let found = scan(&[(0x0004_0000_0003_0800, dir.join("game.3ds"))]);
        assert_eq!(found.iter().map(|extra| (extra.name.as_str(), extra.ticked())).collect::<Vec<_>>(), [("DLC v3.5.0", true), ("Update v3.5.0", true)]);
        let read = from_lines(&lines(&[(0x0004_0000_0003_0800, &found[0])]));
        assert_eq!((read[0].kind.clone(), read[0].path.clone()), (Kind::Dlc { version: 3152 }, dir.join("dlc/courses.CIA")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_zipped_mod_unpacks_from_where_it_starts_and_no_further() {
        let dir = folder("zip");
        zip(&dir.join("pack.zip"), &[("pack/0004000000030800/romfs/a.bin", b"aa"), ("pack/0004000000030800/code.ips", b"PATCHEOF"), ("pack/readme.txt", b"r")]);
        let found = scan(&[(0x0004_0000_0003_0800, dir.join("game.3ds"))]);
        assert_eq!((found.len(), found[0].inner.as_str()), (1, "pack/0004000000030800/"));
        install(&found[0], &dir.join("out")).unwrap();
        assert_eq!(std::fs::read(dir.join("out/romfs/a.bin")).unwrap(), b"aa");
        assert!(dir.join("out/code.ips").is_file() && !dir.join("out/readme.txt").exists());
        zip(&dir.join("bad.zip"), &[("0004000000030800/romfs/../../../x", b"x")]);
        let bad = Extra { kind: Kind::Mod, path: dir.join("bad.zip"), inner: "0004000000030800/".into(), name: "bad".into(), games: vec![], by_id: true, loose: false };
        assert!(install(&bad, &dir.join("out2")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_mod_of_the_games_own_files_lines_up_under_its_folder() {
        let game = Names { files: ["driver/dk/dk.bcmdl".to_owned()].into(), dirs: [String::new(), "driver/".to_owned(), "driver/dk/".to_owned(), "kart/".to_owned()].into() };
        let names = [(7u64, game)];
        let sonic = files(&["readme.txt", "Sonic MK7/Driver/dk/dk.bcmdl", "Sonic MK7/Kart/new.bcmdl"]);
        assert_eq!(line_up(&sonic, &names), [("Sonic MK7/".to_owned(), vec![7])]);
        assert_eq!(line_up(&files(&["Driver/dk/dk.bcmdl", "Kart/x"]), &names), [(String::new(), vec![7])]);
        let two = files(&["tails/Driver/dk/dk.bcmdl", "sonic/Sonic MK7/Driver/dk/dk.bcmdl"]);
        assert_eq!(line_up(&two, &names).len(), 2);
        assert!(line_up(&files(&["photos/a.jpg", "photos/b.jpg"]), &names).is_empty());
    }

    #[test]
    fn a_mod_without_a_title_fits_by_its_folders() {
        let game = Names { files: ["a/b.bin".to_owned()].into(), dirs: [String::new(), "a/".to_owned()].into() };
        assert!(game.fits(&files(&["a/b.bin", "a/new.bin"])));
        assert!(!game.fits(&files(&["a/new.bin"])));
        assert!(!game.fits(&files(&["a/b.bin", "z/1", "z/2"])));
    }
}
