//! a .cia, or an encrypted .3ds/.cci, as a decrypted .3ds, what
//! tools/cia2cci.py does: original (0x2C) and 7.x (0x25), 9.3 (0x18) and 9.6
//! (0x1B) crypto, seeded titles refused. a partition an older tool decrypted
//! and left its crypto flag set only has the flag fixed, and needs no keys.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;

const MU: u64 = 0x200;
const PLAIN: [&[u8]; 4] = [b".code", b"banner", b"icon", b"logo"];
const CHUNK: u64 = 16 << 20;

/// the console's keys from its aes_keys.txt, by lowercase name.
pub type Keys = HashMap<String, u128>;

pub fn load_keys(path: &Path) -> Result<Keys, String> {
    let text = std::fs::read(path).map_err(|e| format!("{}, {e}", path.display()))?;
    let text = String::from_utf8_lossy(&text);
    let pairs = text.trim_start_matches('\u{feff}').lines().filter_map(|line| {
        let (name, value) = line.trim().split_once('=')?;
        Some((name.trim().to_ascii_lowercase(), u128::from_str_radix(value.trim(), 16).ok()?))
    });
    Ok(pairs.collect())
}

/// the key the console's scrambler makes of a slot's key X and a key Y.
fn normal_key(keys: &Keys, slot: u8, key_y: u128) -> Result<Aes128, String> {
    let x = keys.get(&format!("slot0x{slot:02x}keyx"));
    let generator = keys.get("generator");
    let (Some(&x), Some(&generator)) = (x, generator) else {
        let missing: Vec<String> = [(x.is_none(), format!("slot0x{slot:02X}KeyX")), (generator.is_none(), "generator".into())].into_iter().filter_map(|(gone, name)| gone.then_some(name)).collect();
        return Err(format!("the aes_keys.txt given has no {} line: it needs your console's full aes_keys.txt", missing.join(" or ")));
    };
    Ok(Aes128::new(&GenericArray::from(((x.rotate_left(2) ^ key_y).wrapping_add(generator)).rotate_left(87).to_be_bytes())))
}

/// AES-CTR over a partition's section, from a byte offset into it.
struct Ctr {
    key: Aes128,
    counter: u128,
}

impl Ctr {
    fn new(key: &Aes128, partition: u64, kind: u8, offset: u64) -> Ctr {
        Ctr { key: key.clone(), counter: ((partition as u128) << 64 | (kind as u128) << 56).wrapping_add((offset / 16) as u128) }
    }

    fn apply(&mut self, data: &mut [u8]) {
        let mut stream: Vec<_> = (0..data.len().div_ceil(16) as u128).map(|i| GenericArray::from(self.counter.wrapping_add(i).to_be_bytes())).collect();
        self.counter = self.counter.wrapping_add(stream.len() as u128);
        self.key.encrypt_blocks(&mut stream);
        for (byte, key) in data.iter_mut().zip(stream.iter().flatten()) {
            *byte ^= key;
        }
    }
}

/// AES-CBC decryption of whole blocks.
pub fn cbc(key: &Aes128, mut iv: [u8; 16], data: &mut [u8]) {
    let mut blocks: Vec<_> = data.chunks_exact(16).map(GenericArray::clone_from_slice).collect();
    key.decrypt_blocks(&mut blocks);
    for (block, plain) in data.chunks_exact_mut(16).zip(blocks) {
        let cipher: [u8; 16] = block.try_into().unwrap();
        for ((byte, plain), iv) in block.iter_mut().zip(plain).zip(iv) {
            *byte = plain ^ iv;
        }
        iv = cipher;
    }
}

/// where a ticket's or TMD's body starts, past its signature.
fn body(signed: &[u8]) -> Result<usize, String> {
    match signed.get(..4).map(|kind| u32::from_be_bytes(kind.try_into().unwrap())) {
        Some(0x10000 | 0x10003) => Ok(0x240),
        Some(0x10001 | 0x10004) => Ok(0x140),
        Some(0x10002 | 0x10005) => Ok(0x80),
        _ => Err("a ticket or TMD with a signature of a kind not known".into()),
    }
}

/// the ticket's title key, opened with the common key it names.
pub fn title_key(ticket: &[u8], keys: Option<&Keys>) -> Result<Aes128, String> {
    let at = body(ticket)?;
    let field = |from: usize, to: usize| ticket.get(at + from..at + to).ok_or("the ticket is cut short");
    let common = format!("common{}", field(0xB1, 0xB2)?[0]);
    let Some((keys, &common_key)) = keys.and_then(|keys| Some((keys, keys.get(&common)?))) else {
        return Err(format!("the .cia is encrypted with its title key, as eShop games are: it needs your console's full aes_keys.txt, with the slot0x3DKeyX and {common} lines"));
    };
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(field(0x9C, 0xA4)?);
    let mut key: [u8; 16] = field(0x7F, 0x8F)?.try_into().unwrap();
    cbc(&normal_key(keys, 0x3D, common_key)?, iv, &mut key);
    Ok(Aes128::new(&GenericArray::from(key)))
}

/// a TMD's contents: id, index, type and size.
pub fn contents(tmd: &[u8]) -> Result<Vec<(u32, u16, u16, u64)>, String> {
    let at = body(tmd)?;
    let count = tmd.get(at + 0x9E..at + 0xA0).map(|bytes| u16::from_be_bytes(bytes.try_into().unwrap())).ok_or("the TMD is cut short")?;
    (0..count as usize)
        .map(|i| {
            let record = tmd.get(at + 0x9C4 + i * 0x30..at + 0x9C4 + i * 0x30 + 16).ok_or("the TMD is cut short")?;
            let word = |from: usize, to: usize| record[from..to].iter().fold(0u64, |value, &byte| value << 8 | byte as u64);
            Ok((word(0, 4) as u32, word(4, 6) as u16, word(6, 8) as u16, word(8, 16)))
        })
        .collect()
}

/// the IV a .cia content's CBC starts from, its index.
pub fn content_iv(index: u16) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[..2].copy_from_slice(&index.to_be_bytes());
    iv
}

/// what a partition is read from: a file or a content of a .cia.
pub trait ReadAt {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> std::io::Result<()>;
}

impl<R: Read + Seek> ReadAt for R {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.seek(SeekFrom::Start(at))?;
        self.read_exact(buf)
    }
}

/// a content encrypted with the title key, read as if it weren't: a block in
/// CBC needs only the one before it.
struct Opened<'a> {
    file: &'a mut File,
    base: u64,
    key: Aes128,
    index: u16,
}

impl ReadAt for Opened<'_> {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let at = at - self.base;
        let start = at / 16 * 16;
        let mut iv = content_iv(self.index);
        if start > 0 {
            self.file.read_at(self.base + start - 16, &mut iv)?;
        }
        let mut data = vec![0u8; ((at + buf.len() as u64).div_ceil(16) * 16 - start) as usize];
        self.file.read_at(self.base + start, &mut data)?;
        cbc(&self.key, iv, &mut data);
        buf.copy_from_slice(&data[(at - start) as usize..][..buf.len()]);
        Ok(())
    }
}

fn copy_region(src: &mut dyn ReadAt, from: u64, dst: &mut (impl Write + Seek), to: u64, size: u64, mut cipher: Option<Ctr>) -> std::io::Result<()> {
    dst.seek(SeekFrom::Start(to))?;
    let mut buf = vec![0u8; size.min(CHUNK) as usize];
    let mut done = 0;
    while done < size {
        let chunk = &mut buf[..(size - done).min(CHUNK) as usize];
        src.read_at(from + done, chunk)?;
        if let Some(cipher) = &mut cipher {
            cipher.apply(chunk);
        }
        dst.write_all(chunk)?;
        done += chunk.len() as u64;
    }
    Ok(())
}

fn word(header: &[u8], at: usize) -> u64 {
    u32::from_le_bytes(header[at..at + 4].try_into().unwrap()) as u64
}

fn decrypt_contents(src: &mut dyn ReadAt, from: u64, dst: &mut (impl Write + Seek), to: u64, header: &[u8], keys: &Keys) -> Result<(), String> {
    let io = |e: std::io::Error| format!("decrypting, {e}");
    if header[0x18F] & 0x20 != 0 {
        return Err("the game is seeded, which needs the console's seeddb, and that isn't supported".into());
    }
    let (exefs, exefs_size) = (word(header, 0x1A0) * MU, word(header, 0x1A4) * MU);
    let (romfs, romfs_size) = (word(header, 0x1B0) * MU, word(header, 0x1B4) * MU);
    let key_y = u128::from_be_bytes(header[..16].try_into().unwrap());
    let partition = u64::from_le_bytes(header[0x108..0x110].try_into().unwrap());
    let slot = match header[0x18B] {
        0x00 => 0x2C,
        0x01 => 0x25,
        0x0A => 0x18,
        0x0B => 0x1B,
        other => return Err(format!("the game's crypto, 0x{other:02X}, is not one known")),
    };
    let (base, secondary) = (normal_key(keys, 0x2C, key_y)?, normal_key(keys, slot, key_y)?);
    if word(header, 0x180) > 0 {
        copy_region(src, from + 0x200, dst, to + 0x200, 0x800, Some(Ctr::new(&base, partition, 1, 0))).map_err(io)?;
        copy_region(src, from + 0xA00, dst, to + 0xA00, 0x400, Some(Ctr::new(&base, partition, 1, 0x800))).map_err(io)?;
    }
    if exefs_size > 0 {
        let mut files = [0u8; 0x200];
        src.read_at(from + exefs, &mut files).map_err(io)?;
        Ctr::new(&base, partition, 2, 0).apply(&mut files);
        dst.seek(SeekFrom::Start(to + exefs)).and_then(|_| dst.write_all(&files)).map_err(io)?;
        for file in files[..0xA0].chunks_exact(16) {
            let (offset, size) = (word(file, 8), word(file, 12));
            if size == 0 {
                continue;
            }
            let name = &file[..file[..8].iter().position(|&b| b == 0).unwrap_or(8)];
            let key = if name == b"icon" || name == b"banner" { &base } else { &secondary };
            let at = 0x200 + offset;
            copy_region(src, from + exefs + at, dst, to + exefs + at, size.div_ceil(MU) * MU, Some(Ctr::new(key, partition, 2, at))).map_err(io)?;
        }
    }
    if romfs_size > 0 {
        copy_region(src, from + romfs, dst, to + romfs, romfs_size, Some(Ctr::new(&secondary, partition, 3, 0))).map_err(io)?;
    }
    Ok(())
}

/// copies a partition, decrypted, from src at from to dst at to.
pub fn ncch(src: &mut dyn ReadAt, from: u64, dst: &mut (impl Write + Seek), to: u64, size: u64, keys: Option<&Keys>, needed: bool) -> Result<(), String> {
    let io = |e: std::io::Error| format!("decrypting, {e}");
    let mut header = [0u8; 0x200];
    src.read_at(from, &mut header).map_err(io)?;
    if &header[0x100..0x104] != b"NCCH" {
        return Err("a partition of the game is not an NCCH".into());
    }
    copy_region(src, from, dst, to, size, None).map_err(io)?;
    if header[0x18F] & 0x04 != 0 {
        return Ok(());
    }
    let (exefs, exefs_size) = (word(&header, 0x1A0) * MU, word(&header, 0x1A4) * MU);
    let romfs = word(&header, 0x1B0) * MU;
    let mut start = [0u8; 8];
    src.read_at(from + if exefs_size > 0 { exefs } else { romfs }, &mut start).map_err(io)?;
    // older tools decrypted the contents and left the flag set, some only the
    // game's and not the manual's or the update's, which it can do without
    let name = &start[..start.iter().position(|&b| b == 0).unwrap_or(8)];
    if !(exefs_size > 0 && PLAIN.contains(&name) || exefs_size == 0 && &start[..4] == b"IVFC") {
        match keys {
            None if !needed => return Ok(()),
            None => return Err("the game is encrypted: put your console's aes_keys.txt next to it or in the kit's folder, or give it with --keys".into()),
            Some(keys) => decrypt_contents(src, from, dst, to, &header, keys)?,
        }
    }
    header[0x18B] = 0;
    header[0x18F] = header[0x18F] & !0x03 | 0x04;
    dst.seek(SeekFrom::Start(to)).and_then(|_| dst.write_all(&header)).map_err(io)
}

/// input decrypted into output, a card image keeping its layout and a .cia
/// made into one.
pub fn decrypt(input: &Path, output: &Path, keys: Option<&Keys>) -> Result<(), String> {
    let io = |e: std::io::Error| format!("decrypting, {e}");
    if std::fs::canonicalize(input).ok() == std::fs::canonicalize(output).ok() && output.exists() {
        return Err("refusing to write over the game being decrypted".into());
    }
    let mut src = File::open(input).map_err(|e| format!("{}, {e}", input.display()))?;
    let mut dst = File::create(output).map_err(|e| format!("{}, {e}", output.display()))?;
    let mut header = [0u8; 0x200];
    src.read_at(0, &mut header).map_err(io)?;
    if &header[0x100..0x104] == b"NCSD" {
        // a cartridge image keeps its layout, each partition decrypted where
        // it is
        let table: Vec<(u64, u64)> = (0..8).map(|i| (word(&header, 0x120 + 8 * i) * MU, word(&header, 0x124 + 8 * i) * MU)).collect();
        let first = table.iter().filter(|(_, size)| *size > 0).map(|(at, _)| *at).min().ok_or("the card image has no partitions")?;
        copy_region(&mut src, 0, &mut dst, 0, first, None).map_err(io)?;
        let length = src.metadata().map_err(io)?.len();
        let mut end = 0;
        for (i, &(at, size)) in table.iter().enumerate().filter(|(_, (_, size))| *size > 0) {
            if at + size > length {
                if i == 0 {
                    return Err(format!("the file stops at {} MB, before the game's end at {} MB: it looks cut short, copy or dump it again", length >> 20, (at + size) >> 20));
                }
                // a trimmed copy can lose the manual or update at its end,
                // the game does without them
                println!("partition {i} isn't all in the file, left out");
                dst.seek(SeekFrom::Start(0x120 + 8 * i as u64)).and_then(|_| dst.write_all(&[0; 8])).map_err(io)?;
                continue;
            }
            ncch(&mut src, at, &mut dst, at, size, keys, i == 0)?;
            end = end.max(at + size);
        }
        return dst.set_len(end).map_err(io);
    }
    let field = |at: usize| word(&header, at);
    let align = |at: u64| (at + 63) & !63;
    let (certificates, ticket_size, tmd_size) = (field(0x08), field(0x0C), field(0x10));
    let ticket_at = align(align(field(0)) + certificates);
    let tmd_at = align(ticket_at + ticket_size);
    let mut read = |at: u64, size: u64| {
        let mut data = vec![0u8; size as usize];
        src.read_at(at, &mut data).map(|_| data).map_err(io)
    };
    let (ticket, tmd) = (read(ticket_at, ticket_size)?, read(tmd_at, tmd_size)?);
    let mut key = None;
    let (mut table, mut at, mut to) = (Vec::new(), align(tmd_at + tmd_size), 0x4000);
    let mut title = [0u8; 8];
    for (_, index, kind, size) in contents(&tmd)? {
        if index < 8 {
            // some tools decrypt the contents and leave the TMD saying otherwise
            let mut magic = [0u8; 4];
            src.read_at(at + 0x100, &mut magic).map_err(io)?;
            let encrypted = kind & 1 != 0 && &magic != b"NCCH";
            if encrypted && key.is_none() {
                key = Some(title_key(&ticket, keys)?);
            }
            let mut opened;
            let content: &mut dyn ReadAt = match key.clone().filter(|_| encrypted) {
                Some(key) => {
                    opened = Opened { file: &mut src, base: at, key, index };
                    &mut opened
                }
                None => &mut src,
            };
            ncch(content, at, &mut dst, to, size, keys, true)?;
            if table.is_empty() {
                content.read_at(at + 0x108, &mut title).map_err(io)?;
            }
            table.push((index, to, size));
            to += size.div_ceil(MU) * MU;
        }
        at += align(size);
    }
    let mut ncsd = [0u8; 0x400];
    ncsd[0x100..0x104].copy_from_slice(b"NCSD");
    // the title version, from the TMD's, to tell a newer update by
    (ncsd[0x310], ncsd[0x311]) = (tmd[0x140 + 0x9D], tmd[0x140 + 0x9C]);
    ncsd[0x104..0x108].copy_from_slice(&((to / MU) as u32).to_le_bytes());
    ncsd[0x108..0x110].copy_from_slice(&title);
    for (index, at, size) in table {
        let entry = 0x120 + index as usize * 8;
        ncsd[entry..entry + 4].copy_from_slice(&((at / MU) as u32).to_le_bytes());
        ncsd[entry + 4..entry + 8].copy_from_slice(&(size.div_ceil(MU) as u32).to_le_bytes());
    }
    ncsd[0x18D] = 1;
    ncsd[0x18F] = 0x02;
    dst.seek(SeekFrom::Start(0)).and_then(|_| dst.write_all(&ncsd)).and_then(|_| dst.set_len(to)).map_err(io)
}

/// a DLC's .cia decrypted, its layout kept: a game asks for its contents by
/// the numbers its TMD gives them.
pub fn dlc(input: &Path, output: &Path, keys: Option<&Keys>) -> Result<(), String> {
    let io = |e: std::io::Error| format!("decrypting, {e}");
    let mut src = File::open(input).map_err(|e| format!("{}, {e}", input.display()))?;
    let mut dst = File::create(output).map_err(|e| format!("{}, {e}", output.display()))?;
    let length = src.metadata().map_err(io)?.len();
    let mut header = vec![0u8; crate::rom::CIA_HEADER_SIZE as usize];
    src.read_at(0, &mut header).map_err(io)?;
    let align = |at: u64| at.next_multiple_of(64);
    let ticket_at = align(align(word(&header, 0)) + word(&header, 0x08));
    let tmd_at = align(ticket_at + word(&header, 0x0C));
    let mut read = |at: u64, size: u64| {
        if at + size > length {
            return Err("the .cia is cut short".to_owned());
        }
        let mut data = vec![0u8; size as usize];
        src.read_at(at, &mut data).map(|_| data).map_err(io)
    };
    let (ticket, tmd) = (read(ticket_at, word(&header, 0x0C))?, read(tmd_at, word(&header, 0x10))?);
    let mut at = align(tmd_at + tmd.len() as u64);
    copy_region(&mut src, 0, &mut dst, 0, at.min(length), None).map_err(io)?;
    let mut key = None;
    for (i, (_, index, kind, size)) in contents(&tmd)?.into_iter().enumerate() {
        if header[0x20 + index as usize / 8] & 0x80 >> (index % 8) == 0 {
            continue;
        }
        if at + size > length {
            return Err("the .cia is cut short".into());
        }
        let mut magic = [0u8; 4];
        src.read_at(at + 0x100, &mut magic).map_err(io)?;
        if kind & 1 != 0 && &magic != b"NCCH" {
            let key = match &key {
                Some(key) => Aes128::clone(key),
                None => key.insert(title_key(&ticket, keys)?).clone(),
            };
            ncch(&mut Opened { file: &mut src, base: at, key, index }, at, &mut dst, at, size, keys, true)?;
        } else {
            ncch(&mut src, at, &mut dst, at, size, keys, true)?;
        }
        let flags = tmd_at + (body(&tmd)? + 0x9C4 + i * 0x30 + 6) as u64;
        dst.seek(SeekFrom::Start(flags)).and_then(|_| dst.write_all(&(kind & !1).to_be_bytes())).map_err(io)?;
        at = align(at + size);
    }
    dst.set_len(at).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a card trimmed past its game: what's missing at the end is left out,
    /// a game cut short is named so.
    #[test]
    fn a_trimmed_card_keeps_its_game() {
        let dir = std::env::temp_dir().join(format!("pn-trimmed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut card = vec![0u8; 0x600];
        card[0x100..0x104].copy_from_slice(b"NCSD");
        card[0x120..0x128].copy_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
        card[0x158..0x160].copy_from_slice(&[3, 0, 0, 0, 8, 0, 0, 0]);
        card[0x300..0x304].copy_from_slice(b"NCCH");
        card[0x38F] = 0x04;
        let (input, output) = (dir.join("in.3ds"), dir.join("out.3ds"));
        std::fs::write(&input, &card).unwrap();
        decrypt(&input, &output, None).unwrap();
        let out = std::fs::read(&output).unwrap();
        assert_eq!((out.len(), &out[0x158..0x160]), (0x600, &[0u8; 8][..]));
        card[0x124] = 9;
        std::fs::write(&input, &card).unwrap();
        assert!(decrypt(&input, &output, None).unwrap_err().contains("cut short"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// a decrypted .cia needs no keys, its TMD saying so or not, whatever the
    /// file is named, and one still encrypted asks for them.
    #[test]
    fn a_decrypted_cia_needs_no_keys() {
        let dir = std::env::temp_dir().join(format!("pn-cia-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ticket, tmd, content) = (0x2040, 0x2040 + 0x380, 0x2040 + 0x380 + 0xB40);
        let mut cia = vec![0u8; content + 0x400];
        cia[..4].copy_from_slice(&0x2020u32.to_le_bytes());
        cia[0x0C..0x10].copy_from_slice(&0x350u32.to_le_bytes());
        cia[0x10..0x14].copy_from_slice(&0xB34u32.to_le_bytes());
        for signed in [ticket, tmd] {
            cia[signed..signed + 4].copy_from_slice(&0x10004u32.to_be_bytes());
        }
        cia[tmd + 0x140 + 0x9F] = 1;
        cia[tmd + 0x140 + 0x9C4 + 14] = 4;
        cia[content + 0x100..content + 0x104].copy_from_slice(b"NCCH");
        cia[content + 0x108..content + 0x110].copy_from_slice(&0x0004_0000_0E4C_3200u64.to_le_bytes());
        cia[content + 0x18F] = 0x04;
        let (input, output) = (dir.join("game.cci"), dir.join("out.3ds"));
        for flag in [0, 1] {
            cia[tmd + 0x140 + 0x9C4 + 7] = flag;
            std::fs::write(&input, &cia).unwrap();
            decrypt(&input, &output, None).unwrap();
            let out = std::fs::read(&output).unwrap();
            assert_eq!((&out[0x100..0x104], &out[0x108..0x110], &out[0x4100..0x4104]), (&b"NCSD"[..], &0x0004_0000_0E4C_3200u64.to_le_bytes()[..], &b"NCCH"[..]));
        }
        cia[content + 0x100] = 0;
        std::fs::write(&input, &cia).unwrap();
        assert!(decrypt(&input, &output, None).unwrap_err().contains("aes_keys.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// a DLC's contents come out readable where they were, one the file
    /// leaves out still told of, and its TMD no longer calling them encrypted.
    #[test]
    fn a_dlc_keeps_its_layout() {
        let dir = std::env::temp_dir().join(format!("pn-dlc-kit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ticket, tmd, first) = (0x2040, 0x2040 + 0x380, 0x2040 + 0x380 + 0xBC0);
        let mut cia = vec![0u8; first + 0x800];
        cia[..4].copy_from_slice(&0x2020u32.to_le_bytes());
        cia[0x0C..0x10].copy_from_slice(&0x350u32.to_le_bytes());
        cia[0x10..0x14].copy_from_slice(&0xB94u32.to_le_bytes());
        // contents 0 and 5, 1 left out
        cia[0x20] = 0x84;
        for signed in [ticket, tmd] {
            cia[signed..signed + 4].copy_from_slice(&0x10004u32.to_be_bytes());
        }
        cia[tmd + 0x140 + 0x9F] = 3;
        for (i, (index, flags)) in [(0, 1), (1, 1), (5, 0)].into_iter().enumerate() {
            let record = tmd + 0x140 + 0x9C4 + i * 0x30;
            (cia[record + 5], cia[record + 7], cia[record + 14]) = (index, flags, 4);
        }
        for (i, at) in [first, first + 0x400].into_iter().enumerate() {
            cia[at + 0x100..at + 0x104].copy_from_slice(b"NCCH");
            cia[at + 0x18F] = 0x04;
            cia[at + 0x300] = 0xD0 + i as u8;
        }
        let plain = cia.clone();
        let keys: Keys = [("common0".to_owned(), 7u128), ("slot0x3dkeyx".to_owned(), 9u128), ("generator".to_owned(), 5u128)].into_iter().collect();
        let key = title_key(&cia[ticket..ticket + 0x350], Some(&keys)).unwrap();
        let mut before = content_iv(0);
        for block in cia[first..first + 0x400].chunks_exact_mut(16) {
            block.iter_mut().zip(before).for_each(|(byte, with)| *byte ^= with);
            key.encrypt_block(GenericArray::from_mut_slice(block));
            before.copy_from_slice(block);
        }
        let (input, output) = (dir.join("in.cia"), dir.join("out.cia"));
        std::fs::write(&input, &cia).unwrap();
        assert!(dlc(&input, &output, None).unwrap_err().contains("aes_keys.txt"));
        dlc(&input, &output, Some(&keys)).unwrap();
        let out = std::fs::read(&output).unwrap();
        assert!(out[first..] == plain[first..] && out[..tmd] == plain[..tmd]);
        assert_eq!(contents(&out[tmd..]).unwrap(), [(0, 0, 0, 0x400), (0, 1, 1, 0x400), (0, 5, 0, 0x400)]);
        std::fs::write(&input, &cia[..first + 0x600]).unwrap();
        assert!(dlc(&input, &output, Some(&keys)).unwrap_err().contains("cut short"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// FIPS-197's AES-128 example, encrypting through CTR's counter block and
    /// decrypting through CBC.
    #[test]
    fn ctr_and_cbc_are_aes_as_the_standard_gives_it() {
        let key = Aes128::new(&GenericArray::from(0x000102030405060708090a0b0c0d0e0fu128.to_be_bytes()));
        let expected = 0x69c4e0d86a7b0430d8cdb78070b4c55au128.to_be_bytes();
        let mut ctr = Ctr { key: key.clone(), counter: 0x00112233445566778899aabbccddeeff };
        let mut zeros = [0u8; 16];
        ctr.apply(&mut zeros);
        assert_eq!(zeros, expected);
        let mut block = expected;
        cbc(&key, [0; 16], &mut block);
        assert_eq!(block, 0x00112233445566778899aabbccddeeffu128.to_be_bytes());
    }

    /// the counter for a partition: its id little end first, the section's
    /// kind, and the block the offset is in.
    #[test]
    fn the_counter_starts_from_the_partition_id_and_kind() {
        let key = Aes128::new(&GenericArray::from([0u8; 16]));
        let ctr = Ctr::new(&key, 0x0004000000054000, 2, 0x400);
        assert_eq!(ctr.counter.to_be_bytes(), [0x00, 0x04, 0x00, 0x00, 0x00, 0x05, 0x40, 0x00, 0x02, 0, 0, 0, 0, 0, 0, 0x40]);
    }
}
