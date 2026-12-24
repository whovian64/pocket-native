//! 3dsrecomp as a library, for tools that find a 3DS title's code or
//! recompile it themselves.
//!
//! rom reads the title, discover finds its functions, codegen writes them as
//! C against recomp.h, with any overrides in place of the functions they
//! replace, and compile builds that into a shared or a static library. port
//! makes a program of a title out of the static one. abi is the interface
//! the code runs against, which loads the shared one from Rust with the
//! host feature.
//!
//! ```no_run
//! let title = recomp3ds::rom::Title::load("game.3ds")?;
//! for (name, program) in recomp3ds::programs(&title)? {
//!     let analysis = recomp3ds::discover::analyze(&program);
//!     println!("{name}, {} functions", analysis.functions.len());
//! }
//! # Ok::<(), recomp3ds::rom::Error>(())
//! ```

pub use recomp_abi as abi;
pub mod arm;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod bare;
pub mod build;
pub mod codegen;
pub mod compile;
pub mod cro;
pub mod decrypt;
pub mod discover;
pub mod image;
pub mod kit;
pub mod migrate;
pub mod overrides;
pub mod parts;
pub mod phone;
pub mod port;
pub mod precache;
pub mod rom;
pub mod shaders;
pub mod swap;
pub mod thumb;
pub mod update;
#[cfg(feature = "verify")]
pub mod verify;

use discover::Program;
use rom::{u32_at, DirEntry, Error, FileEntry, RomFs, Title};

/// the title's programs, the executable first and then its modules, each
/// named and ready for discovery.
pub fn programs(title: &Title) -> Result<Vec<(String, Program)>, Error> {
    let image = image::Image::from_title(title)?;
    let files = module_files(title);
    let crs = static_module(title);
    let exports = crs.as_ref().map(|module| module.code_exports()).unwrap_or_default();
    let imported_from_executable = crs.as_ref().map(|module| imported(&files, crs.as_ref(), module)).unwrap_or_default();
    let mut programs = vec![("executable".to_owned(), image.into_program(&exports, &imported_from_executable))];
    programs.extend(files.iter().filter_map(|(module, bytes)| {
        Some((module.name.clone(), module.program(bytes, &imported(&files, crs.as_ref(), module))?))
    }));
    Ok(programs)
}

/// the code addresses in module that the other modules, and the executable
/// through its crs, take from it without a name, which nothing else may lead
/// to.
pub fn imported(files: &[(cro::Module, Vec<u8>)], crs: Option<&cro::Module>, module: &cro::Module) -> Vec<u32> {
    files
        .iter()
        .map(|(other, _)| other)
        .chain(crs)
        .flat_map(|other| &other.anonymous_imports)
        .filter(|(name, _)| *name == module.name)
        .filter_map(|&(_, tag)| module.code_address(tag))
        .collect()
}

/// the main executable's module description, the static.crs every title
/// carries in its RomFS.
pub fn static_module(title: &Title) -> Option<cro::Module> {
    let romfs = title.romfs.as_ref()?;
    let file = romfs.lookup("static.crs").ok()?;
    cro::parse(&title.read_romfs(&file, 0, file.data_size as usize)?)
}

/// every CRO module in the RomFS with its file.
pub fn module_files(title: &Title) -> Vec<(cro::Module, Vec<u8>)> {
    let Some(romfs) = &title.romfs else { return Vec::new() };
    let mut found = Vec::new();
    if let Ok(root) = romfs.root() {
        find_modules(romfs, &root, &mut found);
    }
    let mut files = found
        .into_iter()
        .filter(|file| !file.name.to_ascii_lowercase().ends_with(".sarc") || title.read_romfs(file, 0, 12).is_some_and(|head| packed(&head).is_some()))
        .filter_map(|file| title.read_romfs(&file, 0, file.data_size as usize))
        .flat_map(|bytes| match packed(&bytes) {
            Some(count) => unpack(&bytes, count),
            None => vec![bytes],
        })
        .filter_map(|bytes| Some((cro::parse(&bytes)?, bytes)))
        .collect::<Vec<_>>();
    // a mod's module goes in place of the game's of the same name
    for bytes in &title.mod_modules {
        if let Some(module) = cro::parse(bytes) {
            files.retain(|(other, _)| other.name != module.name);
            files.push((module, bytes.clone()));
        }
    }
    files
}

/// each module the title's code is translated from, by name, with its hash,
/// see [abi::mods::module_hash].
pub fn module_hashes(title: &Title) -> Vec<(String, u64)> {
    module_files(title).into_iter().map(|(module, bytes)| (module.name, abi::mods::module_hash(&bytes))).collect()
}

/// how many files a "SARC" archive with a "CRC" table holds, Smash Bros.
/// keeps its modules in one
fn packed(bytes: &[u8]) -> Option<usize> {
    (bytes.get(..4)? == b"SARC" && bytes.get(8..12)? == b"CRC\0").then(|| u32_at(bytes, 4) as usize)
}

/// the files of such an archive: from +0x10 each one's hash, offset, size
/// and size packed, packed with zlib
fn unpack(bytes: &[u8], count: usize) -> Vec<Vec<u8>> {
    (0..count)
        .filter_map(|i| {
            let entry = bytes.get(0x10 + 16 * i..0x20 + 16 * i)?;
            let (offset, size, packed) = (u32_at(entry, 4) as usize, u32_at(entry, 8) as usize, u32_at(entry, 12) as usize);
            let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(bytes.get(offset..offset.checked_add(packed)?)?, size).ok()?;
            (out.len() == size).then_some(out)
        })
        .collect()
}

fn find_modules(romfs: &RomFs, dir: &DirEntry, files: &mut Vec<FileEntry>) {
    for (_, file) in romfs.files(dir) {
        let name = file.name.to_ascii_lowercase();
        if name.ends_with(".cro") || name.ends_with(".sarc") {
            files.push(file);
        }
    }
    for (_, subdir) in romfs.subdirs(dir) {
        find_modules(romfs, &subdir, files);
    }
}
