//! the interface between the code 3dsrecomp generates and the programs that
//! run it. recomp.h is the C side and this is the same thing in Rust, which
//! a test holds to the header's layout. docs/interface.md describes it.
//! mods has the code mods a library is built with and carries, layout the
//! folders a game's files are in, and cheats
//! the cheat files that some of them come from, found the patches that
//! find their place by the game's code.

pub mod cheats;
pub mod found;
pub mod folders;
pub mod live;
#[cfg(all(unix, feature = "load"))]
pub mod low;
pub mod mods;
#[cfg_attr(not(feature = "load"), allow(dead_code, unused_imports))]
pub mod pieces;

use std::ffi::{c_char, c_void, CStr};
#[cfg(feature = "load")]
use std::path::Path;
use std::path::PathBuf;

/// recomp.h, which the generated code includes.
pub const HEADER: &str = include_str!("../recomp.h");

/// the interface version, which code has to match to be run.
pub const ABI: u32 = 8;

/// the version a library built with code mods says it is, which engines
/// from before code mods refuse rather than run it on the code without them.
pub const ABI_MODS: u32 = 9;

/// the oldest version the host still runs, whose code stops at every svc
/// and never reaches the host's.
pub const OLDEST_ABI: u32 = 5;

/// why the code gave control back.
pub const EXIT_NONE: u32 = 0;
pub const EXIT_SVC: u32 = 1;
pub const EXIT_BUDGET: u32 = 2;
pub const EXIT_UNWIND: u32 = 3;

pub const MOST_AT_ONCE: i32 = 1 << 15;

pub type Code = unsafe extern "C" fn(*mut Context);

/// where 3dsrecomp build installs libraries for hosts to find, one per
/// title, in the system's place for a program's data.
pub fn library_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|home| home.join(".local/share")))
    };
    dir.map(|dir| dir.join("3dsrecomp"))
}

/// the file a title's library goes by, named after its title id, with the
/// system's extension for them, so, dll or dylib.
pub fn library_name(program_id: u64) -> String {
    // a library built for another machine, RECOMP_TARGET, is named as it
    let extension = std::env::var("RECOMP_TARGET").ok().filter(|target| !target.is_empty()).map_or(std::env::consts::DLL_EXTENSION, |target| if target.contains("windows") { "dll" } else { "so" });
    format!("{program_id:016X}.{extension}")
}

/// the library installed for a title, if there is one.
pub fn installed(program_id: u64) -> Option<PathBuf> {
    let path = library_dir()?.join(library_name(program_id));
    path.is_file().then_some(path)
}

#[repr(C)]
pub struct Host {
    pub read8: unsafe extern "C" fn(*mut Context, u32) -> u8,
    pub read16: unsafe extern "C" fn(*mut Context, u32) -> u16,
    pub read32: unsafe extern "C" fn(*mut Context, u32) -> u32,
    pub write8: unsafe extern "C" fn(*mut Context, u32, u8),
    pub write16: unsafe extern "C" fn(*mut Context, u32, u16),
    pub write32: unsafe extern "C" fn(*mut Context, u32, u32),
    pub interpret: unsafe extern "C" fn(*mut Context, u32, u32),
    pub lookup: unsafe extern "C" fn(*mut Context, u32) -> Option<Code>,
    pub svc: unsafe extern "C" fn(*mut Context, u32),
}

#[repr(C)]
pub struct Context {
    pub r: [u32; 16],
    pub n: u8,
    pub z: u8,
    pub c: u8,
    pub v: u8,
    pub q: u8,
    pub thumb: u8,
    pub ge: u8,
    pub exclusive: u8,
    pub budget: i32,
    pub exit: u32,
    pub svc: u32,
    pub depth: u32,
    pub exclusive_address: u32,
    pub tls: u32,
    pub read_pages: *const *mut u8,
    pub write_pages: *const *mut u8,
    pub vfp: *mut u32,
    pub fpscr: *mut u32,
    pub host: *const Host,
    pub user: *mut c_void,
    pub fastmem: *mut u8,
    pub exclusive_value: u64,
}

#[repr(C)]
pub struct Entry {
    pub address: u32,
    pub code: Code,
}

/// a module's code, whose entries are offsets from where it gets loaded.
#[repr(C)]
pub struct Module {
    name: *const c_char,
    base: *mut u32,
    pub size: u32,
    count: u32,
    entries: *const Entry,
}

impl Module {
    pub fn name(&self) -> &str {
        // SAFETY: the generated table holds string literals
        unsafe { CStr::from_ptr(self.name) }.to_str().unwrap_or_default()
    }

    pub fn entries(&self) -> &[Entry] {
        // SAFETY: the table lives as long as the code does
        unsafe { std::slice::from_raw_parts(self.entries, self.count as usize) }
    }
}

/// the tables of code linked into the program itself rather than loaded
/// from a library, which is how a program 3dsrecomp port made runs.
#[derive(Debug, Clone, Copy)]
pub struct Linked {
    program_id: u64,
    abi: u32,
    entries: *const c_void,
    count: u32,
    modules: *const c_void,
    module_count: u32,
}

impl Linked {
    /// # Safety
    ///
    /// the pointers and counts have to be the recomp_ symbols of code that
    /// 3dsrecomp generated, linked into this program.
    pub unsafe fn new(
        program_id: u64,
        abi: u32,
        entries: *const c_void,
        count: u32,
        modules: *const c_void,
        module_count: u32,
    ) -> Linked {
        Linked { program_id, abi, entries, count, modules, module_count }
    }

    /// the title the code was recompiled from.
    pub fn program_id(&self) -> u64 {
        self.program_id
    }
}

// SAFETY: the tables live as long as the program and are read only, apart
// from the module bases, which only the thread running the code touches.
unsafe impl Send for Linked {}
unsafe impl Sync for Linked {}

/// code 3dsrecomp generated, from a library or linked in.
pub struct Library {
    entries: *const Entry,
    count: usize,
    modules: *const Module,
    module_count: usize,
    /// the modules placed somewhere, as base, size and index, which a core
    /// may look in while another places one.
    placed: std::sync::RwLock<Vec<(u32, u32, usize)>>,
    /// built with RECOMP_FASTMEM, so the host has to give it Context::fastmem.
    fastmem: bool,
    /// its recomp_shared, none in a library from before it.
    shared: Option<*mut u8>,
    /// the code mods it was built with: their stamp, and the bytes they
    /// changed as an IPS32 patch of the code.
    mods: Option<(u64, *const u8, usize)>,
    /// the modules it was translated from, by name, with their hashes, none
    /// in a library from before the list.
    module_hashes: Option<Vec<(String, u64)>>,
    /// the code its functions came from, see [live], none in a library from
    /// before that, those written by hand, and the way out of translated
    /// ones.
    ranges: Option<(*const [u32; 3], usize)>,
    replaced: *const live::Replaced,
    taken_out: usize,
    piece: Option<pieces::Piece>,
    joined: Option<pieces::Joined>,
    trouble: Option<String>,
    /// the library the tables are in, none when they are linked in.
    #[cfg(feature = "load")]
    _library: Option<libloading::Library>,
}

// SAFETY: as for Linked
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    /// a library 3dsrecomp build made.
    #[cfg(feature = "load")]
    pub fn open(path: &Path) -> Result<Library, String> {
        Library::open_most(path, u64::MAX)
    }

    #[cfg(feature = "load")]
    pub fn open_most(path: &Path, most: u64) -> Result<Library, String> {
        let size = |n: usize| std::fs::metadata(pieces::path(path, n)).map_or(0, |about| about.len());
        let mut all = size(0);
        let first = Library::open_one(path)?;
        if first.piece.is_none() {
            return Ok(first);
        }
        let mut parts = vec![std::sync::Arc::new(first)];
        let mut trouble = None;
        while all < most {
            all = all.saturating_add(size(parts.len()));
            match Library::open_piece(path, parts.len()) {
                Ok(Some(next)) if next.beside(&parts[0]) => parts.push(std::sync::Arc::new(next)),
                Ok(None) => break,
                other => {
                    let error = other.err().unwrap_or_else(|| "it is of other code".to_owned());
                    trouble = Some(format!("piece {} and those after it are left out, {error}", parts.len()));
                    break;
                }
            }
        }
        Ok(Library { trouble, ..Library::join(parts) })
    }

    #[cfg(feature = "load")]
    pub fn open_piece(path: &Path, n: usize) -> Result<Option<Library>, String> {
        let path = pieces::path(path, n);
        if !path.exists() {
            return Ok(None);
        }
        pieces::open(&path).map(Some)
    }

    pub fn beside(&self, other: &Library) -> bool {
        self.piece.as_ref().map(|piece| piece.stamp) == other.piece.as_ref().map(|piece| piece.stamp)
    }

    /// whether the pieces at path are all of the game's.
    #[cfg(feature = "load")]
    pub fn is_whole(&self, path: &Path) -> bool {
        let parts = self.parts();
        let stamp = parts.first().and_then(|part| part.piece.as_ref()).map(|piece| piece.stamp);
        stamp.is_some_and(|stamp| std::fs::read_to_string(pieces::whole(path)).is_ok_and(|text| text == pieces::whole_text(stamp, parts.len())))
    }

    pub fn join(parts: Vec<std::sync::Arc<Library>>) -> Library {
        let first = parts[0].clone();
        let (modules, module_count, fastmem, mods, module_hashes) = (first.modules, first.module_count, first.fastmem, first.mods, first.module_hashes.clone());
        let joined = pieces::Joined::new(parts);
        Library {
            entries: first.entries,
            count: 0,
            modules,
            module_count,
            placed: std::sync::RwLock::new(Vec::new()),
            fastmem,
            shared: None,
            mods,
            module_hashes,
            ranges: None,
            replaced: std::ptr::null(),
            taken_out: 0,
            piece: None,
            joined: Some(joined),
            trouble: None,
            #[cfg(feature = "load")]
            _library: None,
        }
    }

    pub fn parts(&self) -> &[std::sync::Arc<Library>] {
        if let Some(joined) = &self.joined {
            return &joined.parts;
        }
        &[]
    }

    pub fn code(&self) -> std::ops::Range<usize> {
        self.piece.as_ref().map_or(0..0, |piece| piece.code())
    }

    #[cfg(feature = "load")]
    fn open_one(path: &Path) -> Result<Library, String> {
        if pieces::is(path) {
            return pieces::open(path);
        }
        // SAFETY: a library 3dsrecomp built, whose symbols have the types
        // recomp.h gives them, which the version check makes sure of
        unsafe {
            let library = libloading::Library::new(path).map_err(|e| e.to_string())?;
            let symbol = |name: &[u8]| -> Result<*const c_void, String> {
                library.get::<*const c_void>(name).map(|s| *s).map_err(|e| e.to_string())
            };
            let linked = Linked {
                program_id: 0,
                abi: *(symbol(b"recomp_abi")? as *const u32),
                entries: symbol(b"recomp_entries")?,
                count: *(symbol(b"recomp_entry_count")? as *const u32),
                modules: symbol(b"recomp_modules")?,
                module_count: *(symbol(b"recomp_module_count")? as *const u32),
            };
            let mut code = Library::linked(&linked)?;
            code.fastmem = symbol(b"recomp_fastmem").is_ok();
            code.shared = symbol(b"recomp_shared").ok().map(|shared| shared as *mut u8);
            code.mods = symbol(b"recomp_mods_stamp").ok().map(|stamp| {
                let size = symbol(b"recomp_mods_size").map_or(0, |size| *(size as *const u32) as usize);
                let patch = symbol(b"recomp_mods").map_or(std::ptr::null(), |patch| patch as *const u8);
                (*(stamp as *const u64), patch, if patch.is_null() { 0 } else { size })
            });
            if let Ok(text) = symbol(b"recomp_module_hashes") {
                let text = std::ffi::CStr::from_ptr(text as *const std::ffi::c_char).to_string_lossy();
                code.module_hashes = Some(text.lines().filter_map(|line| {
                    let (name, hash) = line.rsplit_once(' ')?;
                    Some((name.to_owned(), u64::from_str_radix(hash, 16).ok()?))
                }).collect());
            }
            if let (Ok(ranges), Ok(count)) = (symbol(b"recomp_ranges"), symbol(b"recomp_range_count")) {
                code.ranges = Some((ranges as *const [u32; 3], *(count as *const u32) as usize));
                code.replaced = symbol(b"recomp_replaced").map_or(std::ptr::null(), |replaced| replaced as *const live::Replaced);
                code.taken_out = symbol(b"recomp_taken_out").map_or(0, |out| out as usize);
            }
            code._library = Some(library);
            Ok(code)
        }
    }

    /// whether the code reads and writes memory through Context::fastmem,
    /// which the host then has to set.
    pub fn needs_fastmem(&self) -> bool {
        self.fastmem
    }

    pub fn needs_low(&self) -> bool {
        let low = |library: &Library| library.piece.as_ref().is_some_and(|piece| !piece.far);
        low(self) || self.parts().iter().any(|part| low(part))
    }

    /// whether another core's code may run beside this one, its strex and
    /// swp atomic then; set before any of it runs.
    pub fn set_shared(&self, shared: bool) {
        self.parts().iter().for_each(|part| part.set_shared(shared));
        if let Some(flag) = self.shared {
            // SAFETY: the library's own byte for this, nothing running yet
            unsafe { *flag = shared as u8 }
        }
    }

    /// the stamp of the code mods it was built with and the patch of what
    /// they changed in the code, none for a library built with none.
    pub fn code_mods(&self) -> Option<(u64, &[u8])> {
        // SAFETY: the patch lives as long as the library does
        self.mods.map(|(stamp, patch, size)| (stamp, if size == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(patch, size) } }))
    }

    /// whether the library lists the modules it was translated from.
    pub fn knows_modules(&self) -> bool {
        self.module_hashes.is_some()
    }

    /// the hash of the module called name the library was translated from,
    /// see [mods::module_hash].
    pub fn module_hash(&self, name: &str) -> Option<u64> {
        self.module_hashes.as_ref()?.iter().find(|(module, _)| module == name).map(|&(_, hash)| hash)
    }

    /// whether the library says which code its functions came from, so that
    /// the host can change it while the game runs.
    pub fn knows_code(&self) -> bool {
        self.ranges.is_some() || self.joined.is_some()
    }

    pub fn in_pieces(&self) -> bool {
        self.joined.is_some()
    }

    pub fn title(&self) -> Option<u64> {
        self.piece.as_ref().or_else(|| self.parts().first()?.piece.as_ref()).map(|piece| piece.title)
    }

    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref().or_else(|| self.joined.as_ref()?.trouble.as_deref())
    }

    /// the functions with code in changed, the guest's addresses in order.
    pub fn homes(&self, changed: &[std::ops::Range<u32>]) -> std::collections::BTreeSet<u32> {
        // SAFETY: the table lives as long as the library does
        self.ranges.map(|(ranges, count)| live::homes(unsafe { std::slice::from_raw_parts(ranges, count) }, changed)).unwrap_or_default()
    }

    /// every way into a function that homes gave, those written by hand for
    /// code of it too.
    pub fn ways_in(&self, home: u32) -> Vec<live::WayIn> {
        let code = |address: u32| self.entries().binary_search_by_key(&address, |entry| entry.address).ok().map(|i| self.entries()[i].code);
        // SAFETY: home is the library's, and its entry point the function
        let mut ways = code(live::entry(home)).map_or_else(Vec::new, |code| unsafe { live::ways_in(home, code, self.taken_out) });
        let mut at = self.replaced;
        while !at.is_null() {
            // SAFETY: the table ends with one that has no code
            let (replaced, next) = unsafe { (&*at, at.add(1)) };
            let Some(original) = replaced.original else { break };
            if replaced.home == live::entry(home) {
                ways.push(live::WayIn::Code(original as usize));
                ways.extend(code(replaced.address).map(|code| live::WayIn::Code(code as usize)));
            }
            at = next;
        }
        ways.sort_unstable();
        ways.dedup();
        ways
    }

    /// the code linked into the program.
    pub fn linked(linked: &Linked) -> Result<Library, String> {
        if !(OLDEST_ABI..=ABI_MODS).contains(&linked.abi) {
            return Err(format!("it was built for version {} of the interface, this is {ABI_MODS}", linked.abi));
        }
        Ok(Library {
            entries: linked.entries as *const Entry,
            count: linked.count as usize,
            modules: linked.modules as *const Module,
            module_count: linked.module_count as usize,
            placed: std::sync::RwLock::new(Vec::new()),
            fastmem: false,
            shared: None,
            mods: None,
            module_hashes: None,
            ranges: None,
            replaced: std::ptr::null(),
            taken_out: 0,
            piece: None,
            joined: None,
            trouble: None,
            #[cfg(feature = "load")]
            _library: None,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        // SAFETY: the table lives as long as the code does
        unsafe { std::slice::from_raw_parts(self.entries, self.count) }
    }

    pub fn modules(&self) -> &[Module] {
        // SAFETY: as above
        unsafe { std::slice::from_raw_parts(self.modules, self.module_count) }
    }

    pub fn starts(&self, unit: usize) -> Vec<u32> {
        let entries = || if unit == 0 { self.entries() } else { self.modules()[unit - 1].entries() };
        self.joined.as_ref().map_or_else(|| entries().iter().map(|entry| entry.address).collect(), |joined| joined.starts(unit))
    }

    /// how many functions and modules there is code for.
    pub fn describe(&self) -> String {
        let pieces = if self.parts().is_empty() { String::new() } else { format!(" in {} pieces", self.parts().len()) };
        format!("{} entry points, {} modules{pieces}", self.joined.as_ref().map_or(self.count, pieces::Joined::count), self.module_count)
    }

    /// the code that can run from address, bit 0 set for Thumb, in the
    /// executable or in a module that is placed.
    pub fn lookup(&self, address: u32) -> Option<Code> {
        let find = |entries: &[Entry], address: u32| {
            entries.binary_search_by_key(&address, |entry| entry.address).ok().map(|i| entries[i].code)
        };
        let own = || self.joined.as_ref().map_or_else(|| find(self.entries(), address), |joined| joined.lookup(0, address));
        own().or_else(|| {
            let placed = self.placed.read().unwrap_or_else(|poisoned| poisoned.into_inner());
            let &(base, _, index) = placed.iter().find(|&&(base, size, _)| address.wrapping_sub(base) < size)?;
            self.joined.as_ref().map_or_else(|| find(self.modules()[index].entries(), address - base), |joined| joined.lookup(index + 1, address - base))
        })
    }

    /// the module called name.
    pub fn module_index(&self, name: &str) -> Option<usize> {
        self.modules().iter().position(|module| module.name() == name)
    }

    /// tells the code of module index where it was loaded, zero when it goes
    /// away.
    pub fn place(&self, index: usize, base: u32) {
        let module = &self.modules()[index];
        match &self.joined {
            Some(joined) => joined.place(index + 1, base),
            // SAFETY: base points at the module's variable beside the code, which
            // the code only reads on entry
            None => unsafe { *module.base = base },
        }
        let size = module.size;
        let mut placed = self.placed.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        placed.retain(|&(_, _, i)| i != index);
        if base != 0 {
            placed.push((base, size, index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    use std::process::Command;

    /// prints the header's layout, the way the lines below expect it.
    const LAYOUT: &str = r#"
#include <stddef.h>
#include <stdio.h>
#include "recomp.h"

#define SIZE(type) printf(#type " %zu\n", sizeof(type))
#define AT(type, field) printf(#type "." #field " %zu\n", offsetof(type, field))

int main(void) {
    SIZE(Context);
    AT(Context, r); AT(Context, n); AT(Context, z); AT(Context, c); AT(Context, v);
    AT(Context, q); AT(Context, thumb); AT(Context, ge); AT(Context, exclusive);
    AT(Context, budget); AT(Context, exit); AT(Context, svc); AT(Context, depth);
    AT(Context, exclusive_address); AT(Context, tls); AT(Context, read_pages);
    AT(Context, write_pages); AT(Context, vfp); AT(Context, fpscr); AT(Context, host);
    AT(Context, user);
    SIZE(Host);
    AT(Host, read8); AT(Host, read16); AT(Host, read32); AT(Host, write8);
    AT(Host, write16); AT(Host, write32); AT(Host, interpret); AT(Host, lookup); AT(Host, svc);
    SIZE(Entry);
    AT(Entry, address); AT(Entry, code);
    SIZE(Module);
    AT(Module, name); AT(Module, base); AT(Module, size); AT(Module, count); AT(Module, entries);
    printf("RECOMP_ABI %d\n", RECOMP_ABI);
    printf("EXIT_NONE %d\nEXIT_SVC %d\nEXIT_BUDGET %d\nEXIT_UNWIND %d\n", EXIT_NONE, EXIT_SVC, EXIT_BUDGET, EXIT_UNWIND);
    return 0;
}
"#;

    macro_rules! at {
        ($lines:ident, $type:ident, $($field:ident),*) => {
            $lines.push(format!("{} {}", stringify!($type), size_of::<$type>()));
            $($lines.push(format!("{}.{} {}", stringify!($type), stringify!($field), offset_of!($type, $field)));)*
        };
    }

    /// recomp.h and the structs here describe the same memory, which a C
    /// program built from the header reports on.
    #[test]
    fn the_header_has_the_same_layout() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("recomp.h"), HEADER).unwrap();
        std::fs::write(dir.join("layout.c"), LAYOUT).unwrap();
        // CC, else the first compiler there is, which on Windows is rarely cc
        let compilers = std::env::var("CC").map_or_else(|_| vec!["cc".to_owned(), "gcc".to_owned(), "clang".to_owned()], |cc| vec![cc]);
        let math: &[&str] = if cfg!(unix) { &["-lm"] } else { &[] };
        let built = compilers.iter().any(|compiler| {
            Command::new(compiler)
                .args(["-w", "-o", "layout", "layout.c"])
                .args(math)
                .current_dir(&dir)
                .status()
                .is_ok_and(|status| status.success())
        });
        if !built {
            eprintln!("no C compiler to build the header with, its layout went unchecked");
            return;
        }
        let output = Command::new(dir.join("layout")).output().unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let header: Vec<String> = String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect();

        let mut lines = Vec::new();
        at!(lines, Context, r, n, z, c, v, q, thumb, ge, exclusive, budget, exit, svc, depth, exclusive_address, tls,
            read_pages, write_pages, vfp, fpscr, host, user);
        at!(lines, Host, read8, read16, read32, write8, write16, write32, interpret, lookup, svc);
        at!(lines, Entry, address, code);
        at!(lines, Module, name, base, size, count, entries);
        lines.push(format!("RECOMP_ABI {ABI}"));
        for (name, value) in
            [("EXIT_NONE", EXIT_NONE), ("EXIT_SVC", EXIT_SVC), ("EXIT_BUDGET", EXIT_BUDGET), ("EXIT_UNWIND", EXIT_UNWIND)]
        {
            lines.push(format!("{name} {value}"));
        }
        assert_eq!(header, lines);
    }

    /// a library built with code mods gives back their stamp and patch, one
    /// built with none gives none.
    #[cfg(all(unix, feature = "load"))]
    #[test]
    fn a_library_carries_its_code_mods() {
        let dir = std::env::temp_dir().join(format!("recomp-abi-mods-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("recomp.h"), HEADER).unwrap();
        let tables = "#include \"recomp.h\"\nRECOMP_EXPORT const uint32_t recomp_abi = RECOMP_ABI;\nRECOMP_EXPORT const uint32_t recomp_entry_count = 0;\nRECOMP_EXPORT const Entry recomp_entries[1];\nRECOMP_EXPORT const uint32_t recomp_module_count = 0;\nRECOMP_EXPORT const Module recomp_modules[1];\n";
        std::fs::write(dir.join("entries.c"), tables).unwrap();
        let patch: Vec<u8> = (0..100u8).collect();
        std::fs::write(dir.join("mods.c"), mods::source(0x0123_4567_89AB_CDEF, &patch)).unwrap();
        std::fs::write(dir.join("modules.c"), mods::modules_source(&[("DllField".to_owned(), 0xFEDC_BA98_7654_3210), ("a\"b\\c".to_owned(), 1)])).unwrap();
        let compiler = std::env::var("CC").unwrap_or_else(|_| "cc".to_owned());
        let build = |name: &str, sources: &[&str]| {
            Command::new(&compiler).args(["-w", "-shared", "-fPIC", "-o", name]).args(sources).current_dir(&dir).status().is_ok_and(|status| status.success())
        };
        if !build("with.so", &["entries.c", "mods.c", "modules.c"]) || !build("without.so", &["entries.c"]) {
            eprintln!("no C compiler to build a library with, its code mods went unchecked");
            return;
        }
        let with = Library::open(&dir.join("with.so")).unwrap();
        assert_eq!(with.code_mods(), Some((0x0123_4567_89AB_CDEF, &patch[..])));
        assert_eq!((with.module_hash("DllField"), with.module_hash("DllBag")), (Some(0xFEDC_BA98_7654_3210), None));
        // a name that would close the C string comes back whole
        assert_eq!(with.module_hash("a\"b\\c"), Some(1));
        let without = Library::open(&dir.join("without.so")).unwrap();
        assert_eq!((without.code_mods(), without.knows_modules()), (None, false));
        drop(with);
        std::fs::remove_dir_all(&dir).ok();
    }
}
