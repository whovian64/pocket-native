//! code mods: the code.bin, code.ips or code.bps of the mods a game has on,
//! and the cheats that write into its code where a build can put them. a build
//! translates the code with them and keeps the bytes they changed in the
//! library, for the host to put the same in memory, with a stamp of them
//! to tell when the game's have changed since.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::cheats::{self, Cheat};
use crate::folders::{self, Folders};

/// a patch's changes, each an offset and the bytes there.
pub type Records = Vec<(u32, Vec<u8>)>;

/// an IPS patch read whole: "PATCH", records of a 3-byte offset, a 2-byte
/// size and the bytes, or a size of 0, a 2-byte count and the byte to
/// repeat, then "EOF" and maybe a 3-byte size to cut the file to. IPS32 is
/// the same from "IPS32" with 4-byte offsets, up to "EEOF".
pub fn records(patch: &[u8]) -> Result<(Records, Option<u32>), String> {
    let (wide, end): (usize, &[u8]) = if patch.starts_with(b"IPS32") {
        (4, b"EEOF")
    } else if patch.starts_with(b"PATCH") {
        (3, b"EOF")
    } else {
        return Err("is not an IPS patch".into());
    };
    let mut at = 5;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let bytes = patch.get(at..at + n).ok_or("is cut short before its end")?;
        at += n;
        Ok(bytes)
    };
    let number = |bytes: &[u8]| bytes.iter().fold(0u32, |value, &byte| value << 8 | byte as u32);
    let mut records = Records::new();
    loop {
        let offset = take(wide)?;
        if offset == end {
            break;
        }
        let offset = number(offset);
        let size = number(take(2)?) as usize;
        let bytes = if size == 0 {
            let count = number(take(2)?) as usize;
            vec![take(1)?[0]; count]
        } else {
            take(size)?.to_vec()
        };
        records.push((offset, bytes));
    }
    let size = match &patch[at..] {
        [] => None,
        rest if rest.len() == wide => Some(number(rest)),
        _ => return Err("has bytes after its end".into()),
    };
    Ok((records, size))
}

/// applies an IPS patch to code, all of it or, when it doesn't fit in the
/// code, none.
pub fn apply_ips(code: &mut [u8], patch: &[u8]) -> Result<(), String> {
    let (records, size) = records(patch)?;
    if let Some(size) = size.filter(|&size| size as usize != code.len()) {
        return Err(format!("cuts the code to 0x{size:X} bytes of 0x{:X}", code.len()));
    }
    if let Some((offset, bytes)) = records.iter().find(|(offset, bytes)| (*offset as usize).checked_add(bytes.len()).is_none_or(|end| end > code.len())) {
        return Err(format!("writes 0x{:X} bytes at 0x{offset:X}, past the code's end at 0x{:X}", bytes.len(), code.len()));
    }
    for (offset, bytes) in records {
        code[offset as usize..][..bytes.len()].copy_from_slice(&bytes);
    }
    Ok(())
}

/// what a mod's code.bin is kept behind among the patches, the whole code
/// in place of the game's.
const WHOLE: &[u8] = b"CODE.BIN";

/// puts a code.bin in place of the code, zeros past its end.
pub fn apply_bin(code: &mut [u8], bin: &[u8]) -> Result<(), String> {
    if bin.len() > code.len() {
        return Err(format!("is 0x{:X} bytes, past the code's end at 0x{:X}", bin.len(), code.len()));
    }
    code[..bin.len()].copy_from_slice(bin);
    code[bin.len()..].fill(0);
    Ok(())
}

/// applies a BPS patch to code, all of it or none: "BPS1", the sizes of
/// what it was made from, of what it makes and of a note, then copies, the
/// low two bits of each length saying from where, and the CRC-32 of both and
/// of the patch. code may be longer than what it was made from, zeros there.
pub fn apply_bps(code: &mut [u8], patch: &[u8]) -> Result<(), String> {
    let crc32 = |bytes: &[u8]| !bytes.iter().fold(!0u32, |crc, &byte| (0..8).fold(crc ^ byte as u32, |crc, _| crc >> 1 ^ (crc & 1) * 0xEDB8_8320));
    let body = patch.len().checked_sub(12).filter(|&body| body >= 4 && patch.starts_with(b"BPS1")).ok_or("is not a BPS patch")?;
    let sum = |at: usize| u32::from_le_bytes(patch[at..at + 4].try_into().unwrap());
    if crc32(&patch[..body + 8]) != sum(body + 8) {
        return Err("doesn't match its own checksum".into());
    }
    let mut at = 4;
    let number = |at: &mut usize| -> Result<usize, String> {
        let (mut value, mut shift) = (0usize, 1usize);
        loop {
            let byte = *patch[..body].get(*at).ok_or("is cut short before its end")? as usize;
            *at += 1;
            value = (byte & 0x7F).checked_mul(shift).and_then(|part| value.checked_add(part)).ok_or("holds a number too big")?;
            if byte & 0x80 != 0 {
                return Ok(value);
            }
            shift = shift.checked_mul(128).ok_or("holds a number too big")?;
            value = value.checked_add(shift).ok_or("holds a number too big")?;
        }
    };
    let (from, to, note) = (number(&mut at)?, number(&mut at)?, number(&mut at)?);
    at = at.checked_add(note).ok_or("holds a number too big")?;
    if from > code.len() || code[from..].iter().any(|&byte| byte != 0) || crc32(&code[..from]) != sum(body) {
        return Err("was made from other code".into());
    }
    if to > code.len() {
        return Err(format!("makes 0x{to:X} bytes, past the code's end at 0x{:X}", code.len()));
    }
    let mut made: Vec<u8> = Vec::with_capacity(to);
    let (mut source, mut target) = (0usize, 0usize);
    while at < body {
        let length = number(&mut at)?;
        let (kind, length) = (length & 3, (length >> 2) + 1);
        if length > to - made.len() {
            return Err("makes more than it says".into());
        }
        let mut moved = |from: usize| -> Result<usize, String> {
            let by = number(&mut at)?;
            (if by & 1 != 0 { from.checked_sub(by >> 1) } else { from.checked_add(by >> 1) }).ok_or("copies from outside the code".into())
        };
        match kind {
            0 => made.extend_from_slice(code[..from].get(made.len()..made.len() + length).ok_or("copies from outside the code")?),
            1 => {
                made.extend_from_slice(patch[..body].get(at..at + length).ok_or("is cut short before its end")?);
                at += length;
            }
            2 => {
                source = moved(source)?;
                made.extend_from_slice(source.checked_add(length).and_then(|end| code[..from].get(source..end)).ok_or("copies from outside the code")?);
                source += length;
            }
            _ => {
                target = moved(target)?;
                // it may reach what it makes itself, a byte at a time
                for _ in 0..length {
                    made.push(*made.get(target).ok_or("copies from outside the code")?);
                    target += 1;
                }
            }
        }
    }
    if made.len() != to || crc32(&made) != sum(body + 4) {
        return Err("doesn't make what its checksum says".into());
    }
    code[..to].copy_from_slice(&made);
    code[to..].fill(0);
    Ok(())
}

/// the IPS32 patch that turns original into patched, of the same size.
pub fn diff(original: &[u8], patched: &[u8]) -> Vec<u8> {
    let mut patch = b"IPS32".to_vec();
    let mut at = 0;
    while at < patched.len() {
        if original.get(at) == Some(&patched[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < patched.len() && at - start < 0xFFFF && original.get(at) != Some(&patched[at]) {
            at += 1;
        }
        patch.extend((start as u32).to_be_bytes());
        patch.extend(((at - start) as u16).to_be_bytes());
        patch.extend(&patched[start..at]);
    }
    patch.extend(b"EEOF");
    patch
}

/// the C a library carries code mods in, their stamp and the patch of
/// what they changed, which Library::code_mods reads back.
pub fn source(stamp: u64, patch: &[u8]) -> String {
    let mut source = format!(
        "#include \"recomp.h\"\n\nRECOMP_EXPORT const uint64_t recomp_mods_stamp = 0x{stamp:016X}ull;\nRECOMP_EXPORT const uint32_t recomp_mods_size = {};\nRECOMP_EXPORT const uint8_t recomp_mods[] = {{\n",
        patch.len()
    );
    for row in patch.chunks(32) {
        source.extend(row.iter().map(|byte| format!("{byte},")));
        source.push('\n');
    }
    source + "};\n"
}

/// the entry of dir called name, in any case, the one in its own first.
pub fn child(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    let entries = std::fs::read_dir(dir).ok()?.flatten();
    entries.map(|entry| entry.path()).find(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// where a mod keeps its romfs folder and code patch: the mod's folder, or
/// one inside it up to 5 deep, as a Luma mod's luma/titles/<title id>.
pub fn root(dir: &Path, program_id: u64) -> Option<PathBuf> {
    // a pack for more than one game keeps each under its title id: the one
    // of the game it is a mod of, never another's
    let title = |name: &str| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
    let id = folders::id(program_id);
    let other = |path: &Path| {
        path.strip_prefix(dir).is_ok_and(|inner| {
            inner.components().any(|part| {
                let part = part.as_os_str().to_string_lossy().to_ascii_uppercase();
                title(&part) && part != id
            })
        })
    };
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..5 {
        if let Some(found) = level.iter().find(|dir| child(dir, "romfs").is_some_and(|path| path.is_dir()) || code_patch(dir).is_some()) {
            return Some(found.clone());
        }
        level = level.iter().filter_map(|dir| std::fs::read_dir(dir).ok()).flat_map(|read| read.flatten().map(|entry| entry.path())).filter(|path| path.is_dir() && !other(path)).collect();
        level.sort();
    }
    None
}

/// a mod's file, at the top of its root or in its exefs folder (Luma's and
/// Citra's ways), named in any case.
fn file_of(root: &Path, name: &str) -> Option<PathBuf> {
    child(root, name).filter(|file| file.is_file()).or_else(|| child(&child(root, "exefs")?, name))
}

/// a mod's code.bin, code.bps or code.ips, in that order: a code.bin is
/// the whole code, which Citra takes over a patch beside it.
pub fn code_patch(root: &Path) -> Option<PathBuf> {
    file_of(root, "code.bin").or_else(|| file_of(root, "code.bps")).or_else(|| file_of(root, "code.ips"))
}

/// the exheader.bin of the last mod on that brings one with its code, with
/// the mod's name: the game's code laid out with room for the mod's own.
pub fn exheader(folders: &Folders, program_id: u64) -> Option<(String, PathBuf)> {
    enabled(folders, program_id).ok()?.into_iter().rev().find_map(|(name, root)| code_patch(&root).and_then(|_| Some((name, file_of(&root, "exheader.bin")?))))
}

/// FNV-1a, what tells a module a mod brings from another.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325u64, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01B3))
}

/// the hash of a CRO module, as far as its header says the file goes, eight
/// bytes at a time: the engine hashes each module a game loads, and runs its
/// translation only when it is the one the library was built from.
pub fn module_hash(bytes: &[u8]) -> u64 {
    let size = bytes.get(0x90..0x94).map_or(0, |size| u32::from_le_bytes(size.try_into().unwrap()) as usize);
    let bytes = &bytes[..if (0x94..=bytes.len()).contains(&size) { size } else { bytes.len() }];
    let (words, tail) = bytes.as_chunks::<8>();
    let words = words.iter().fold(0xCBF2_9CE4_8422_2325u64, |hash, word| (hash ^ u64::from_le_bytes(*word)).wrapping_mul(0x0000_0100_0000_01B3));
    tail.iter().fold(words, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01B3))
}

/// the source of the library's list of its modules with their hashes,
/// "name HASH" a line.
pub fn modules_source(modules: &[(String, u64)]) -> String {
    let listed: String = modules.iter().map(|(name, hash)| format!("{} {hash:016X}\\n", c_string(name))).collect();
    format!("#include \"recomp.h\"\n\nRECOMP_EXPORT const char recomp_module_hashes[] = \"{listed}\";\n")
}

/// text for inside a C string literal: a name from a mod's files or a
/// module's header, which could otherwise close the string and go on as code.
pub fn c_string(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b" _.-".contains(&byte) { (byte as char).to_string() } else { format!("\\{byte:03o}") }).collect()
}

fn at(path: &Path, error: std::io::Error) -> String {
    format!("{}, {error}", path.display())
}

/// the mods a game has on, mods/<title id>/<name>/ in the order of their
/// names, each with its root. a mod with a file named off in it is off.
fn enabled(folders: &Folders, program_id: u64) -> Result<Vec<(String, PathBuf)>, String> {
    let mods = folders.mods(&folders::id(program_id));
    if !mods.is_dir() {
        return Ok(Vec::new());
    }
    let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(&mods)
        .map_err(|e| at(&mods, e))?
        .flatten()
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .filter(|(name, path)| path.is_dir() && !name.starts_with('.'))
        .collect();
    dirs.sort();
    Ok(dirs.into_iter().filter(|(_, dir)| !dir.join("off").exists()).filter_map(|(name, dir)| Some((name, root(&dir, program_id)?))).collect())
}

/// the code.bin, code.ips or code.bps of each mod a game has on, in turn.
pub fn patches(folders: &Folders, program_id: u64) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found = Vec::new();
    for (name, root) in enabled(folders, program_id)? {
        let Some(file) = code_patch(&root) else { continue };
        let bytes = std::fs::read(&file).map_err(|e| at(&file, e))?;
        let whole = file.file_name().is_some_and(|name| name.eq_ignore_ascii_case("code.bin"));
        found.push((name, if whole { [WHOLE, &bytes].concat() } else { bytes }));
    }
    Ok(found)
}

/// the modules, .cro files, the mods on bring in their romfs, by file name
/// without .cro, a later mod's over an earlier one's.
pub fn modules(folders: &Folders, program_id: u64) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found: Vec<(String, Vec<u8>)> = Vec::new();
    for (_, root) in enabled(folders, program_id)? {
        let mut dirs: Vec<PathBuf> = child(&root, "romfs").filter(|dir| dir.is_dir()).into_iter().collect();
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(&dir).map_err(|e| at(&dir, e))?.flatten().map(|entry| entry.path()) {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if path.is_dir() {
                    dirs.push(path);
                } else if let Some(stem) = name.len().checked_sub(4).filter(|&cut| name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".cro")).map(|cut| name[..cut].to_owned()) {
                    let bytes = std::fs::read(&path).map_err(|e| at(&path, e))?;
                    found.retain(|(other, _)| !other.eq_ignore_ascii_case(&stem));
                    found.push((stem, bytes));
                }
            }
        }
    }
    found.sort_by_key(|(name, _)| name.to_ascii_lowercase());
    Ok(found)
}

/// the code mods and code cheats a game has on: each mod's code patch, and
/// each cheat's fixed writes into text, the executable's code.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodeMods {
    pub patches: Vec<(String, Vec<u8>)>,
    /// the modules the mods bring, by file name, see [modules].
    pub modules: Vec<(String, Vec<u8>)>,
    /// the cheats by name, with their writes, an address and the bytes.
    pub cheats: Vec<(String, Vec<(u32, Vec<u8>)>)>,
    /// the found cheats on that the code has no place for, left out.
    pub lost: Vec<String>,
}

impl CodeMods {
    /// the mods' patches with the cheats that are on.
    pub fn new(patches: Vec<(String, Vec<u8>)>, cheats: &[Cheat], text: &Range<u32>) -> CodeMods {
        let cheats = cheats
            .iter()
            .filter(|cheat| cheat.enabled)
            .map(|cheat| (cheat.name.clone(), writes(cheat, text)))
            .filter(|(_, writes)| !writes.is_empty())
            .collect();
        CodeMods { patches, modules: Vec::new(), cheats, lost: Vec::new() }
    }

    pub fn with_modules(self, modules: Vec<(String, Vec<u8>)>) -> CodeMods {
        CodeMods { modules, ..self }
    }

    /// those of a game a build can put in, its mods and
    /// cheats/<title id>.txt, the found ones where the code has them, and the
    /// tested ones, on where the file has no word of them yet. a mod
    /// with an exheader.bin has its code beside the game's, which the host
    /// lays out and runs as the game starts.
    pub fn find(folders: &Folders, program_id: u64, text: &Range<u32>, code: &[u8], tested: &[(String, String)]) -> Result<CodeMods, String> {
        let file = folders.cheats(&folders::id(program_id));
        let mut cheats = match std::fs::read(&file) {
            Ok(bytes) => cheats::parse(&String::from_utf8_lossy(&bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("{}, {error}", file.display())),
        };
        let hosts: Vec<String> = enabled(folders, program_id)?.into_iter().filter(|(_, root)| file_of(root, "exheader.bin").is_some()).map(|(name, _)| name).collect();
        let patches = patches(folders, program_id)?.into_iter().filter(|(name, _)| !hosts.contains(name)).collect();
        for (name, patch) in tested {
            if !cheats.iter().any(|cheat| cheat.name == *name) {
                if let Some(codes) = crate::found::find(patch, code, text.start, 60) {
                    cheats.push(Cheat { enabled: true, ..crate::found::cheat(name, patch, &codes) });
                }
            }
        }
        let on: Vec<String> = cheats.iter().filter(|cheat| cheat.enabled).map(|cheat| cheat.name.clone()).collect();
        let lost = crate::found::refresh(&mut cheats, code, text.start, 60).into_iter().filter(|name| on.contains(name)).collect();
        Ok(CodeMods { lost, ..CodeMods::new(patches, &cheats, text).with_modules(modules(folders, program_id)?) })
    }

    pub fn is_empty(&self) -> bool {
        self.patches.is_empty() && self.cheats.is_empty() && self.modules.is_empty()
    }

    /// what tells one set of them from another, 0 for none.
    pub fn stamp(&self) -> u64 {
        if self.is_empty() {
            return 0;
        }
        // FNV-1a
        let mut hash = 0xCBF2_9CE4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for &byte in bytes {
                hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01B3);
            }
        };
        for (_, patch) in &self.patches {
            eat(b"ips");
            eat(&(patch.len() as u64).to_le_bytes());
            eat(patch);
        }
        for (address, bytes) in self.cheats.iter().flat_map(|(_, writes)| writes) {
            eat(b"put");
            eat(&address.to_le_bytes());
            eat(&(bytes.len() as u64).to_le_bytes());
            eat(bytes);
        }
        for (name, bytes) in &self.modules {
            eat(b"cro");
            eat(name.to_ascii_lowercase().as_bytes());
            eat(&self::hash(bytes).to_le_bytes());
        }
        hash.max(1)
    }

    /// patches code, the executable's .code decompressed, text at its
    /// start: the mods in turn, then the cheats. one that doesn't fit the
    /// code is left out, and why is given back, a line each.
    pub fn apply(&mut self, code: &mut [u8], text: &Range<u32>) -> Vec<String> {
        let mut left_out = Vec::new();
        self.patches.retain(|(name, patch)| {
            let (file, done) = match patch.strip_prefix(WHOLE) {
                Some(bin) => ("code.bin", apply_bin(code, bin)),
                None if patch.starts_with(b"BPS") => ("code.bps", apply_bps(code, patch)),
                None => ("code.ips", apply_ips(code, patch)),
            };
            let Err(error) = done else { return true };
            let why = if ["past the code", "cuts the code", "from other code"].iter().any(|said| error.contains(said)) { ", it may be made for another version of the game" } else { ", the file may be damaged" };
            left_out.push(format!("left out the mod {name}: its {file} {error}{why}"));
            false
        });
        self.cheats.retain(|(name, writes)| {
            let size = code.len();
            let place = |address: u32, len: usize| address.checked_sub(text.start).map(|at| at as usize..at as usize + len).filter(|range| range.end <= size);
            if let Some((address, _)) = writes.iter().find(|(address, bytes)| place(*address, bytes.len()).is_none()) {
                left_out.push(format!("left out the cheat {name}: it writes at 0x{address:08X}, past the code's end at 0x{:08X}", text.start as usize + size));
                return false;
            }
            for (address, bytes) in writes {
                if let Some(range) = place(*address, bytes.len()) {
                    code[range].copy_from_slice(bytes);
                }
            }
            true
        });
        left_out
    }
}

/// a cheat's fixed writes into text.
pub fn writes(cheat: &Cheat, text: &Range<u32>) -> Vec<(u32, Vec<u8>)> {
    cheats::fixed_writes(&cheat.lines).into_iter().filter(|(_, address, _)| text.contains(address)).map(|(_, address, bytes)| (address, bytes)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: Range<u32> = 0x0010_0000..0x0010_2000;

    fn ips(records: &[(u32, &[u8])]) -> Vec<u8> {
        let mut patch = b"PATCH".to_vec();
        for (offset, bytes) in records {
            patch.extend(&offset.to_be_bytes()[1..]);
            patch.extend((bytes.len() as u16).to_be_bytes());
            patch.extend(*bytes);
        }
        patch.extend(b"EOF");
        patch
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("recomp-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_runs_and_the_end_apply() {
        let mut code = vec![0u8; 16];
        let mut patch = ips(&[(2, &[1, 2, 3])]);
        patch.truncate(patch.len() - 3);
        // a run of five 9s from 8
        patch.extend([0, 0, 8, 0, 0, 0, 5, 9]);
        patch.extend(b"EOF");
        apply_ips(&mut code, &patch).unwrap();
        assert_eq!(code, [0, 0, 1, 2, 3, 0, 0, 0, 9, 9, 9, 9, 9, 0, 0, 0]);
    }

    #[test]
    fn ips32_reads_wide_offsets() {
        let mut code = vec![0u8; 0x0100_0010];
        let mut patch = b"IPS32".to_vec();
        patch.extend([0x01, 0x00, 0x00, 0x04, 0x00, 0x02, 0xAA, 0xBB]);
        patch.extend(b"EEOF");
        apply_ips(&mut code, &patch).unwrap();
        assert_eq!(code[0x0100_0004..0x0100_0006], [0xAA, 0xBB]);
    }

    #[test]
    fn a_bad_patch_changes_nothing() {
        let mut code = vec![0u8; 16];
        let good = ips(&[(0, &[7])]);
        for (patch, said) in [
            (b"PATCHED".to_vec(), "cut short"),
            (good[..good.len() - 1].to_vec(), "cut short"),
            (b"NOPE".to_vec(), "not an IPS"),
            ([good.clone(), vec![1]].concat(), "after its end"),
            (ips(&[(0, &[7]), (14, &[1, 2, 3])]), "past the code's end"),
            ([good.clone(), vec![0, 0, 8]].concat(), "cuts the code"),
        ] {
            let error = apply_ips(&mut code, &patch).unwrap_err();
            assert!(error.contains(said), "{error}");
            assert_eq!(code, [0; 16]);
        }
        apply_ips(&mut code, &[good, vec![0, 0, 16]].concat()).unwrap();
        assert_eq!(code[0], 7);
    }

    /// a BPS patch of the actions, each a length and kind with its bytes,
    /// with the checksums it ends on.
    fn bps(from: &[u8], to: &[u8], actions: &[u8]) -> Vec<u8> {
        let crc32 = |bytes: &[u8]| !bytes.iter().fold(!0u32, |crc, &byte| (0..8).fold(crc ^ byte as u32, |crc, _| crc >> 1 ^ (crc & 1) * 0xEDB8_8320));
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let number = |mut value: usize| {
            let mut bytes = Vec::new();
            while value > 0x7F {
                bytes.push(value as u8 & 0x7F);
                value = (value >> 7) - 1;
            }
            bytes.push(value as u8 | 0x80);
            bytes
        };
        let mut patch = [b"BPS1".to_vec(), number(from.len()), number(to.len()), number(4), b"note".to_vec(), actions.to_vec()].concat();
        patch.extend(crc32(from).to_le_bytes());
        patch.extend(crc32(to).to_le_bytes());
        patch.extend(crc32(&patch).to_le_bytes());
        patch
    }

    #[test]
    fn a_bps_patch_makes_longer_code_in_the_room_there_is() {
        let original: Vec<u8> = (0..200).collect();
        // 0..8 kept, 7 8 9 new, 4 from 100, 4 from 98, then those 7 8 9 over
        // and over
        let actions = [vec![0x80 | 7 << 2, 0x80 | 2 << 2 | 1, 7, 8, 9], vec![0x80 | 3 << 2 | 2, 200 & 0x7F, 0x80], vec![0x80 | 3 << 2 | 2, 0x80 | 6 << 1 | 1], vec![0x80 | 8 << 2 | 3, 0x80 | 8 << 1]].concat();
        let made = [&original[..8], &[7, 8, 9], &original[100..104], &original[98..102], &[7, 8, 9, 100, 101, 102, 103, 98, 99]].concat();
        let patch = bps(&original, &made, &actions);
        let mut code = [original.clone(), vec![0; 56]].concat();
        apply_bps(&mut code, &patch).unwrap();
        assert_eq!(code[..made.len()], made);
        assert!(code[made.len()..].iter().all(|&byte| byte == 0));
        // the last copy reaches what it makes
        let made = [&original[..1], &[5, 6], &[5, 6, 5, 6, 5, 6, 5, 6, 5][..]].concat();
        let patch = bps(&original[..4], &made, &[0x80, 0x80 | 1 << 2 | 1, 5, 6, 0x80 | 8 << 2 | 3, 0x80 | 1 << 1]);
        let mut code = [&original[..4], &[0; 12]].concat();
        apply_bps(&mut code, &patch).unwrap();
        assert_eq!(code[..12], made);
        for (code, patch, said) in [
            ([&original[..4], &[0; 4]].concat(), patch.clone(), "past the code's end"),
            ([&[9], &original[1..4], &[0; 12]].concat(), patch.clone(), "from other code"),
            ([&original[..4], &[0, 1, 0, 0]].concat(), patch.clone(), "from other code"),
            (original[..16].to_vec(), patch[..patch.len() - 1].to_vec(), "own checksum"),
            (original[..16].to_vec(), b"BPS1".to_vec(), "not a BPS"),
            ([&original[..4], &[0; 12]].concat(), bps(&original[..4], &made, &[0x80 | 9 << 2]), "outside the code"),
            ([&original[..4], &[0; 12]].concat(), bps(&original[..4], &made, &[0x80 | 1 << 2 | 1, 5]), "cut short"),
            ([&original[..4], &[0; 12]].concat(), bps(&original[..4], &made, &[0x80 | 3, 0x80 | 1 << 1]), "outside the code"),
            ([&original[..4], &[0; 12]].concat(), bps(&original[..4], &made, &[0x80 | 1 << 2]), "what its checksum says"),
            ([&original[..4], &[0; 12]].concat(), bps(&original[..4], &made, &[0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0xFF]), "too big"),
        ] {
            let mut now = code.clone();
            let error = apply_bps(&mut now, &patch).unwrap_err();
            assert!(error.contains(said), "{said}: {error}");
            assert_eq!(now, code);
        }
    }

    /// a mod with room of its own for its code is left to the host, whole.
    #[test]
    fn a_mod_with_an_exheader_stays_out_of_a_build() {
        let top = folder("exheader");
        let (folders, game) = (Folders::new(&top), top.join("mods").join("0000000000000001"));
        for (path, bytes) in [("a/code.ips", &b"a"[..]), ("b/code.ips", b"b"), ("b/code.bps", b"bps"), ("b/exheader.bin", b"x"), ("c/romfs/f", b"c"), ("c/exheader.bin", b"y")] {
            let path = game.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let names = |patches: &[(String, Vec<u8>)]| patches.iter().map(|(name, bytes)| format!("{name} {}", String::from_utf8_lossy(bytes))).collect::<Vec<_>>();
        assert_eq!(names(&patches(&folders, 1).unwrap()), ["a a", "b bps"]);
        assert_eq!(names(&CodeMods::find(&folders, 1, &TEXT, &[], &[]).unwrap().patches), ["a a"]);
        assert_eq!(exheader(&folders, 1), Some(("b".to_owned(), game.join("b").join("exheader.bin"))));
        std::fs::write(game.join("b").join("off"), b"").unwrap();
        assert_eq!(exheader(&folders, 1), None);
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_diff_patches_the_original_into_the_patched() {
        let original: Vec<u8> = (0..0x30000u32).map(|i| i as u8).collect();
        let mut patched = original.clone();
        patched[3] = 0xFF;
        patched[0x100..0x20100].fill(0xEE);
        patched[0x2FFFF] = 0;
        let patch = diff(&original, &patched);
        let mut code = original.clone();
        apply_ips(&mut code, &patch).unwrap();
        assert_eq!(code, patched);
        assert_eq!(diff(&original, &original), b"IPS32EEOF");
    }

    #[test]
    fn a_code_bin_goes_in_whole_over_a_patch_beside_it() {
        let top = folder("bin");
        let (game, id) = (Folders::new(&top), 0x0004_0000_0005_5D00);
        let put = |path: &str, bytes: &[u8]| {
            let path = game.mods("0004000000055D00").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("a/exefs/code.bin", &[7; 6]);
        put("a/exefs/code.ips", &ips(&[(0, &[1])]));
        put("b/code.bin", &[9; 9]);
        let mut mods = CodeMods::new(patches(&game, id).unwrap(), &[], &TEXT);
        let mut code = vec![1; 8];
        let said = mods.apply(&mut code, &TEXT);
        assert_eq!(code, [7, 7, 7, 7, 7, 7, 0, 0]);
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with("left out the mod b: its code.bin is 0x9 bytes") && said[0].ends_with("another version of the game"), "{}", said[0]);
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn mods_on_go_in_name_order_from_either_layout() {
        let top = folder("layouts");
        let put = |path: &str, bytes: &[u8]| {
            let path = top.join("mods").join("0004000000055D00").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("b citra/ExeFS/Code.IPS", b"b");
        put("a luma/code.ips", b"a");
        put("c off/code.ips", b"c");
        put("c off/off", b"");
        put("d romfs only/romfs/file.bin", b"d");
        put("e as dropped in/luma/titles/0004000000055D00/exefs/code.ips", b"e");
        put(".hidden/code.ips", b".");
        let names: Vec<(String, Vec<u8>)> = patches(&Folders::new(&top), 0x0004_0000_0005_5D00).unwrap();
        let said = [("a luma", b"a"), ("b citra", b"b"), ("e as dropped in", b"e")].map(|(name, bytes)| (name.to_owned(), bytes.to_vec()));
        assert_eq!(names, said);
        assert!(patches(&Folders::new(folder("none")), 0x0004_0000_0005_5D00).unwrap().is_empty());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn cheats_on_write_into_text_after_the_mods() {
        let top = folder("cheats");
        let (game, id) = (Folders::new(&top), 0x0004_0000_0005_5D00);
        std::fs::create_dir_all(game.cheats_folder()).unwrap();
        std::fs::create_dir_all(game.mods("0004000000055D00").join("one")).unwrap();
        std::fs::write(game.mods("0004000000055D00").join("one").join("code.ips"), ips(&[(0x10, &[1, 2, 3, 4])])).unwrap();
        let cheats = "[Code]\n*citra_enabled\n00100010 E3A00001\n[Off]\n00100020 E3A00001\n[Data]\n*citra_enabled\n08100000 00000001\n";
        std::fs::write(game.cheats("0004000000055D00"), cheats).unwrap();
        let mut mods = CodeMods::find(&game, id, &TEXT, &[], &[]).unwrap();
        assert_eq!(mods.cheats, [("Code".to_owned(), vec![(0x0010_0010, vec![0x01, 0x00, 0xA0, 0xE3])])]);
        let mut code = vec![0u8; 0x40];
        assert!(mods.apply(&mut code, &TEXT).is_empty());
        assert_eq!(code[0x10..0x14], [0x01, 0x00, 0xA0, 0xE3]);
        // the same set read by the host, from its own list, stamps the same
        let host = CodeMods::new(patches(&game, id).unwrap(), &cheats::parse(cheats), &TEXT);
        assert_eq!(host.stamp(), mods.stamp());
        assert_ne!(mods.stamp(), 0);
        let mut off = cheats::parse(cheats);
        off[0].enabled = false;
        assert_ne!(CodeMods::new(patches(&game, id).unwrap(), &off, &TEXT).stamp(), mods.stamp());
        assert_eq!(CodeMods::new(Vec::new(), &off, &TEXT).stamp(), 0);
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn what_doesnt_fit_is_left_out_and_said_why() {
        let top = folder("left-out");
        let game = Folders::new(&top);
        std::fs::create_dir_all(game.cheats_folder()).unwrap();
        for (name, patch) in [("a fine", ips(&[(0, &[1])])), ("b other version", ips(&[(0x1000, &[2])])), ("c broken", b"PATCH\0".to_vec())] {
            std::fs::create_dir_all(game.mods("0004000000055D00").join(name)).unwrap();
            std::fs::write(game.mods("0004000000055D00").join(name).join("code.ips"), patch).unwrap();
        }
        std::fs::write(game.cheats("0004000000055D00"), "[Far]\n*citra_enabled\n00101FF0 E3A00001\n").unwrap();
        let mut mods = CodeMods::find(&game, 0x0004_0000_0005_5D00, &TEXT, &[], &[]).unwrap();
        let mut code = vec![0u8; 0x40];
        let said = mods.apply(&mut code, &TEXT);
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[0].starts_with("left out the mod b other version: its code.ips writes") && said[0].ends_with("another version of the game"), "{}", said[0]);
        assert!(said[1].starts_with("left out the mod c broken") && said[1].ends_with("damaged"), "{}", said[1]);
        assert!(said[2].starts_with("left out the cheat Far"), "{}", said[2]);
        assert_eq!(code[0], 1);
        // what's left stamps as a set of only the fine one would
        let fine = CodeMods::new(vec![("a fine".to_owned(), ips(&[(0, &[1])]))], &[], &TEXT);
        assert_eq!(mods.stamp(), fine.stamp());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn modules_come_from_the_mods_on_a_later_one_over() {
        let top = folder("modules");
        let put = |path: &str, bytes: &[u8]| {
            let path = top.join("mods").join("0004000000055D00").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("a/romfs/DllField.cro", b"a");
        put("a/romfs/sub/DllBag.CRO", b"bag");
        put("b/luma/titles/0004000000055D00/romfs/dllfield.cro", b"b");
        put("c/romfs/DllBox.cro", b"c");
        put("c/off", b"");
        let game = Folders::new(&top);
        let found = modules(&game, 0x0004_0000_0005_5D00).unwrap();
        assert_eq!(found, [("DllBag".to_owned(), b"bag".to_vec()), ("dllfield".to_owned(), b"b".to_vec())]);
        let with = CodeMods::find(&game, 0x0004_0000_0005_5D00, &TEXT, &[], &[]).unwrap();
        assert!(!with.is_empty());
        assert_ne!(with.stamp(), 0);
        std::fs::remove_dir_all(top).unwrap();
    }
    #[test]
    fn a_pack_for_two_games_gives_each_its_own() {
        let top = folder("pack");
        let game = Folders::new(&top);
        for (id, other) in [("0004000000055D00", "0004000000055E00"), ("0004000000055E00", "0004000000055D00")] {
            for title in [id, other] {
                let ips = game.mods(id).join("x and y").join("luma").join("titles").join(title).join("code.ips");
                std::fs::create_dir_all(ips.parent().unwrap()).unwrap();
                std::fs::write(ips, title).unwrap();
            }
            assert_eq!(patches(&game, u64::from_str_radix(id, 16).unwrap()).unwrap(), [("x and y".to_owned(), id.as_bytes().to_vec())]);
        }
        std::fs::remove_dir_all(top).unwrap();
    }
}
