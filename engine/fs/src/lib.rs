//! ROM container parsing, NCSD cartridge images, CIA archives, NCCH
//! partitions, ExeFS, RomFS and the BLZ compression the CTR SDK applies to
//! .code.

pub mod cia;
pub mod exefs;
pub mod extras;
pub mod lz77;
pub mod ncch;
pub mod ncsd;
mod reader;
pub mod romfs;
pub mod overlay;
pub mod romfs_build;

use std::path::{Path, PathBuf};

use memmap2::Mmap;

pub use cia::{Cia, Content};
pub use exefs::ExeFs;
pub use ncch::{n3ds_application_memory, CodeSetInfo, ExHeader, MemoryType, NcchHeader, SystemMode};
pub use ncsd::Ncsd;
pub use romfs::RomFs;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("bad magic at 0x{offset:X}: expected {expected:?}, got {got:?}")]
    BadMagic {
        expected: [u8; 4],
        got: [u8; 4],
        offset: usize,
    },

    #[error("read past end of data: offset 0x{offset:X} in a {len}-byte region")]
    Truncated { offset: usize, len: usize },

    #[error("unrecognized ROM format")]
    UnknownFormat,

    #[error("cartridge has no executable partition")]
    NoExecutablePartition,

    #[error("this NCCH is encrypted (crypto method 0x{0:02X}); Zakuro needs a decrypted dump")]
    Encrypted(u8),

    #[error("this .cia is encrypted; Zakuro needs a decrypted one")]
    EncryptedCia,

    #[error("this .cia is {0}, not a game")]
    NotAGame(&'static str),

    #[error("malformed CIA: {0}")]
    BadCia(&'static str),

    #[error("the RomFS can't be read, the dump is still partly encrypted or damaged: {0}")]
    UnreadableRomFs(String),

    #[error("the game file is cut short, {have} of the {need} MiB the game needs: copy it again, or dump it again if it is short on the PC too")]
    CutShort { have: u64, need: u64 },

    #[error("ExeFS has no .code section")]
    NoCode,

    #[error("malformed BLZ stream: {0}")]
    BadLz77(&'static str),

    #[error("malformed RomFS: {0}")]
    BadRomFs(&'static str),

    #[error("path not found in RomFS: {0}")]
    PathNotFound(String),
}

/// a memory-mapped ROM file. Games are up to 4 GiB, so nothing is read eagerly.
pub struct RomImage {
    path: PathBuf,
    map: std::sync::Arc<Mmap>,
}

impl RomImage {
    pub fn open(path: impl AsRef<Path>) -> Result<RomImage, FsError> {
        let path = path.as_ref().to_path_buf();
        let file = std::fs::File::open(&path)?;
        // SAFETY: the ROM is a regular file we only ever read.
        let map = unsafe { Mmap::map(&file)? };
        Ok(RomImage { path, map: std::sync::Arc::new(map) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data(&self) -> &[u8] {
        &self.map
    }

    /// the mapping itself, for another thread to read.
    pub fn share(&self) -> std::sync::Arc<Mmap> {
        self.map.clone()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// a loaded title, the executable NCCH of a cartridge, with its headers parsed
/// and its filesystems located.
pub struct Title {
    image: RomImage,
    /// offset of the CXI inside the image.
    ncch_offset: u64,
    pub ncch: NcchHeader,
    pub exheader: ExHeader,
    pub exefs: ExeFs,
    exefs_offset: u64,
    pub romfs: Option<RomFs>,
    /// how long code is with the room a mod's exheader gives it, 0 without.
    room: usize,
    /// the game's update beside it, `<name>.update.3ds`, whose exheader and
    /// ExeFS stand in for the game's, its RomFS a second one the code opens.
    update: Option<Box<Title>>,
    /// the game's DLC beside it, `<name>.dlc.cia`.
    dlc: Option<Dlc>,
}

impl Title {
    pub fn load(path: impl AsRef<Path>) -> Result<Title, FsError> {
        let mut title = Title::open(path.as_ref())?;
        let beside = path.as_ref().with_extension("update.3ds");
        if beside.is_file() {
            match Title::open(&beside) {
                Ok(update) if update.program_id() == title.program_id() & 0xFFFF_FFFF | 0x0004_000E_0000_0000 => {
                    log::info!("the game's update v{} goes over it, {}", update.ncch.version, beside.display());
                    title.exheader = update.exheader.clone();
                    title.update = Some(Box::new(update));
                }
                Ok(update) => log::warn!("{} is title {:016X}, not this game's update, left out", beside.display(), update.program_id()),
                Err(error) => log::warn!("{} could not be read, {error}, left out", beside.display()),
            }
        }
        let beside = path.as_ref().with_extension("dlc.cia");
        if beside.is_file() {
            match Dlc::load(&beside) {
                Ok(dlc) if dlc.title_id == title.program_id() & 0xFFFF_FFFF | 0x0004_008C_0000_0000 => {
                    let held = dlc.contents.iter().filter(|content| content.offset.is_some()).count();
                    log::info!("the game's DLC v{}, {held} of its {} contents, {}", dlc.version, dlc.contents.len(), beside.display());
                    title.dlc = Some(dlc);
                }
                Ok(dlc) => log::warn!("{} is title {:016X}, not this game's DLC, left out", beside.display(), dlc.title_id),
                Err(error) => log::warn!("{} could not be read, {error}, left out", beside.display()),
            }
        }
        Ok(title)
    }

    fn open(path: &Path) -> Result<Title, FsError> {
        let image = RomImage::open(path)?;
        let data = image.data();

        let ncch_offset = if Ncsd::detect(data) {
            let ncsd = Ncsd::parse(data)?;
            log::info!(
                "NCSD cartridge, media id {:016X}, image size {} MiB",
                ncsd.media_id,
                ncsd.image_size / (1024 * 1024)
            );
            ncsd.executable_partition()?.offset
        } else if Cia::detect(data) {
            let cia = Cia::parse(data)?;
            log::info!("CIA archive, title {:016X}", cia.title_id);
            cia.executable.0
        } else if NcchHeader::detect(data) {
            0
        } else {
            return Err(FsError::UnknownFormat);
        };

        let ncch_data = &data[ncch_offset as usize..];
        let ncch = NcchHeader::parse(ncch_data)?;

        if !ncch.is_decrypted() && ncch.crypto_method() != 0 {
            return Err(FsError::Encrypted(ncch.crypto_method()));
        }
        let need = ncch_offset + ncch.content_size.min(if ncch.has_romfs() { ncch.romfs_offset + ncch.romfs_size } else { ncch.exefs_offset + ncch.exefs_size });
        if (data.len() as u64) < need {
            return Err(FsError::CutShort { have: data.len() as u64 >> 20, need: need.div_ceil(1 << 20) });
        }

        let exheader_raw = &ncch_data[NcchHeader::SIZE..NcchHeader::SIZE + ExHeader::HASHED_SIZE];
        let exheader = ExHeader::parse(exheader_raw)?;

        let exefs_offset = ncch_offset + ncch.exefs_offset;
        let exefs = ExeFs::parse(&data[exefs_offset as usize..])?;

        // a game reads its data from the RomFS, without one that reads it
        // stops on its first file
        let romfs = if ncch.has_romfs() {
            let fs = RomFs::parse(data, ncch_offset + ncch.romfs_offset)
                .map_err(|error| FsError::UnreadableRomFs(error.to_string()))?;
            Some(fs)
        } else {
            None
        };

        Ok(Title {
            image,
            ncch_offset,
            ncch,
            exheader,
            exefs,
            exefs_offset,
            romfs,
            room: 0,
            update: None,
            dlc: None,
        })
    }

    /// where the update's RomFS is in its image and how long, while there is
    /// an update with one.
    pub fn update_romfs(&self) -> Option<(u64, u64)> {
        let update = self.update.as_ref()?;
        Some((update.romfs.as_ref()?.base, update.ncch.romfs_size.saturating_sub(0x1000)))
    }

    pub fn update_image(&self) -> Option<&RomImage> {
        self.update.as_ref().map(|update| &update.image)
    }

    pub fn dlc(&self) -> Option<&Dlc> {
        self.dlc.as_ref()
    }

    pub fn image(&self) -> &RomImage {
        &self.image
    }

    pub fn ncch_offset(&self) -> u64 {
        self.ncch_offset
    }

    /// raw bytes of an ExeFS entry.
    pub fn exefs_file(&self, name: &str) -> Option<&[u8]> {
        if let Some(update) = &self.update {
            return update.exefs_file(name);
        }
        let entry = self.exefs.find(name)?;
        let start = (self.exefs_offset + exefs::HEADER_SIZE + entry.offset) as usize;
        let end = start.checked_add(entry.size as usize)?;
        self.image.data().get(start..end)
    }

    /// the executable image, decompressed if the exheader says it is BLZ'd.
    /// laid out as a mod's, it goes on in zeros to the end of .bss.
    pub fn code(&self) -> Result<Vec<u8>, FsError> {
        let raw = self.exefs_file(".code").ok_or(FsError::NoCode)?;
        let mut code = if self.exheader.compress_code { lz77::decompress(raw)? } else { raw.to_vec() };
        if self.room > code.len() {
            code.resize(self.room, 0);
        }
        Ok(code)
    }

    /// lays the code out as a mod's exheader.bin says, which makes .data or
    /// .bss longer for the mod's own code. the rest of it isn't taken.
    pub fn lay_out(&mut self, exheader: &[u8]) -> Result<(), String> {
        let mod_s = ExHeader::parse(exheader).map_err(|error| error.to_string())?;
        if mod_s.program_id != self.ncch.program_id && mod_s.program_id != self.exheader.program_id {
            return Err(format!("is for title {:016X}", mod_s.program_id));
        }
        let pages = |info: &CodeSetInfo| info.num_pages as u64 * 0x1000;
        let (text, rodata, data) = (mod_s.text, mod_s.rodata, mod_s.data);
        let end = data.address as u64 + (data.size as u64 + mod_s.bss_size as u64).next_multiple_of(0x1000).max(pages(&data));
        if [text, rodata, data].iter().any(|info| info.address % 0x1000 != 0 || info.size as u64 > pages(info))
            || text.address != self.exheader.text.address
            || text.address as u64 + pages(&text) > rodata.address as u64
            || rodata.address as u64 + pages(&rodata) > data.address as u64
            || end > 0x0400_0000
        {
            return Err("lays the code out in a way it can't be".into());
        }
        self.room = (pages(&text) + pages(&rodata) + (end - data.address as u64)) as usize;
        (self.exheader.text, self.exheader.rodata, self.exheader.data) = (text, rodata, data);
        (self.exheader.bss_size, self.exheader.stack_size) = (mod_s.bss_size, mod_s.stack_size);
        Ok(())
    }

    /// whether a mod's exheader lays the code out.
    pub fn laid_out(&self) -> bool {
        self.room > 0
    }

    /// reads len bytes at offset from a RomFS file.
    pub fn read_romfs(&self, file: &romfs::FileEntry, offset: u64, len: usize) -> Option<&[u8]> {
        let fs = self.romfs.as_ref()?;
        if offset >= file.data_size {
            return Some(&[]);
        }
        let avail = (file.data_size - offset) as usize;
        let len = len.min(avail);
        let start = (fs.file_data_offset(file) + offset) as usize;
        self.image.data().get(start..start.checked_add(len)?)
    }

    pub fn program_id(&self) -> u64 {
        self.ncch.program_id
    }

    /// human-readable one-liner for the log banner.
    pub fn describe(&self) -> String {
        format!(
            "{} [{}] title={:016X} v{}",
            self.exheader.title, self.ncch.product_code, self.ncch.program_id, self.ncch.version
        )
    }
}

/// downloadable content, from its CIA: contents a game opens by their
/// index, each an NCCH with a RomFS.
pub struct Dlc {
    image: RomImage,
    pub title_id: u64,
    pub version: u16,
    /// every content its TMD lists, those the file holds with a place.
    pub contents: Vec<Content>,
}

impl Dlc {
    pub fn load(path: impl AsRef<Path>) -> Result<Dlc, FsError> {
        let image = RomImage::open(path)?;
        if !Cia::detect(image.data()) {
            return Err(FsError::BadCia("DLC comes as a CIA"));
        }
        let (title_id, version) = Cia::title(image.data())?;
        if title_id >> 32 != 0x0004_008C {
            return Err(FsError::BadCia("it is not DLC"));
        }
        let contents = Cia::contents(image.data())?;
        if contents.iter().any(|content| content.offset.is_some() && content.encrypted()) {
            return Err(FsError::EncryptedCia);
        }
        Ok(Dlc { image, title_id, version, contents })
    }

    pub fn image(&self) -> &RomImage {
        &self.image
    }

    pub fn content(&self, index: u16) -> Option<Content> {
        self.contents.iter().find(|content| content.index == index).copied()
    }

    /// where the RomFS of the content of an index is in the image and how
    /// long, none when the file leaves it out or it is encrypted.
    pub fn romfs(&self, index: u16) -> Option<(u64, u64)> {
        let offset = self.content(index)?.offset?;
        let ncch = NcchHeader::parse(self.image.data().get(offset as usize..)?).ok()?;
        if !ncch.has_romfs() || (!ncch.is_decrypted() && ncch.crypto_method() != 0) {
            return None;
        }
        let romfs = RomFs::parse(self.image.data(), offset + ncch.romfs_offset).ok()?;
        Some((romfs.base, (offset + ncch.romfs_offset + ncch.romfs_size).saturating_sub(romfs.base)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a DLC's CIA of one delivered content, an NCCH whose RomFS holds one
    /// file: the archive, where the content starts and the level-3 image.
    fn dlc_cia(title_id: u64, flags: u16) -> (Vec<u8>, u64, Vec<u8>) {
        use crate::romfs_build::{build, BuildFile};
        // the TMD's own header, past the signature and its padding
        const TMD_HEADER: usize = 0x140;
        // its content records follow 64 content info records
        const RECORDS: usize = 0xC4 + 64 * 0x24;
        let level3 = build(&[BuildFile { path: "addon.bin".into(), data: vec![1, 2, 3, 4] }]);
        // the NCCH: its header, an IVFC header a page long, the level-3 image
        let romfs_offset = 0x200;
        let romfs_size = (0x1000 + level3.len()).next_multiple_of(0x200);
        let mut content = vec![0u8; romfs_offset + romfs_size];
        content[0x100..0x104].copy_from_slice(b"NCCH");
        content[0x1B0..0x1B4].copy_from_slice(&((romfs_offset / 0x200) as u32).to_le_bytes());
        content[0x1B4..0x1B8].copy_from_slice(&((romfs_size / 0x200) as u32).to_le_bytes());
        // flags[7]: decrypted, and with a RomFS
        content[0x18F] = 4;
        content[romfs_offset..romfs_offset + 4].copy_from_slice(b"IVFC");
        content[romfs_offset + 4..romfs_offset + 8].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        // level 3's blocks are a page, which is where its image then starts
        content[romfs_offset + 0x0C + 2 * 0x18 + 0x10..][..4].copy_from_slice(&12u32.to_le_bytes());
        content[romfs_offset + 0x1000..romfs_offset + 0x1000 + level3.len()].copy_from_slice(&level3);

        let (certificates, ticket) = (0xA00u32, 0x350u32);
        let tmd_size = TMD_HEADER + RECORDS + 0x30;
        let tmd_offset = (0x2020u64 + certificates as u64).next_multiple_of(0x40) + ticket as u64;
        let tmd_offset = tmd_offset.next_multiple_of(0x40);
        let mut data = vec![0u8; 0x2020];
        data[..4].copy_from_slice(&0x2020u32.to_le_bytes());
        data[0x08..0x0C].copy_from_slice(&certificates.to_le_bytes());
        data[0x0C..0x10].copy_from_slice(&ticket.to_le_bytes());
        data[0x10..0x14].copy_from_slice(&(tmd_size as u32).to_le_bytes());
        // content 0 is the one the file holds
        data[0x20] = 0x80;
        data.resize(tmd_offset as usize + tmd_size, 0);
        let tmd = &mut data[tmd_offset as usize..];
        tmd[..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        let header = &mut tmd[TMD_HEADER..];
        header[0x4C..0x54].copy_from_slice(&title_id.to_be_bytes());
        header[0x9C..0x9E].copy_from_slice(&0x0400u16.to_be_bytes());
        header[0x9E..0xA0].copy_from_slice(&1u16.to_be_bytes());
        let record = &mut header[RECORDS..];
        record[0x00..0x04].copy_from_slice(&1u32.to_be_bytes());
        record[0x06..0x08].copy_from_slice(&flags.to_be_bytes());
        record[0x08..0x10].copy_from_slice(&(content.len() as u64).to_be_bytes());

        let content_offset = (tmd_offset + tmd_size as u64).next_multiple_of(0x40);
        data.resize(content_offset as usize + content.len(), 0);
        data[content_offset as usize..].copy_from_slice(&content);
        (data, content_offset, level3)
    }

    #[test]
    fn a_dlc_content_reads_through_its_romfs() {
        let (data, content_offset, level3) = dlc_cia(0x0004_008C_0016_4800, 0);
        let path = std::env::temp_dir().join(format!("pn-dlc-{}.cia", std::process::id()));
        std::fs::write(&path, &data).unwrap();
        let dlc = Dlc::load(&path).unwrap();
        assert_eq!(dlc.title_id, 0x0004_008C_0016_4800);
        assert_eq!(dlc.version, 0x0400);

        // everything past the IVFC header, which is what a game reads
        let (offset, size) = dlc.romfs(0).expect("content 0 has a RomFS");
        assert_eq!(offset, content_offset + 0x200 + 0x1000);
        assert_eq!(size, (0x1000 + level3.len() as u64).next_multiple_of(0x200) - 0x1000);
        assert_eq!(&dlc.image().data()[offset as usize..][..level3.len()], level3);
        // and an index its TMD does not list is simply not there
        assert_eq!(dlc.romfs(1), None);

        // a game is not DLC, and a content too encrypted to read is refused
        std::fs::write(&path, dlc_cia(0x0004_0000_0016_4800, 0).0).unwrap();
        assert!(matches!(Dlc::load(&path), Err(FsError::BadCia(_))));
        std::fs::write(&path, dlc_cia(0x0004_008C_0016_4800, 1).0).unwrap();
        assert!(matches!(Dlc::load(&path), Err(FsError::EncryptedCia)));
    }
}
