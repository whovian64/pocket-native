//! a game's RomFS with mods laid over it, served without a copy: the header
//! and tables are built anew, the game's own file data is read from the ROM
//! where it is, and the mods' files come after it.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::romfs::RomFs;
use crate::romfs_build::{lay_out, Dir, File};

pub struct Overlay {
    /// the header and tables, up to where the file data starts.
    head: Vec<u8>,
    /// where the game's file data starts in the ROM image, and how long it is.
    rom_start: u64,
    rom_len: u64,
    /// the mods' files: offset in the file data, size, path.
    files: Vec<(u64, u64, PathBuf)>,
    size: u64,
    /// the mod file read last, a game reads one file in pieces.
    open: Mutex<Option<(usize, std::fs::File)>>,
    pub replaced: usize,
    pub added: usize,
    /// the modules a mod brings its own of, by name, with their files.
    modules: Vec<(String, PathBuf)>,
}

fn align16(value: u64) -> u64 {
    value.div_ceil(16) * 16
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase()
}

/// what a PC or Mac leaves in a folder, never the game's.
fn junk(name: &str) -> bool {
    name == ".DS_Store" || name.starts_with("._") || name.eq_ignore_ascii_case("thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")
}

/// a folder's entries, files and folders, in name order, junk left out.
fn entries(dir: &Path) -> Vec<(String, PathBuf, bool)> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<_> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = entry.file_type().ok()?;
            (!junk(&name)).then(|| (name, entry.path(), kind.is_dir()))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

impl Overlay {
    /// the game's RomFS with each folder in mods laid over it in turn, a
    /// later one's files over an earlier one's. Names match whatever their
    /// case, as on the console's SD card. None when the mods hold no files.
    pub fn new(romfs: &RomFs, mods: &[PathBuf]) -> Option<Overlay> {
        let mut dirs: Vec<Dir> = Vec::new();
        let mut files: Vec<File> = Vec::new();
        let mut queue = VecDeque::from([(0u32, 0usize)]);
        while let Some((at, parent)) = queue.pop_front() {
            let entry = romfs.dir_at(at).ok()?;
            let index = dirs.len();
            dirs.push(Dir { name: entry.name.clone(), parent, children: Vec::new(), files: Vec::new(), offset: 0 });
            if index != 0 {
                dirs[parent].children.push(index);
            }
            for (_, file) in romfs.files(&entry) {
                dirs[index].files.push(files.len());
                files.push(File { name: file.name, parent: index, data_offset: file.data_offset, data_size: file.data_size, offset: 0 });
            }
            queue.extend(romfs.subdirs(&entry).into_iter().map(|(child, _)| (child, index)));
        }
        let rom_len = files.iter().map(|file| file.data_offset + file.data_size).max().unwrap_or(0);

        let mut from: Vec<Option<PathBuf>> = vec![None; files.len()];
        let mut replaced = 0;
        let mut added = 0;
        // an image whose root holds only a nameless folder keeps its files in that
        let top = match dirs[0].children[..] {
            [only] if dirs[0].files.is_empty() && dirs[only].name.is_empty() => only,
            _ => 0,
        };
        let mut pending: Vec<(PathBuf, usize)> = mods.iter().rev().map(|dir| (dir.clone(), top)).collect();
        while let Some((host, dir)) = pending.pop() {
            let mut deeper = Vec::new();
            for (name, path, is_dir) in entries(&host) {
                if is_dir {
                    let child = match dirs[dir].children.iter().copied().find(|&child| same(&dirs[child].name, &name)) {
                        Some(child) => child,
                        None => {
                            dirs.push(Dir { name, parent: dir, children: Vec::new(), files: Vec::new(), offset: 0 });
                            let child = dirs.len() - 1;
                            dirs[dir].children.push(child);
                            child
                        }
                    };
                    deeper.push((path, child));
                    continue;
                }
                let Ok(size) = std::fs::metadata(&path).map(|meta| meta.len()) else { continue };
                let index = match dirs[dir].files.iter().copied().find(|&file| same(&files[file].name, &name)) {
                    Some(file) => {
                        replaced += from[file].is_none() as usize;
                        file
                    }
                    None => {
                        files.push(File { name, parent: dir, data_offset: 0, data_size: 0, offset: 0 });
                        from.push(None);
                        let file = files.len() - 1;
                        dirs[dir].files.push(file);
                        added += 1;
                        file
                    }
                };
                files[index].data_size = size;
                from[index] = Some(path);
            }
            // a later mod's files go over an earlier one's: the stack takes
            // the folders of one mod before the next mod's
            pending.splice(pending.len()..pending.len(), deeper.into_iter().rev());
        }
        if replaced + added == 0 {
            return None;
        }

        let modules = files
            .iter()
            .zip(&from)
            .filter_map(|(file, path)| Some((file.name.to_ascii_lowercase().strip_suffix(".cro")?.to_owned(), path.clone()?)))
            .collect();
        let mut placed = Vec::new();
        let mut cursor = align16(rom_len);
        for (file, path) in files.iter_mut().zip(&from) {
            if let Some(path) = path {
                file.data_offset = cursor;
                placed.push((cursor, file.data_size, path.clone()));
                cursor = align16(cursor + file.data_size);
            }
        }
        let head = lay_out(&mut dirs, &mut files, true);
        Some(Overlay {
            size: head.len() as u64 + cursor,
            head,
            rom_start: romfs.base + romfs.header.file_data_offset as u64,
            rom_len,
            files: placed,
            open: Mutex::new(None),
            replaced,
            added,
            modules,
        })
    }

    /// the file of the module called name, when a mod brings its own.
    pub fn module_file(&self, name: &str) -> Option<&Path> {
        self.modules.iter().find(|(module, _)| module.eq_ignore_ascii_case(name)).map(|(_, path)| path.as_path())
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// fills out from offset in the image, rom reading the ROM image at an
    /// offset into a buffer. Returns how much was read.
    pub fn read(&self, offset: u64, out: &mut [u8], rom: &mut dyn FnMut(u64, &mut [u8])) -> usize {
        let end = (offset + out.len() as u64).min(self.size);
        if offset >= end {
            return 0;
        }
        let out = &mut out[..(end - offset) as usize];
        out.fill(0);
        // the part of [start, start + len) inside what's asked, as a range of out
        let part = |start: u64, len: u64| {
            let from = start.max(offset);
            let to = (start + len).min(end);
            (from < to).then(|| ((from - offset) as usize..(to - offset) as usize, from - start))
        };
        let head = self.head.len() as u64;
        if let Some((range, at)) = part(0, head) {
            out[range.clone()].copy_from_slice(&self.head[at as usize..at as usize + range.len()]);
        }
        if let Some((range, at)) = part(head, self.rom_len) {
            rom(self.rom_start + at, &mut out[range]);
        }
        let first = self.files.partition_point(|(at, size, _)| head + at + size <= offset);
        for (index, (at, size, path)) in self.files.iter().enumerate().skip(first) {
            if head + at >= end {
                break;
            }
            if let Some((range, skip)) = part(head + at, *size) {
                self.read_file(index, path, skip, &mut out[range]);
            }
        }
        out.len()
    }

    fn read_file(&self, index: usize, path: &Path, at: u64, out: &mut [u8]) {
        let mut open = self.open.lock().unwrap_or_else(|poison| poison.into_inner());
        if open.as_ref().is_none_or(|(which, _)| *which != index) {
            log::debug!("mods: reading {}", path.display());
            *open = std::fs::File::open(path).ok().map(|file| (index, file));
        }
        let Some((_, file)) = open.as_mut() else {
            log::warn!("mods: can't read {}", path.display());
            return;
        };
        let mut done = 0;
        if file.seek(SeekFrom::Start(at)).is_ok() {
            while done < out.len() {
                match file.read(&mut out[done..]) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => done += count,
                }
            }
        }
        if done < out.len() {
            log::warn!("mods: {} is shorter than when the game started", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romfs_build::{build, BuildFile};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zakuro-overlay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_all(overlay: &Overlay, image: &[u8], base: u64) -> Vec<u8> {
        let mut out = vec![0; overlay.size() as usize];
        // in odd pieces, as a game reads
        let mut at = 0;
        while at < out.len() {
            let end = (at + 37).min(out.len());
            let count = overlay.read(at as u64, &mut out[at..end], &mut |offset, buffer| {
                let offset = (offset - base) as usize;
                buffer.copy_from_slice(&image[offset..offset + buffer.len()]);
            });
            assert_eq!(count, end - at);
            at = end;
        }
        out
    }

    fn content(romfs: &RomFs, image: &[u8], path: &str) -> Vec<u8> {
        let file = romfs.lookup(path).unwrap();
        let start = romfs.file_data_offset(&file) as usize;
        image[start..start + file.data_size as usize].to_vec()
    }

    #[test]
    fn mods_replace_and_add_files_whatever_their_case() {
        let image = build(&[
            BuildFile { path: "Stage/One.szs".into(), data: vec![1; 40] },
            BuildFile { path: "Stage/Two.szs".into(), data: vec![2; 7] },
            BuildFile { path: "Text/en.msbt".into(), data: vec![3; 20] },
        ]);
        let romfs = RomFs::parse_level3(&image, 0).unwrap();
        let first = temp("first");
        std::fs::create_dir_all(first.join("stage")).unwrap();
        std::fs::write(first.join("stage").join("one.SZS"), [9; 5]).unwrap();
        std::fs::create_dir_all(first.join("Text")).unwrap();
        std::fs::write(first.join("Text").join("pt.msbt"), b"ola").unwrap();
        let second = temp("second");
        std::fs::create_dir_all(second.join("Text")).unwrap();
        std::fs::write(second.join("Text").join("pt.msbt"), b"oi").unwrap();

        let overlay = Overlay::new(&romfs, &[first.clone(), second.clone()]).unwrap();
        assert_eq!((overlay.replaced, overlay.added), (1, 1));
        assert!(overlay.module_file("One").is_none());
        let laid = read_all(&overlay, &image, romfs.base);
        let back = RomFs::parse_level3(&laid, 0).unwrap();
        assert_eq!(content(&back, &laid, "Stage/One.szs"), vec![9; 5]);
        assert_eq!(content(&back, &laid, "Stage/Two.szs"), vec![2; 7]);
        assert_eq!(content(&back, &laid, "Text/en.msbt"), vec![3; 20]);
        assert_eq!(content(&back, &laid, "Text/pt.msbt"), b"oi");
        let _ = std::fs::remove_dir_all(first);
        let _ = std::fs::remove_dir_all(second);
    }

    #[test]
    fn empty_mods_change_nothing() {
        let image = build(&[BuildFile { path: "a.bin".into(), data: vec![1] }]);
        let romfs = RomFs::parse_level3(&image, 0).unwrap();
        let empty = temp("empty");
        assert!(Overlay::new(&romfs, &[empty.clone()]).is_none());
        let _ = std::fs::remove_dir_all(empty);
    }
}
