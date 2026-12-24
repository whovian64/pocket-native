//! save states, experimental: the whole console between two frames, kept
//! as a header, the JSON of everything but memory, then the memory's pages
//! that aren't all zeros, compressed.

mod bits;

use std::io::{Read, Write};
use std::sync::OnceLock;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use zakuro_cpu::Cpu;
use zakuro_gpu::Gpu;

use crate::cro::CroManager;
use crate::kernel::Kernel;
use crate::memory::Layout;
use crate::services::uds::Activity;
use crate::services::{self, ServiceState};
use crate::{dual, System};
use bits::Bits;

const MAGIC: &[u8; 8] = b"PNSTATE\n";
const FORMAT: u32 = 1;
const PAGE: usize = zakuro_common::memory_map::PAGE_SIZE as usize;
/// the most pages compressed together, so that every core has some.
const BLOCK_PAGES: usize = 256;

/// what a state keeps of the system itself.
#[derive(Serialize, Deserialize)]
struct Clock {
    frames: u64,
    boot_clock: u64,
    next_frame_boundary: u64,
    frame_cycles: u64,
    frame_began: u64,
    next_audio_frame: u64,
    next_preempt: u64,
    core1_cycles: u64,
    core2_cycles: u64,
    lcd_force_black: bool,
    screen_buffers: Vec<u32>,
    flushed: Vec<(u32, u32)>,
    code: Option<u64>,
    changed: bool,
    translated: Vec<(String, u64)>,
}

#[derive(Serialize)]
struct Saving<'a> {
    clock: Clock,
    cpu: &'a Cpu,
    memory: Layout,
    kernel: &'a Kernel,
    services: &'a ServiceState,
    cro: &'a CroManager,
    gpu: &'a Gpu,
}

#[derive(Deserialize)]
struct Loading {
    clock: Clock,
    cpu: Box<Cpu>,
    memory: Layout,
    kernel: Kernel,
    services: ServiceState,
    cro: CroManager,
    gpu: Gpu,
}

/// the version and a hash of the program or library this is in, which
/// tells builds of one version apart.
fn engine() -> &'static str {
    static ENGINE: OnceLock<String> = OnceLock::new();
    ENGINE.get_or_init(|| match build() {
        Some(hash) => format!("{} {hash:016x}", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_owned(),
    })
}

fn build() -> Option<u64> {
    use std::hash::Hasher;
    let mut paths = Vec::new();
    #[cfg(unix)]
    {
        // SAFETY: dladdr fills info for an address in a loaded object, the
        // name it gives lives as long as the object
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        if unsafe { libc::dladdr(build as *const libc::c_void, &mut info) } != 0 && !info.dli_fname.is_null() {
            let name = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned();
            // a library loaded from inside an APK goes by the APK
            paths.push(std::path::PathBuf::from(name.split_once("!/").map_or(name.as_str(), |(apk, _)| apk)));
        }
    }
    paths.extend(std::env::current_exe().ok());
    let mut file = paths.into_iter().find_map(|path| std::fs::File::open(path).ok())?;
    let (mut hasher, mut chunk) = (rustc_hash::FxHasher::default(), vec![0u8; 1 << 20]);
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Some(hasher.finish()),
            Ok(read) => hasher.write(&chunk[..read]),
            Err(_) => return None,
        }
    }
}

fn zeros(page: &[u8]) -> bool {
    page.chunks(64).all(|chunk| chunk.iter().fold(0, |any, &byte| any | byte) == 0)
}

/// reads a state's parts in order.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        if self.0.len() < len {
            return Err(DAMAGED.into());
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

const DAMAGED: &str = "The state is damaged";

impl System {
    fn modules_translated(&self) -> Vec<(String, u64)> {
        let library = self.recompiled.as_ref();
        self.cro.placed.iter().filter_map(|(name, _)| Some((name.clone(), library?.module_hash(name)?))).collect()
    }

    /// why a state can't be saved or loaded now, none when it can.
    pub fn state_refused(&self) -> Option<&'static str> {
        if dual::enabled(1) || dual::enabled(2) {
            return Some("Not with the second or third core on");
        }
        if !matches!(services::uds::activity(self), Activity::Off | Activity::Idle) || services::dlp::busy(self) {
            return Some("Not during wireless play");
        }
        if self.services.apt.library_applet.is_some() || self.services.apt.keyboard.is_some() {
            return Some("Not while a keyboard or applet is open");
        }
        None
    }

    /// the console as it is between two frames, for load_state to go back
    /// to. what the host's GPU drew is written back first, so that memory
    /// holds the pictures.
    pub fn save_state(&mut self) -> Result<Vec<u8>, String> {
        if let Some(refused) = self.state_refused() {
            return Err(refused.into());
        }
        services::fs::finish(self);
        self.wait_gpu();
        services::dsp::collect(self);
        self.gpu_work(&[], |gpu, _, guest| gpu.write_back_all(guest));
        self.wait_gpu_idle(None);

        let mut out = MAGIC.to_vec();
        out.extend(FORMAT.to_le_bytes());
        out.extend((engine().len() as u32).to_le_bytes());
        out.extend(engine().as_bytes());
        out.extend(self.kernel.program_id.to_le_bytes());
        for (_, store) in self.memory.phys.stores() {
            out.extend((store.len() as u32).to_le_bytes());
        }
        let clock = Clock {
            frames: self.frames,
            boot_clock: self.boot_clock,
            next_frame_boundary: self.next_frame_boundary,
            frame_cycles: self.frame_cycles,
            frame_began: self.frame_began,
            next_audio_frame: self.next_audio_frame,
            next_preempt: self.next_preempt,
            core1_cycles: self.core1_cycles,
            core2_cycles: self.core2_cycles,
            lcd_force_black: self.lcd_force_black,
            screen_buffers: self.screen_buffers.clone(),
            flushed: self.flushed.clone(),
            code: self.code.started,
            changed: self.code.changed,
            translated: self.modules_translated(),
        };
        let saving = Saving { clock, cpu: &self.cpu, memory: self.memory.layout(), kernel: &self.kernel, services: &self.services, cro: &self.cro, gpu: &self.gpu };
        let length = out.len();
        out.extend(0u64.to_le_bytes());
        saving.serialize(Bits(&mut serde_json::Serializer::new(&mut out))).map_err(|error| format!("The state could not be made, {error}"))?;
        let json = (out.len() - length - 8) as u64;
        out[length..length + 8].copy_from_slice(&json.to_le_bytes());

        // the pages with anything in them, in runs of at most BLOCK_PAGES
        let stores: Vec<&[u8]> = self.memory.phys.stores().into_iter().map(|(_, store)| &**store).collect();
        let mut blocks = Vec::new();
        for (index, store) in stores.iter().enumerate() {
            let used: Vec<bool> = store.par_chunks(PAGE).map(|page| !zeros(page)).collect();
            let mut page = 0;
            while page < used.len() {
                if !used[page] {
                    page += 1;
                    continue;
                }
                let run = used[page..].iter().take(BLOCK_PAGES).take_while(|&&used| used).count();
                blocks.push((index, page, run));
                page += run;
            }
        }
        let packed: Vec<Vec<u8>> = blocks
            .par_iter()
            .map(|&(index, first, pages)| {
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                let _ = encoder.write_all(&stores[index][first * PAGE..(first + pages) * PAGE]);
                encoder.finish().unwrap_or_default()
            })
            .collect();
        out.extend((blocks.len() as u32).to_le_bytes());
        for (&(index, first, pages), packed) in blocks.iter().zip(&packed) {
            for value in [index as u32, first as u32, pages as u32, packed.len() as u32] {
                out.extend(value.to_le_bytes());
            }
            out.extend(packed);
        }
        Ok(out)
    }

    /// goes back to a state save_state made, of this game and this build,
    /// between two frames.
    pub fn load_state(&mut self, state: &[u8]) -> Result<(), String> {
        self.start_code();
        if let Some(refused) = self.state_refused() {
            return Err(refused.into());
        }
        let mut reader = Reader(state);
        if reader.take(MAGIC.len()).ok() != Some(MAGIC.as_slice()) {
            return Err("Not a save state".into());
        }
        if reader.u32()? != FORMAT {
            return Err("A state from another version of Pocket Native".into());
        }
        let len = reader.u32()? as usize;
        if reader.take(len)? != engine().as_bytes() {
            return Err("A state from another build of Pocket Native".into());
        }
        if reader.u64()? != self.kernel.program_id {
            return Err("A state of another game".into());
        }
        let sizes: Vec<usize> = self.memory.phys.stores().into_iter().map(|(_, store)| store.len()).collect();
        for size in &sizes {
            if reader.u32()? as usize != *size {
                return Err("A state of another console model".into());
            }
        }
        let len = reader.u64()? as usize;
        let json = reader.take(len)?;
        let mut deserializer = serde_json::Deserializer::from_slice(json);
        let loading = Loading::deserialize(Bits(&mut deserializer)).map_err(|error| {
            log::warn!("state: {error}");
            DAMAGED.to_owned()
        })?;
        let mut blocks = Vec::new();
        for _ in 0..reader.u32()? {
            let (index, first, pages, len) = (reader.u32()? as usize, reader.u32()? as usize, reader.u32()? as usize, reader.u32()? as usize);
            if sizes.get(index).is_none_or(|&size| (first + pages) * PAGE > size) {
                return Err(DAMAGED.into());
            }
            blocks.push((index, first, pages, reader.take(len)?));
        }
        let unpacked: Vec<Option<Vec<u8>>> = blocks
            .par_iter()
            .map(|&(_, _, pages, packed)| {
                let mut bytes = Vec::with_capacity(pages * PAGE);
                flate2::read::DeflateDecoder::new(packed).read_to_end(&mut bytes).ok()?;
                (bytes.len() == pages * PAGE).then_some(bytes)
            })
            .collect();
        if unpacked.iter().any(Option::is_none) {
            return Err(DAMAGED.into());
        }

        // nothing in flight past here, the GPU's work and the sound's done
        self.wait_gpu();
        services::dsp::collect(self);
        let Loading { clock, cpu, memory, kernel, mut services, cro, mut gpu } = loading;
        self.memory.set_layout(memory)?;
        let ranges: Vec<(u32, u32)> = self.memory.phys.stores().into_iter().map(|(paddr, store)| (paddr, store.len() as u32)).collect();
        for (paddr, len) in ranges {
            self.memory.phys.zero(paddr, len);
        }
        let stores = self.memory.phys.stores();
        for (&(index, first, _, _), bytes) in blocks.iter().zip(unpacked.into_iter().flatten()) {
            stores[index].1[first * PAGE..first * PAGE + bytes.len()].copy_from_slice(&bytes);
        }

        if let Some(library) = &self.recompiled {
            for (name, _) in &self.cro.placed {
                library.place(name, 0);
            }
            for (name, base) in &cro.placed {
                library.place(name, *base);
            }
            library.forget();
        }
        services.take_host(&mut self.services);
        gpu.take_host(&mut self.gpu);
        (self.cpu, self.kernel, self.services, self.cro, self.gpu) = (cpu, kernel, services, cro, gpu);
        self.gpu_work(&[], |gpu, _, guest| gpu.forget_memory(guest));
        self.wait_gpu_idle(None);
        let ours = |name: &str| self.recompiled.as_ref().and_then(|library| library.module_hash(name));
        let same = clock.code == self.code.started && clock.translated.iter().all(|(name, hash)| ours(name) == Some(*hash));
        self.code.changed |= clock.changed || !same;

        self.frames = clock.frames;
        self.boot_clock = clock.boot_clock;
        self.next_frame_boundary = clock.next_frame_boundary;
        self.frame_cycles = clock.frame_cycles;
        self.frame_began = clock.frame_began;
        self.next_audio_frame = clock.next_audio_frame;
        self.next_preempt = clock.next_preempt;
        self.core1_cycles = clock.core1_cycles;
        self.core2_cycles = clock.core2_cycles;
        self.lcd_force_black = clock.lcd_force_black;
        self.screen_buffers = clock.screen_buffers;
        self.flushed = clock.flushed;
        (self.showing, self.panel) = ([None, None], (None, 0));
        Ok(())
    }
}
