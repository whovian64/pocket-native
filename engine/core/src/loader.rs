//! turning a ROM into a running process.

use zakuro_common::memory_map::*;
use zakuro_common::ConsoleModel;
use zakuro_fs::ncch::{CodeSetInfo, ExHeader};
use zakuro_fs::{MemoryType, Title};

use crate::memory::{self, MemoryState, Permission};
use crate::{Config, System};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Fs(#[from] zakuro_fs::FsError),
    #[error("the code image is too small for the segments the exheader describes")]
    ShortCodeImage,
    #[error("{0}")]
    Library(String),
}

/// the main thread's stack ends where the shared-memory region begins, which
/// is what the retail kernel does.
const STACK_TOP: u32 = SHARED_MEMORY_VADDR;

/// the regions the game's SMDH lets it run in, one bit each from Japan's.
pub fn region_lockout(path: impl AsRef<std::path::Path>) -> Option<u32> {
    let title = Title::load(path).ok()?;
    Some(u32::from_le_bytes(title.exefs_file("icon")?.get(0x2018..0x201C)?.try_into().ok()?))
}

/// the title id of a game's file, of an update's or DLC's too.
pub fn title_id(path: impl AsRef<std::path::Path>) -> Option<u64> {
    zakuro_fs::extras::title_of(path.as_ref()).map(|(id, _)| id)
}

/// the game's name in its SMDH, the English one, else the Japanese one.
pub fn name(path: impl AsRef<std::path::Path>) -> Option<String> {
    named(Title::load(path).ok()?.exefs_file("icon")?)
}

/// its name and its large icon, 48 by 48 pixels.
pub fn name_and_icon(path: impl AsRef<std::path::Path>) -> Option<(Option<String>, Option<Vec<u8>>)> {
    let title = Title::load(path).ok()?;
    let smdh = title.exefs_file("icon")?;
    Some((named(smdh), smdh.get(0x24C0..0x36C0).map(icon)))
}

/// RGB565 in tiles of 8 by 8 to rows of RGBA.
fn icon(tiles: &[u8]) -> Vec<u8> {
    let mut out = vec![255; 48 * 48 * 4];
    for (at, texel) in tiles.as_chunks::<2>().0.iter().enumerate() {
        let (tile, within) = (at / 64, at % 64);
        let bits = |from: usize| (0..3).map(|bit| (within >> (from + 2 * bit) & 1) << bit).sum::<usize>();
        let (x, y) = (tile % 6 * 8 + bits(0), tile / 6 * 8 + bits(1));
        let texel = u16::from_le_bytes(*texel);
        let (red, green, blue) = ((texel >> 11) as u8, (texel >> 5 & 0x3F) as u8, (texel & 0x1F) as u8);
        out[(y * 48 + x) * 4..][..3].copy_from_slice(&[red << 3 | red >> 2, green << 2 | green >> 4, blue << 3 | blue >> 2]);
    }
    out
}

fn named(smdh: &[u8]) -> Option<String> {
    [1, 0].into_iter().find_map(|language| {
        let short = smdh.get(8 + language * 0x200..)?.get(..0x80)?;
        let units: Vec<u16> = short.as_chunks::<2>().0.iter().map(|&unit| u16::from_le_bytes(unit)).take_while(|&unit| unit != 0).collect();
        Some(String::from_utf16_lossy(&units).split_whitespace().collect::<Vec<_>>().join(" ")).filter(|name| !name.is_empty())
    })
}

pub fn load(path: impl AsRef<std::path::Path>, mut config: Config) -> Result<System, LoadError> {
    let mut title = Title::load(path)?;
    log::info!("loaded {}", title.describe());
    if let Some((name, path)) = &config.exheader {
        match std::fs::read(path).map_err(|error| error.to_string()).and_then(|exheader| title.lay_out(&exheader)) {
            Ok(()) => log::info!("the code laid out as the mod {name}'s exheader.bin says"),
            Err(error) => log::warn!("the mod {name}'s exheader.bin {error}, its code may not fit"),
        }
    }

    let exheader = &title.exheader;
    let region = match exheader.memory_type {
        MemoryType::Application => memory::MemoryRegion::Application,
        MemoryType::System => memory::MemoryRegion::System,
        MemoryType::Base => memory::MemoryRegion::Base,
    };

    // a title marked New3DS-only runs as one, one with a New3DS system mode
    // when the player asks, and the rest as on an Old 3DS
    let n3ds_memory = zakuro_fs::n3ds_application_memory(exheader.n3ds_system_mode);
    // the New 3DS's own games have their unique ids from 0xF7000, as
    // Xenoblade Chronicles 3D, whose header still says Old 3DS, or a KTR
    // product code, as Minecraft's, which panics in an Old 3DS's memory
    let n3ds_only = (0xF7000..0xF8000).contains(&(title.program_id() >> 8 & 0xF_FFFF)) || title.ncch.product_code.starts_with("KTR");
    config.new3ds = title.ncch.platform() == 2 || n3ds_only || config.new3ds && n3ds_memory.is_some();
    if config.new3ds {
        config.model = ConsoleModel::New3ds;
    }
    let (app_bytes, app_mem_type) = match n3ds_memory {
        Some(memory) if config.new3ds => memory,
        _ => (exheader.system_mode.application_memory(), exheader.system_mode as u32),
    };

    let mut system = System::new(config);
    system.services.dlp.smdh = title.exefs_file("icon").map(<[u8]>::to_vec).unwrap_or_default();
    let library = match system.config.linked {
        Some(_) => None,
        None => open_library(&system, &title)?,
    };
    let low = library.as_ref().map_or_else(crate::newer::watches, |(library, _)| library.needs_low());
    system.memory = memory::Memory::with_view(system.config.new3ds, app_bytes, low).with_linear_base(linear_heap_base(system.config.new3ds));
    system.kernel = crate::kernel::Kernel::new(
        title.program_id(),
        region,
        linear_heap_base(system.config.new3ds),
    );

    map_special_pages(&mut system, app_bytes, app_mem_type);
    let library = library.filter(|(library, path)| {
        let fits = library.fits(system.memory.fastmem());
        if !fits {
            log::warn!("could not use {}, it was built for a processor or a view of memory this host has not, interpreting everything", path.display());
        }
        fits
    });
    map_code(&mut system, &title, library.as_ref().and_then(|(library, _)| library.code_mods()))?;
    map_stack(&mut system, exheader.stack_size);

    system.kernel.heap_top = HEAP_VADDR;

    // the main thread starts at the beginning of .text.
    let entry = exheader.text.address;
    let priority = exheader.main_thread_priority as u32;
    let main = system.kernel.create_thread(
        "main",
        entry,
        STACK_TOP,
        0,
        priority,
        exheader.ideal_processor as i32,
    );
    system.map_tls_page(main);
    system.kernel.reschedule_pending = true;

    log::info!(
        "entry 0x{entry:08X}, stack top 0x{STACK_TOP:08X}, priority {priority}, {} MiB app memory",
        app_bytes / (1024 * 1024)
    );

    if let Some(linked) = &system.config.linked {
        if linked.program_id() != title.program_id() {
            log::warn!(
                "the code linked in is for title {:016X}, not {:016X}, interpreting everything",
                linked.program_id(),
                title.program_id()
            );
        } else {
            match crate::recompiled::Library::linked(linked) {
                Ok(library) => {
                    log::info!("running the recompiled code linked in, {}", library.describe());
                    system.recompiled = Some(std::sync::Arc::new(library));
                }
                Err(error) => log::warn!("could not use the code linked in, {error}, interpreting everything"),
            }
        }
    } else if let Some((library, path)) = library {
        log::info!("running recompiled code from {}, {}", path.display(), library.describe());
        library.tell_trouble();
        system.recompiled = Some(std::sync::Arc::new(library));
        let text = exheader_text(&title);
        system.hints = Some(crate::hints::Hints::new(&path, text));
    }

    if let Some(path) = &system.config.recompiled {
        system.newer = crate::newer::Newer::watch(path, system.recompiled.as_deref(), system.memory.low());
    }

    if system.config.hardware_renderer && system.config.software_draws {
        match system.gpu.enable_panel() {
            Ok(()) => log::info!("switch: drawing in software, the screens shown through OpenGL ES"),
            Err(error) => log::warn!("{error}, drawing in software with no panel"),
        }
    } else if system.config.hardware_renderer {
        match system.gpu.enable_hardware_renderer(system.config.resolution) {
            Ok(name) => log::info!("drawing on {name}"),
            Err(error) => log::warn!("{error}, drawing in software"),
        }
    }

    if let Some(romfs) = title.romfs.as_ref().filter(|_| !system.config.romfs_mods.is_empty()) {
        system.services.fs.mods = zakuro_fs::overlay::Overlay::new(romfs, &system.config.romfs_mods).map(std::sync::Arc::new);
        match &system.services.fs.mods {
            Some(mods) => log::info!("mods: {} files replaced, {} added", mods.replaced, mods.added),
            None => log::info!("mods: nothing in {} folders", system.config.romfs_mods.len()),
        }
    }
    system.title = Some(title);
    Ok(system)
}

/// a system with no title, the screens shown for Download Play's page.
pub fn empty(config: Config) -> System {
    let mut system = System::new(config);
    if system.config.hardware_renderer {
        if let Err(error) = system.gpu.enable_panel() {
            log::warn!("{error}, nothing shown");
        }
    }
    system
}

/// the recompiled code for the title, from where the config says or where
/// 3dsrecomp build installed it, none to interpret it all.
fn open_library(system: &System, title: &Title) -> Result<Option<(crate::recompiled::Library, std::path::PathBuf)>, LoadError> {
    let Some(path) = system.config.recompiled.clone().or_else(|| installed(system, title)) else { return Ok(None) };
    let path = if path.is_dir() { path.join(recomp_abi::library_name(title.program_id())) } else { path };
    let most = if crate::newer::watches() && !recomp_abi::pieces::whole(&path).is_file() { crate::newer::FIRST } else { u64::MAX };
    match crate::recompiled::Library::open(&path, most) {
        Ok(library) => Ok(Some((library, path))),
        Err(error) if error.contains("of the interface") => {
            Err(LoadError::Library(format!("could not load {}, {error}", path.display())))
        }
        Err(error) => {
            log::warn!("could not load {}, {error}, interpreting everything", path.display());
            Ok(None)
        }
    }
}

/// where the executable's code is.
fn exheader_text(title: &Title) -> std::ops::Range<u32> {
    let text = &title.exheader.text;
    text.address..text.address + text.num_pages * PAGE_SIZE
}

/// the library 3dsrecomp build installed for the title, when the system is
/// to look for one.
fn installed(system: &System, title: &Title) -> Option<std::path::PathBuf> {
    if !system.config.find_recompiled {
        return None;
    }
    let found = recomp_abi::installed(title.program_id());
    if found.is_none() {
        log::info!(
            "no recompiled code for {:016X}, interpreting, 3dsrecomp build makes it",
            title.program_id()
        );
    }
    found
}

fn map_special_pages(system: &mut System, app_bytes: u32, app_mem_type: u32) {
    let model = system.config.model;
    let sys = system
        .memory
        .phys
        .region_size(memory::MemoryRegion::System);
    let base = system.memory.phys.region_size(memory::MemoryRegion::Base);

    memory::config::init_config_mem(
        system.memory.phys.config_mem_mut(),
        model,
        app_mem_type,
        app_bytes,
        sys,
        base,
    );
    let slider = system.config.slider_3d;
    let clock = system.boot_clock;
    memory::config::init_shared_page(system.memory.phys.shared_page_mut(), model, slider, clock);

    // both pages are read-only to the guest and live in AXI WRAM.
    system.memory.map(
        CONFIG_MEM_VADDR,
        AXI_WRAM_PADDR,
        CONFIG_MEM_SIZE,
        Permission::READ,
        MemoryState::Static,
    );
    system.memory.map(
        SHARED_PAGE_VADDR,
        AXI_WRAM_PADDR + (SHARED_PAGE_VADDR - CONFIG_MEM_VADDR),
        SHARED_PAGE_SIZE,
        Permission::READ,
        MemoryState::Static,
    );

    // VRAM is mapped into every process.
    system.memory.map(
        VRAM_VADDR,
        VRAM_PADDR,
        VRAM_SIZE,
        Permission::RW,
        MemoryState::Static,
    );
    // so is the DSP's memory.
    system.memory.map(
        DSP_RAM_VADDR,
        DSP_RAM_PADDR,
        DSP_RAM_SIZE,
        Permission::RW,
        MemoryState::Static,
    );
}

/// a part of the game's code, and where in .code it starts.
pub(crate) struct Segment {
    pub name: &'static str,
    pub info: CodeSetInfo,
    permission: Permission,
    start: u32,
}

impl Segment {
    /// its bytes of a .code that long: .text and .rodata in whole pages, as
    /// the console maps them, a translation's patch puts its code in the
    /// padding after .text. .data's stays zero, .bss starts there.
    pub fn bytes(&self, len: usize) -> std::ops::Range<usize> {
        let start = self.start as usize;
        let whole = if self.name == ".data" { self.info.size } else { self.info.num_pages * PAGE_SIZE } as usize;
        start..(start + whole).min(len).max(start + self.info.size as usize)
    }
}

pub(crate) fn segments(exheader: &ExHeader) -> [Segment; 3] {
    let (text, rodata) = (exheader.text.num_pages * PAGE_SIZE, exheader.rodata.num_pages * PAGE_SIZE);
    [
        Segment { name: ".text", info: exheader.text, permission: Permission::RX, start: 0 },
        Segment { name: ".rodata", info: exheader.rodata, permission: Permission::READ, start: text },
        Segment { name: ".data", info: exheader.data, permission: Permission::RW, start: text + rodata },
    ]
}

/// the code mapped as the library was built from it, with the code mods
/// it carries, whatever the game's folder has on now.
fn map_code(system: &mut System, title: &Title, mods: Option<(u64, &[u8])>) -> Result<(), LoadError> {
    let mut code = title.code()?;
    let exheader = &title.exheader;
    if let Some((stamp, patch)) = mods {
        match crate::mods::apply_ips(&mut code, patch) {
            Ok(()) => log::info!("the code with the code mods it was built with, {stamp:016X}"),
            Err(error) => log::warn!("the code mods the code was built with don't fit this game's code, it {error}"),
        }
    }

    for segment in segments(exheader) {
        let Segment { name, info, permission, .. } = segment;
        if info.num_pages == 0 {
            continue;
        }
        let mapped_size = info.num_pages * PAGE_SIZE;
        let block = system
            .memory
            .phys
            .allocate(system.kernel.memory_region, mapped_size)
            .expect("FCRAM for a code segment");
        system.memory.map(
            info.address,
            block.addr,
            mapped_size,
            permission,
            MemoryState::Code,
        );

        // zero the whole mapped region first so the padding between the
        // segment's real size and its page-aligned size is defined.
        system.memory.zero_physical(block.addr, mapped_size);

        let bytes = code.get(segment.bytes(code.len())).ok_or(LoadError::ShortCodeImage)?;
        // the write has to go to physical memory, .text and .rodata are about
        // to be visible to the guest without write permission.
        system.memory.write_physical(block.addr, bytes);

        log::debug!(
            "mapped {name} at 0x{:08X}, 0x{:X} bytes in 0x{mapped_size:X}",
            info.address,
            info.size
        );
    }

    // BSS starts right where .data's bytes end, in the rest of its last page,
    // and must start zeroed. what does not fit there gets pages of its own.
    let bss_start = exheader.data.address + exheader.data.num_pages * PAGE_SIZE;
    let bss_end = exheader.data.address + exheader.data.size + exheader.bss_size;
    if bss_end > bss_start {
        let bss_size = zakuro_common::bits::align_up(bss_end - bss_start, PAGE_SIZE);
        let block = system
            .memory
            .phys
            .allocate(system.kernel.memory_region, bss_size)
            .expect("FCRAM for BSS");
        system.memory.map(
            bss_start,
            block.addr,
            bss_size,
            Permission::RW,
            MemoryState::Private,
        );
        system.memory.zero_physical(block.addr, bss_size);
        log::debug!("mapped .bss at 0x{bss_start:08X}, 0x{bss_size:X} bytes");
    }

    Ok(())
}

fn map_stack(system: &mut System, stack_size: u32) {
    let size = zakuro_common::bits::align_up(stack_size.max(0x4000), PAGE_SIZE);
    let base = STACK_TOP - size;
    let block = system
        .memory
        .phys
        .allocate(system.kernel.memory_region, size)
        .expect("FCRAM for the main stack");
    system.memory.map(
        base,
        block.addr,
        size,
        Permission::RW,
        MemoryState::Locked,
    );
    system.memory.zero_physical(block.addr, size);
    log::debug!("mapped the main stack at 0x{base:08X}, 0x{size:X} bytes");
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// a bare executable partition, mov r0, #0 and bx lr at 0x00100000.
    fn bare_title() -> Vec<u8> {
        let mut image = vec![0u8; 0x1C00];
        let put = |image: &mut Vec<u8>, at: usize, value: u32| image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        image[0x100..0x104].copy_from_slice(b"NCCH");
        put(&mut image, 0x104, 0xE);
        image[0x118..0x120].copy_from_slice(&0x0004_0000_0005_5D00u64.to_le_bytes());
        image[0x18F] = 0x04 | 0x02;
        put(&mut image, 0x1A0, 5);
        put(&mut image, 0x1A4, 9);
        for (at, value) in [(0x210, 0x0010_0000), (0x214, 1), (0x218, 0x1000), (0x220, 0x0010_1000), (0x230, 0x0010_1000)] {
            put(&mut image, at, value);
        }
        image[0xA00..0xA05].copy_from_slice(b".code");
        put(&mut image, 0xA0C, 0x1000);
        put(&mut image, 0xC00, 0xE3A0_0000);
        put(&mut image, 0xC04, 0xE12F_FF1E);
        image
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn going_round(dir: &std::path::Path) -> System {
        let mut system = translated(dir, &[0xEB00_0005, 0xE1A0_5000, 0xE59F_7014, 0xE3A0_0601, 0xE3A0_1000, 0xEF00_000A, 0xEAFF_FFF8, 0xE3A0_0001, 0xE12F_FF1E, 0x11]);
        assert_eq!(runs(&mut system), (1, 0x11));
        system
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn calls_that_never_return_fit_on_the_stack() {
        let _low = crate::memory::fastmem::low_for_a_test();
        let dir = std::env::temp_dir().join(format!("zakuro-loader-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.clone();
        let run = move || {
            let mut system = translated(&folder, &[0xE1A0_1006, 0xEF00_0035, 0xE285_5001, 0xEBFF_FFFB]);
            for _ in 0..4 {
                system.run_frame();
            }
            (system.cpu.regs[5], system.recompiled.as_ref().unwrap().in_place())
        };
        let (rounds, in_place) = std::thread::Builder::new().stack_size(2 << 20).spawn(run).unwrap().join().unwrap();
        assert!(rounds > 200_000 && in_place > 200_000, "{rounds} {in_place}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn translated(dir: &std::path::Path, words: &[u32]) -> System {
        std::fs::create_dir_all(dir).unwrap();
        let mut image = bare_title();
        words.iter().enumerate().for_each(|(at, word)| image[0xC00 + 4 * at..][..4].copy_from_slice(&word.to_le_bytes()));
        std::fs::write(dir.join("game.cxi"), &image).unwrap();
        let options = recomp3ds::bare::Options { jobs: 1, chunk: 100, piece: 100, far: false };
        recomp3ds::bare::build(&dir.join("game.cxi"), None, &dir.join("game.so"), &options, &|_| ()).unwrap();
        let system = load(dir.join("game.cxi"), Config { recompiled: Some(dir.join("game.so")), ..Config::default() }).unwrap();
        assert!(system.recompiled.is_some());
        system
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn runs(system: &mut System) -> (u32, u32) {
        (0..3).for_each(|_| assert!(matches!(system.run_frame(), crate::FrameOutcome::Completed)));
        (system.cpu.regs[5], system.cpu.regs[7])
    }

    #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
    #[test]
    fn pieces_do_not_run_on_another_processor() {
        let dir = std::env::temp_dir().join(format!("zakuro-loader-processor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("game.cxi"), bare_title()).unwrap();
        let options = recomp3ds::bare::Options { jobs: 1, chunk: 100, piece: 100, far: false };
        recomp3ds::bare::build(&dir.join("game.cxi"), None, &dir.join("game.so"), &options, &|_| ()).unwrap();
        let system = load(dir.join("game.cxi"), Config { recompiled: Some(dir.join("game.so")), ..Config::default() }).unwrap();
        assert!(dir.join("game.so").is_file() && system.recompiled.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("zakuro-loader-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    const CHANGED: (u32, u32, [u8; 4]) = (0x0010_001C, 0x0010_0024, 0xE3A0_0002u32.to_le_bytes());

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn code_changed_in_place_is_what_runs() {
        use crate::cheats::Space;
        let (_low, dir, (f, word, two)) = (crate::memory::fastmem::low_for_a_test(), folder("changed"), CHANGED);
        let mut system = going_round(&dir.join("cheat"));
        let (ran, _) = (system.recompiled_instructions, system.cheat_space().write(f, &two));
        assert_eq!((runs(&mut system), system.recompiled_instructions), ((2, 0x11), ran));
        system.cheat_space().write(word, &0x22u32.to_le_bytes());
        assert_eq!(runs(&mut system), (2, 0x22));
        system.change_code(false, |_| ()).unwrap();
        assert_eq!((runs(&mut system), system.recompiled_instructions), ((1, 0x11), ran));
        drop(system);

        let mut system = going_round(&dir.join("own"));
        let regs = system.cpu.regs;
        system.cpu.regs[..6].copy_from_slice(&[0, 0x0010_0000, 0x0010_0000, 0x1000, 6, 7]);
        crate::kernel::svc::dispatch(&mut system, 0x70);
        assert_eq!(system.cpu.regs[0], 0);
        system.cpu.regs = regs;
        assert!(system.memory.write_bytes_quiet(f, &two) && system.memory.write_bytes_quiet(word, &[0x33]));
        assert_eq!(runs(&mut system), (2, 0x33));
        system.change_code(false, |_| ()).unwrap();
        assert!(system.memory.write_bytes_quiet(f, &two));
        assert_eq!(runs(&mut system), (2, 0x11));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn a_state_s_own_code_is_what_runs() {
        use crate::cheats::Space;
        let (_low, dir, (f, _, two)) = (crate::memory::fastmem::low_for_a_test(), folder("state"), CHANGED);
        let mut system = going_round(&dir);
        let same = system.save_state().unwrap();
        system.cheat_space().write(f, &two);
        runs(&mut system);
        let changed = system.save_state().unwrap();
        drop(system);
        let mut system = going_round(&dir);
        system.load_state(&same).unwrap();
        let ran = system.recompiled_instructions;
        assert_eq!(runs(&mut system), (1, 0x11));
        assert!(system.recompiled_instructions > ran);
        system.load_state(&changed).unwrap();
        let ran = system.recompiled_instructions;
        assert_eq!((runs(&mut system), system.recompiled_instructions), ((2, 0x11), ran));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn a_cheat_into_a_module_is_what_runs() {
        use crate::cheats::Space;
        use recomp3ds::codegen::bare::{write, Next, Work};
        use recomp3ds::discover::{Program, Source};
        let (_low, dir) = (crate::memory::fastmem::low_for_a_test(), folder("module"));
        const MODULE: u32 = STACK_TOP - 0x4000;
        let title = [0xE59F_3014, 0xE12F_FF33, 0xE1A0_5000, 0xE3A0_0601, 0xE3A0_1000, 0xEF00_000A, 0xEAFF_FFF8, MODULE];
        let mut system = translated(&dir, &title);
        let check = system.recompiled.as_ref().unwrap().title().unwrap();
        system.recompiled = None;
        let module: Vec<u8> = [0xE3A0_0001u32, 0xE12F_FF1E].iter().flat_map(|word| word.to_le_bytes()).collect();
        let program = |base: u32, bytes: Vec<u8>| Program { text: recomp3ds::image::Segment { base, bytes }, seeds: vec![(base, Source::Entry)], slots: None, far: false };
        let bytes = title.iter().flat_map(|word: &u32| word.to_le_bytes()).collect();
        let programs = [("executable".to_owned(), program(0x0010_0000, bytes)), ("test.cro".to_owned(), program(0, module.clone()))];
        let (mut work, mut count) = (Work::new(&programs), 0);
        loop {
            match work.next(&[], 100) {
                Next::Translate(chunk) | Next::Hot(chunk) => {
                    let piece = write(&programs[chunk.unit].1, &chunk).unwrap();
                    let contents = piece.link(&programs, &[("test.cro".to_owned(), 1)], 1, check).unwrap();
                    std::fs::write(recomp_abi::pieces::path(&dir.join("game.so"), count), contents.to_bytes()).unwrap();
                    count += 1;
                }
                Next::Looking => {}
                Next::Done => break,
            }
        }
        let library = crate::recompiled::Library::open(&dir.join("game.so"), u64::MAX).unwrap();
        system.memory.poke_bytes(MODULE, &module);
        system.cro.modules.push(crate::cro::Module { name: "test.cro".into(), base: MODULE, size: 0x1000, exports: Default::default(), indexed_exports: Vec::new(), segments: Vec::new(), auto_link: false });
        system.cro.placed.push(("test.cro".into(), MODULE));
        library.place("test.cro", MODULE);
        system.recompiled = Some(std::sync::Arc::new(library));
        assert_eq!(runs(&mut system).0, 1);
        assert!(system.recompiled.as_ref().unwrap().has_code(MODULE));
        system.cheat_space().write(MODULE, &CHANGED.2);
        let ran = system.recompiled_instructions;
        assert_eq!(runs(&mut system).0, 2);
        assert_eq!((system.recompiled_instructions, system.recompiled.is_none()), (ran, true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    fn with_switches(test: &str, switches: &[&str], times: usize) -> bool {
        if std::env::var_os(switches[0]).is_some() {
            return true;
        }
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again.args(["--exact", &format!("loader::tests::{test}"), "--nocapture"]).envs(switches.iter().map(|&switch| (switch, "1")));
        for _ in 0..times {
            let done = again.output().unwrap();
            assert!(done.status.success(), "{}\n{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        }
        false
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn code_another_core_runs_is_changed() {
        if !with_switches("code_another_core_runs_is_changed", &["ZAKURO_SECOND_CORE"], 5) {
            return;
        }
        let dir = folder("cores");
        let mut system = translated(&dir, &[0xE35D_0000, 0x0A00_002A, 0xE24D_9B02, 0xE3A0_0000, 0xE589_0000, 0xE589_0004, 0xE589_0008, 0xE3A0_0030, 0xE28F_108C, 0xE1A0_2009, 0xE24D_3A01, 0xE3A0_4001, 0xEF00_0008, 0xE3A0_0801, 0xE3A0_1000, 0xEF00_000A, 0xE599_0004, 0xE350_0001, 0x1AFF_FFF9, 0xE3A0_6701, 0xE256_6001, 0x1AFF_FFFD, 0xE3A0_1601, 0xE1A0_2001, 0xE3A0_3A01, 0xE3A0_4006, 0xE3A0_5007, 0xEF00_0070, 0xE28F_704C, 0xE597_0000, 0xE280_0001, 0xE587_0000, 0xEE07_0F9A, 0xE3A0_0801, 0xE3A0_1000, 0xEF00_000A, 0xE599_0004, 0xE350_0002, 0x1AFF_FFF9, 0xE3A0_0077, 0xE589_0008, 0xE3A0_0801, 0xE3A0_1000, 0xEF00_000A, 0xEAFF_FFFB, 0xE1A0_9000, 0xEB00_0001, 0xE589_0004, 0xEAFF_FFFC, 0xE3A0_0001, 0xE12F_FF1E]);
        system.services.apt.cpu_time_limit = 80;
        let at = STACK_TOP - 0x800;
        for frame in 0..600 {
            assert!(matches!(system.run_frame(), crate::FrameOutcome::Completed), "frame {frame}");
            let word = |system: &System, at: u32| { let mut word = [0; 4]; system.memory.read_bytes_quiet(at, &mut word); u32::from_le_bytes(word) };
            if word(&system, at + 8) == 0x77 {
                let ran = system.recompiled_instructions;
                assert_eq!((crate::dual::active(1), ran > 1000, system.code.changed), (true, true, true), "{ran}");
                std::fs::remove_dir_all(&dir).unwrap();
                return;
            }
        }
        panic!("the other core never had the new code");
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn nobody_is_in_code_that_was_closed() {
        let (_low, dir) = (crate::memory::fastmem::low_for_a_test(), folder("left"));
        for round in 0..40 {
            let mut system = translated(&dir, &[0xE24D_9B02, 0xEB00_0001, 0xE589_0004, 0xEAFF_FFFC, 0xE3A0_0001, 0xE12F_FF1E]);
            system.run_frame();
            let library = system.recompiled.clone().unwrap();
            let stop = std::sync::atomic::AtomicBool::new(false);
            let word = |at: u32| unsafe { std::sync::atomic::AtomicU32::from_ptr(at as usize as *mut u32) };
            let (f, given) = (0x0010_0010, STACK_TOP - 0x800 + 4);
            use std::sync::atomic::Ordering::SeqCst;
            let stored = std::thread::scope(|scope| {
                let changes = scope.spawn(|| {
                    std::thread::sleep(std::time::Duration::from_micros(200 + 37 * round));
                    library.close();
                    word(f).store(u32::from_le_bytes(CHANGED.2), SeqCst);
                    let next = || {
                        word(given).store(0, SeqCst);
                        std::iter::repeat_with(|| word(given).load(SeqCst)).find(|&given| given != 0)
                    };
                    let stored = [next(), next(), next()];
                    stop.store(true, SeqCst);
                    stored
                });
                crate::dual::this_thread_is(1);
                while !stop.load(SeqCst) {
                    system.run_frame();
                }
                crate::dual::this_thread_is(0);
                changes.join().unwrap()
            });
            assert_eq!(stored[1..], [Some(2); 2], "round {round}, {stored:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn the_code_the_title_starts_with_is_translated() {
        let (_low, dir) = (crate::memory::fastmem::low_for_a_test(), folder("starts"));
        drop(going_round(&dir));
        let start = || {
            let mut system = load(dir.join("game.cxi"), Config { recompiled: Some(dir.join("game.so")), ..Config::default() }).unwrap();
            system.change_code(true, |code| code[0x1C..0x20].copy_from_slice(&CHANGED.2)).unwrap();
            system
        };
        let mut system = start();
        assert_eq!((runs(&mut system), system.recompiled.is_none()), ((2, 0x11), true));
        drop(system);
        let options = recomp3ds::bare::Options { jobs: 1, chunk: 100, piece: 100, far: false };
        recomp3ds::bare::build(&dir.join("game.cxi"), None, &dir.join("game.so"), &options, &|_| ()).unwrap();
        let mut system = start();
        assert_eq!(runs(&mut system), (2, 0x11));
        assert!(system.recompiled.is_some() && system.recompiled_instructions > 0 && !system.code.changed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    #[test]
    fn what_is_translated_beside_the_title_is_taken_up() {
        if !with_switches("what_is_translated_beside_the_title_is_taken_up", &["ZAKURO_TAKE_UP"], 1) {
            return;
        }
        let dir = folder("beside");
        drop(going_round(&dir));
        let mut system = load(dir.join("game.cxi"), Config { recompiled: Some(dir.join("game.so")), ..Config::default() }).unwrap();
        system.change_code(true, |code| code[0x1C..0x20].copy_from_slice(&CHANGED.2)).unwrap();
        assert_eq!((runs(&mut system), system.recompiled.is_none()), ((2, 0x11), true));
        zakuro_common::behind::finish();
        let options = recomp3ds::bare::Options { jobs: 1, chunk: 100, piece: 100, far: false };
        recomp3ds::bare::build(&dir.join("game.cxi"), None, &dir.join("game.so"), &options, &|_| ()).unwrap();
        for _ in 0..500 {
            if system.recompiled.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            system.run_frame();
        }
        let ran = system.recompiled_instructions;
        assert_eq!(runs(&mut system), (2, 0x11));
        assert!(system.recompiled_instructions > ran && !system.code.changed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// a mod's exheader gives its code room past the game's, where it is in
    /// place before the game starts, and the mod has it run from there.
    #[test]
    fn a_mods_own_code_goes_where_its_exheader_has_room() {
        let dir = std::env::temp_dir().join(format!("zakuro-loader-exheader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = bare_title();
        std::fs::write(dir.join("game.cxi"), &image).unwrap();
        let mut exheader = image[0x200..0xA00].to_vec();
        exheader[0x3C..0x40].copy_from_slice(&0x2800u32.to_le_bytes());
        exheader[0x200..0x208].copy_from_slice(&0x0004_0000_0005_5D00u64.to_le_bytes());
        let start = |exheader: &[u8]| {
            std::fs::write(dir.join("exheader.bin"), exheader).unwrap();
            load(dir.join("game.cxi"), Config { exheader: Some(("one".into(), dir.join("exheader.bin"))), ..Config::default() }).unwrap()
        };
        let mut system = start(&exheader);
        let put = |code: &mut [u8]| {
            assert_eq!(code.len(), 0x4000);
            code[0] = 7;
            code[0x3F00..0x3F04].copy_from_slice(&[1, 2, 3, 4]);
        };
        system.change_code(true, put).unwrap();
        let mut now = [0u8; 4];
        system.memory.read_bytes_quiet(0x0010_3F00, &mut now);
        assert_eq!(now, [1, 2, 3, 4]);
        // not again once it runs, where the mod keeps its data too
        system.memory.poke_bytes(0x0010_3F00, &[9]);
        system.change_code(false, put).unwrap();
        system.memory.read_bytes_quiet(0x0010_3F00, &mut now);
        assert_eq!(now, [9, 2, 3, 4]);

        // its loader: its own process, then the code's page to write to
        assert!(!system.memory.write_bytes_quiet(0x0010_0000, &[8]));
        let mut call = |number: u32, regs: [u32; 6]| {
            system.cpu.regs[..6].copy_from_slice(&regs);
            crate::kernel::svc::dispatch(&mut system, number);
            (system.cpu.regs[0], system.cpu.regs[1])
        };
        let (_, id) = call(0x35, [0, 0xFFFF_8001, 0, 0, 0, 0]);
        let (result, process) = call(0x33, [0, id, 0, 0, 0, 0]);
        assert_eq!(result, 0);
        assert_ne!(call(0x33, [0, id + 1, 0, 0, 0, 0]).0, 0);
        assert_eq!(call(0x70, [process, 0x0010_0000, 0x0010_0000, 0x1000, 6, 7]).0, 0);
        assert_ne!(call(0x70, [process, 0x0030_0000, 0x0030_0000, 0x1000, 6, 7]).0, 0);
        assert_ne!(call(0x70, [process, 0xFFFF_F000, 0xFFFF_F000, 0x2000, 6, 7]).0, 0);
        assert!(system.memory.write_bytes_quiet(0x0010_0000, &[8]));

        // another game's, and one that can't be, change nothing
        let mut other = exheader.clone();
        other[0x201] = 1;
        let mut far = exheader.clone();
        far[0x3C..0x40].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        for wrong in [&other[..], &far, &exheader[..0x100]] {
            start(wrong).change_code(true, |code| assert_eq!(code.len(), 0x1000)).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// the code is mapped with the code mods the library carries, the
    /// bytes its translation read.
    #[test]
    fn the_code_is_mapped_with_the_mods_the_library_was_built_with() {
        let dir = std::env::temp_dir().join(format!("zakuro-loader-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = bare_title();
        std::fs::write(dir.join("game.cxi"), &image).unwrap();
        let original = image[0xC00..0x1C00].to_vec();
        let mut patched = original.clone();
        patched[..4].copy_from_slice(&0xE3A0_0007u32.to_le_bytes());

        std::fs::write(dir.join("recomp.h"), recomp_abi::HEADER).unwrap();
        let tables = "#include \"recomp.h\"\nRECOMP_EXPORT const uint32_t recomp_abi = RECOMP_ABI;\nRECOMP_EXPORT const uint32_t recomp_entry_count = 0;\nRECOMP_EXPORT const Entry recomp_entries[1];\nRECOMP_EXPORT const uint32_t recomp_module_count = 0;\nRECOMP_EXPORT const Module recomp_modules[1];\n";
        std::fs::write(dir.join("entries.c"), tables).unwrap();
        std::fs::write(dir.join("mods.c"), recomp_abi::mods::source(1, &recomp_abi::mods::diff(&original, &patched))).unwrap();
        let built = std::process::Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".to_owned()))
            .args(["-w", "-shared", "-fPIC", "-o", "title.so", "entries.c", "mods.c"])
            .current_dir(&dir)
            .status()
            .is_ok_and(|status| status.success());
        if !built {
            eprintln!("no C compiler to build a library with, the code mods went unchecked");
            return;
        }
        let system = load(dir.join("game.cxi"), Config { recompiled: Some(dir.join("title.so")), ..Config::default() }).unwrap();
        let mut code = [0u8; 8];
        system.memory.read_bytes_quiet(0x0010_0000, &mut code);
        assert_eq!(code, [0x07, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]);
        assert!(system.recompiled.is_some());
        drop(system);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
