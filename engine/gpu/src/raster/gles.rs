//! filling triangles on the host's GPU through OpenGL ES 3.1, for GPUs
//! without Vulkan. the CPU shades, clips and places the triangles, the GPU
//! does the pixels with raster.frag. buffers the GPU draws into go back to
//! guest memory when the command list ends or something else reads them,
//! everything else goes through the software paths.

use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::Arc;
use std::thread::{self, ThreadId};

use glow::HasContext;
use glutin_egl_sys::egl;

use super::host::{Draw, Geometry, Input, Shading, Transfer};
use between::{Between, Step};
use super::{color_words, BoundTexture, DepthMap, DrawnTexture, Lod, Screen, Wrap, COLOR_WORDS, TEXTURE_UNIT_BASES};
use crate::blend::LogicOp;
use crate::format::{morton_offset, ColorFormat};
use crate::texture::Packing;
use crate::lighting::Tables;
use crate::proctex;

use crate::registers::*;
use crate::shader::glsl::{self, SEMANTICS};
use crate::shader::{ShaderUnit, DESCRIPTOR_SIZE, FLOAT_UNIFORMS, INPUT_REGISTERS, PROGRAM_SIZE};
use crate::{GpuMemory, Picture, ScreenRef};

mod between;
mod display;
mod filter;
mod lists;
mod packed;
mod prepare;
mod programs;
mod sources;
#[cfg(feature = "vulkan")]
#[cfg_attr(not(test), allow(dead_code))]
mod vk;

pub(crate) use lists::TITLES;
#[cfg(feature = "vulkan")]
use vk::{vk, vulkan};

#[cfg(not(feature = "vulkan"))]
fn vulkan() -> bool {
    false
}

static VULKAN_NOTE: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();

/// what the player should hear of how Vulkan started, when it did not as
/// chosen: not at all, or with the system's driver in place of theirs.
pub fn vulkan_note() -> Option<&'static str> {
    #[cfg(feature = "vulkan")]
    if crate::raster::vulkan::FELL_BACK.load(std::sync::atomic::Ordering::Relaxed) && vulkan() {
        return Some("GPU driver failed to load, using the system driver");
    }
    VULKAN_NOTE.get().copied().flatten()
}

/// whether the build has Vulkan.
pub const VULKAN_BUILT: bool = cfg!(feature = "vulkan");

/// whether Vulkan can draw here, as far as known: built in, and not failed
/// to start.
pub fn vulkan_usable() -> bool {
    VULKAN_BUILT && VULKAN_NOTE.get().is_none()
}

/// whether the GPU is an Adreno, as GL names it.
pub fn adreno() -> bool {
    ADRENO.load(std::sync::atomic::Ordering::Relaxed)
}

type Choose = Box<dyn Fn(&str) -> Option<Option<std::path::PathBuf>> + Send + Sync>;

static CHOOSE: std::sync::OnceLock<Choose> = std::sync::OnceLock::new();

/// what draws, asked with GL's name for the GPU once it is up, before
/// Vulkan would start: none for OpenGL ES, else Vulkan with a driver's
/// folder, none for the system's. ZAKURO_VULKAN and ZAKURO_VULKAN_DRIVER
/// say where nothing asks.
pub fn choose_vulkan(choose: impl Fn(&str) -> Option<Option<std::path::PathBuf>> + Send + Sync + 'static) {
    let _ = CHOOSE.set(Box::new(choose));
}

static SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// how many pictures went up on the panel so far.
pub fn shown() -> u64 {
    SHOWN.load(std::sync::atomic::Ordering::Acquire)
}

use display::*;
use prepare::Precache;
use programs::*;
use sources::*;
pub use display::{set_filter, set_filter_failed, filter_failed, set_look, Look, ask_frame_rate, asked_frame_rate, clipboard, laid_out, layout_scale, layout_size, PanelClock, paste, refresh_rate, second_window, set_second_shows_top, set_second_stretched, set_refresh_rate, set_second_window, set_stacked, set_top_crop, set_typing, set_window, stacked, stay_off_screen, typed, Typed};
pub use programs::{compiling, compiling_stand_ins, note_compiler_crash, preparing, skip_preparing, start_playing, waited_draws};
pub(crate) use programs::{COMPILING, WAITED};

const VERTEX_SIZE: usize = 24 * 4;
const PROCTEX_WORDS: usize = 8;
/// the fog's color, unit 0's shadow register and the shadow map's
/// attenuation.
const FOG_WORDS: usize = 4;
const UNIFORM_WORDS: usize = 12 * 4 + 4 + 3 * 4 + 4 + 328 + PROCTEX_WORDS + COLOR_WORDS + FOG_WORDS;
const TABLES_SIZE: usize = (24 * 256 + 3 * proctex::MAP_ENTRIES + 4 * proctex::COLOR_ENTRIES + crate::fog::ENTRIES) * 8;
const FRAGMENT_CONSTANTS: usize = 30;
const WRITES_DEPTH: u32 = 4;
/// bit 28 of the texture configuration constant, unit 0 projected.
const PROJECTED: u32 = 1 << 28;
/// the pixels stand-ins fill before the work goes to the GPU: the kernel ends a
/// job half a second long, and MK7 hung the RG DS that way.
const STAND_IN_PIXELS: u32 = 1 << 18;

/// what stand-ins for one program may fill before its own is waited for
/// instead.
const STAND_IN_WORTH: u32 = 1 << 17;

/// what a draw adds to those, its triangles inside the scissor box of so
/// many pixels, lit ones costing more.
fn stand_in_pixels(geometry: &Geometry, scissor: [i32; 4], scale: f32, lit: bool) -> u32 {
    let whole = scissor[2].max(0) as f32 * scissor[3].max(0) as f32;
    let filled = match geometry {
        Geometry::Triangles(triangles) => triangles.iter().map(|[p, q, r]| (((q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)).abs() / 2.0 * scale).min(whole)).sum(),
        Geometry::Shaded(_) => whole,
    };
    (filled * if lit { 4.0 } else { 1.0 }).min(STAND_IN_PIXELS as f32 * 2.0) as u32
}
const CUBE: u32 = 1 << 29;
/// unit 0 a shadow map, its texels compared with set 0's depth.
const SHADOW: u32 = 1 << 30;
/// in the alpha test's constant, a shadow map drawn rather than colors.
const SHADOW_WRITE: u32 = 0x400;
/// the shadow map's attenuation, two 16-bit floats.
const REG_SHADOW: usize = 0x130;
/// whether the driver has the image atomics shadow maps are drawn with.
static SHADOW_WRITES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const STAGE_REGISTERS: [usize; 6] = [0x0C0, 0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8];
const REG_UPDATE_BUFFER: usize = 0x0E0;
const REG_BUFFER_COLOR: usize = 0x0FD;
const REG_BLEND_COLOR: usize = 0x103;

const COMPARES: [u32; 8] = [glow::NEVER, glow::ALWAYS, glow::EQUAL, glow::NOTEQUAL, glow::LESS, glow::LEQUAL, glow::GREATER, glow::GEQUAL];
const STENCIL_OPS: [u32; 8] = [glow::KEEP, glow::ZERO, glow::REPLACE, glow::INCR, glow::DECR, glow::INVERT, glow::INCR_WRAP, glow::DECR_WRAP];
const FACTORS: [u32; 15] = [
    glow::ZERO,
    glow::ONE,
    glow::SRC_COLOR,
    glow::ONE_MINUS_SRC_COLOR,
    glow::DST_COLOR,
    glow::ONE_MINUS_DST_COLOR,
    glow::SRC_ALPHA,
    glow::ONE_MINUS_SRC_ALPHA,
    glow::DST_ALPHA,
    glow::ONE_MINUS_DST_ALPHA,
    glow::CONSTANT_COLOR,
    glow::ONE_MINUS_CONSTANT_COLOR,
    glow::CONSTANT_ALPHA,
    glow::ONE_MINUS_CONSTANT_ALPHA,
    glow::SRC_ALPHA_SATURATE,
];
const EQUATIONS: [u32; 5] = [glow::FUNC_ADD, glow::FUNC_SUBTRACT, glow::FUNC_REVERSE_SUBTRACT, glow::MIN, glow::MAX];

const TEXTURE_KEEP_FLUSHES: u64 = 600;

/// batches a program nothing drew with is kept for once the driver ran out
/// of room.
const PROGRAM_KEEP_FLUSHES: u64 = 600;

/// batches a surface nothing drew into or read stays for, and how often the
/// ones past it are let go.
const SURFACE_KEEP_FLUSHES: u64 = 600;
const RETIRE_EVERY: u64 = 60;

/// the longest side of a buffer the console draws into.
const LONGEST_SURFACE: u32 = 1024;

/// what a title keeps drawn, at the console's resolution: two dozen
/// surfaces the top screen's size, room over the most seen, Kid Icarus's
/// surfaces and copies of them, 526 MiB at 10x, some 14 of them.
const KEPT_BYTES: u64 = 24 * 400 * 240 * 4;

/// batches a surface drawn bigger stays unused for once memory runs low.
const ROOM_KEEP_FLUSHES: u64 = 60;

/// batches a surface's memory goes without being compared with its shadow
/// while the journal says nothing wrote there.
const SURFACE_TRUSTED_FLUSHES: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Color(ColorFormat),
    Depth(u32),
}

impl Kind {
    fn bytes(self) -> u32 {
        match self {
            Kind::Color(format) => format.bytes_per_pixel() as u32,
            Kind::Depth(bytes) => bytes,
        }
    }
}

fn aa_cap_active() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch("ZAKURO_AA_CAP", "cap 2x1/2x2 hardware AA oversampling at >=2x"))
}

fn aa_effective_quarters(quarters: u32, dx: u32, dy: u32, active: bool) -> (u32, u32) {
    if !active {
        return (quarters, quarters);
    }
    let qx = if dx > 1 && quarters >= 4 * dx && quarters.is_multiple_of(dx) { quarters / dx } else { quarters };
    let qy = if dy > 1 && quarters >= 4 * dy && quarters.is_multiple_of(dy) { quarters / dy } else { quarters };
    (qx, qy)
}

struct Surface {
    texture: glow::Texture,
    addr: u32,
    width: u32,
    height: u32,
    qx: u32,
    qy: u32,
    kind: Kind,
    tiled: bool,
    shadow: Vec<u8>,
    checked: bool,
    /// the rows it was checked for, and whether no other surface was since
    /// it last had those over them look again.
    settled: (u32, u32),
    alone: bool,
    dirty: Option<(u32, u32)>,
    screen_batch: u64,
    picture: Option<(u64, Arc<Vec<u8>>)>,
    upright: Option<(glow::Texture, glow::Framebuffer)>,
    packed: Option<(glow::Texture, glow::Framebuffer)>,
    version: u64,
    /// rows of its drawing went to another or under a fill and go up from
    /// memory before it is drawn again. shadow keeps what memory held.
    stale: bool,
    /// since they did, its rows it has not drawn may not hold memory's,
    /// which only matters once those are needed.
    lost: bool,
    /// the batch it was last drawn into or read in.
    used: u64,
    /// the journal's stamp when memory was last found to hold the shadow,
    /// and the batch that was in.
    matched: (u64, u64),
    /// bytes at the end of its memory a transfer into it never writes, which
    /// another surface has: a texture padded to a wider row whose last
    /// row's padding runs into the picture copied into it.
    tail_gap: u32,
    uniform_clear: Option<Vec<u8>>,
    border_clear: Option<(Option<[i32; 4]>, Vec<u8>)>,
}

static VERSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// words as their bytes, how the GPU reads them on a little-endian host. what
/// tells a draw's uniforms from the last one's, worked out on the GPU's thread.
fn words_hash(words: &[u32]) -> u64 {
    // four lanes, whose multiplies overlap where one chain waited on each
    let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    let (blocks, rest) = words.as_chunks::<8>();
    let mut lanes = [words.len() as u64, 1, 2, 3];
    for block in blocks {
        for (lane, &[low, high]) in lanes.iter_mut().zip(block.as_chunks::<2>().0) {
            *lane = step(*lane, low as u64 | (high as u64) << 32);
        }
    }
    let hash = lanes.into_iter().fold(0, step);
    rest.iter().fold(hash, |hash, &word| step(hash, word as u64))
}

fn word_bytes(words: &[u32]) -> &[u8] {
    // SAFETY: the words' own bytes
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * 4) }
}

fn next_version() -> u64 {
    VERSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Whether GPU-drawn rows overlap the rows sampled by a texture.
fn drawn_over(s: &Surface, row: u32, height: u32) -> bool {
    s.dirty.is_some_and(|(start, end)| start < row.saturating_add(height) && row < end)
}

impl Surface {
    fn phys_x(&self, length: u32) -> u32 {
        length * self.qx / 4
    }

    fn phys_y(&self, length: u32) -> u32 {
        length * self.qy / 4
    }

    fn size(&self) -> u32 {
        self.width * self.height * self.kind.bytes()
    }

    fn overlaps(&self, addr: u32, len: u32) -> bool {
        addr < self.addr + self.size() - self.tail_gap && self.addr < addr + len
    }

    fn row_bytes(&self) -> u32 {
        self.width * self.kind.bytes()
    }

    /// the rows it was checked for are its own drawing or as memory was.
    fn holds(&self) -> bool {
        !self.lost || self.dirty.is_some_and(|(first, last)| first <= self.settled.0 && self.settled.1 <= last)
    }

    /// the memory its drawn rows are in.
    fn drawn(&self) -> Option<(u32, u32)> {
        self.dirty.map(|(start, end)| (self.addr + start * self.row_bytes(), (self.addr + end * self.row_bytes()).min(self.addr + self.size() - self.tail_gap))).filter(|(from, to)| from < to)
    }

    /// drawn since another was, over all that one has drawn between from and
    /// to: nothing there is the other's any more.
    fn over(&self, other: &Surface, (from, to): (u32, u32)) -> bool {
        let (Some(mine), Some(its)) = (self.drawn(), other.drawn()) else { return false };
        self.version > other.version && mine.0 <= its.0.max(from) && its.1.min(to) <= mine.1
    }

    fn dirty_overlaps(&self, addr: u32, len: u32) -> bool {
        self.drawn().is_some_and(|(from, to)| addr < to && from < addr + len)
    }

    fn drew(&mut self, (start, end): (u32, u32)) {
        crate::mark_drawn(self.addr, self.size());
        let rows = ((start / 8 * 8).min(self.height), end.div_ceil(8).saturating_mul(8).min(self.height));
        self.dirty = Some(match self.dirty {
            Some((from, to)) => (from.min(rows.0), to.max(rows.1)),
            None => rows,
        });
        self.picture = None;
        self.uniform_clear = None;
        self.border_clear = None;
        self.version = next_version();
    }
}

fn crop(image: Arc<Vec<u8>>, screen: ScreenRef) -> Arc<Vec<u8>> {
    let (row_pixels, rows) = screen.size;
    let (first, count) = screen.rows;
    if first == 0 && count == rows && screen.columns == row_pixels {
        return image;
    }
    let width = rows as usize;
    let (left, right) = (first as usize, (first + count) as usize);
    let (top, bottom) = ((row_pixels - screen.columns) as usize, row_pixels as usize);
    let mut out = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for y in top..bottom {
        out.extend_from_slice(&image[(y * width + left) * 4..(y * width + right) * 4]);
    }
    Arc::new(out)
}

const TIMED: [&str; 23] = ["display_transfer", "picture", "upload", "clear", "read_depth", "write_back", "texture", "upload_tables", "draw", "draw_gl", "surface_rows", "filled", "depth_pass", "stencil_pass", "depth_read", "gpu_pending", "shading_bytes", "push", "gl_draw", "uniform_words", "gl_wait", "respec_fetched", "respec_resident"];
static TIMES: [std::sync::atomic::AtomicU64; 46] = [const { std::sync::atomic::AtomicU64::new(0) }; 46];

struct Timed(usize, std::time::Instant);

impl Drop for Timed {
    fn drop(&mut self) {
        TIMES[self.0 * 2].fetch_add(self.1.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        TIMES[self.0 * 2 + 1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// whether memory still holds what a surface was made from, in fast mode judged
/// from a few spots. one in 16 is compared whole too, and always once the spots
/// missed a change, all of them past the third.
fn same(bytes: &[u8], shadow: &[u8], addr: u32) -> bool {
    static WHOLE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    static SPOTTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if !crate::fast_with(crate::speedup::SPOTS) || bytes.len() != shadow.len() || bytes.len() < 64 * 64 {
        return bytes == shadow;
    }
    let mut whole = WHOLE.lock().unwrap();
    if whole.len() >= 3 || whole.contains(&addr) {
        return bytes == shadow;
    }
    let step = (bytes.len() - 64) / 63;
    let spots = (0..64).all(|spot| bytes[spot * step..spot * step + 64] == shadow[spot * step..spot * step + 64]);
    if spots && SPOTTED.fetch_add(0x9E37_79B9, std::sync::atomic::Ordering::Relaxed) < 1 << 28 && bytes != shadow {
        whole.push(addr);
        log::info!("switch: surface at {addr:08X} compared whole, the title changes it where the spots miss ({} bytes){}", bytes.len(), if whole.len() == 3 { ", all of them from now on" } else { "" });
        return false;
    }
    spots
}

/// counts draws by what they are, ZAKURO_DRAW_STATS=1 prints the busiest
/// every 600 calls of a few seconds, ZAKURO_DROP_DRAWS=prefix,prefix>n
/// leaves out the draws whose signature starts with one (of more than n
/// indices) and
/// ZAKURO_THIN_DRAWS=prefix thins them, whether dropped and whether thinned.
fn draw_filter(signature: impl FnOnce() -> String, count: usize) -> (bool, bool) {
    use std::sync::OnceLock;
    static STATS: OnceLock<bool> = OnceLock::new();
    static THIN: OnceLock<String> = OnceLock::new();
    static COUNTS: std::sync::Mutex<Option<(HashMap<String, (u64, u64)>, u64)>> = std::sync::Mutex::new(None);
    let drops = drops();
    let drop = &drops.prefixes;
    let stats = *STATS.get_or_init(|| std::env::var_os("ZAKURO_DRAW_STATS").is_some());
    let thin = THIN.get_or_init(|| std::env::var("ZAKURO_THIN_DRAWS").unwrap_or_default());
    if drop.is_empty() && !stats && thin.is_empty() {
        return (false, false);
    }
    let signature = signature();
    let dropped = drop.iter().any(|(prefix, least)| count > *least && signature.starts_with(prefix.as_str()));
    if stats {
        let mut counts = COUNTS.lock().unwrap();
        let (map, total) = counts.get_or_insert_with(Default::default);
        let entry = map.entry(signature.to_owned()).or_default();
        entry.0 += 1;
        entry.1 += count as u64;
        *total += 1;
        if *total % 20000 == 0 {
            let mut busiest: Vec<_> = map.iter().collect();
            busiest.sort_by_key(|(_, (draws, _))| std::cmp::Reverse(*draws));
            for (signature, (draws, indices)) in busiest.into_iter().take(25) {
                log::info!("draws {draws:6} indices {indices:9} {signature}");
            }
            map.clear();
        }
    }
    (dropped, !thin.is_empty() && signature.starts_with(thin.as_str()))
}

/// the fragment stages' outputs nothing reads, bit 8 the color and bit 9
/// the alpha, for the alpha test constant: masked off, or blended in with a
/// zero factor and read by no factor, so the shader leaves out what only
/// they need.
fn unused_outputs(r: &[u32]) -> u32 {
    let mask = if r[REG_COLOR_BUFFER_WRITE] != 0 && LogicOp::read(r) != Some(LogicOp::Noop) { (r[REG_DEPTH_COLOR_MASK] >> 8) & 0xF } else { 0 };
    let (color, alpha) = (mask & 7 != 0, mask & 8 != 0);
    let (color_used, alpha_used) = if r[REG_COLOR_OPERATION] & 0x100 == 0 {
        (color, alpha)
    } else {
        let config = r[REG_BLEND_FUNC];
        let field = |shift: u32| (config >> shift) & 0xF;
        let min_max = |equation: u32| matches!(equation & 7, 3 | 4);
        let reads_alpha = |factor: u32| matches!(factor, 6 | 7 | 14);
        let color_blended = color && !min_max(config);
        (
            color && (min_max(config) || field(16) != 0 || matches!(field(20), 2 | 3)),
            alpha && (min_max(config >> 8) || field(24) != 0 || matches!(field(28), 2 | 3) || reads_alpha(field(28)))
                || color_blended && (reads_alpha(field(16)) || reads_alpha(field(20))),
        )
    };
    let alpha_used = alpha_used || r[REG_ALPHA_TEST] & 1 != 0;
    (!color_used as u32) << 8 | (!alpha_used as u32) << 9
}

/// the draws left out: signature prefixes, each with the indices a draw
/// needs more than (prefix>n), and, for @depth or @depth:prefix, the
/// prefixes of the screen-wide passes that read a depth buffer as a texture,
/// as the shading battles put over the Pokémon.
struct Drops {
    prefixes: Vec<(String, usize)>,
    depth: Vec<String>,
}

static DROPS: std::sync::RwLock<Option<Arc<Drops>>> = std::sync::RwLock::new(None);

/// leaves out the draws the rules name from now on, written as
/// ZAKURO_DROP_DRAWS takes them, which they replace.
pub fn set_drops(rules: &str) {
    let entries: Vec<&str> = rules.split(',').filter(|entry| !entry.is_empty()).collect();
    let prefixes = entries
        .iter()
        .filter(|entry| !entry.starts_with('@'))
        .map(|entry| match entry.split_once('>') {
            Some((prefix, least)) => (prefix.to_owned(), least.trim().parse().unwrap_or(0)),
            None => ((*entry).to_owned(), 0),
        })
        .collect();
    let depth = entries.iter().filter_map(|entry| entry.strip_prefix("@depth")).map(|rest| rest.strip_prefix(':').unwrap_or(rest).to_owned()).collect();
    *DROPS.write().unwrap() = Some(Arc::new(Drops { prefixes, depth }));
}

fn drops() -> Arc<Drops> {
    if let Some(drops) = DROPS.read().unwrap().as_ref() {
        return drops.clone();
    }
    set_drops(&std::env::var("ZAKURO_DROP_DRAWS").unwrap_or_default());
    drops()
}

/// times a stretch of GL work for ZAKURO_GLES_TIMES, nothing without it.
fn timed(index: usize) -> Option<Timed> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var_os("ZAKURO_GLES_TIMES").is_some()).then(|| Timed(index, std::time::Instant::now()))
}

static WAITS: std::sync::Mutex<Vec<(&'static str, u32)>> = std::sync::Mutex::new(Vec::new());


/// a name from a pool the GL thread makes 64 at a time ahead of need,
/// sending them once it gets to it, so a new object waits on it only when
/// the pool runs dry.
fn pooled<T: Send + 'static>(worker: &Worker, gl: GlRef, (pool, coming): (&mut Vec<T>, &mut Option<std::sync::mpsc::Receiver<Vec<T>>>), make: fn(&glow::Context) -> Option<T>, waited: &'static str) -> Result<T, String> {
    if let Some(names) = coming.as_ref().and_then(|coming| coming.try_recv().ok()) {
        pool.extend(names);
        *coming = None;
    }
    if pool.len() < 32 && coming.is_none() {
        let (send, receiver) = std::sync::mpsc::channel();
        worker.post_now(move || drop(send.send((0..64).filter_map(|_| make(&gl)).collect::<Vec<_>>())));
        *coming = Some(receiver);
    }
    if pool.is_empty() {
        wait_from(waited);
        let names = coming.take().map(|coming| coming.recv()).ok_or("no names coming")?.map_err(|_| "the GL thread stopped")?;
        pool.extend(names);
    }
    Ok(pool.pop().expect("a name was made"))
}

thread_local! {
    /// what the next sync is for, so that its wait says so in the log.
    static SYNC_WHY: std::cell::Cell<&'static str> = const { std::cell::Cell::new("sync") };
}

/// names what the next sync on this thread is for.
pub(crate) fn sync_why(why: &'static str) {
    SYNC_WHY.with(|cell| cell.set(why));
}

/// a copy or transfer left to the CPU, in the log once each. pixels of four
/// bytes, rows of width, drawn quarters as big.
fn enlarged(pixels: Vec<u8>, width: u32, (qx, qy): (u32, u32)) -> Vec<u8> {
    if (qx, qy) == (4, 4) {
        return pixels;
    }
    let (row, height) = ((width * 4) as usize, pixels.len() as u32 / (width * 4));
    let nearest = |at: u32, q: u32| ((at * 2 + 1) * 2 / q) as usize;
    let columns: Vec<usize> = (0..width * qx / 4).map(|x| nearest(x, qx) * 4).collect();
    let mut out = Vec::with_capacity(columns.len() * 4 * (height * qy / 4) as usize);
    for y in 0..height * qy / 4 {
        let from = &pixels[nearest(y, qy) * row..][..row];
        if y > 0 && nearest(y - 1, qy) == nearest(y, qy) {
            out.extend_from_within(out.len() - columns.len() * 4..);
        } else {
            columns.iter().for_each(|&x| out.extend_from_slice(&from[x..x + 4]));
        }
    }
    out
}

fn left_to_cpu(what: &str, input: u32, len: u32, details: String, surfaces: &[Surface]) {
    static LOGGED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let Some(s) = surfaces.iter().find(|s| s.dirty_overlaps(input, len)) else { return };
    let mut logged = LOGGED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if logged.len() >= 100 || logged.contains(&details) {
        return;
    }
    log::info!(
        "{what} left to the CPU, {len} bytes from {input:08X}, {details}; the drawing there is {:08X} {}x{} {:?} {} rows {:?}",
        s.addr,
        s.width,
        s.height,
        s.kind,
        if s.tiled { "tiled" } else { "linear" },
        s.dirty
    );
    logged.push(details);
}

fn wait_from(name: &'static str) {
    let mut waits = WAITS.lock().unwrap();
    match waits.iter_mut().find(|(n, _)| *n == name) {
        Some(entry) => entry.1 += 1,
        None => waits.push((name, 1)),
    }
}

fn report_times() {
    log::info!("gl waits: {:?}", std::mem::take(&mut *WAITS.lock().unwrap()));
    let line: Vec<String> = TIMED
        .iter()
        .enumerate()
        .map(|(i, name)| format!("{name} {}ms/{}", TIMES[i * 2].swap(0, std::sync::atomic::Ordering::Relaxed) / 1000, TIMES[i * 2 + 1].swap(0, std::sync::atomic::Ordering::Relaxed)))
        .collect();
    log::info!("gl times: {}", line.join(", "));
    let culled = CULLED.each_ref().map(|count| count.swap(0, std::sync::atomic::Ordering::Relaxed));
    if culled[1] > 0 {
        log::info!("culled {} of {} heavy draws", culled[0], culled[1]);
    }
}

fn fnv(parts: &[&str]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in parts.iter().flat_map(|part| part.bytes().chain([0])) {
        hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// a shader's text hashed, eight bytes at a time as they are long, or
/// several as [`hash_of`] theirs, so that each is gone over once
fn source_hash(parts: &[&str]) -> u64 {
    if let [text] = parts {
        let (words, rest) = text.as_bytes().as_chunks::<8>();
        let mut last = [0; 8];
        last[..rest.len()].copy_from_slice(rest);
        return hash_words(words.iter().map(|word| u64::from_le_bytes(*word)).chain([u64::from_le_bytes(last), text.len() as u64]));
    }
    hash_words(parts.iter().map(|part| source_hash(&[part])))
}

/// a program's hash from its stages', as source_hash has it of both.
fn hash_of(hashes: &[u64]) -> u64 {
    hash_words(hashes.iter().copied())
}

fn hash_words(words: impl Iterator<Item = u64>) -> u64 {
    words.fold(0xcbf2_9ce4_8422_2325, |hash: u64, word| {
        let hash = (hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        hash ^ hash >> 32
    })
}

fn format_index(format: ColorFormat) -> i32 {
    match format {
        ColorFormat::Rgba8 => 0,
        ColorFormat::Rgb8 => 1,
        ColorFormat::Rgb565 => 2,
        ColorFormat::Rgb5A1 => 3,
        ColorFormat::Rgba4 => 4,
    }
}

fn pixel_offset(tiled: bool, x: u32, y: u32, width: u32, bpp: u32) -> usize {
    if tiled {
        morton_offset(x, y, width, bpp) as usize
    } else {
        ((y * width + x) * bpp) as usize
    }
}

/// the rows first..last of a picture read back from GL, bottom up in RGBA8,
/// stored in a surface's own layout, a tiled row eight pixels at a time.
fn store_rows<const BPP: usize>(data: &[u8], out: &mut [u8], width: u32, height: u32, tiled: bool, rows: (u32, u32), encode: impl Fn([u8; 4]) -> [u8; BPP]) {
    // x's bits spread to the even places of a tile's Morton order
    const SPREAD: [usize; 8] = [0, 1, 4, 5, 16, 17, 20, 21];
    let width = width as usize;
    for y in rows.0..rows.1 {
        let source = &data[(height - 1 - y) as usize * width * 4..][..width * 4];
        if tiled && width.is_multiple_of(8) {
            let row_base = y as usize / 8 * width * 8 + (SPREAD[y as usize & 7] << 1);
            for (tile, pixels) in source.as_chunks::<32>().0.iter().enumerate() {
                let tile_base = row_base + tile * 64;
                for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let at = (tile_base + SPREAD[i]) * BPP;
                    out[at..at + BPP].copy_from_slice(&encode(*pixel));
                }
            }
        } else {
            for (x, pixel) in source.as_chunks::<4>().0.iter().enumerate() {
                let at = pixel_offset(tiled, x as u32, y, width as u32, BPP as u32);
                out[at..at + BPP].copy_from_slice(&encode(*pixel));
            }
        }
    }
}

/// the rows of a depth surface as load_rows decodes colour, depth over
/// stencil in one native word each.
fn load_depth(sample: u32, load: (&[u8], &mut [u8], u32, u32, bool, (u32, u32))) {
    let word = |depth: u32, stencil: u32| (depth << 8 | stencil).to_ne_bytes();
    match sample {
        2 => load_rows::<2>(load, |p| word(((u16::from_le_bytes(p) as u64 * 0xFF_FFFF + 0x7FFF) / 0xFFFF) as u32, 0)),
        3 => load_rows::<3>(load, |p| word(u32::from_le_bytes([p[0], p[1], p[2], 0]), 0)),
        _ => load_rows::<4>(load, |p| {
            let packed = u32::from_le_bytes(p);
            word(packed & 0xFF_FFFF, packed >> 24)
        }),
    }
}

/// store_rows the other way: the rows first..last of a surface's own
/// layout decoded into a picture bottom up in RGBA8.
fn load_rows<const BPP: usize>((bytes, staging, width, height, tiled, rows): (&[u8], &mut [u8], u32, u32, bool, (u32, u32)), decode: impl Fn([u8; BPP]) -> [u8; 4]) {
    const SPREAD: [usize; 8] = [0, 1, 4, 5, 16, 17, 20, 21];
    let width = width as usize;
    for y in rows.0..rows.1 {
        let out = &mut staging[(height - 1 - y) as usize * width * 4..][..width * 4];
        if tiled && width.is_multiple_of(8) {
            let row_base = y as usize / 8 * width * 8 + (SPREAD[y as usize & 7] << 1);
            for (tile, pixels) in out.as_chunks_mut::<32>().0.iter_mut().enumerate() {
                let tile_base = row_base + tile * 64;
                for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let at = (tile_base + SPREAD[i]) * BPP;
                    *pixel = decode(bytes[at..at + BPP].try_into().unwrap());
                }
            }
        } else {
            for (x, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let at = pixel_offset(tiled, x as u32, y, width as u32, BPP as u32);
                *pixel = decode(bytes[at..at + BPP].try_into().unwrap());
            }
        }
    }
}

const LIGHTING_BASE: usize = 68;

#[derive(Default)]
struct Cached {
    framebuffer: Option<glow::Framebuffer>,
    program: Option<glow::Program>,
    depth_range: Option<(u32, u32)>,
    scissor: Option<[i32; 4]>,
    color_mask: Option<u32>,
    blend: Option<Option<(u32, u32)>>,
    depth: Option<Option<u32>>,
    depth_mask: Option<bool>,
    stencil: Option<Option<(u32, u32, u32)>>,
    units: [Option<(glow::Texture, Option<glow::Sampler>)>; 6],
    cube: Option<(glow::Texture, glow::Sampler)>,
    active_unit: Option<usize>,
    tables_bound: Option<usize>,
    viewport: Option<[i32; 4]>,
    cull: Option<u32>,
    vertex_array: Option<glow::VertexArray>,
    stride: Option<usize>,
    /// the shaded vertex array's slots switched on, one bit each.
    enabled: Option<u16>,
    /// each slot's constant, as bits, which a slot switched on loses.
    constants: [Option<[u32; 4]>; 16],
    /// the resident arrays the shaded vertex array reads and how.
    resident: Option<(Vec<usize>, Vec<(usize, Attribute)>)>,
    uniforms: Option<u64>,
    shading: Option<u64>,
}

/// switches the shaded vertex array's slots in `want` on and the rest off,
/// calling GL only for those that change.
///
/// SAFETY: on the GL thread with the shaded vertex array bound
unsafe fn enable_slots(gl: &glow::Context, enabled: &mut Option<u16>, want: u16) {
    let changed = enabled.map_or(u16::MAX, |was| was ^ want);
    for slot in (0..16).filter(|slot| changed & 1 << slot != 0) {
        if want & 1 << slot != 0 {
            gl.enable_vertex_attrib_array(slot);
        } else {
            gl.disable_vertex_attrib_array(slot);
        }
    }
    *enabled = Some(want);
}

/// points the bound vertex array's slots into the bound buffer of vertices
/// shaded on the CPU.
///
/// SAFETY: on the GL thread
unsafe fn triangle_slots(gl: &glow::Context) {
    for location in 0..6 {
        gl.enable_vertex_attrib_array(location);
        gl.vertex_attrib_pointer_f32(location, 4, glow::FLOAT, false, VERTEX_SIZE as i32, (location * 16) as i32);
    }
}

/// sets a slot's constant unless it holds it already.
///
/// SAFETY: on the GL thread
unsafe fn constant(gl: &glow::Context, held: &mut [Option<[u32; 4]>; 16], slot: u32, value: [f32; 4]) {
    let bits = Some(value.map(f32::to_bits));
    if held[slot as usize] != bits {
        gl.vertex_attrib_4_f32(slot, value[0], value[1], value[2], value[3]);
        held[slot as usize] = bits;
    }
}

struct Ring {
    buffer: glow::Buffer,
    size: usize,
    offset: usize,
    align: usize,
    laps: u64,
    /// the whole buffer mapped for good, where the driver has buffer storage,
    /// with a fence after each quarter: Adreno's driver waits for the GPU on
    /// every map of a buffer in use
    mapped: Option<(*mut u8, [Option<glow::Fence>; 4])>,
    /// the quarter left without its fence yet: one in the middle of a pass
    /// has a tiled GPU store and load the picture once more.
    due: Option<usize>,
}

/// whether rings are mapped for good, where the driver has buffer storage,
/// unless ZAKURO_NO_PERSISTENT: the R36S's Mali took 11 us a push to map and
/// unmap, mario kart 7 4% slower.
fn persistent(gl: &glow::Context) -> bool {
    static PERSISTENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PERSISTENT.get_or_init(|| gl.supported_extensions().contains("GL_EXT_buffer_storage") && !crate::switch("ZAKURO_NO_PERSISTENT", "rings written through GL"))
}

impl Ring {
    fn new(gl: &glow::Context, target: u32, size: usize, align: usize) -> Result<Ring, String> {
        // SAFETY: the context is current, and the mapping lasts as long as
        // the buffer, which a ring keeps
        unsafe {
            let mut buffer = gl.create_buffer()?;
            gl.bind_buffer(target, Some(buffer));
            if persistent(gl) {
                let flags = glow::MAP_WRITE_BIT | glow::MAP_PERSISTENT_BIT | glow::MAP_COHERENT_BIT;
                gl.buffer_storage(target, size as i32, None, flags);
                let base = gl.map_buffer_range(target, 0, size as i32, flags);
                if !base.is_null() {
                    return Ok(Ring { buffer, size, offset: 0, align, laps: 0, mapped: Some((base, Default::default())), due: None });
                }
                log::warn!("could not map a buffer for good, GL error {:#x}, written through GL instead: target {target:#x}, {} KiB", gl.get_error(), size >> 10);
                gl.delete_buffer(buffer);
                buffer = gl.create_buffer()?;
                gl.bind_buffer(target, Some(buffer));
            }
            gl.buffer_data_size(target, size as i32, glow::STREAM_DRAW);
            Ok(Ring { buffer, size, offset: 0, align, laps: 0, mapped: None, due: None })
        }
    }

    fn push(&mut self, gl: &glow::Context, target: u32, bytes: &[u8]) -> Result<usize, String> {
        self.push_aligned(gl, target, bytes, self.align)
    }

    /// whether what was pushed there is what a draw now may still read.
    fn holds(&self, laps: u64, at: usize) -> bool {
        let quarter = self.size / 4;
        laps == self.laps && (self.mapped.is_none() || at / quarter == self.offset.saturating_sub(1) / quarter)
    }

    /// the fence of the quarter left last, after every draw that read it.
    fn settle(&mut self, gl: &glow::Context) -> Result<(), String> {
        let (Some(quarter), Some((_, fences))) = (self.due.take(), &mut self.mapped) else { return Ok(()) };
        // SAFETY: the context is current
        unsafe {
            if let Some(old) = fences[quarter].replace(gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)?) {
                gl.delete_sync(old);
            }
        }
        Ok(())
    }

    /// makes room for a push of len bytes, true where that took another buffer,
    /// bound now.
    fn room(&mut self, gl: &glow::Context, target: u32, len: usize, align: usize) -> Result<bool, String> {
        if self.mapped.is_none() || len == 0 || len + align <= self.size / 4 {
            return Ok(false);
        }
        // more than a quarter: a ring that holds it in place of this one,
        // GL keeping the old buffer for the draws that read it
        let mut bigger = Ring::new(gl, target, ((len + align) * 4).next_power_of_two(), self.align)?;
        bigger.laps = self.laps + 1;
        let old = std::mem::replace(self, bigger);
        // SAFETY: the context is current
        unsafe {
            if let Some((_, fences)) = old.mapped {
                fences.into_iter().flatten().for_each(|fence| gl.delete_sync(fence));
            }
            gl.delete_buffer(old.buffer);
        }
        Ok(true)
    }

    fn push_aligned(&mut self, gl: &glow::Context, target: u32, bytes: &[u8], align: usize) -> Result<usize, String> {
        let _timed = timed(17);
        self.room(gl, target, bytes.len(), align)?;
        let mut at = self.offset.div_ceil(align) * align;
        if self.mapped.is_some() {
            let quarter = self.size / 4;
            if bytes.is_empty() {
                return Err(format!("{} bytes for a ring of {}", bytes.len(), self.size));
            }
            // each push inside one quarter, the next one over when it would
            // run across, so that a quarter's fence follows every draw of it
            if at / quarter != (at + bytes.len() - 1) / quarter {
                at = ((at / quarter + 1) * quarter).div_ceil(align) * align;
            }
            if at + bytes.len() > self.size {
                at = 0;
                self.laps += 1;
            }
            let (open, next) = (self.offset.saturating_sub(1) / quarter, at / quarter);
            if next != open {
                self.settle(gl)?;
                self.due = Some(open);
            }
            let Some((base, fences)) = &mut self.mapped else { unreachable!() };
            // SAFETY: the context is current, the quarter written is one the
            // GPU is done with, and the range lies inside the mapping
            unsafe {
                if next != open {
                    if let Some(fence) = fences[next].take() {
                        crate::wait_for_gpu(|most| gl.client_wait_sync(fence, glow::SYNC_FLUSH_COMMANDS_BIT, most as i32) != glow::TIMEOUT_EXPIRED);
                        gl.delete_sync(fence);
                    }
                }
                // a uniform ring is bound by range after each push, the bind
                // only for what reads the buffer bound: pointers, indices
                if target != glow::UNIFORM_BUFFER {
                    gl.bind_buffer(target, Some(self.buffer));
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(at), bytes.len());
            }
            self.offset = at + bytes.len();
            return Ok(at);
        }
        // SAFETY: the context is current, the range mapped lies inside the
        // buffer and past everything a draw before it reads, or in storage
        // orphaned for it
        unsafe {
            gl.bind_buffer(target, Some(self.buffer));
            if at + bytes.len() > self.size {
                if bytes.len() > self.size {
                    self.size = bytes.len().next_power_of_two();
                }
                gl.buffer_data_size(target, self.size as i32, glow::STREAM_DRAW);
                at = 0;
                self.laps += 1;
            }
            let access = glow::MAP_WRITE_BIT | glow::MAP_UNSYNCHRONIZED_BIT | glow::MAP_INVALIDATE_RANGE_BIT;
            let mapped = gl.map_buffer_range(target, at as i32, bytes.len() as i32, access);
            if mapped.is_null() {
                return Err("could not map a buffer".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped, bytes.len());
            gl.unmap_buffer(target);
        }
        self.offset = at + bytes.len();
        Ok(at)
    }
}

struct Texture {
    texture: glow::Texture,
    /// ETC1A4's alpha, which ETC1 leaves out.
    alpha: Option<glow::Texture>,
    /// what the texture cache knows it by, held there while the texture's
    /// memory stays the same.
    token: Arc<()>,
    used: u64,
}

enum Attribute {
    Constant([f32; 4]),
    Array { offset: usize, ty: u32, count: u32, stride: u32 },
}

impl PartialEq for Attribute {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Attribute::Constant(a), Attribute::Constant(b)) => a.map(f32::to_bits) == b.map(f32::to_bits),
            (Attribute::Array { offset: a, ty: b, count: c, stride: d }, Attribute::Array { offset: e, ty: f, count: g, stride: h }) => (a, b, c, d) == (e, f, g, h),
            _ => false,
        }
    }
}

enum Attributes {
    Packed { bytes: Vec<u8>, stride: usize },
    Fetched { bytes: Vec<u8>, slots: Vec<Attribute> },
    /// in fast mode, arrays kept in buffers of their own on the GPU while
    /// the mesh cache keeps them, an offset of a slot is into its array.
    Resident { arrays: Vec<Arc<[u8]>>, slots: Vec<(usize, Attribute)>, streamed: u32 },
}

/// the vertex arrays of meshes the scenery draws every frame, each in a
/// buffer on the GPU, so it is uploaded once rather than every draw.
#[derive(Default)]
struct Resident {
    /// each array's buffer, where in it it starts, and the draw that last
    /// used it.
    buffers: rustc_hash::FxHashMap<(usize, usize), (glow::Buffer, usize, Arc<[u8]>, u64)>,
    /// the buffers the arrays are packed into, their sizes and where they
    /// are mapped, the last one taking arrays from `filled` on.
    slabs: Vec<(glow::Buffer, usize, *mut u8)>,
    filled: usize,
    bytes: usize,
    draws: u64,
}

/// how big a buffer arrays are packed into: Panfrost's kernel takes some
/// time over every buffer a submit uses, a fifth of Pokémon X's GL thread on
/// an RG DS with a buffer for each of its 300 arrays a frame.
const SLAB_BYTES: usize = 4 << 20;

/// the most an array rewritten each frame takes through the ring, a bigger
/// one getting a buffer of its own.
const STREAMED_BYTES: usize = 512 << 10;

/// how many bytes of arrays stay on the GPU before the oldest go, each
/// counted in whole pages.
const RESIDENT_BYTES: usize = 64 << 20;

/// the memory left, MemAvailable, and below how much of it what can be made
/// again goes: a fifth of the memory, 128 to 256 MiB. an RG DS Plus slowed to
/// 1 fps at 170 MiB left, before the system killed Ocarina of Time 3D.
fn memory_available_mib() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok()).map(|kib| kib >> 10);
    Some((field("MemAvailable:")?, (field("MemTotal:")? / 5).clamp(128, 256)))
}

/// all the memory there is, MemTotal.
fn memory_total_mib() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    text.lines().find_map(|line| line.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse::<u64>().ok()).map(|kib| kib >> 10)
}

/// the most quarters surfaces are drawn at: whole times that keep the
/// biggest within the longest side the driver takes, and what a title keeps
/// drawn within the memory they may take.
fn most_quarters(largest: u32, room_mib: Option<u64>) -> u32 {
    let fits = (largest / LONGEST_SURFACE) as u64;
    let room = room_mib.map_or(u64::MAX, |mib| ((mib << 20) / KEPT_BYTES).isqrt());
    (fits.min(room).max(1) * 4) as u32
}

/// how many buffers of arrays stay on the GPU before the oldest go: the driver
/// keeps pages for each, and Ocarina makes some 85 small ones a second.
const RESIDENT_ARRAYS: usize = 2048;

impl Resident {
    /// A cached VAO still reads these buffers in this draw, even when no
    /// attribute pointer changes. Protect them before allocating indices.
    /// A missing entry forces the caller to rebuild instead of trusting it.
    fn touch(&mut self, array: &Arc<[u8]>) -> bool {
        let key = (Arc::as_ptr(array) as *const u8 as usize, array.len());
        match self.buffers.get_mut(&key) {
            Some((_, _, _, used)) => { *used = self.draws; true }
            None => false,
        }
    }

    fn buffer(&mut self, gl: &glow::Context, array: &Arc<[u8]>) -> Result<(glow::Buffer, usize), String> {
        let key = (Arc::as_ptr(array) as *const u8 as usize, array.len());
        let draws = self.draws;
        if let Some((buffer, at, _, used)) = self.buffers.get_mut(&key) {
            *used = draws;
            return Ok((*buffer, *at));
        }
        let len = array.len();
        let at = self.filled.next_multiple_of(64);
        if self.slabs.last().is_some_and(|&(_, size, base)| !base.is_null() && at + len <= size) {
            let &(buffer, _, base) = self.slabs.last().expect("a buffer with room");
            // SAFETY: the range lies inside the mapping, past every array a
            // draw issued before reads
            unsafe { std::ptr::copy_nonoverlapping(array.as_ptr(), base.add(at), len) };
            self.filled = at + len;
            self.buffers.insert(key, (buffer, at, array.clone(), draws));
            return Ok((buffer, at));
        }
        // a buffer packed where the driver maps one for good, written with no
        // call into GL, else one an array, as writing a buffer in use again
        // could wait for the GPU
        let packed = persistent(gl);
        let size = if packed { len.max(SLAB_BYTES) } else { len }.next_multiple_of(4096);
        // the buffer no draw used for longest goes, one for each new one
        // once full rather than many in one draw, and never one the draw
        // being made already took
        let mut newest = rustc_hash::FxHashMap::<glow::Buffer, u64>::default();
        if self.bytes + size > RESIDENT_BYTES || self.slabs.len() >= RESIDENT_ARRAYS {
            for &(buffer, _, _, used) in self.buffers.values() {
                let newest = newest.entry(buffer).or_default();
                *newest = (*newest).max(used);
            }
        }
        while self.bytes + size > RESIDENT_BYTES || self.slabs.len() >= RESIDENT_ARRAYS {
            let used = |slab: &(glow::Buffer, usize, *mut u8)| newest.get(&slab.0).copied().unwrap_or(0);
            let Some(oldest) = (0..self.slabs.len()).filter(|&index| used(&self.slabs[index]) != draws).min_by_key(|&index| used(&self.slabs[index])) else { break };
            let (buffer, size, _) = self.slabs.remove(oldest);
            self.buffers.retain(|_, (taken, ..)| *taken != buffer);
            self.bytes -= size;
            // SAFETY: on the GL thread, the draws that read it were issued
            unsafe { gl.delete_buffer(buffer) };
        }
        // SAFETY: on the GL thread with the context current, the mapping
        // lasting as long as the buffer
        let (buffer, base) = unsafe {
            let mut buffer = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            let mut base = std::ptr::null_mut();
            if packed {
                let flags = glow::MAP_WRITE_BIT | glow::MAP_PERSISTENT_BIT | glow::MAP_COHERENT_BIT;
                gl.buffer_storage(glow::ARRAY_BUFFER, size as i32, None, flags);
                base = gl.map_buffer_range(glow::ARRAY_BUFFER, 0, size as i32, flags);
                if base.is_null() {
                    log::warn!("could not map a buffer for arrays, GL error {:#x}, a buffer each instead", gl.get_error());
                    gl.delete_buffer(buffer);
                    buffer = gl.create_buffer()?;
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                }
            }
            if base.is_null() {
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, array, glow::STATIC_DRAW);
            } else {
                std::ptr::copy_nonoverlapping(array.as_ptr(), base, len);
            }
            (buffer, base)
        };
        self.slabs.push((buffer, size, base));
        (self.bytes, self.filled) = (self.bytes + size, len);
        self.buffers.insert(key, (buffer, 0, array.clone(), draws));
        Ok((buffer, 0))
    }
}

/// buffers the GPU thread fills for a draw, handed back once the GL thread has
/// sent them on: freeing them there cost both threads a fifth of their time.
struct Pool<T: 'static>(std::sync::Mutex<Vec<Vec<T>>>, &'static std::thread::LocalKey<std::cell::RefCell<Vec<Vec<T>>>>);

type Stash<T> = std::cell::RefCell<Vec<Vec<T>>>;

impl<T> Pool<T> {
    const fn new(held: &'static std::thread::LocalKey<Stash<T>>) -> Self {
        Pool(std::sync::Mutex::new(Vec::new()), held)
    }

    /// a few at a time, each lock moving the pool between the two threads
    fn take(&self, capacity: usize) -> Vec<T> {
        let mut buffer = self
            .1
            .with_borrow_mut(|held| {
                held.pop().or_else(|| {
                    let mut pool = self.0.lock().unwrap();
                    let from = pool.len().saturating_sub(8);
                    held.extend(pool.drain(from..));
                    drop(pool);
                    held.pop()
                })
            })
            .unwrap_or_default();
        buffer.reserve(capacity);
        buffer
    }

    fn give(&self, mut buffer: Vec<T>) {
        // a big one goes, rather than stay held
        if buffer.capacity() == 0 || buffer.capacity() * std::mem::size_of::<T>() > 1 << 20 {
            return;
        }
        buffer.clear();
        self.1.with_borrow_mut(|held| {
            held.push(buffer);
            if held.len() >= 16 {
                self.put(held);
            }
        });
    }

    fn put(&self, held: &mut Vec<Vec<T>>) {
        let mut pool = self.0.lock().unwrap();
        let room = 64usize.saturating_sub(pool.len());
        pool.extend(held.drain(..).take(room));
    }

    fn put_held(&self) {
        self.1.with_borrow_mut(|held| {
            if !held.is_empty() {
                self.put(held);
            }
        });
    }
}

/// word buffers both threads read, handed back as Pool's are by whichever
/// lets go of one last.
struct Shared(std::sync::Mutex<Vec<Arc<[u32]>>>);

thread_local! {
    static SHARED_HELD: std::cell::RefCell<Vec<Arc<[u32]>>> = const { std::cell::RefCell::new(Vec::new()) };
    static WORDS_HELD: Stash<u32> = const { std::cell::RefCell::new(Vec::new()) };
    static BYTES_HELD: Stash<u8> = const { std::cell::RefCell::new(Vec::new()) };
    static ARRAYS_HELD: Stash<Arc<[u8]>> = const { std::cell::RefCell::new(Vec::new()) };
    static SLOTS_HELD: Stash<(usize, Attribute)> = const { std::cell::RefCell::new(Vec::new()) };
    static DRAWN_HELD: Stash<Held> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Shared {
    fn copy(&self, words: &[u32]) -> Arc<[u32]> {
        let kept = {
            let mut pool = self.0.lock().unwrap();
            pool.iter().rposition(|kept| kept.len() == words.len()).map(|at| pool.swap_remove(at))
        };
        match kept {
            Some(mut kept) => {
                Arc::get_mut(&mut kept).expect("held by the pool alone").copy_from_slice(words);
                kept
            }
            None => Arc::from(words),
        }
    }

    fn give(&self, mut words: Arc<[u32]>) {
        if Arc::get_mut(&mut words).is_some() {
            SHARED_HELD.with_borrow_mut(|held| {
                held.push(words);
                if held.len() >= 16 {
                    self.put(held);
                }
            });
        }
    }

    fn put(&self, held: &mut Vec<Arc<[u32]>>) {
        let mut pool = self.0.lock().unwrap();
        let room = 64usize.saturating_sub(pool.len());
        pool.extend(held.drain(..).take(room));
    }
}

/// what this thread was handed back goes to the pools.
fn put_held() {
    SHARED_HELD.with_borrow_mut(|held| {
        if !held.is_empty() {
            SHARED.put(held);
        }
    });
    WORDS.put_held();
    BYTES.put_held();
    ARRAYS.put_held();
    SLOTS.put_held();
}

static SHARED: Shared = Shared(std::sync::Mutex::new(Vec::new()));
static WORDS: Pool<u32> = Pool::new(&WORDS_HELD);
static BYTES: Pool<u8> = Pool::new(&BYTES_HELD);
static ARRAYS: Pool<Arc<[u8]>> = Pool::new(&ARRAYS_HELD);
static SLOTS: Pool<(usize, Attribute)> = Pool::new(&SLOTS_HELD);

enum Submit {
    Triangles { viewport: [i32; 4], vertices: Vec<u8>, count: i32 },
    Shaded { viewport: [i32; 4], cull: u32, uniforms: Arc<[u32]>, uniforms_hash: u64, attributes: Attributes, indices: Vec<u8>, count: i32, range: (u32, u32), resident_indices: Option<Arc<[u8]>> },
}

struct DrawJob {
    /// a heavy mesh's key and the picture, for occlusion culling.
    occlusion: Option<(u64, u64)>,
    framebuffer: glow::Framebuffer,
    program: glow::Program,
    /// the program's sources' fingerprint, 0 for one of ours.
    fingerprint: u64,
    depth_range: (f32, f32),
    scissor: [i32; 4],
    color_mask: u32,
    blend: Option<(u32, u32)>,
    depth: Option<u32>,
    depth_mask: bool,
    stencil: Option<(u32, u32, bool)>,
    /// the units' textures, then ETC1A4's alphas.
    bound: [(glow::Texture, Option<glow::Sampler>); 6],
    /// unit 0's cube map, on a unit of its own.
    cube: Option<(glow::Texture, glow::Sampler)>,
    uniforms: Arc<[u32]>,
    uniforms_hash: u64,
    vertex_array: glow::VertexArray,
    shaded_array: glow::VertexArray,
    geometry: Submit,
    targets: [Option<glow::Texture>; 2],
    sources: [Option<glow::Texture>; 3],
    tables: Option<(u64, Arc<[u8]>)>,
    /// the color surface a shadow map is drawn into, as an image.
    shadow: Option<glow::Texture>,
    /// true when this draw provably overwrites every pixel inside its scissor.
    overwrite_scissor: bool,
    /// the pixels it fills with a generic stand-in, see STAND_IN_PIXELS.
    stand_in: u32,
}

impl DrawJob {
    fn submit_logged(self, gl: GlRef) {
        #[cfg(feature = "vulkan")]
        if vulkan() {
            if let Err(error) = vk::draw(self) {
                if super::first_time(&error) {
                    log::error!("Vulkan could not draw, {error}");
                }
            }
            return;
        }
        if let Err(error) = self.submit(gl) {
            if super::first_time(&error) {
                log::error!("the GPU could not draw, {error}");
            }
        }
    }

    fn submit(self, gl: GlRef) -> Result<(), String> {
        let _timed_gl = timed(9);
        for source in self.sources.into_iter().chain([self.shadow]).flatten() {
            flush_clears(Some(source));
        }
        local(|local| {
            // the GL thread puts them past what the draws before still read,
            // this draw and those after bind them there
            if let Some((id, bytes)) = &self.tables {
                match local.table_sets.get(id).filter(|&&(laps, at)| local.tables.holds(laps, at)) {
                    Some(&(_, at)) => local.tables_at = Some(at),
                    None => match local.tables.push(&gl, glow::SHADER_STORAGE_BUFFER, bytes) {
                        Ok(at) => {
                            local.tables_at = Some(at);
                            if local.table_sets.len() > 1024 {
                                local.table_sets.clear();
                            }
                            local.table_sets.insert(*id, (local.tables.laps, at));
                        }
                        Err(error) => log::error!("could not upload the lighting tables, {error}"),
                    },
                }
            }
            // SAFETY: on the GL thread
            let look = match (self.occlusion, &self.geometry) {
                (Some((key, picture)), Submit::Shaded { uniforms, .. }) => unsafe { local.occlusion.look(&gl, key, picture, uniforms) },
                _ => Sight::default(),
            };
            if look.left_out && look.near.is_none() {
                return Ok(());
            }
            let mut cleared = false;
            let mut i = 0;
            while i < local.clears.len() {
                if !self.targets.contains(&Some(local.clears[i].texture)) {
                    i += 1;
                    continue;
                }
                let clear = local.clears.swap_remove(i);
                // SAFETY: on the GL thread, the framebuffer holds the surface,
                // cleared first thing in its pass
                unsafe {
                    if !cleared {
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
                    }
                    clear_bound(&gl, clear.kind, &clear.pixel);
                }
                cleared = true;
            }
            local.stand_in += self.stand_in;
            if local.stand_in > STAND_IN_PIXELS {
                local.stand_in = self.stand_in;
                // SAFETY: the context is current on this thread
                unsafe { gl.flush() };
            }
            if std::mem::take(&mut local.disturbed) || cleared {
                // what only draws set stays: the uniform blocks and tables
                // they bound and the shaded vertex array's attributes
                let old = std::mem::take(&mut local.cache);
                local.cache = Cached { uniforms: old.uniforms, shading: old.shading, tables_bound: old.tables_bound, stride: old.stride, enabled: old.enabled, constants: old.constants, resident: old.resident, ..Cached::default() };
                if cleared {
                    local.cache.framebuffer = Some(self.framebuffer);
                }
            }
            if local.cache.framebuffer != Some(self.framebuffer) {
                for ring in [&mut local.uniforms, &mut local.shading, &mut local.inputs, &mut local.indices, &mut local.vertices, &mut local.tables] {
                    ring.settle(&gl)?;
                }
            }
            GAME_DRAWN.set(true);
            if RESTED.take() {
                local.cache.program = None;
            }
            let cache = &mut local.cache;
            let factor = |raw: u32| FACTORS.get((raw & 0xF) as usize).copied().unwrap_or(glow::ONE);
            let equation = |raw: u32| EQUATIONS.get((raw & 7) as usize).copied().unwrap_or(glow::FUNC_ADD);
            // SAFETY: on the GL thread, everything bound was made from its
            // context and the buffers are sized for what is written into them
            unsafe {
                if cache.framebuffer != Some(self.framebuffer) {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
                    cache.framebuffer = Some(self.framebuffer);
                }
                drawing(self.fingerprint);
                let _drawing = Drawing;
                if cache.program != Some(self.program) {
                    bind_program(&gl, self.program);
                    cache.program = Some(self.program);
                }
                let range = (self.depth_range.0.to_bits(), self.depth_range.1.to_bits());
                if cache.depth_range != Some(range) {
                    gl.depth_range_f32(self.depth_range.0, self.depth_range.1);
                    cache.depth_range = Some(range);
                }
                let scissor = self.scissor;
                if cache.scissor != Some(scissor) {
                    if cache.scissor.is_none() {
                        gl.enable(glow::SCISSOR_TEST);
                    }
                    gl.scissor(scissor[0], scissor[1], scissor[2], scissor[3]);
                    cache.scissor = Some(scissor);
                }
                let color_mask = self.color_mask;
                if cache.color_mask != Some(color_mask) {
                    gl.color_mask(color_mask & 1 != 0, color_mask & 2 != 0, color_mask & 4 != 0, color_mask & 8 != 0);
                    cache.color_mask = Some(color_mask);
                }
                if cache.blend != Some(self.blend) {
                    match self.blend {
                        Some((config, color)) => {
                            let constant = color.to_le_bytes().map(|c| c as f32 / 255.0);
                            gl.enable(glow::BLEND);
                            gl.blend_equation_separate(equation(config), equation(config >> 8));
                            gl.blend_func_separate(factor(config >> 16), factor(config >> 20), factor(config >> 24), factor(config >> 28));
                            gl.blend_color(constant[0], constant[1], constant[2], constant[3]);
                        }
                        None => gl.disable(glow::BLEND),
                    }
                    cache.blend = Some(self.blend);
                }
                if cache.depth != Some(self.depth) {
                    match self.depth {
                        Some(func) => {
                            gl.enable(glow::DEPTH_TEST);
                            gl.depth_func(func);
                        }
                        None => gl.disable(glow::DEPTH_TEST),
                    }
                    cache.depth = Some(self.depth);
                }
                if cache.depth_mask != Some(self.depth_mask) {
                    gl.depth_mask(self.depth_mask);
                    cache.depth_mask = Some(self.depth_mask);
                }
                let stencil = self.stencil.map(|(test, op, writable)| (test & 0xFFFF_FFF0, op, if writable { (test >> 8) & 0xFF } else { 0 }));
                if cache.stencil != Some(stencil) {
                    match self.stencil {
                        Some((test, op, writable)) => {
                            gl.enable(glow::STENCIL_TEST);
                            gl.stencil_func(COMPARES[((test >> 4) & 7) as usize], ((test >> 16) & 0xFF) as i32, (test >> 24) & 0xFF);
                            gl.stencil_op(STENCIL_OPS[(op & 7) as usize], STENCIL_OPS[((op >> 4) & 7) as usize], STENCIL_OPS[((op >> 8) & 7) as usize]);
                            gl.stencil_mask(if writable { (test >> 8) & 0xFF } else { 0 });
                        }
                        None => gl.disable(glow::STENCIL_TEST),
                    }
                    cache.stencil = Some(stencil);
                }
                // the texture and the sampler each only when it changed, the
                // alpha units mostly share their colour unit's sampler
                for (unit, (texture, sampler)) in self.bound.into_iter().enumerate() {
                    let was = cache.units[unit];
                    if was.map(|(texture, _)| texture) != Some(texture) {
                        if cache.active_unit != Some(unit) {
                            gl.active_texture(glow::TEXTURE0 + unit as u32);
                            cache.active_unit = Some(unit);
                        }
                        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    }
                    if was.map(|(_, sampler)| sampler) != Some(sampler) {
                        gl.bind_sampler(unit as u32, sampler);
                    }
                    cache.units[unit] = Some((texture, sampler));
                }
                if let Some((texture, sampler)) = self.cube.filter(|&cube| cache.cube != Some(cube)) {
                    gl.active_texture(glow::TEXTURE0 + 6);
                    cache.active_unit = Some(6);
                    gl.bind_texture(glow::TEXTURE_CUBE_MAP, Some(texture));
                    gl.bind_sampler(6, Some(sampler));
                    cache.cube = Some((texture, sampler));
                }
                if cache.uniforms != Some(self.uniforms_hash) {
                    let offset = local.uniforms.push(&gl, glow::UNIFORM_BUFFER, word_bytes(&self.uniforms))?;
                    gl.bind_buffer_range(glow::UNIFORM_BUFFER, 3, Some(local.uniforms.buffer), offset as i32, self.uniforms.len() as i32 * 4);
                    local.cache.uniforms = Some(self.uniforms_hash);
                }
                SHARED.give(self.uniforms);
                if let Some(at) = local.tables_at.filter(|&at| local.cache.tables_bound != Some(at)) {
                    gl.bind_buffer_range(glow::SHADER_STORAGE_BUFFER, 4, Some(local.tables.buffer), at as i32, TABLES_SIZE as i32);
                    local.cache.tables_bound = Some(at);
                }
                let cache = &mut local.cache;
                if let Some(texture) = self.shadow {
                    gl.bind_image_texture(0, Some(texture), 0, false, 0, glow::READ_WRITE, glow::R32UI);
                }
                match self.geometry {
                    Submit::Triangles { viewport, vertices, count } => {
                        if cache.viewport != Some(viewport) {
                            gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
                            cache.viewport = Some(viewport);
                        }
                        if cache.cull != Some(0) {
                            gl.disable(glow::CULL_FACE);
                            cache.cull = Some(0);
                        }
                        if cache.vertex_array != Some(self.vertex_array) {
                            gl.bind_vertex_array(Some(self.vertex_array));
                            cache.vertex_array = Some(self.vertex_array);
                        }
                        if local.vertices.room(&gl, glow::ARRAY_BUFFER, vertices.len(), VERTEX_SIZE)? {
                            triangle_slots(&gl);
                        }
                        let offset = local.vertices.push(&gl, glow::ARRAY_BUFFER, &vertices)?;
                        BYTES.give(vertices);
                        gl.draw_arrays(glow::TRIANGLES, (offset / VERTEX_SIZE) as i32, count);
                    }
                    Submit::Shaded { viewport, cull, uniforms, uniforms_hash, attributes, indices, count, range, resident_indices } => {
                        if cache.viewport != Some(viewport) {
                            gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
                            cache.viewport = Some(viewport);
                        }
                        if cache.cull != Some(cull) {
                            // bit 2 a buffer upside down, its triangles wound
                            // the other way round in the window
                            match cull & 3 {
                                0 => gl.disable(glow::CULL_FACE),
                                mode => {
                                    gl.enable(glow::CULL_FACE);
                                    gl.front_face(if cull & 4 != 0 { glow::CW } else { glow::CCW });
                                    gl.cull_face(if mode == 1 { glow::FRONT } else { glow::BACK });
                                }
                            }
                            cache.cull = Some(cull);
                        }
                        if cache.shading != Some(uniforms_hash) {
                            let offset = local.shading.push(&gl, glow::UNIFORM_BUFFER, word_bytes(&uniforms))?;
                            gl.bind_buffer_range(glow::UNIFORM_BUFFER, 6, Some(local.shading.buffer), offset as i32, uniforms.len() as i32 * 4);
                            local.cache.shading = Some(uniforms_hash);
                        }
                        // the vertex programs' depth_map.zw, what widescreen
                        // scales a position by. below 0, upside down and
                        // mirrored, it does a flat drawing's too
                        let nearer = look.near.map(|(_, past)| {
                            let mut words = uniforms.to_vec();
                            for word in &mut words[FLOAT_UNIFORMS * 4 + 22..FLOAT_UNIFORMS * 4 + 24] {
                                let scale = f32::from_bits(*word);
                                *word = (if scale == 0.0 { 1.0 } else { scale } / -(1.0 + past)).to_bits();
                            }
                            words
                        });
                        SHARED.give(uniforms);
                        let cache = &mut local.cache;
                        if cache.vertex_array != Some(self.shaded_array) {
                            gl.bind_vertex_array(Some(self.shaded_array));
                            cache.vertex_array = Some(self.shaded_array);
                        }
                        let base_vertex = match attributes {
                            Attributes::Fetched { bytes, slots } => {
                                let _respec = timed(21);
                                let at = local.inputs.push_aligned(&gl, glow::ARRAY_BUFFER, &bytes, 16)?;
                                BYTES.give(bytes);
                                let want = slots.iter().enumerate().fold(0u16, |want, (slot, attribute)| want | (matches!(attribute, Attribute::Array { .. }) as u16) << slot);
                                enable_slots(&gl, &mut local.cache.enabled, want);
                                for (slot, attribute) in slots.iter().enumerate() {
                                    let slot = slot as u32;
                                    match *attribute {
                                        Attribute::Array { offset, ty, count, stride } => {
                                            let kind = [glow::BYTE, glow::UNSIGNED_BYTE, glow::SHORT, glow::FLOAT][(ty & 3) as usize];
                                            gl.vertex_attrib_pointer_f32(slot, count as i32, kind, false, stride as i32, (at + offset) as i32);
                                            local.cache.constants[slot as usize] = None;
                                        }
                                        Attribute::Constant(value) => constant(&gl, &mut local.cache.constants, slot, value),
                                    }
                                }
                                (local.cache.stride, local.cache.resident) = (None, None);
                                0
                            }
                            Attributes::Resident { arrays, slots, streamed } => {
                                local.resident.draws += 1;
                                // the draw before's arrays read the same way,
                                // the vertex array still has them
                                let at = |array: &Arc<[u8]>| Arc::as_ptr(array) as *const u8 as usize;
                                let same = streamed == 0 && local.cache.resident.as_ref().is_some_and(|(last, read)| last.len() == arrays.len() && last.iter().zip(&arrays).all(|(&last, array)| last == at(array)) && *read == slots)
                                    && arrays.iter().all(|array| local.resident.touch(array));
                                if !same {
                                    let key: Vec<usize> = arrays.iter().map(at).collect();
                                    let _respec = timed(22);
                                    // an array rewritten each frame goes through the ring
                                    // rather than into a buffer of its own made each frame,
                                    // as all do without the mesh cache, new for every draw
                                    let cached = crate::fast_with(crate::speedup::MESHES);
                                    let kept = |index: usize, array: &[u8]| streamed & 1 << index == 0 && (cached || array.len() > STREAMED_BYTES);
                                    // the ring grown first, not between two of its arrays, for
                                    // all of them: a draw's in two quarters at most, whose
                                    // fences come after it
                                    let all = arrays.iter().enumerate().filter(|(index, array)| !kept(*index, array)).map(|(_, array)| array.len() + 16).sum();
                                    local.inputs.room(&gl, glow::ARRAY_BUFFER, all, 16)?;
                                    let mut buffers = Vec::with_capacity(arrays.len());
                                    for (index, array) in arrays.iter().enumerate() {
                                        buffers.push(match kept(index, array) {
                                            true => local.resident.buffer(&gl, array)?,
                                            false => (local.inputs.buffer, local.inputs.push_aligned(&gl, glow::ARRAY_BUFFER, array, 16)?),
                                        });
                                    }
                                    let want = slots.iter().enumerate().fold(0u16, |want, (slot, (_, attribute))| want | (matches!(attribute, Attribute::Array { .. }) as u16) << slot);
                                    enable_slots(&gl, &mut local.cache.enabled, want);
                                    let mut bound = None;
                                    for (slot, (array, attribute)) in slots.iter().enumerate() {
                                        let slot = slot as u32;
                                        match *attribute {
                                            Attribute::Array { offset, ty, count, stride } => {
                                                let kind = [glow::BYTE, glow::UNSIGNED_BYTE, glow::SHORT, glow::FLOAT][(ty & 3) as usize];
                                                let (buffer, base) = buffers[*array];
                                                if bound != Some(buffer) {
                                                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                                                    bound = Some(buffer);
                                                }
                                                gl.vertex_attrib_pointer_f32(slot, count as i32, kind, false, stride as i32, (base + offset) as i32);
                                                local.cache.constants[slot as usize] = None;
                                            }
                                            Attribute::Constant(value) => constant(&gl, &mut local.cache.constants, slot, value),
                                        }
                                    }
                                    local.cache.stride = None;
                                    let (kept, given) = match streamed {
                                        0 => (Some((key, slots)), None),
                                        _ => (None, Some(slots)),
                                    };
                                    for old in std::mem::replace(&mut local.cache.resident, kept).map(|(_, old)| old).into_iter().chain(given) {
                                        SLOTS.give(old);
                                    }
                                } else {
                                    SLOTS.give(slots);
                                }
                                ARRAYS.give(arrays);
                                0
                            }
                            Attributes::Packed { bytes, stride } => {
                                let vertex_bytes = stride.max(1) * 16;
                                if local.inputs.room(&gl, glow::ARRAY_BUFFER, bytes.len(), vertex_bytes)? {
                                    local.cache.stride = None;
                                }
                                let offset = local.inputs.push_aligned(&gl, glow::ARRAY_BUFFER, &bytes, vertex_bytes)?;
                                BYTES.give(bytes);
                                local.cache.resident = None;
                                if local.cache.stride != Some(stride) {
                                    enable_slots(&gl, &mut local.cache.enabled, (1u32 << stride.min(16)).wrapping_sub(1) as u16);
                                    for slot in 0..stride.min(16) as u32 {
                                        gl.vertex_attrib_pointer_f32(slot, 4, glow::FLOAT, false, (stride * 16) as i32, (slot as usize * 16) as i32);
                                        local.cache.constants[slot as usize] = None;
                                    }
                                    local.cache.stride = Some(stride);
                                }
                                (offset / vertex_bytes) as i32
                            }
                        };
                        // a mesh's indices stay on the GPU, others go through the ring
                        let (index_offset, kind) = match &resident_indices {
                            Some(bytes) => {
                                let (buffer, at) = local.resident.buffer(&gl, bytes)?;
                                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                                (at, if bytes.len() == count as usize * 2 { glow::UNSIGNED_SHORT } else { glow::UNSIGNED_INT })
                            }
                            None => {
                                let kind = if indices.len() == count as usize * 2 { glow::UNSIGNED_SHORT } else { glow::UNSIGNED_INT };
                                let offset = local.indices.push(&gl, glow::ELEMENT_ARRAY_BUFFER, &indices)?;
                                BYTES.give(indices);
                                (offset, kind)
                            }
                        };
                        let called = timed(18);
                        // the range the indices span, which the driver would
                        // otherwise work out reading them back from the
                        // buffer, memory the CPU does not cache
                        let draw_range = DRAW_RANGE.load(std::sync::atomic::Ordering::Relaxed);
                        static NO_RANGE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                        let call = || {
                            if draw_range != 0 && range.0 <= range.1 && !*NO_RANGE.get_or_init(|| crate::switch("ZAKURO_NO_RANGE", "vertex ranges off")) {
                                let draw: extern "C" fn(u32, u32, u32, i32, u32, *const c_void, i32) = std::mem::transmute(draw_range);
                                draw(glow::TRIANGLES, range.0, range.1, count, kind, index_offset as *const c_void, base_vertex);
                            } else {
                                gl.draw_elements_base_vertex(glow::TRIANGLES, count, kind, index_offset as i32, base_vertex);
                            }
                        };
                        if !look.left_out {
                            look.seen.inspect(|&query| gl.begin_query(glow::ANY_SAMPLES_PASSED_CONSERVATIVE, query));
                            call();
                            look.seen.inspect(|_| gl.end_query(glow::ANY_SAMPLES_PASSED_CONSERVATIVE));
                        }
                        if let Some(((query, _), words)) = look.near.zip(nearer) {
                            let offset = local.shading.push(&gl, glow::UNIFORM_BUFFER, word_bytes(&words))?;
                            gl.bind_buffer_range(glow::UNIFORM_BUFFER, 6, Some(local.shading.buffer), offset as i32, words.len() as i32 * 4);
                            gl.scissor(viewport[0], viewport[1], viewport[2], viewport[3]);
                            gl.color_mask(false, false, false, false);
                            gl.depth_mask(false);
                            gl.disable(glow::DEPTH_TEST);
                            // one showing its back is about to turn round
                            gl.disable(glow::CULL_FACE);
                            gl.begin_query(glow::ANY_SAMPLES_PASSED_CONSERVATIVE, query);
                            call();
                            gl.end_query(glow::ANY_SAMPLES_PASSED_CONSERVATIVE);
                            let cache = &mut local.cache;
                            (cache.shading, cache.scissor, cache.color_mask, cache.depth_mask, cache.depth, cache.cull) = (None, None, None, None, None, None);
                        }
                        drop(called);
                    }
                }
                if self.shadow.is_some() {
                    gl.memory_barrier(glow::ALL_BARRIER_BITS);
                }
            }
            Ok(())
        })
    }
}

#[cfg(feature = "vulkan")]
thread_local! {
    static MIRRORS: std::cell::RefCell<[Option<(glow::Texture, (u32, u32))>; 2]> = const { std::cell::RefCell::new([None, None]) };
}

/// GL_EXT_memory_object_fd and GL_EXT_semaphore_fd, which glow does not wrap.
#[cfg(feature = "vulkan")]
struct ShareFns {
    create_memory: unsafe extern "system" fn(i32, *mut u32),
    delete_memory: unsafe extern "system" fn(i32, *const u32),
    memory_parameter: unsafe extern "system" fn(u32, u32, *const i32),
    import_memory: unsafe extern "system" fn(u32, u64, u32, i32),
    storage: unsafe extern "system" fn(u32, i32, u32, i32, i32, u32, u64),
    gen_semaphores: unsafe extern "system" fn(i32, *mut u32),
    delete_semaphores: unsafe extern "system" fn(i32, *const u32),
    import_semaphore: unsafe extern "system" fn(u32, u32, i32),
    wait: unsafe extern "system" fn(u32, u32, *const u32, u32, *const u32, *const u32),
    signal: unsafe extern "system" fn(u32, u32, *const u32, u32, *const u32, *const u32),
    bytes: unsafe extern "system" fn(u32, *mut u8),
    bytes_at: unsafe extern "system" fn(u32, u32, *mut u8),
}

#[cfg(feature = "vulkan")]
const OPAQUE_FD: u32 = 0x9586;
#[cfg(feature = "vulkan")]
const LAYOUT_GENERAL: u32 = 0x958D;

/// a screen's image Vulkan shares with GL: GL's texture, memory object and
/// semaphores, its size, and whether GL has shown it yet.
#[cfg(feature = "vulkan")]
struct SharedScreen {
    texture: glow::Texture,
    memory: u32,
    ready: u32,
    done: u32,
    extent: (u32, u32),
    shown: bool,
}

#[cfg(feature = "vulkan")]
thread_local! {
    static SHARING: std::cell::OnceCell<Option<ShareFns>> = const { std::cell::OnceCell::new() };
    static SCREENS: std::cell::RefCell<[Option<SharedScreen>; 2]> = const { std::cell::RefCell::new([None, None]) };
    /// after anything went wrong sharing, read back for good
    static SHARE_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// GL's ways into Vulkan's memory, where GL has them and runs on the same
/// device and driver.
/// SAFETY: on the GL thread
#[cfg(feature = "vulkan")]
unsafe fn share_fns(gl: &glow::Context) -> Result<ShareFns, String> {
    let extensions = gl.supported_extensions();
    if !["GL_EXT_memory_object_fd", "GL_EXT_semaphore_fd"].iter().all(|name| extensions.contains(*name)) {
        return Err("GL has no external memory and semaphores".to_owned());
    }
    let uuids = vk(|vk| Ok::<_, String>(vk.can_share()))?.ok_or("Vulkan has no external memory and semaphores")?;
    let egl = ["libEGL.so.1", "libEGL.so"].iter().find_map(|name| libloading::Library::new(name).ok()).ok_or("no EGL")?;
    let get: unsafe extern "system" fn(*const std::ffi::c_char) -> *const c_void = *egl.get(b"eglGetProcAddress\0").map_err(|e| e.to_string())?;
    // EGL stays loaded with the context
    std::mem::forget(egl);
    let load = |name: &std::ffi::CStr| {
        let address = get(name.as_ptr());
        (!address.is_null()).then_some(address).ok_or_else(|| format!("no {name:?}"))
    };
    let fns = ShareFns {
        create_memory: std::mem::transmute(load(c"glCreateMemoryObjectsEXT")?),
        delete_memory: std::mem::transmute(load(c"glDeleteMemoryObjectsEXT")?),
        memory_parameter: std::mem::transmute(load(c"glMemoryObjectParameterivEXT")?),
        import_memory: std::mem::transmute(load(c"glImportMemoryFdEXT")?),
        storage: std::mem::transmute(load(c"glTexStorageMem2DEXT")?),
        gen_semaphores: std::mem::transmute(load(c"glGenSemaphoresEXT")?),
        delete_semaphores: std::mem::transmute(load(c"glDeleteSemaphoresEXT")?),
        import_semaphore: std::mem::transmute(load(c"glImportSemaphoreFdEXT")?),
        wait: std::mem::transmute(load(c"glWaitSemaphoreEXT")?),
        signal: std::mem::transmute(load(c"glSignalSemaphoreEXT")?),
        bytes: std::mem::transmute(load(c"glGetUnsignedBytevEXT")?),
        bytes_at: std::mem::transmute(load(c"glGetUnsignedBytei_vEXT")?),
    };
    let mut driver = [0u8; 16];
    (fns.bytes)(0x9598, driver.as_mut_ptr());
    let same_device = (0..gl.get_parameter_i32(0x9596).max(0) as u32).any(|index| {
        let mut device = [0u8; 16];
        (fns.bytes_at)(0x9597, index, device.as_mut_ptr());
        device == uuids.0
    });
    if driver != uuids.1 || !same_device {
        return Err("GL and Vulkan run on different devices or drivers".to_owned());
    }
    Ok(fns)
}

/// the screen in the slot's image shared with GL, made again at another size:
/// GL signals it is done with the last before Vulkan copies the new one in,
/// and waits for the copy before showing it, on the GPU.
/// SAFETY: on the GL thread
#[cfg(feature = "vulkan")]
unsafe fn shared(gl: &glow::Context, fns: &ShareFns, texture: glow::Texture, slot: usize) -> Result<glow::Texture, String> {
    let extent = vk(|vk| vk.extent(texture))?;
    SCREENS.with_borrow_mut(|screens| {
        if screens[slot].as_ref().is_none_or(|screen| screen.extent != extent) {
            if let Some(old) = screens[slot].take() {
                gl.finish();
                let_go(gl, fns, old);
            }
            // errors from before are not the import's
            while gl.get_error() != glow::NO_ERROR {}
            let texture = gl.create_texture()?;
            let exported = match vk(|vk| vk.share_image(slot, extent)) {
                Ok(exported) => exported,
                Err(error) => {
                    gl.delete_texture(texture);
                    return Err(error);
                }
            };
            let mut memory = 0;
            (fns.create_memory)(1, &mut memory);
            (fns.memory_parameter)(memory, 0x9581, &1);
            (fns.import_memory)(memory, exported.memory.0, OPAQUE_FD, exported.memory.1);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(glow::TEXTURE_2D, 0x9580, 0x9584);
            (fns.storage)(glow::TEXTURE_2D, 1, glow::RGBA8, extent.0 as i32, extent.1 as i32, memory, 0);
            let mut semaphores = [0u32; 2];
            (fns.gen_semaphores)(2, semaphores.as_mut_ptr());
            (fns.import_semaphore)(semaphores[0], OPAQUE_FD, exported.ready);
            (fns.import_semaphore)(semaphores[1], OPAQUE_FD, exported.done);
            let screen = SharedScreen { texture, memory, ready: semaphores[0], done: semaphores[1], extent, shown: false };
            match gl.get_error() {
                glow::NO_ERROR => screens[slot] = Some(screen),
                error => {
                    let_go(gl, fns, screen);
                    return Err(format!("GL could not take in Vulkan's image, 0x{error:X}"));
                }
            }
        }
        let screen = screens[slot].as_mut().expect("made above");
        let (textures, layouts) = ([screen.texture.0.get()], [LAYOUT_GENERAL]);
        if screen.shown {
            (fns.signal)(screen.done, 0, std::ptr::null(), 1, textures.as_ptr(), layouts.as_ptr());
            gl.flush();
        }
        vk(|vk| vk.share(texture, slot, screen.shown))?;
        (fns.wait)(screen.ready, 0, std::ptr::null(), 1, textures.as_ptr(), layouts.as_ptr());
        screen.shown = true;
        Ok(screen.texture)
    })
}

/// GL's side of a shared screen deleted.
/// SAFETY: on the GL thread, GL done with it
#[cfg(feature = "vulkan")]
unsafe fn let_go(gl: &glow::Context, fns: &ShareFns, screen: SharedScreen) {
    gl.delete_texture(screen.texture);
    (fns.delete_memory)(1, &screen.memory);
    (fns.delete_semaphores)(2, [screen.ready, screen.done].as_ptr());
}

/// EGL's and GL's ways to take in an Android hardware buffer and to swap
/// sync files with Vulkan, which glutin and glow do not all wrap.
#[cfg(all(feature = "vulkan", target_os = "android"))]
struct BufferFns {
    egl: egl::Egl,
    display: egl::types::EGLDisplay,
    client_buffer: unsafe extern "system" fn(*const c_void) -> *const c_void,
    target_texture: unsafe extern "system" fn(u32, *const c_void),
}

/// a screen's hardware buffer as GL has it: its texture and EGL image, its
/// size, and whether GL has shown it yet.
#[cfg(all(feature = "vulkan", target_os = "android"))]
struct BufferScreen {
    texture: glow::Texture,
    image: egl::types::EGLImageKHR,
    extent: (u32, u32),
    shown: bool,
}

#[cfg(all(feature = "vulkan", target_os = "android"))]
thread_local! {
    static BUFFERING: std::cell::OnceCell<Option<BufferFns>> = const { std::cell::OnceCell::new() };
    static BUFFER_SCREENS: std::cell::RefCell<[Option<BufferScreen>; 2]> = const { std::cell::RefCell::new([None, None]) };
    static BUFFERS_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BUFFER_WAITS_ON_CPU: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// SAFETY: on the GL thread, its context current
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn buffer_fns() -> Result<BufferFns, String> {
    if !vk(|vk| vk.can_share_buffers()) {
        return Err("Vulkan has no hardware buffers or sync files".to_owned());
    }
    let library = open(&["libEGL.so"])?;
    let get = library.get::<unsafe extern "system" fn(*const std::ffi::c_char) -> *const c_void>(b"eglGetProcAddress\0").map(|get| *get).map_err(|error| error.to_string())?;
    let find = |name: &str| match symbol(&library, name) {
        found if found.is_null() => CString::new(name).map_or(std::ptr::null(), |name| get(name.as_ptr())),
        found => found,
    };
    for name in ["eglCreateImageKHR", "eglDestroyImageKHR", "eglCreateSyncKHR", "eglDestroySyncKHR", "eglWaitSyncKHR", "eglClientWaitSyncKHR", "eglDupNativeFenceFDANDROID", "eglGetNativeClientBufferANDROID", "glEGLImageTargetTexture2DOES"] {
        if find(name).is_null() {
            return Err(format!("no {name}"));
        }
    }
    let loaded = egl::Egl::load_with(find);
    let display = loaded.GetCurrentDisplay();
    let extensions = match loaded.QueryString(display, egl::EXTENSIONS as i32) {
        none if none.is_null() => return Err("no EGL display".to_owned()),
        extensions => std::ffi::CStr::from_ptr(extensions).to_string_lossy().into_owned(),
    };
    if let Some(missing) = ["EGL_ANDROID_image_native_buffer", "EGL_ANDROID_native_fence_sync", "EGL_KHR_wait_sync"].into_iter().find(|name| !extensions.split(' ').any(|has| has == *name)) {
        return Err(format!("EGL has no {missing}"));
    }
    let fns = BufferFns {
        client_buffer: std::mem::transmute::<*const c_void, unsafe extern "system" fn(*const c_void) -> *const c_void>(find("eglGetNativeClientBufferANDROID")),
        target_texture: std::mem::transmute::<*const c_void, unsafe extern "system" fn(u32, *const c_void)>(find("glEGLImageTargetTexture2DOES")),
        egl: loaded,
        display,
    };
    // EGL stays loaded with the context
    std::mem::forget(library);
    Ok(fns)
}

/// the screen in the slot's hardware buffer, made again at another size:
/// GL's sync file for its last use goes to Vulkan to wait for before the
/// copy, and Vulkan's for the copy to GL to wait for before showing it, on
/// the GPU.
/// SAFETY: on the GL thread
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn buffered(gl: &glow::Context, fns: &BufferFns, texture: glow::Texture, slot: usize, extent: (u32, u32)) -> Result<glow::Texture, String> {
    let (egl, display) = (&fns.egl, fns.display);
    BUFFER_SCREENS.with_borrow_mut(|screens| {
        if screens[slot].as_ref().is_none_or(|screen| screen.extent != extent) {
            if let Some(old) = screens[slot].take() {
                gl.finish();
                let_go_buffer(gl, fns, old);
            }
            while gl.get_error() != glow::NO_ERROR {}
            let buffer = vk(|vk| vk.share_buffer(slot, extent))?;
            let client = (fns.client_buffer)(buffer.cast_const());
            if client.is_null() {
                return Err(format!("EGL has no client buffer for Vulkan's hardware buffer, 0x{:X}", egl.GetError()));
            }
            let attributes = [egl::IMAGE_PRESERVED_KHR as i32, egl::TRUE as i32, egl::NONE as i32];
            let image = egl.CreateImageKHR(display, egl::NO_CONTEXT, NATIVE_BUFFER_ANDROID, client as egl::types::EGLClientBuffer, attributes.as_ptr());
            if image.is_null() {
                return Err(format!("EGL could not take in Vulkan's hardware buffer, 0x{:X}", egl.GetError()));
            }
            let texture = match gl.create_texture() {
                Ok(texture) => texture,
                Err(error) => {
                    egl.DestroyImageKHR(display, image);
                    return Err(error);
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            (fns.target_texture)(glow::TEXTURE_2D, image);
            // one level, the default filter would want more and show nothing
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            let screen = BufferScreen { texture, image, extent, shown: false };
            match gl.get_error() {
                glow::NO_ERROR => {
                    let agreed = agrees(gl, fns, &screen, slot);
                    screens[slot] = Some(BufferScreen { shown: true, ..screen });
                    agreed?;
                }
                error => {
                    let_go_buffer(gl, fns, screen);
                    return Err(format!("GL could not take in Vulkan's hardware buffer, 0x{error:X}"));
                }
            }
        }
        let screen = screens[slot].as_mut().expect("made above");
        let gl_done = if screen.shown {
            let sync = egl.CreateSyncKHR(display, egl::SYNC_NATIVE_FENCE_ANDROID, [egl::NONE as i32].as_ptr());
            if sync.is_null() {
                return Err(format!("EGL could not make a fence, 0x{:X}", egl.GetError()));
            }
            gl.flush();
            let fd = egl.DupNativeFenceFDANDROID(display, sync);
            egl.DestroySyncKHR(display, sync);
            if fd < 0 {
                // no file for it: Vulkan goes on once GL is done
                gl.finish();
            }
            Some(fd.max(-1))
        } else {
            None
        };
        let ready = vk(|vk| vk.share_through_buffer(texture, slot, gl_done))?;
        wait_for_copy(fns, ready)?;
        screen.shown = true;
        Ok(screen.texture)
    })
}

/// GL's next commands after Vulkan's copy, whose sync file this takes.
/// SAFETY: on the GL thread
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn wait_for_copy(fns: &BufferFns, ready: i32) -> Result<(), String> {
    let (egl, display) = (&fns.egl, fns.display);
    if ready < 0 {
        return Ok(());
    }
    let attributes = [egl::SYNC_NATIVE_FENCE_FD_ANDROID as i32, ready, egl::NONE as i32];
    let sync = egl.CreateSyncKHR(display, egl::SYNC_NATIVE_FENCE_ANDROID, attributes.as_ptr());
    if sync.is_null() {
        libc::close(ready);
        return Err(format!("EGL could not take in Vulkan's sync file, 0x{:X}", egl.GetError()));
    }
    // GL waits on the GPU, or where EGL can't, here
    let waited = egl.WaitSyncKHR(display, sync, 0) == egl::TRUE as i32 || {
        if !BUFFER_WAITS_ON_CPU.replace(true) {
            log::warn!("EGL could not wait for Vulkan's copy on the GPU, 0x{:X}, waiting for it here", egl.GetError());
        }
        egl.ClientWaitSyncKHR(display, sync, 0, egl::FOREVER) == egl::CONDITION_SATISFIED as i32
    };
    egl.DestroySyncKHR(display, sync);
    if !waited {
        return Err(format!("EGL could not wait for Vulkan's copy, 0x{:X}", egl.GetError()));
    }
    Ok(())
}

/// whether GL finds in a new hardware buffer what Vulkan writes there: two
/// drivers that lay it out differently show noise and report nothing.
/// SAFETY: on the GL thread
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn agrees(gl: &glow::Context, fns: &BufferFns, screen: &BufferScreen, slot: usize) -> Result<(), String> {
    let (width, height) = (screen.extent.0, screen.extent.1.min(64));
    let wrote: Vec<u8> = (0..width * height).flat_map(|texel| (texel.wrapping_mul(0x9E37_79B1) | 0xFF00_0000).to_le_bytes()).collect();
    let pattern = vk(|vk| vk.texture(ash::vk::Format::R8G8B8A8_UNORM, screen.extent))?;
    let ready = vk(|vk| vk.upload_to(pattern, 0, 0, (0, 0, width, height), &wrote).and_then(|_| vk.share_through_buffer(pattern, slot, None)));
    vk(|vk| vk.delete_texture(pattern));
    wait_for_copy(fns, ready?)?;
    let framebuffer = gl.create_framebuffer()?;
    let mut read = vec![0u8; wrote.len()];
    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(screen.texture), 0);
    gl.read_pixels(0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut read)));
    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
    gl.delete_framebuffer(framebuffer);
    if read == wrote { Ok(()) } else { Err("GL reads a hardware buffer differently from how Vulkan writes it".to_owned()) }
}

#[cfg(all(feature = "vulkan", target_os = "android"))]
const NATIVE_BUFFER_ANDROID: u32 = 0x3140;

/// GL's side of a hardware buffer's screen deleted.
/// SAFETY: on the GL thread, GL done with it
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn let_go_buffer(gl: &glow::Context, fns: &BufferFns, screen: BufferScreen) {
    gl.delete_texture(screen.texture);
    fns.egl.DestroyImageKHR(fns.display, screen.image);
}

/// both sides of every hardware buffer's screen let go of.
/// SAFETY: on the GL thread
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn let_go_buffers(gl: &glow::Context) {
    let Some(fns) = BUFFERING.with(|buffering| buffering.get().and_then(Option::as_ref).map(|fns| fns as *const BufferFns)) else { return };
    gl.finish();
    for (slot, screen) in BUFFER_SCREENS.with_borrow_mut(|screens| screens.each_mut().map(Option::take)).into_iter().enumerate() {
        if let Some(screen) = screen {
            let_go_buffer(gl, &*fns, screen);
        }
        if let Err(error) = vk(|vk| vk.unshare(slot)) {
            log::error!("Vulkan could not let go of a shared screen, {error}");
        }
    }
}

/// a Vulkan screen in a hardware buffer GL takes in, where EGL and Vulkan
/// have the ways to share them.
/// SAFETY: on the GL thread
#[cfg(all(feature = "vulkan", target_os = "android"))]
unsafe fn through_buffer(gl: &glow::Context, texture: glow::Texture, slot: usize) -> Option<glow::Texture> {
    if BUFFERS_OFF.get() {
        return None;
    }
    // a picture that isn't Vulkan's goes the other way, this time only
    let extent = vk(|vk| vk.extent(texture)).ok()?;
    let fns = BUFFERING.with(|buffering| {
        buffering
            .get_or_init(|| match buffer_fns() {
                Ok(fns) => {
                    log::info!("Vulkan's screens shared with GL through hardware buffers");
                    Some(fns)
                }
                Err(error) => {
                    log::info!("Vulkan's screens not shared through hardware buffers: {error}");
                    None
                }
            })
            .as_ref()
            .map(|fns| fns as *const BufferFns)
    })?;
    match buffered(gl, &*fns, texture, slot, extent) {
        Ok(shown) => Some(shown),
        Err(error) => {
            log::error!("Vulkan could not share a screen through a hardware buffer, reading them back from now on: {error}");
            BUFFERS_OFF.set(true);
            let_go_buffers(gl);
            None
        }
    }
}

/// a Vulkan screen as a GL texture of the top or bottom panel's, shared with
/// GL where it can be.
/// SAFETY: on the GL thread
#[cfg(feature = "vulkan")]
unsafe fn mirrored(gl: &glow::Context, texture: glow::Texture, slot: usize) -> Option<glow::Texture> {
    #[cfg(target_os = "android")]
    if let Some(shown) = through_buffer(gl, texture, slot) {
        return Some(shown);
    }
    let fns = SHARING.with(|sharing| {
        if SHARE_OFF.get() {
            return None;
        }
        sharing
            .get_or_init(|| match share_fns(gl) {
                Ok(fns) => {
                    log::info!("Vulkan's screens shared with GL");
                    Some(fns)
                }
                Err(error) => {
                    log::info!("Vulkan's screens read back for GL: {error}");
                    None
                }
            })
            .as_ref()
            .map(|fns| fns as *const ShareFns)
    });
    if let Some(fns) = fns {
        match shared(gl, &*fns, texture, slot) {
            Ok(shown) => return Some(shown),
            Err(error) => {
                // a semaphore may be left signalled with nothing waiting:
                // both sides let go of everything and sharing stops
                log::error!("Vulkan could not share a screen with GL, reading them back from now on: {error}");
                SHARE_OFF.set(true);
                gl.finish();
                for (slot, screen) in SCREENS.with_borrow_mut(|screens| screens.each_mut().map(Option::take)).into_iter().enumerate() {
                    if let Some(screen) = screen {
                        let_go(gl, &*fns, screen);
                    }
                    if let Err(error) = vk(|vk| vk.unshare(slot)) {
                        log::error!("Vulkan could not let go of a shared screen, {error}");
                    }
                }
            }
        }
    }
    None
}

/// a screen read back, as the GL texture of the top or bottom panel's.
/// SAFETY: on the GL thread, the pixels cover the size
#[cfg(feature = "vulkan")]
unsafe fn mirror(gl: &glow::Context, slot: usize, pixels: &[u8], (width, height): (u32, u32)) -> Result<glow::Texture, String> {
    MIRRORS.with_borrow_mut(|mirrors| {
        let mirror = match mirrors[slot] {
            Some((mirror, size)) if size == (width, height) => mirror,
            made => {
                if let Some((old, _)) = made {
                    gl.delete_texture(old);
                }
                let mirror = gl.create_texture()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(mirror));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, width as i32, height as i32);
                mirrors[slot] = Some((mirror, (width, height)));
                mirror
            }
        };
        gl.bind_texture(glow::TEXTURE_2D, Some(mirror));
        rest(&gl);
        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(pixels)));
        Ok(mirror)
    })
}

/// a buffer of the display's kernel driver that Vulkan draws a screen into
/// and GL shows it from: Vulkan's texture and GL's, whether a picture on its
/// way holds it, and the fence of GL's last use.
#[cfg(all(feature = "vulkan", not(target_os = "android")))]
struct Plane {
    drawn: glow::Texture,
    shown: glow::Texture,
    extent: (u32, u32),
    held: bool,
    fence: Option<glow::Fence>,
}

#[cfg(all(feature = "vulkan", not(target_os = "android")))]
struct Planes {
    egl: egl::Egl,
    display: egl::types::EGLDisplay,
    target_texture: unsafe extern "system" fn(u32, *const c_void),
    card: std::os::fd::OwnedFd,
    made: Vec<Plane>,
    /// one could not be made, the pictures on their way keep theirs
    failed: bool,
}

#[cfg(all(feature = "vulkan", not(target_os = "android")))]
thread_local! {
    static PLANES: std::cell::RefCell<Option<Result<Planes, ()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(feature = "vulkan", not(target_os = "android")))]
impl Planes {
    /// SAFETY: on the GL thread
    unsafe fn open() -> Result<Planes, String> {
        if !vk(|vk| vk.can_plane()) {
            return Err("Vulkan takes in no display buffers".to_owned());
        }
        let library = open(&["libEGL.so.1", "libEGL.so"])?;
        let get = library.get::<unsafe extern "system" fn(*const std::ffi::c_char) -> *const c_void>(b"eglGetProcAddress\0").map(|get| *get).map_err(|error| error.to_string())?;
        let find = |name: &str| match symbol(&library, name) {
            found if found.is_null() => CString::new(name).map_or(std::ptr::null(), |name| get(name.as_ptr())),
            found => found,
        };
        let target_texture = find("glEGLImageTargetTexture2DOES");
        if target_texture.is_null() || find("eglCreateImageKHR").is_null() {
            return Err("no EGL images".to_owned());
        }
        let egl = egl::Egl::load_with(find);
        let display = egl.GetCurrentDisplay();
        let extensions = match egl.QueryString(display, egl::EXTENSIONS as i32) {
            none if none.is_null() => return Err("no EGL display".to_owned()),
            extensions => std::ffi::CStr::from_ptr(extensions).to_string_lossy(),
        };
        if !extensions.split(' ').any(|has| has == "EGL_EXT_image_dma_buf_import") {
            return Err("EGL takes in no display buffers".to_owned());
        }
        let card = std::fs::OpenOptions::new().read(true).write(true).open("/dev/dri/card0").map_err(|error| format!("could not open /dev/dri/card0, {error}"))?;
        // EGL stays loaded with the context
        std::mem::forget(library);
        Ok(Planes { egl, display, target_texture: std::mem::transmute::<*const c_void, unsafe extern "system" fn(u32, *const c_void)>(target_texture), card: card.into(), made: Vec::new(), failed: false })
    }

    /// SAFETY: on the GL thread
    unsafe fn make(&self, gl: &glow::Context, extent: (u32, u32)) -> Result<Plane, String> {
        use std::os::fd::{AsRawFd, FromRawFd};
        // struct drm_mode_create_dumb
        #[repr(C)]
        #[derive(Default)]
        struct Create {
            height: u32,
            width: u32,
            bits: u32,
            flags: u32,
            handle: u32,
            pitch: u32,
            size: u64,
        }
        // struct drm_prime_handle
        #[repr(C)]
        struct Prime {
            handle: u32,
            flags: u32,
            fd: i32,
        }
        let card = self.card.as_raw_fd();
        // rows that end on 64 bytes, as Mali wants them
        let mut create = Create { width: extent.0.next_multiple_of(16), height: extent.1, bits: 32, ..Create::default() };
        let failed = |what: &str| format!("could not {what} a display buffer, {}", std::io::Error::last_os_error());
        if libc::ioctl(card, 0xC020_64B2u32 as _, &mut create) != 0 {
            return Err(failed("make"));
        }
        let mut prime = Prime { handle: create.handle, flags: (libc::O_CLOEXEC | libc::O_RDWR) as u32, fd: -1 };
        let shared = libc::ioctl(card, 0xC00C_642Du32 as _, &mut prime) == 0 && prime.fd >= 0;
        let shared = if shared { Ok(std::os::fd::OwnedFd::from_raw_fd(prime.fd)) } else { Err(failed("share")) };
        // the file keeps the buffer
        libc::ioctl(card, 0xC004_64B4u32 as _, &mut create.handle);
        let file = shared?;
        // AB24, red in the first byte
        let attributes = [egl::WIDTH as i32, extent.0 as i32, egl::HEIGHT as i32, extent.1 as i32, 0x3271, 0x3432_4241, 0x3272, file.as_raw_fd(), 0x3273, 0, 0x3274, create.pitch as i32, egl::NONE as i32];
        let image = self.egl.CreateImageKHR(self.display, egl::NO_CONTEXT, 0x3270, std::ptr::null(), attributes.as_ptr());
        if image.is_null() {
            return Err(format!("EGL could not take in a display buffer, 0x{:X}", self.egl.GetError()));
        }
        while gl.get_error() != glow::NO_ERROR {}
        let shown = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(shown));
        (self.target_texture)(glow::TEXTURE_2D, image);
        // one level, the default filter would want more and show nothing
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        // the texture keeps it
        self.egl.DestroyImageKHR(self.display, image);
        let drawn = match gl.get_error() {
            glow::NO_ERROR => vk(|vk| vk.plane(extent, file, create.pitch)),
            error => Err(format!("GL could not take in a display buffer, 0x{error:X}")),
        };
        match drawn {
            Ok(drawn) => Ok(Plane { drawn, shown, extent, held: false, fence: None }),
            Err(error) => {
                gl.delete_texture(shown);
                Err(error)
            }
        }
    }

    /// a buffer of the size no picture holds and GL is done with.
    /// SAFETY: on the GL thread
    unsafe fn free(&mut self, gl: &glow::Context, extent: (u32, u32)) -> Result<usize, String> {
        for (index, plane) in self.made.iter_mut().enumerate().filter(|(_, plane)| plane.extent == extent && !plane.held) {
            if plane.fence.is_none_or(|fence| gl.get_sync_status(fence) == glow::SIGNALED) {
                if let Some(fence) = plane.fence.take() {
                    gl.delete_sync(fence);
                }
                return Ok(index);
            }
        }
        let plane = self.make(gl, extent)?;
        self.made.push(plane);
        Ok(self.made.len() - 1)
    }
}

/// a screen on its way into a display buffer, none where there is no such way.
/// SAFETY: on the GL thread
#[cfg(feature = "vulkan")]
unsafe fn plane_later(gl: &glow::Context, texture: glow::Texture) -> Option<(vk::Read, usize)> {
    #[cfg(not(target_os = "android"))]
    return PLANES.with_borrow_mut(|planes| {
        let open = planes.get_or_insert_with(|| {
            Planes::open().inspect(|_| log::info!("Vulkan's screens shown from display buffers")).map_err(|error| log::info!("no display buffers for Vulkan's screens: {error}"))
        });
        let shared = open.as_mut().ok().filter(|shared| !shared.failed)?;
        let drawn = vk(|vk| vk.extent(texture)).and_then(|extent| shared.free(gl, extent)).and_then(|index| {
            let read = vk(|vk| vk.draw_plane(texture, shared.made[index].drawn))?;
            shared.made[index].held = true;
            Ok((read, index))
        });
        drawn
            .inspect_err(|error| {
                log::error!("reading Vulkan's screens back from now on: {error}");
                shared.failed = true;
            })
            .ok()
    });
    #[cfg(target_os = "android")]
    {
        let _ = (gl, texture);
        None
    }
}

/// a picture for the panel waiting on the GPU, and which of its parts are
/// being read back or drawn into which display buffer.
#[cfg(feature = "vulkan")]
struct Late {
    parts: Vec<Part>,
    reads: Vec<(usize, vk::Read, Option<usize>)>,
    frames: u32,
    presenting: Arc<std::sync::atomic::AtomicUsize>,
    waiter: std::thread::Thread,
}

#[cfg(feature = "vulkan")]
thread_local! {
    static LATE: std::cell::RefCell<std::collections::VecDeque<Late>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// whether the oldest picture waiting on the GPU can go up, none with none
/// waiting.
#[cfg(feature = "vulkan")]
fn late_done() -> Option<bool> {
    LATE.with_borrow(|late| late.front().map(|late| late.reads.iter().all(|(_, read, _)| vk::read_done(read))))
}

/// the pictures the GPU is done with shown, the drawing between going on
/// rather than waiting with the GPU each time.
#[cfg(feature = "vulkan")]
fn show_late(gl: GlRef) {
    while late_done() == Some(true) {
        let Some(mut late) = LATE.with_borrow_mut(|late| late.pop_front()) else { return };
        #[cfg(not(target_os = "android"))]
        let mut planes = Vec::new();
        for (index, read, plane) in late.reads.drain(..) {
            let Some(Part::Surface { texture, top, .. }) = late.parts.get_mut(index) else { continue };
            #[cfg(not(target_os = "android"))]
            if let Some(plane) = plane {
                planes.push(plane);
                *texture = PLANES.with_borrow(|open| open.as_ref().and_then(|open| open.as_ref().ok()).expect("made before").made[plane].shown);
                continue;
            }
            // SAFETY: on the GL thread
            match vk::read_back(read, |pixels, size| unsafe { mirror(&gl, !*top as usize, pixels, size) }) {
                Ok(mirror) => *texture = mirror,
                Err(error) => log::error!("Vulkan could not show a screen, {error}"),
            }
        }
        show_counted(gl, late.parts, late.frames, &late.presenting, &late.waiter);
        #[cfg(not(target_os = "android"))]
        PLANES.with_borrow_mut(|open| {
            let Some(Ok(open)) = open else { return };
            for plane in planes {
                open.made[plane].held = false;
                // SAFETY: on the GL thread
                open.made[plane].fence = unsafe { gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) }.ok();
            }
        });
    }
}

fn show_counted(gl: GlRef, parts: Vec<Part>, frames: u32, presenting: &std::sync::atomic::AtomicUsize, waiter: &std::thread::Thread) {
    // with the next picture already waiting this one goes up at
    // once: held for even pacing, it would hold up the title, which
    // then skips frames and stays behind, Pokémon X at 16 fps
    let frames = if presenting.load(std::sync::atomic::Ordering::Acquire) >= 2 { 1 } else { frames };
    match show(gl, parts, frames) {
        Ok(()) => {
            SHOWN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        Err(error) => log::error!("could not show the screens, {error}"),
    }
    presenting.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    waiter.unpark();
}

/// the GL thread's next work, pictures the GPU finishes shown while there is none.
fn next_job(receiver: &std::sync::mpsc::Receiver<(bool, Job)>, gl: GlRef) -> Option<(bool, Job)> {
    #[cfg(feature = "vulkan")]
    if vulkan() {
        loop {
            show_late(gl);
            if late_done().is_none() {
                break;
            }
            match receiver.recv_timeout(std::time::Duration::from_millis(1)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                job => return job.ok(),
            }
        }
    }
    let _ = gl;
    receiver.recv().ok()
}

#[derive(Clone, Copy)]
struct GlRef(*const glow::Context);

// SAFETY: the context is only ever used on the GL thread, which every
// holder hands its work to
unsafe impl Send for GlRef {}

impl std::ops::Deref for GlRef {
    type Target = glow::Context;

    fn deref(&self) -> &glow::Context {
        // SAFETY: the context is leaked when the GL thread makes it
        unsafe { &*self.0 }
    }
}

/// in fast mode, ZAKURO_NO_CULL turning it off, heavy meshes drawn inside an
/// occlusion query, and left
/// out for a few pictures after one found nothing of them on screen, which
/// spares the GPU shading the vertices of scenery out of view.
#[derive(Default)]
struct Occlusion {
    meshes: rustc_hash::FxHashMap<u64, Copies>,
    free: Vec<glow::Query>,
}

/// a mesh's copies, the first drawn in a picture, the second and so on, as
/// Super Mario 3D Land's coins and blocks: one mesh to the key.
#[derive(Default)]
struct Copies {
    picture: u64,
    /// pictures it was drawn in so far, what its times are counted by: a game
    /// makes anything from one to ten of them a frame
    times: u64,
    drawn: usize,
    /// how many the last two pictures drew
    counts: [usize; 2],
    copies: Vec<Hidden>,
}

#[derive(Default)]
struct Hidden {
    /// the query asked, when, and whether it looked past the edges
    query: Option<(glow::Query, (u64, std::time::Instant), bool)>,
    /// when it was last found out of view
    since: Option<(u64, std::time::Instant)>,
    /// not on screen when last drawn, to be looked for past the edges
    gone: bool,
    /// found on screen, drawn without a query until then
    next: u64,
    /// its uniforms when last looked for, and when last found out of view
    tried: Vec<u32>,
    uniforms: Vec<u32>,
    /// how often in a row it was found out of view, and the most each of its
    /// uniforms moved from one time to the next
    found: u32,
    usual: Vec<f32>,
    /// how far past the edges it is looked for, 0 before the first time
    past: f32,
}

/// what becomes of a mesh in a picture: drawn or not, and the queries to draw
/// it in and to look for it with.
#[derive(Default)]
struct Sight {
    left_out: bool,
    seen: Option<glow::Query>,
    near: Option<(glow::Query, f32)>,
}

/// how far each of a mesh's uniforms moved, as a share of the register's
/// largest value.
fn moves<'a>(before: &'a [u32], now: &'a [u32]) -> impl Iterator<Item = f32> + 'a {
    before.chunks(4).zip(now.chunks(4)).map(|(a, b)| {
        if a == b {
            return 0.0;
        }
        let (a, b) = (a.iter().map(|&bits| f32::from_bits(bits)), b.iter().map(|&bits| f32::from_bits(bits)));
        let size = a.clone().chain(b.clone()).filter(|value| value.is_finite()).fold(1e-3, |size: f32, value| size.max(value.abs()));
        a.zip(b).map(|(a, b)| (a - b).abs() / size).filter(|by| by.is_finite()).fold(0.0, f32::max)
    })
}

/// heavy draws left out and heavy draws looked at, for ZAKURO_GLES_TIMES.
static CULLED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// how often a mesh out of view is left out before it is looked for again, and
/// for how long at most
const HIDDEN_TIMES: u64 = 8;
const HIDDEN_TIME: std::time::Duration = std::time::Duration::from_millis(200);
const AGAIN_TIMES: u64 = 4;
/// how far past the screen's edges a mesh is looked for, in halves of the
/// screen: answers come a picture or two late, and it would flash. half as far
/// each time one there is still off screen BACK_TIMES later
const NEAR_MOST: f32 = 0.3;
const NEAR_LEAST: f32 = 0.02;
const BACK_TIMES: u64 = 16;
/// times one on screen is drawn without a query, which costs a tiled GPU's
/// driver work
const SEEN_TIMES: u64 = 2;
/// a mesh's uniforms may move half of that while it is left out, a camera cut
/// brings it back. twice their usual once found out of view this many times in
/// a row
const HIDDEN_OFTEN: u32 = 8;
/// copies of a mesh before and after one that have to be off screen too, as
/// their number changes
const HIDDEN_BESIDE: usize = 2;

impl Occlusion {
    /// SAFETY: on the GL thread
    unsafe fn look(&mut self, gl: &glow::Context, key: u64, picture: u64, uniforms: &[u32]) -> Sight {
        let Occlusion { meshes, free } = self;
        if meshes.len() > 8192 {
            meshes.retain(|_, mesh| {
                let recent = mesh.picture + 32 >= picture;
                if !recent {
                    free.extend(mesh.copies.drain(..).filter_map(|copy| copy.query.map(|(query, ..)| query)));
                }
                recent
            });
        }
        let copies = meshes.entry(key).or_default();
        if copies.picture != picture {
            copies.counts = [copies.drawn, copies.counts[0]];
            (copies.picture, copies.drawn, copies.times) = (picture, 0, copies.times + 1);
        }
        let (index, now) = (copies.drawn, copies.times);
        copies.drawn += 1;
        if copies.copies.len() <= index {
            copies.copies.resize_with(index + 1, Hidden::default);
        }
        let stable = copies.counts[0] == copies.counts[1] && copies.drawn <= copies.counts[0];
        let beside = index.saturating_sub(HIDDEN_BESIDE)..(index + HIDDEN_BESIDE + 1).min(copies.counts[0]).max(index);
        let alone = beside.into_iter().any(|copy| copy != index && copies.copies.get(copy).is_none_or(|copy| copy.since.is_none()));
        let mesh = &mut copies.copies[index];
        if !stable {
            (mesh.since, mesh.gone) = (None, false);
            free.extend(mesh.query.take().map(|(query, ..)| query));
            return Sight::default();
        }
        let answered = |&(query, tried, _): &(glow::Query, (u64, std::time::Instant), bool)| now > tried.0 && unsafe { gl.get_query_parameter_u32(query, glow::QUERY_RESULT_AVAILABLE) } != 0;
        if let Some((query, tried, near)) = mesh.query.filter(answered) {
            let seen = unsafe { gl.get_query_parameter_u32(query, glow::QUERY_RESULT) } != 0;
            free.push(query);
            (mesh.query, mesh.gone) = (None, !near && !seen);
            if seen {
                (mesh.since, mesh.found) = (None, 0);
                (mesh.next, mesh.past) = match near {
                    true => (now + BACK_TIMES, (mesh.past / 2.0).max(NEAR_LEAST)),
                    false => (now + SEEN_TIMES, NEAR_MOST),
                };
            } else if near {
                mesh.since = Some(tried);
                if mesh.found == 0 {
                    mesh.usual.clear();
                    mesh.usual.resize(uniforms.len().div_ceil(4), 0.0);
                } else {
                    mesh.usual.iter_mut().zip(moves(&mesh.uniforms, &mesh.tried)).for_each(|(usual, by)| *usual = (*usual * 0.9).max(by));
                }
                mesh.found += 1;
                std::mem::swap(&mut mesh.uniforms, &mut mesh.tried);
            }
        }
        CULLED[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let often = mesh.found > HIDDEN_OFTEN;
        let still = mesh.since.is_some() && moves(&mesh.uniforms, uniforms).zip(&mesh.usual).all(|(by, &usual)| by <= mesh.past / 2.0 + if often { usual * 2.0 } else { 0.0 });
        if often && !still {
            mesh.past = NEAR_MOST;
        }
        let hidden = mesh.since.filter(|&(tried, at)| still && now < tried + HIDDEN_TIMES && at.elapsed() < HIDDEN_TIME);
        let left_out = hidden.is_some() && !alone;
        if left_out {
            CULLED[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let near = match hidden {
            Some((tried, _)) => now >= tried + AGAIN_TIMES,
            None => mesh.gone || mesh.since.is_some(),
        };
        if mesh.query.is_some() || !near && (left_out || now < mesh.next) {
            return Sight { left_out, ..Sight::default() };
        }
        let Some(query) = free.pop().or_else(|| unsafe { gl.create_query() }.ok()) else { return Sight { left_out, ..Sight::default() } };
        mesh.query = Some((query, (now, std::time::Instant::now()), near));
        if near {
            if mesh.past == 0.0 {
                mesh.past = NEAR_MOST;
            }
            mesh.tried.clear();
            mesh.tried.extend_from_slice(uniforms);
        }
        Sight { left_out, seen: (!near).then_some(query), near: near.then_some((query, mesh.past)) }
    }
}

struct Local {
    cache: Cached,
    disturbed: bool,
    stand_in: u32,
    uniforms: Ring,
    shading: Ring,
    inputs: Ring,
    indices: Ring,
    vertices: Ring,
    resident: Resident,
    occlusion: Occlusion,
    /// the lighting and procedural texture tables, each set where the last
    /// upload left it.
    tables: Ring,
    tables_at: Option<usize>,
    table_sets: rustc_hash::FxHashMap<u64, (u64, usize)>,
    clears: Vec<Clear>,
}

struct Clear {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    kind: Kind,
    pixel: Vec<u8>,
}

thread_local! {
    static GL_CONTEXT: std::cell::Cell<Option<&'static glow::Context>> = const { std::cell::Cell::new(None) };
}

/// clears the bound framebuffer's attachment of a kind to a pixel.
///
/// # Safety
/// on the GL thread, with a framebuffer holding that kind bound
unsafe fn clear_bound(gl: &glow::Context, kind: Kind, pixel: &[u8]) {
    gl.disable(glow::SCISSOR_TEST);
    match kind {
        Kind::Color(format) => {
            gl.color_mask(true, true, true, true);
            let rgba = format.decode(pixel).map(|c| c as f32 / 255.0);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &rgba);
        }
        Kind::Depth(sample) => {
            let (depth, stencil) = match sample {
                2 => (((u16::from_le_bytes([pixel[0], pixel[1]]) as u64 * 0xFF_FFFF + 0x7FFF) / 0xFFFF) as u32, 0),
                3 => (u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]), 0),
                _ => (u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]), pixel[3] as i32),
            };
            gl.depth_mask(true);
            gl.stencil_mask(0xFF);
            gl.clear_buffer_depth_stencil(glow::DEPTH_STENCIL, 0, depth as f32 / 16_777_215.0, stencil);
        }
    }
}

/// ZAKURO_SIM_GPU=factor, for a PC standing in for a handheld: the GPU time
/// the kernel counts for this process, times the factor, goes on a modelled
/// GPU's timeline, a present waits until that GPU finished the picture before
/// and a write back until it finished everything.
struct SimGpu {
    factor: f64,
    counted: u64,
    checked: std::time::Instant,
    free_at: std::time::Instant,
    previous: Option<std::time::Instant>,
    busy: f64,
    since: std::time::Instant,
}

thread_local! {
    static SIM_GPU: std::cell::RefCell<Option<SimGpu>> = const { std::cell::RefCell::new(None) };
}

fn sim_factor() -> Option<f64> {
    static FACTOR: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *FACTOR.get_or_init(|| std::env::var("ZAKURO_SIM_GPU").ok().and_then(|factor| factor.parse().ok()))
}

/// nanoseconds the GPU spent on this process's work, from its DRM files.
fn sim_gpu_time() -> u64 {
    let Ok(entries) = std::fs::read_dir("/proc/self/fdinfo") else { return 0 };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .map(|text| text.lines().filter(|line| line.starts_with("drm-engine-")).filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok()).sum::<u64>())
        .max()
        .unwrap_or(0)
}

/// the modelled GPU's work so far, and when it is done with it.
fn sim_finish(gl: &glow::Context) -> Option<std::time::Instant> {
    let factor = sim_factor()?;
    SIM_GPU.with(|sim| {
        let mut sim = sim.borrow_mut();
        let now = std::time::Instant::now();
        let sim = sim.get_or_insert_with(|| SimGpu { factor, counted: sim_gpu_time(), checked: now, free_at: now, previous: None, busy: 0.0, since: now });
        // SAFETY: on the GL thread
        unsafe { gl.finish() };
        let counted = sim_gpu_time();
        let modelled = counted.saturating_sub(sim.counted) as f64 * 1e-9 * sim.factor;
        sim.free_at = sim.free_at.max(sim.checked) + std::time::Duration::from_secs_f64(modelled);
        (sim.counted, sim.checked) = (counted, now);
        sim.busy += modelled;
        Some(sim.free_at)
    })
}

fn sim_present(gl: &glow::Context) {
    let Some(done) = sim_finish(gl) else { return };
    SIM_GPU.with(|sim| {
        let mut sim = sim.borrow_mut();
        let Some(sim) = sim.as_mut() else { return };
        if let Some(previous) = sim.previous.replace(done) {
            std::thread::sleep(previous.saturating_duration_since(std::time::Instant::now()));
        }
        let elapsed = sim.since.elapsed().as_secs_f64();
        if elapsed >= 5.0 {
            log::info!("sim gpu load {:.0}%", sim.busy / elapsed * 100.0);
            (sim.busy, sim.since) = (0.0, std::time::Instant::now());
        }
    });
}

fn sim_wait(gl: &glow::Context) {
    if let Some(done) = sim_finish(gl) {
        std::thread::sleep(done.saturating_duration_since(std::time::Instant::now()));
    }
}

/// does the clears left for a draw into their surfaces, all of them or the
/// one surface's.
fn make_program(gl: &glow::Context, vertex: &str, fragment: &str, cached: Option<&std::path::Path>) -> Result<glow::Program, String> {
    #[cfg(feature = "vulkan")]
    if vulkan() {
        return vk(|vk| vk.program(vertex, fragment));
    }
    build_program(gl, vertex, fragment, cached)
}

/// SAFETY: on the GL thread, after every draw that used it
unsafe fn delete_texture(gl: &glow::Context, texture: glow::Texture) {
    #[cfg(feature = "vulkan")]
    if vulkan() {
        return vk(|vk| vk.delete_texture(texture));
    }
    unsafe { gl.delete_texture(texture) }
}

/// SAFETY: on the GL thread, after every draw that used it
unsafe fn delete_framebuffer(gl: &glow::Context, framebuffer: glow::Framebuffer) {
    #[cfg(feature = "vulkan")]
    if vulkan() {
        return vk(|vk| vk.delete_framebuffer(framebuffer));
    }
    unsafe { gl.delete_framebuffer(framebuffer) }
}

fn flush_clears(only: Option<glow::Texture>) {
    #[cfg(feature = "vulkan")]
    if vulkan() {
        vk(|vk| vk.apply_clears(only));
        return;
    }
    let Some(gl) = GL_CONTEXT.get() else { return };
    LOCAL.with(|local| {
        let Ok(mut local) = local.try_borrow_mut() else { return };
        let Some(local) = local.as_mut() else { return };
        let mut i = 0;
        while i < local.clears.len() {
            if only.is_some_and(|texture| local.clears[i].texture != texture) {
                i += 1;
                continue;
            }
            let clear = local.clears.swap_remove(i);
            // SAFETY: on the GL thread, the framebuffer holds the surface
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(clear.framebuffer));
                clear_bound(gl, clear.kind, &clear.pixel);
            }
            local.disturbed = true;
        }
    });
}

thread_local! {
    static LOCAL: std::cell::RefCell<Option<Local>> = const { std::cell::RefCell::new(None) };
}

fn local<R>(f: impl FnOnce(&mut Local) -> R) -> R {
    LOCAL.with(|local| f(local.borrow_mut().as_mut().expect("the GL thread's state is set up")))
}

fn disturb() {
    LOCAL.with(|local| {
        if let Some(local) = local.borrow_mut().as_mut() {
            local.disturbed = true;
        }
    });
}

thread_local! {
    /// whether a game's program is the last one drawn with, and whether
    /// another took its place since, for the next draw to bind its own.
    static GAME_DRAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static RESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RESTING: std::cell::OnceCell<Option<glow::Program>> = const { std::cell::OnceCell::new() };
}

/// sets up a draw of nothing but a program's pixels, read from a texture, into
/// an area of a framebuffer. whole when it covers all of it.
///
/// # Safety
/// on the GL thread after disturb.
unsafe fn pixels_into(gl: &glow::Context, program: glow::Program, source: glow::Texture, framebuffer: Option<glow::Framebuffer>, [x, y, width, height]: [i32; 4], whole: bool) {
    thread_local! {
        static EMPTY: std::cell::OnceCell<Option<glow::VertexArray>> = const { std::cell::OnceCell::new() };
    }
    gl.bind_framebuffer(glow::FRAMEBUFFER, framebuffer);
    if whole {
        gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::COLOR_ATTACHMENT0]);
    }
    gl.viewport(x, y, width, height);
    for state in [glow::SCISSOR_TEST, glow::BLEND, glow::DEPTH_TEST, glow::STENCIL_TEST, glow::CULL_FACE] {
        gl.disable(state);
    }
    gl.color_mask(true, true, true, true);
    gl.bind_vertex_array(EMPTY.with(|empty| *empty.get_or_init(|| gl.create_vertex_array().ok())));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_sampler(0, None);
    gl.bind_texture(glow::TEXTURE_2D, Some(source));
    gl.use_program(Some(program));
    gl.uniform_1_i32(gl.get_uniform_location(program, "source").as_ref(), 0);
}

/// rectangles of a texture into a framebuffer, each from x and y, to x and y,
/// width and height. one draw: Panfrost makes a pass of its own of every blit.
/// false when there is no program for it.
///
/// # Safety
/// on the GL thread after disturb, the rectangles inside both.
unsafe fn draw_rects(gl: &glow::Context, source: glow::Texture, framebuffer: glow::Framebuffer, size: (i32, i32), rects: &[[i32; 6]], flipped: bool) -> bool {
    thread_local! {
        static PROGRAM: std::cell::OnceCell<Option<glow::Program>> = const { std::cell::OnceCell::new() };
    }
    let made = PROGRAM.with(|program| *program.get_or_init(|| link(gl, RECTS_VERTEX_SOURCE, RECTS_SOURCE).map_err(|error| log::warn!("no program for tiles, {error}")).ok()));
    let Some(program) = made else { return false };
    pixels_into(gl, program, source, Some(framebuffer), [0, 0, size.0, size.1], false);
    gl.uniform_2_i32(gl.get_uniform_location(program, "size").as_ref(), size.0, size.1);
    let place = gl.get_uniform_location(program, "rects");
    for rects in rects.chunks(32) {
        let values: Vec<i32> = rects.iter().flat_map(|&[x, y, to_x, to_y, wide, high]| [x, y, to_x, to_y, wide, high, flipped as i32, 0]).collect();
        gl.uniform_4_i32_slice(place.as_ref(), &values);
        gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, rects.len() as i32);
    }
    true
}

/// Panfrost builds the bound vertex program again when it uploads or blits,
/// half a second for a game's on the RG DS. so a tiny one is bound before, and
/// a draw of no vertices has the driver take it up.
///
/// # Safety
/// on the GL thread
unsafe fn rest(gl: &glow::Context) {
    if !GAME_DRAWN.replace(false) {
        return;
    }
    let draw = display::MULTI_DRAW.load(std::sync::atomic::Ordering::Relaxed);
    let resting = RESTING.with(|resting| {
        *resting.get_or_init(|| {
            let wanted = draw != 0 && programs::RENDERER.get().is_some_and(|renderer| renderer.contains("Panfrost"));
            wanted.then(|| link(gl, PACK_VERTEX_SOURCE, "#version 310 es\nvoid main() {}\n").map_err(|error| log::warn!("no program for between draws, {error}")).ok()).flatten()
        })
    });
    if let Some(program) = resting {
        let draw: extern "system" fn(u32, *const i32, *const i32, i32) = std::mem::transmute(draw);
        gl.use_program(Some(program));
        draw(glow::TRIANGLES, &0, &0, 1);
        RESTED.set(true);
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// a vertex program by its words, entry point and output map.
type VertexProgram = (u64, u32, [u32; SEMANTICS]);

/// the sets of on/off uniforms a vertex program is built for, from the
/// lists or drawn, before draws take it whole.
const SWITCH_SETS: u8 = 8;

/// how long a draw waits on a saved program
const LOAD_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// a vertex program with the multiplies the settings ask for.
fn with_multiplies(source: String) -> String {
    if crate::fast_with(crate::speedup::PLAIN_MATH) { plain_multiplies(&source) } else { source }
}

/// what a driver draws a translated vertex program wrong without.
///
/// Mesa 25.0.7 on OpenGL ES numbers the inputs before it drops unused ones:
/// Omega Ruby had no sky.
///
/// Mali's own rounds one position differently in two programs: black triangles
/// in Omega Ruby.
fn suit_driver(source: &mut String) {
    let renderer = programs::RENDERER.get().map_or("", String::as_str);
    if renderer.contains("Mesa") {
        if !vulkan() {
            keep_inputs(source);
        }
    } else if renderer.contains("Mali") {
        hold_position(source);
    }
}

/// vertex programs built whole as before, on Panfrost too: Mesa 25.0.7 drew
/// Mario Kart 7's track black from its program built with them set.
/// ZAKURO_SWITCHES_KEPT=1 or 0 to choose.
fn switches_kept() -> bool {
    static KEPT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KEPT.get_or_init(|| {
        let kept = match std::env::var("ZAKURO_SWITCHES_KEPT").as_deref() {
            Ok("0") => false,
            Ok(_) => true,
            Err(_) => programs::RENDERER.get().is_some_and(|renderer| renderer.contains("Panfrost")),
        };
        if kept {
            log::info!("switch: vertex programs keep their on/off uniforms, ZAKURO_SWITCHES_KEPT");
        }
        kept
    })
}

struct AssertSend<T>(T);

// SAFETY: only used for work the sending thread waits on, so nothing it
// holds is touched from two threads at once
unsafe impl<T> Send for AssertSend<T> {}

struct Worker {
    jobs: std::sync::mpsc::Sender<(bool, Job)>,
    thread: ThreadId,
    /// draws waiting to go over together, one wakeup for many
    held: std::sync::Mutex<Vec<Held>>,
}

/// a draw, or work between draws.
enum Held {
    Draw(DrawJob, GlRef),
    Job(Job),
}

/// the lists of draws sent over, handed back empty to be filled again.
static DRAWN: Pool<Held> = Pool::new(&DRAWN_HELD);

/// whether a draw can go in with the one before: alike in all but their meshes,
/// whose arrays are read the same way, as nearly half of Mario Kart 7's.
fn mergeable(a: &DrawJob, b: &DrawJob) -> bool {
    let (
        Submit::Shaded { viewport, cull, uniforms_hash, attributes: Attributes::Resident { arrays, slots, streamed: 0 }, count, .. },
        Submit::Shaded { viewport: other_viewport, cull: other_cull, uniforms_hash: other_hash, attributes: Attributes::Resident { arrays: other_arrays, slots: other_slots, streamed: 0 }, count: other_count, .. },
    ) = (&a.geometry, &b.geometry)
    else {
        return false;
    };
    *count > 0
        && *other_count > 0
        && (viewport, cull) == (other_viewport, other_cull)
        && uniforms_hash == other_hash
        && arrays.len() == other_arrays.len()
        && slots == other_slots
        && alike(a, b)
}

/// whether two draws differ in nothing but what they draw.
fn alike(a: &DrawJob, b: &DrawJob) -> bool {
    a.occlusion.is_none()
        && b.occlusion.is_none()
        && b.tables.is_none()
        && (a.framebuffer, a.program, a.depth_range.0.to_bits(), a.depth_range.1.to_bits(), a.scissor, a.color_mask, a.blend, a.depth, a.depth_mask, a.stencil)
            == (b.framebuffer, b.program, b.depth_range.0.to_bits(), b.depth_range.1.to_bits(), b.scissor, b.color_mask, b.blend, b.depth, b.depth_mask, b.stencil)
        && (a.bound, a.cube, a.vertex_array, a.shaded_array, a.targets, a.sources, a.shadow) == (b.bound, b.cube, b.vertex_array, b.shaded_array, b.targets, b.sources, b.shadow)
        // the uniforms by their hashes alone, as the GL thread takes them
        && a.uniforms_hash == b.uniforms_hash
}

/// triangles shaded on the CPU join the draw before them where that is alike,
/// Monster Hunter 4 draws hundreds of single ones. given back where it can't
/// be.
fn join(held: &mut [Held], item: Held) -> Option<Held> {
    let (Some(Held::Draw(last, _)), Held::Draw(draw, _)) = (held.last_mut(), &item) else { return Some(item) };
    let joins = last.stand_in == 0 && draw.stand_in == 0 && alike(last, draw);
    let (Submit::Triangles { viewport, vertices, count }, Submit::Triangles { viewport: next_viewport, vertices: next, count: more }) = (&mut last.geometry, &draw.geometry) else { return Some(item) };
    if !joins || viewport != next_viewport || vertices.len() + next.len() > MERGED_BYTES {
        return Some(item);
    }
    vertices.extend_from_slice(next);
    *count += more;
    None
}

/// runs of draws alike made one on Mali, whose drivers take the longest over
/// each. nothing gained on Adreno. ZAKURO_MERGE_DRAWS=1 or 0 to choose.
fn merging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = match std::env::var("ZAKURO_MERGE_DRAWS").as_deref() {
            Ok("0") => false,
            Ok(_) => true,
            Err(_) => programs::RENDERER.get().is_some_and(|renderer| renderer.contains("Mali")),
        };
        if on {
            log::info!("switch: draws alike merged into one, ZAKURO_MERGE_DRAWS");
        }
        on
    })
}

fn put_indices(out: &mut Vec<u8>, indices: impl ExactSizeIterator<Item = u32>, wide: bool) {
    let from = out.len();
    out.resize(from + indices.len() * if wide { 4 } else { 2 }, 0);
    if wide {
        out[from..].as_chunks_mut::<4>().0.iter_mut().zip(indices).for_each(|(place, index)| *place = index.to_le_bytes());
    } else {
        out[from..].as_chunks_mut::<2>().0.iter_mut().zip(indices).for_each(|(place, index)| *place = (index as u16).to_le_bytes());
    }
}

/// the most a run of merged draws copies, arrays and indices: Mario Kart 7's
/// runs take 3 KB a mesh.
const MERGED_BYTES: usize = 128 << 10;

/// each array's stride, from the slots that read it, when every slot's
/// value lies inside its vertex: then a mesh's vertices can follow another's
/// in a copy of the array.
fn array_strides(slots: &[(usize, Attribute)], arrays: usize) -> Option<Vec<usize>> {
    let mut strides = vec![0; arrays];
    for (array, attribute) in slots {
        if let Attribute::Array { offset, ty, count, stride } = *attribute {
            let size = [1, 1, 2, 4][(ty & 3) as usize] * count as usize;
            if stride == 0 || offset + size > stride as usize || (strides[*array] != 0 && strides[*array] != stride as usize) {
                return None;
            }
            strides[*array] = stride as usize;
        }
    }
    Some(strides)
}

/// the runs of mergeable draws in a list made one draw each: the meshes'
/// arrays copied one after another, each array's copies in a block of its
/// own, and every mesh's indices moved past the vertices before it.
fn merge_runs(held: &mut Vec<Held>) {
    if merging() {
        merge_alike(held);
    }
}

fn merge_alike(held: &mut Vec<Held>) {
    let mut at = 0;
    while at < held.len() {
        let Some(Held::Draw(first, gl)) = held.get(at) else {
            at += 1;
            continue;
        };
        if !matches!(held.get(at + 1), Some(Held::Draw(next, _)) if mergeable(first, next)) {
            at += 1;
            continue;
        }
        let (gl, strides) = match &first.geometry {
            Submit::Shaded { attributes: Attributes::Resident { arrays, slots, .. }, .. } => (*gl, array_strides(slots, arrays.len())),
            _ => (*gl, None),
        };
        let Some(strides) = strides else {
            at += 1;
            continue;
        };
        // what a mesh adds to the copy, which stays small: the rings take a
        // quarter of themselves at most, and a big mesh is better left in
        // its buffer on the GPU than copied every frame
        let size = |job: &DrawJob| match &job.geometry {
            Submit::Shaded { count, range, .. } => (range.1 as usize + 1) * strides.iter().sum::<usize>() + *count as usize * 4,
            _ => usize::MAX,
        };
        let mut total = size(first);
        let mut end = at + 1;
        while let (Some(Held::Draw(first, _)), Some(Held::Draw(next, _))) = (held.get(at), held.get(end)) {
            total = total.saturating_add(size(next));
            if total > MERGED_BYTES || !mergeable(first, next) {
                break;
            }
            end += 1;
        }
        if end - at >= 2 {
            let run: Vec<DrawJob> = held
                .drain(at..end)
                .filter_map(|held| match held {
                    Held::Draw(job, _) => Some(job),
                    Held::Job(_) => None,
                })
                .collect();
            held.insert(at, Held::Draw(merge(run, &strides), gl));
        }
        at += 1;
    }
}

fn merge(mut jobs: Vec<DrawJob>, strides: &[usize]) -> DrawJob {
    let (bytes, starts, packed, count, vertices) = {
        // each mesh's vertices, from its first to the highest it indexes
        let meshes: Vec<(&[Arc<[u8]>], &[u8], i32, u32)> = jobs
            .iter()
            .filter_map(|job| match &job.geometry {
                Submit::Shaded { attributes: Attributes::Resident { arrays, .. }, indices, count, range, resident_indices, .. } => Some((&arrays[..], resident_indices.as_deref().unwrap_or(indices), *count, range.1 + 1)),
                _ => None,
            })
            .collect();
        let vertices: usize = meshes.iter().map(|mesh| mesh.3 as usize).sum();
        let mut starts = Vec::with_capacity(strides.len());
        let mut size = 0usize;
        for &stride in strides {
            size = size.next_multiple_of(16);
            starts.push(size);
            size += vertices * stride;
        }
        let mut bytes = BYTES.take(size.max(16));
        bytes.resize(size.max(16), 0);
        let wide = vertices > 0x1_0000;
        let mut packed = BYTES.take(meshes.iter().map(|mesh| mesh.2 as usize).sum::<usize>() * if wide { 4 } else { 2 });
        let mut base = 0;
        for &(arrays, mesh_indices, count, used) in &meshes {
            let used = used as usize;
            for (index, array) in arrays.iter().enumerate() {
                let stride = strides[index];
                let length = array.len().min(used * stride);
                let at = starts[index] + base * stride;
                bytes[at..at + length].copy_from_slice(&array[..length]);
            }
            if mesh_indices.len() == count as usize * 2 {
                put_indices(&mut packed, mesh_indices.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair) as u32 + base as u32), wide);
            } else {
                put_indices(&mut packed, mesh_indices.as_chunks::<4>().0.iter().map(|quad| u32::from_le_bytes(*quad) + base as u32), wide);
            }
            base += used;
        }
        let count = packed.len() / if wide { 4 } else { 2 };
        (bytes, starts, packed, count as i32, vertices)
    };
    let mut merged = jobs.swap_remove(0);
    for job in jobs {
        if let Submit::Shaded { uniforms, attributes: Attributes::Resident { arrays, slots, .. }, indices, .. } = job.geometry {
            SHARED.give(uniforms);
            ARRAYS.give(arrays);
            SLOTS.give(slots);
            BYTES.give(indices);
        }
        SHARED.give(job.uniforms);
    }
    if let Submit::Shaded { attributes, indices, count: merged_count, range, resident_indices, .. } = &mut merged.geometry {
        if let Attributes::Resident { arrays, slots, .. } = std::mem::replace(attributes, Attributes::Packed { bytes: Vec::new(), stride: 0 }) {
            let fetched = slots
                .iter()
                .map(|(array, attribute)| match *attribute {
                    Attribute::Array { offset, ty, count, stride } => Attribute::Array { offset: starts[*array] + offset, ty, count, stride },
                    Attribute::Constant(value) => Attribute::Constant(value),
                })
                .collect();
            *attributes = Attributes::Fetched { bytes, slots: fetched };
            ARRAYS.give(arrays);
            SLOTS.give(slots);
        }
        BYTES.give(std::mem::replace(indices, packed));
        *merged_count = count;
        *range = (range.0, vertices as u32 - 1);
        *resident_indices = None;
    }
    merged
}

impl Worker {
    fn start() -> Result<(Worker, GlRef, Option<Compiler>), String> {
        let (jobs, receiver) = std::sync::mpsc::channel::<(bool, Job)>();
        let (ready, made) = std::sync::mpsc::channel();
        let handle = thread::Builder::new()
            .name("gles".into())
            .spawn(move || match Egl::new_with_panel() {
                Ok((egl, gl, output)) => {
                    let egl: &'static Egl = Box::leak(Box::new(egl));
                    let output = match output {
                        Some(output) => Some(output),
                        // SAFETY: on the GL thread, its context current
                        None if std::env::var_os("ZAKURO_PANEL_SHOT").is_some() => unsafe {
                            let image = gl.create_renderbuffer().expect("a renderbuffer for the panel");
                            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(image));
                            let (width, height) = offscreen_size();
                            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, width, height);
                            let framebuffer = gl.create_framebuffer().expect("a framebuffer for the panel");
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(image));
                            Some(Output::Offscreen(framebuffer))
                        },
                        None => None,
                    };
                    if let Some(output) = output {
                        let ((width, height), turn) = panel_shape(&output);
                        set_layout(if turn.is_some_and(|turn| turn != 2) { (height, width) } else { (width, height) });
                        PANEL.with(|screen| *screen.borrow_mut() = Some(Panel { egl, output, program: None, fast_program: None, shrink_program: None, textures: [None, None], empty: None, linear: None, overlay: None, overlay_textures: HashMap::new(), between: Between::default(), canvas: None, second: None, filter: None, pictures: Default::default() }));
                    }
                    // SAFETY: on the GL thread, its context current
                    let _ = programs::RENDERER.set(unsafe { format!("{} ({})", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION)) });
                    let gl: &'static glow::Context = Box::leak(Box::new(gl));
                    GL_CONTEXT.set(Some(gl));
                    SHARE_GROUP.set(egl as *const Egl as usize);
                    let _ = ready.send(Ok((GlRef(gl), Compiler::start(egl))));
                    while let Some((keeps_clears, job)) = next_job(&receiver, GlRef(gl)) {
                        if !keeps_clears {
                            flush_clears(None);
                        }
                        job();
                    }
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            })
            .map_err(|error| error.to_string())?;
        let (gl, compiler) = made.recv().map_err(|_| "the GL thread stopped".to_owned())??;
        Ok((Worker { jobs, thread: handle.thread().id(), held: Default::default() }, gl, compiler))
    }

    fn here(&self) -> bool {
        thread::current().id() == self.thread
    }

    /// posts work that touches no surface, the clears left for draws stay,
    /// in among the draws held when there are some rather than sending them
    /// off short.
    fn post_keeping(&self, job: impl FnOnce() + Send + 'static) {
        if self.here() {
            job();
            return;
        }
        let held = self.held.lock().unwrap();
        if held.is_empty() {
            drop(held);
            self.jobs.send((true, Box::new(job))).expect("the GL thread stopped");
        } else {
            self.hold(held, Held::Job(Box::new(job)));
        }
    }

    /// posts work something waits on, the draws held going first.
    fn post_now(&self, job: impl FnOnce() + Send + 'static) {
        if self.here() {
            job();
        } else {
            self.flush();
            self.jobs.send((true, Box::new(job))).expect("the GL thread stopped");
        }
    }

    /// a draw, held to go with the next few.
    fn post_draw(&self, job: DrawJob, gl: GlRef) {
        if self.here() {
            job.submit_logged(gl);
            return;
        }
        self.hold(self.held.lock().unwrap(), Held::Draw(job, gl));
    }

    fn hold(&self, mut held: std::sync::MutexGuard<Vec<Held>>, item: Held) {
        if held.capacity() == 0 {
            *held = DRAWN.take(16);
        }
        let Some(item) = join(&mut held, item) else { return };
        held.push(item);
        // a run of draws merged into one goes whole, up to a point
        let running = || matches!(&held[held.len() - 2..], [Held::Draw(last, _), Held::Draw(next, _)] if mergeable(last, next));
        if held.len() >= 64 || held.len() >= 16 && !(merging() && running()) {
            let draws = std::mem::take(&mut *held);
            drop(held);
            self.send_draws(draws);
        }
    }

    fn flush(&self) {
        let draws = std::mem::take(&mut *self.held.lock().unwrap());
        if !draws.is_empty() {
            self.send_draws(draws);
        }
    }

    fn send_draws(&self, mut draws: Vec<Held>) {
        merge_runs(&mut draws);
        self.jobs
            .send((
                true,
                Box::new(move || {
                    draws.drain(..).for_each(|held| match held {
                        Held::Draw(draw, gl) => draw.submit_logged(gl),
                        Held::Job(job) => job(),
                    });
                    DRAWN.give(draws);
                    put_held();
                }),
            ))
            .expect("the GL thread stopped");
    }

    fn run<R>(&self, job: impl FnOnce() -> R) -> R {
        self.run_with(false, job)
    }

    /// run for work that touches no surface but those whose clears it sees to
    /// itself, the clears left for draws stay.
    fn run_keeping<R>(&self, job: impl FnOnce() -> R) -> R {
        self.run_with(true, job)
    }

    fn run_with<R>(&self, keeps_clears: bool, job: impl FnOnce() -> R) -> R {
        if self.here() {
            if !keeps_clears {
                flush_clears(None);
            }
            return job();
        }
        let (done, result) = std::sync::mpsc::sync_channel(1);
        let job = AssertSend(job);
        let wrapped: Box<dyn FnOnce() + '_> = Box::new(move || {
            let job = job;
            let _ = done.send(AssertSend((job.0)()));
        });
        // SAFETY: this thread waits below until the job has run, so what it
        // borrows outlives it, and nothing else touches that meanwhile
        let wrapped: Job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + '_>, Box<dyn FnOnce() + Send + 'static>>(wrapped) };
        let _timed = timed(20);
        self.flush();
        self.jobs.send((keeps_clears, wrapped)).expect("the GL thread stopped");
        result.recv().expect("the GL thread stopped").0
    }
}

/// a geometry halfway picture, the screen surface at addr as it was drawn halfway to the picture of that version
struct MidPicture {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    size: (i32, i32),
    addr: u32,
    version: Option<u64>,
}

pub struct Gles {
    mids: [Option<MidPicture>; 2],
    mid_next: usize,
    gl: GlRef,
    worker: Arc<Worker>,
    presenting: Arc<std::sync::atomic::AtomicUsize>,
    name: String,
    programs: rustc_hash::FxHashMap<ProgramKey, glow::Program>,
    compiler: Option<Compiler>,
    shades: bool,
    translated: rustc_hash::FxHashMap<(VertexProgram, Option<u16>), Option<u64>>,
    /// how many sets of on/off uniforms each vertex program was built for.
    switch_variants: rustc_hash::FxHashMap<VertexProgram, u8>,
    /// the programs that whole would be a dispatch loop, slow to build and run:
    /// only built for a draw's switches.
    never_whole: rustc_hash::FxHashSet<VertexProgram>,
    /// programs whose SPIR-V a translator saved, made at the next draw
    spirv_ready: rustc_hash::FxHashSet<ProgramKey>,
    vertex_sources: HashMap<u64, String>,
    /// what each translation came from, for the manifest.
    vertex_inputs: HashMap<u64, (VertexProgram, Option<u64>, Option<u16>)>,
    /// what each program being made came from, for the manifest.
    inputs: HashMap<ProgramKey, String>,
    shaded_array: glow::VertexArray,
    generic: bool,
    vertex_array: glow::VertexArray,
    tables: Option<(u64, u64, u64)>,
    /// tables changed since the last draw went, they go with the next.
    tables_due: Option<(u64, Arc<[u8]>)>,
    table_hashes: [(u64, u64); 24],
    table_sets: rustc_hash::FxHashMap<[u64; 26], (u64, Arc<[u8]>)>,
    table_set_ids: u64,
    texture_names: Vec<glow::Texture>,
    names_coming: Option<std::sync::mpsc::Receiver<Vec<glow::Texture>>>,
    framebuffer_names: Vec<glow::Framebuffer>,
    framebuffers_coming: Option<std::sync::mpsc::Receiver<Vec<glow::Framebuffer>>>,
    sampler_names: Vec<glow::Sampler>,
    samplers_coming: Option<std::sync::mpsc::Receiver<Vec<glow::Sampler>>>,
    surfaces: Vec<Surface>,
    framebuffers: rustc_hash::FxHashMap<(Option<usize>, Option<usize>), glow::Framebuffer>,
    textures: rustc_hash::FxHashMap<usize, Texture>,
    /// texture pack pictures on the GPU, by the hash of the texture each
    /// replaces.
    // ponytail: kept for the whole game, a budget and letting the least used
    // go if a pack ever outgrows the GPU's memory
    replaced: rustc_hash::FxHashMap<u64, glow::Texture>,
        samplers: rustc_hash::FxHashMap<(bool, Wrap, Wrap, Lod, bool), glow::Sampler>,
    blank: glow::Texture,
    /// by how many pixels go to one, and the formats, none of which Vulkan's
    /// one asks for.
    transfers: rustc_hash::FxHashMap<((u32, u32), i32, i32), glow::Program>,
    reinterpreter: Option<glow::Program>,
    /// the last draw's colour words and program and what they came from.
    fragment: Option<((u64, u32, [bool; 3], bool, bool, u64), Arc<[u32]>, glow::Program, u64)>,
    /// the last draw's vertex uniform words and their hash.
    vertex_words: Option<(Arc<[u32]>, u64)>,
    upright: Option<glow::Program>,
    packers: Option<(glow::Program, glow::Program, glow::VertexArray)>,
    copiers: Option<([glow::Program; 3], glow::VertexArray)>,
    /// the colour and depth surfaces of the last draw's framebuffer.
    drawn_into: Option<(usize, usize)>,
    copies: rustc_hash::FxHashMap<DrawnTexture, (glow::Texture, glow::Framebuffer, (u32, u32))>,
    copied: rustc_hash::FxHashMap<DrawnTexture, (glow::Texture, u64, u32)>,
    /// the memory rows a texture over a drawing last had, to upload them
    /// again only when they change.
    over_drawing: rustc_hash::FxHashMap<DrawnTexture, Vec<u8>>,
    flushes: u64,
    /// the batch surfaces left unused are next looked for.
    retire_at: u64,
    /// the batch each program last drew in, and the last one stamped.
    program_used: rustc_hash::FxHashMap<glow::Program, u64>,
    stamped: Option<(glow::Program, u64)>,
    /// the batch room was last made in, and the programs that got a second
    /// try after it.
    room_made: Option<u64>,
    /// the memory left when room was last made for it, and how many batches
    /// to wait before the next: longer each time that gave little back.
    room_left: u64,
    room_wait: u64,
    /// how many linked programs stay alive at most, ZAKURO_PROGRAM_CAP, none
    /// when 0: Mali-G31's r13p0 driver, on handhelds of 1 GB, fails to link
    /// any more past a few hundred and then draws on the CPU.
    program_cap: usize,
    retried: rustc_hash::FxHashSet<ProgramKey>,
    /// fingerprints of the sources the driver crashed on before.
    crashed: rustc_hash::FxHashSet<u64>,
    /// the sources' fingerprints of programs queued, then of those built,
    /// for a crash in the driver's compiler at a draw to name its program.
    fingerprints: (rustc_hash::FxHashMap<ProgramKey, u64>, rustc_hash::FxHashMap<glow::Program, u64>),
    /// display transfers so far, the clock occlusion culling keeps time by.
    pictures: u64,
    warned_logic_op: bool,
    preloading: bool,
    precaching: bool,
    /// the programs the manifest has a line for, so one built again after
    /// it was let go isn't written in twice.
    noted: rustc_hash::FxHashSet<ProgramKey>,
    /// the precache list's programs, built at a first start, with the setup
    /// each came from: one the game uses goes into the manifest then, as the
    /// next starts prepare the manifest and leave the list.
    precached: HashMap<ProgramKey, String>,
    /// where to note the list built once its programs are, beside their
    /// saved copies, which a cleared cache takes with them.
    precache_stamp: Option<std::path::PathBuf>,
    /// the names the list's programs are saved by
    precache_saved: rustc_hash::FxHashSet<u64>,
    /// the list's lines still to hand out, a few each time the screens go up.
    precache: Option<Precache>,
    /// a hash of the manifest's line of each program a start prepared,
    /// through Vulkan.
    lines: rustc_hash::FxHashMap<ProgramKey, u64>,
    /// the pipelines an earlier run kept, each with its program, or none for
    /// a precached program's shaders, still to make before the game draws,
    /// how many were made, and since when.
    #[cfg(feature = "vulkan")]
    kept_pipelines: Option<(Vec<(ProgramKey, Option<String>)>, usize, std::time::Instant)>,
    /// the console's resolution times this over 4 is what the surfaces are
    /// drawn at, 4 native.
    quarters: u32,
    /// the quarters set, or fewer after Vulkan ran out of memory.
    set_quarters: u32,
    /// the contexts its programs' stages are shared by, see SHARE_GROUP.
    group: usize,
    /// with split shaders, the stages of the programs asked for and the
    /// fingerprint of both.
    halves: rustc_hash::FxHashMap<ProgramKey, ([u64; 2], u64)>,
    /// the pixels generic stand-ins filled for a program that still builds.
    stood_in: rustc_hash::FxHashMap<ProgramKey, u32>,
    /// the programs the compiler threads load rather than build.
    loads: rustc_hash::FxHashSet<ProgramKey>,
    /// when one of those last took longer than a draw waits.
    late_load: Option<std::time::Instant>,
    /// the vertex programs whole, see whole_stage, none for one never whole.
    wholes: rustc_hash::FxHashMap<VertexProgram, Option<u64>>,
    /// the longest side the driver takes for a texture, a renderbuffer and
    /// the viewport.
    largest: u32,
    /// textures and framebuffers the console's size, by depth or not and
    /// size, which a surface drawn bigger goes through to and from memory.
    natives: rustc_hash::FxHashMap<(bool, u32, u32), (glow::Texture, glow::Framebuffer)>,
    /// how much smaller hardware AA draws a buffer (sx, sy), by its (addr,
    /// width, height).
    aa_div: rustc_hash::FxHashMap<(u32, u32, u32), (u32, u32)>,
    /// surfaces that must stay at uniform (quarters, quarters) scale.
    aa_forbidden: rustc_hash::FxHashSet<(u32, u32, u32)>,
}

impl Gles {
    pub fn new() -> Result<Gles, String> {
        // the tests start more than one, each on its own thread
        #[cfg(all(test, feature = "vulkan"))]
        vk::VULKAN.store(false, std::sync::atomic::Ordering::Relaxed);
        let (worker, gl, compiler) = Worker::start()?;
        let worker = Arc::new(worker);
        let on = worker.clone();
        on.run(move || Self::made(worker, gl, compiler))
    }

    fn made(worker: Arc<Worker>, gl: GlRef, compiler: Option<Compiler>) -> Result<Gles, String> {
        // SAFETY: on the GL thread, every object is made from its context
        unsafe {
            let name = format!("{} ({})", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION));
            if RENDERER_NAME.set(name.clone()).is_ok() {
                // once the game has started and loaded what it has
                let _ = std::thread::Builder::new().name("saved programs".into()).spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    trim_cache();
                });
            }
            let vertex_array = gl.create_vertex_array()?;
            let vertices = Ring::new(&gl, glow::ARRAY_BUFFER, 8 << 20, VERTEX_SIZE)?;
            gl.bind_vertex_array(Some(vertex_array));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices.buffer));
            triangle_slots(&gl);
            let align = gl.get_parameter_i32(glow::UNIFORM_BUFFER_OFFSET_ALIGNMENT).max(16) as usize;
            let mut viewport = [0; 2];
            gl.get_parameter_i32_slice(glow::MAX_VIEWPORT_DIMS, &mut viewport);
            let largest = [gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE), gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE), viewport[0], viewport[1]];
            let largest = largest.into_iter().min().unwrap_or(0).max(0) as u32;
            let uniforms = Ring::new(&gl, glow::UNIFORM_BUFFER, 2 << 20, align)?;
            let shading = Ring::new(&gl, glow::UNIFORM_BUFFER, 2 << 20, align)?;
            let inputs = Ring::new(&gl, glow::ARRAY_BUFFER, 8 << 20, 16)?;
            let shaded_array = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(shaded_array));
            let indices = Ring::new(&gl, glow::ELEMENT_ARRAY_BUFFER, 2 << 20, 4)?;
            gl.bind_vertex_array(None);
            let shades = !crate::switch("ZAKURO_CPU_SHADERS", "vertices shaded on the CPU") && gl.get_parameter_i32(glow::MAX_VERTEX_ATTRIBS) >= 16;
            let storage_align = gl.get_parameter_i32(glow::SHADER_STORAGE_BUFFER_OFFSET_ALIGNMENT).max(16) as usize;
            let tables = Ring::new(&gl, glow::SHADER_STORAGE_BUFFER, 8 << 20, storage_align)?;
            // the generic programs check the fog at run time and so read the
            // tables whatever the draw, which Panfrost faults on with nothing
            // bound there: the ring's start stands in until a draw's go up
            gl.bind_buffer_range(glow::SHADER_STORAGE_BUFFER, 4, Some(tables.buffer), 0, TABLES_SIZE as i32);
            #[cfg(feature = "vulkan")]
            let chosen = match CHOOSE.get() {
                Some(choose) => choose(&name),
                None => std::env::var_os("ZAKURO_VULKAN").map(|_| std::env::var_os("ZAKURO_VULKAN_DRIVER").map(Into::into)),
            };
            #[cfg(feature = "vulkan")]
            if let Some(driver) = chosen {
                let _ = crate::raster::vulkan::DRIVER.set(driver);
                if let Err(error) = vk::start() {
                    log::error!("Vulkan did not start, drawing through OpenGL ES: {error}");
                    VULKAN_NOTE.set(Some("Vulkan failed to start, using OpenGL ES")).ok();
                }
            }
            #[cfg(feature = "vulkan")]
            let largest = if vulkan() { vk(|vk| vk.largest()) } else { largest };
            let blank = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(blank));
            gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, 1, 1);
            rest(&gl);
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&[0, 0, 0, 255])));
            #[cfg(feature = "vulkan")]
            let blank = match vulkan() {
                true => vk(|vk| {
                    let blank = vk.reserve_texture();
                    vk.storage(blank, glow::RGBA8, (1, 1), 1, false, None)?;
                    vk.upload_to(blank, 0, 0, (0, 0, 1, 1), &[0, 0, 0, 255]).map(|_| blank)
                })?,
                false => blank,
            };
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::DITHER);
            log::info!("drawing with OpenGL ES on {name}");
            let extensions = gl.supported_extensions();
            log::info!(
                "shader compiling: KHR_parallel_shader_compile {}, ARB_parallel_shader_compile {}",
                if extensions.contains("GL_KHR_parallel_shader_compile") { "yes" } else { "no" },
                if extensions.contains("GL_ARB_parallel_shader_compile") { "yes" } else { "no" }
            );
            ADRENO.store(name.contains("Adreno"), std::sync::atomic::Ordering::Relaxed);
            if !vulkan() {
                SHADOW_WRITES.store(extensions.contains("GL_OES_shader_image_atomic"), std::sync::atomic::Ordering::Relaxed);
            }
            let etc1 = match vulkan() {
                #[cfg(feature = "vulkan")]
                true => vk(|vk| vk.samples_etc1()),
                _ => extensions.contains("GL_OES_compressed_ETC1_RGB8_texture"),
            };
            if etc1 && !crate::switch("ZAKURO_NO_ETC1", "ETC1 textures decoded") {
                crate::raster::SAMPLES_ETC1.store(true, std::sync::atomic::Ordering::Relaxed);
                let split = !crate::switch("ZAKURO_NO_ETC1A4", "ETC1A4 textures decoded");
                crate::raster::SAMPLES_ETC1A4.store(split, std::sync::atomic::Ordering::Relaxed);
                log::info!("ETC1 textures stay compressed");
            }
            LOCAL.with(|local| {
                *local.borrow_mut() = Some(Local { cache: Cached::default(), disturbed: true, stand_in: 0, uniforms, shading, inputs, indices, vertices, resident: Resident::default(), tables, tables_at: None, table_sets: Default::default(), clears: Vec::new(), occlusion: Occlusion::default() });
            });
            let program_cap = std::env::var("ZAKURO_PROGRAM_CAP").ok().and_then(|cap| cap.parse().ok()).unwrap_or(if name.contains("r13p0") || programs::low_ram() { 200 } else { 0 });
            let mut gles = Gles {
                gl,
                worker,
                presenting: Arc::default(),
                name,
                programs: Default::default(),
                compiler: match vulkan() {
                    #[cfg(feature = "vulkan")]
                    true => Compiler::translator(vk(|vk| vk.maker())?),
                    _ => compiler,
                },
                spirv_ready: Default::default(),
                shades,
                translated: Default::default(),
                switch_variants: Default::default(),
                never_whole: Default::default(),
                vertex_sources: HashMap::new(),
                vertex_inputs: HashMap::new(),
                inputs: HashMap::new(),
                shaded_array,
                generic: crate::switch("ZAKURO_GENERIC_SHADERS", "generic shaders"),
                vertex_array,
                tables: None,
                tables_due: None,
                table_hashes: [(u64::MAX, 0); 24],
                table_sets: Default::default(),
                table_set_ids: 0,
                texture_names: Vec::new(),
                names_coming: None,
                framebuffer_names: Vec::new(),
                framebuffers_coming: None,
                sampler_names: Vec::new(),
                samplers_coming: None,
                surfaces: Vec::new(),
                framebuffers: Default::default(),
                textures: Default::default(),
                replaced: Default::default(),
                samplers: Default::default(),
                blank,
                transfers: Default::default(),
                reinterpreter: None,
                fragment: None,
                vertex_words: None,
                upright: None,
                packers: None,
                copiers: None,
                drawn_into: None,
                copies: Default::default(),
                copied: Default::default(),
                over_drawing: Default::default(),
                flushes: 0,
                retire_at: RETIRE_EVERY,
                program_used: Default::default(),
                stamped: None,
                room_made: None,
                room_left: 0,
                room_wait: 600,
                program_cap,
                retried: Default::default(),
                crashed: crashed(),
                fingerprints: Default::default(),
                pictures: 0,
                mids: [None, None],
                mid_next: 0,
                warned_logic_op: false,
                preloading: false,
                precaching: false,
                noted: Default::default(),
                precached: HashMap::new(),
                precache_stamp: None,
                precache_saved: Default::default(),
                precache: None,
                lines: Default::default(),
                #[cfg(feature = "vulkan")]
                kept_pipelines: None,
                quarters: 4,
                set_quarters: 4,
                group: programs::SHARE_GROUP.get(),
                halves: Default::default(),
                stood_in: Default::default(),
                loads: Default::default(),
                late_load: None,
                wholes: Default::default(),
                largest,
                natives: Default::default(),
                aa_div: Default::default(),
                aa_forbidden: Default::default(),
            };
            if !crate::NO_GAME.load(std::sync::atomic::Ordering::Relaxed) {
                gles.prepare_helpers();
                gles.preload();
                gles.preload_precache();
                gles.preload_vertex_list();
                gles.prepare_stand_ins();
            }
            PREPARING.store(compiling() + PRECACHE_LEFT.load(std::sync::atomic::Ordering::Relaxed) + PIPELINES_LEFT.load(std::sync::atomic::Ordering::Relaxed), std::sync::atomic::Ordering::Relaxed);
            Ok(gles)
        }
    }

    /// builds the programs copies, transfers and read backs use before the
    /// compiler thread has work, or the first one needed waits for its lock.
    fn prepare_helpers(&mut self) {
        let mut build = || -> Result<(), String> {
            if vulkan() {
                self.transfers.insert(Default::default(), self.compute(TRANSFER_SOURCE)?);
                return Ok(());
            }
            for key in [((1, 1), 0, 0), ((1, 1), 0, 1), ((1, 1), 0, 2), ((2, 1), 0, 1), ((2, 2), 0, 1)] {
                let (vertex, fragment) = transfer_sources(key);
                self.transfers.insert(key, self.graphics(vertex, &fragment)?);
            }
            self.reinterpreter = Some(self.reinterpret_program()?);
            self.upright = Some(self.compute(UPRIGHT_SOURCE)?);
            let depth = self.graphics(PACK_VERTEX_SOURCE, PACK_DEPTH_SOURCE)?;
            let stencil = self.graphics(PACK_VERTEX_SOURCE, PACK_STENCIL_SOURCE)?;
            let copiers = [
                self.graphics(PACK_VERTEX_SOURCE, COPY_COLOR_SOURCE)?,
                self.graphics(PACK_VERTEX_SOURCE, COPY_DEPTH_SOURCE)?,
                self.graphics(PACK_VERTEX_SOURCE, COPY_STENCIL_SOURCE)?,
            ];
            // SAFETY: on the GL thread
            let (packing, copying) = unsafe { (self.gl.create_vertex_array()?, self.gl.create_vertex_array()?) };
            self.packers = Some((depth, stencil, packing));
            self.copiers = Some((copiers, copying));
            Ok(())
        };
        // the ones not built are built when first needed, as before
        if let Err(error) = build() {
            log::warn!("the copy and transfer programs wait until needed, {error}");
        }
    }

    /// has the compiler thread make the generic programs a draw stands in
    /// with while its own compiles, before any draw needs one.
    fn prepare_stand_ins(&mut self) {
        for writes_depth in [false, true] {
            for unbordered in [0, 0x400] {
                for lighting in [0, 1] {
                    let mut constants = [0u32; FRAGMENT_CONSTANTS];
                    constants[25] = unbordered;
                    constants[26] = lighting;
                    constants[28] = if writes_depth { WRITES_DEPTH } else { 0 };
                    let _ = self.program(&generic_constants(&constants), writes_depth, &[], 0, false, None);
                }
            }
        }
    }

    /// a vertex program's variant for a buffer upside down, y turned over
    /// where it leaves the program, under a hash of its own so that the
    /// programs of buffers the right way up stay as they were.
    fn flipped(&mut self, vertex: u64) -> u64 {
        const FROM: &str = "gl_Position = vec4(position.xy,";
        let flipped = vertex ^ 1 << 63;
        if !self.vertex_sources.contains_key(&flipped) {
            let Some(source) = self.vertex_sources.get(&vertex).filter(|source| source.contains(FROM)) else { return vertex };
            let source = source.replace(FROM, "gl_Position = vec4(position.x, -position.y,");
            self.vertex_sources.insert(flipped, source);
        }
        flipped
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn shades(&self) -> bool {
        self.shades
    }

    pub(crate) fn fetches(&self) -> bool {
        self.shades
    }

    /// the scale pictures read back come at: always the console's own, the
    /// surfaces drawn bigger are brought down to it.
    pub fn scale(&self) -> u32 {
        1
    }

    /// draws at scale times the console's resolution from now on, in
    /// quarters from a half to 10, and says what it draws at: whole times less
    /// where the GPU or the memory would not take it.
    pub fn set_scale(&mut self, scale: f32) -> f32 {
        let asked = (scale * 4.0).round().clamp(2.0, 40.0) as u32;
        // Vulkan's budget for the memory images go in where the driver gives
        // one, as it is what this process may take, else a quarter of it all
        #[cfg(feature = "vulkan")]
        let budget = if vulkan() { self.worker.run(|| vk(|vk| vk.budget_mib())) } else { None };
        #[cfg(not(feature = "vulkan"))]
        let budget = None;
        let room = budget.or_else(|| memory_total_mib().map(|mib| mib / 4));
        self.quarters = asked.min(most_quarters(self.largest, room));
        self.set_quarters = self.quarters;
        crate::QUARTERS.store(self.quarters, std::sync::atomic::Ordering::Relaxed);
        if self.quarters < asked {
            let memory = room.map_or(String::new(), |mib| format!(" and {mib} MiB of memory for them"));
            log::warn!("{}x is more than {} pixels a side{memory} take, drawing at {}x", asked as f32 / 4.0, self.largest, self.quarters / 4);
        }
        self.quarters as f32 / 4.0
    }

    /// a length of the console's in the surfaces' pixels: whole for any
    /// multiple of 4, as every tile and surface edge is.
    /// whether pictures between can be kept, not yet where the screens are Vulkan images
    pub(crate) fn keeps_mid(&self) -> bool {
        !vulkan()
    }

    /// keeps the screen surface at addr as the halfway picture to the one it is drawn over with next
    pub(crate) fn keep_mid(&mut self, addr: u32) -> Result<(), String> {
        if !self.worker.here() {
            let worker = self.worker.clone();
            return worker.run(|| self.keep_mid(addr));
        }
        let Some(index) = self.surfaces.iter().position(|s| s.addr == addr && matches!(s.kind, Kind::Color(_)) && !s.tiled) else { return Ok(()) };
        let size = (self.up(self.surfaces[index].width) as i32, self.up(self.surfaces[index].height) as i32);
        let from = self.framebuffer(Some(index), None)?;
        self.mid_next ^= 1;
        let slot = self.mid_next;
        disturb();
        let gl = &self.gl;
        // SAFETY: on the GL thread, as the transfer before it
        unsafe {
            if self.mids[slot].as_ref().is_none_or(|mid| mid.size != size) {
                if let Some(old) = self.mids[slot].take() {
                    gl.delete_texture(old.texture);
                    gl.delete_framebuffer(old.framebuffer);
                }
                let texture = gl.create_texture()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, size.0, size.1);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                let framebuffer = gl.create_framebuffer()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                self.mids[slot] = Some(MidPicture { texture, framebuffer, size, addr, version: None });
            }
            let Some(mid) = self.mids[slot].as_mut() else { return Ok(()) };
            (mid.addr, mid.version) = (addr, None);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(mid.framebuffer));
            gl.disable(glow::SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            rest(&gl);
            gl.blit_framebuffer(0, 0, size.0, size.1, 0, 0, size.0, size.1, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        Ok(())
    }

    /// the halfway picture kept last goes with the screen surface's version the real picture made
    pub(crate) fn tag_mid(&mut self, addr: u32) {
        let version = self.surfaces.iter().find(|s| s.addr == addr && matches!(s.kind, Kind::Color(_)) && !s.tiled).map(|s| s.version);
        if let Some(mid) = self.mids.iter_mut().flatten().find(|mid| mid.addr == addr && mid.version.is_none()) {
            mid.version = version;
        }
    }

    fn up(&self, length: u32) -> u32 {
        length * self.quarters / 4
    }

    fn scaled(&self) -> bool {
        self.quarters != 4
    }

    /// the console-size texture and framebuffer for a kind of surface and
    /// size.
    /// SAFETY: on the GL thread
    unsafe fn native(&mut self, depth: bool, width: u32, height: u32) -> Result<(glow::Texture, glow::Framebuffer), String> {
        if let Some(&made) = self.natives.get(&(depth, width, height)) {
            return Ok(made);
        }
        // blitted, so with no framebuffer of its own
        #[cfg(feature = "vulkan")]
        if vulkan() {
            let made = vk(|vk| {
                let texture = vk.reserve_texture();
                vk.storage(texture, if depth { glow::DEPTH24_STENCIL8 } else { glow::RGBA8 }, (width, height), 1, false, None).map(|_| (texture, vk.reserve_framebuffer()))
            })?;
            self.natives.insert((depth, width, height), made);
            return Ok(made);
        }
        let gl = &self.gl;
        let texture = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, if depth { glow::DEPTH24_STENCIL8 } else { glow::RGBA8 }, width as i32, height as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        let framebuffer = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        if depth {
            gl.draw_buffers(&[glow::NONE]);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(texture), 0);
        } else {
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        self.natives.insert((depth, width, height), (texture, framebuffer));
        Ok((texture, framebuffer))
    }

    /// rows of a surface, from the bottom as GL counts them, between it and
    /// its console-size twin, the nearest pixel scaled each way: up after an
    /// upload into the twin, or down to read it back.
    /// SAFETY: on the GL thread
    unsafe fn through_native(&mut self, index: usize, up: bool, rows: &[(u32, u32)]) -> Result<(glow::Texture, glow::Framebuffer), String> {
        let (width, height, kind) = (self.surfaces[index].width, self.surfaces[index].height, self.surfaces[index].kind);
        let depth = matches!(kind, Kind::Depth(_));
        let native = self.native(depth, width, height)?;
        let (qx, qy) = (self.surfaces[index].qx, self.surfaces[index].qy);
        let rect = move |(bottom, count): (u32, u32)| {
            let big_x = |length: u32| (length * qx / 4) as i32;
            let big_y = |length: u32| (length * qy / 4) as i32;
            let (small, big) = ([0, bottom as i32, width as i32, (bottom + count) as i32], [0, big_y(bottom), big_x(width), big_y(bottom + count)]);
            if up { (small, big) } else { (big, small) }
        };
        #[cfg(feature = "vulkan")]
        if vulkan() {
            let texture = self.surfaces[index].texture;
            let (from, to) = if up { (native.0, texture) } else { (texture, native.0) };
            let rects: Vec<[i32; 8]> = rows.iter().map(|&rows| rect(rows)).map(|(a, b)| [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]]).collect();
            vk(|vk| vk.blit(from, to, &rects))?;
            return Ok(native);
        }
        let surface = if depth { self.framebuffer(None, Some(index))? } else { self.framebuffer(Some(index), None)? };
        let (from, to) = if up { (native.1, surface) } else { (surface, native.1) };
        let mask = if depth { glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT } else { glow::COLOR_BUFFER_BIT };
        disturb();
        let gl = &self.gl;
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(to));
        gl.disable(glow::SCISSOR_TEST);
        gl.color_mask(true, true, true, true);
        gl.depth_mask(true);
        gl.stencil_mask(0xFF);
        for &rows in rows {
            let (a, b) = rect(rows);
            rest(&gl);
            gl.blit_framebuffer(a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], mask, glow::NEAREST);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        Ok(native)
    }

    fn texture_source(&self, texture: &DrawnTexture) -> Option<(usize, u32)> {
        let depth = match texture.format {
            ColorFormat::Rgba8 => Kind::Depth(4),
            ColorFormat::Rgb8 => Kind::Depth(3),
            _ => Kind::Color(texture.format),
        };
        let kinds = [Kind::Color(texture.format), depth];
        let tile_rows = 8 * texture.width * Kind::Color(texture.format).bytes();
        let end = texture.addr as u64 + (texture.height / 8 * tile_rows) as u64;
        static FROM_MEMORY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let past = !*FROM_MEMORY.get_or_init(|| crate::switch("ZAKURO_NO_PAST_DRAWING", "textures past a drawing read from memory"));
        (0..self.surfaces.len())
            .filter(|&i| {
                let s = &self.surfaces[i];
                kinds.contains(&s.kind) && s.tiled && !s.stale && s.width == texture.width && {
                    let offset = texture.addr.checked_sub(s.addr).filter(|offset| offset % tile_rows == 0);
                    offset.is_some_and(|offset| {
                        let row = offset / tile_rows * 8;
                        // a power-of-two texture over a smaller drawing, as a
                        // 512 row texture over 400 drawn rows, repeats the
                        // last row past it unless another drawing of its kind
                        // is there: Smash's small colour and depth buffers
                        // below its picture would read as noise
                        let below = s.addr as u64 + s.size() as u64;
                        row + texture.height <= s.height
                            || (past && matches!(s.kind, Kind::Color(_)) && row < s.height && !self.surfaces.iter().any(|o| o.dirty.is_some() && o.kind == s.kind && below < o.addr as u64 + o.size() as u64 && (o.addr as u64) < end))
                    })
                }
            })
            .max_by_key(|&i| {
                let s = &self.surfaces[i];
                let row = (texture.addr - s.addr) / tile_rows * 8;
                // Prefer drawing over the sampled rows to a taller surface
                // whose dirty rows lie elsewhere in the same memory.
                (drawn_over(s, row, texture.height), s.dirty.is_some(), s.height)
            })
            .map(|index| (index, (texture.addr - self.surfaces[index].addr) / tile_rows * 8))
    }

    /// a texture that starts with rows nothing drew and goes on into a
    /// drawing, as Fire Emblem Awakening samples its picture for an effect:
    /// the drawing and how many rows of memory come before it, which the
    /// copy takes from memory as they are.
    fn texture_over_drawing(&self, texture: &DrawnTexture) -> Option<(usize, u32)> {
        static FROM_MEMORY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *FROM_MEMORY.get_or_init(|| std::env::var_os("ZAKURO_NO_PAST_DRAWING").is_some()) {
            return None;
        }
        let kind = Kind::Color(texture.format);
        let tile_rows = 8 * texture.width * kind.bytes();
        let (index, lead) = self.surfaces.iter().enumerate().find_map(|(index, s)| {
            let offset = s.addr.checked_sub(texture.addr).filter(|&offset| offset > 0 && offset % tile_rows == 0)?;
            let lead = offset / tile_rows * 8;
            let fits = s.kind == kind && s.tiled && !s.stale && s.dirty.is_some() && s.width == texture.width && lead < texture.height && texture.height <= lead + s.height;
            fits.then_some((index, lead))
        })?;
        // the rows before it as memory has them, which another drawing there
        // would not be, nor its own rows where another drew
        let (s, whole) = (&self.surfaces[index], texture.height / 8 * tile_rows);
        let other = |(i, o): (usize, &Surface)| i != index && o.dirty_overlaps(texture.addr, whole) && !s.over(o, (texture.addr, texture.addr + whole));
        (!self.surfaces.iter().enumerate().any(other)).then_some((index, lead))
    }

    /// a texture inside rows drawings of other widths drew, as Moon's bloom and
    /// Kingdom Hearts 3D's glow: each drawing, how many tiles past the
    /// texture's start it starts, and the tiles it holds, none for rows that
    /// come from memory. taken over on the GPU, RGBA8 alone.
    fn retiled_sources(&self, texture: &DrawnTexture) -> Option<(Vec<(Option<usize>, i64, i64, i64)>, Vec<usize>)> {
        let kind = Kind::Color(ColorFormat::Rgba8);
        if texture.format != ColorFormat::Rgba8 || !texture.width.is_multiple_of(8) || !texture.height.is_multiple_of(8) {
            return None;
        }
        let (tile, len) = ((64 * kind.bytes()) as i64, texture.width * texture.height * kind.bytes());
        let (across, tiles) = ((texture.width / 8) as i64, (texture.width / 8 * texture.height / 8) as i64);
        let (mut pieces, mut apart) = (Vec::new(), Vec::new());
        let shown = |s: &Surface| s.dirty_overlaps(texture.addr, len) && !self.surfaces.iter().any(|o| o.over(s, (texture.addr, texture.addr + len)));
        for (index, s) in self.surfaces.iter().enumerate().filter(|(_, s)| shown(s)) {
            // its dirty rows are what it drew, though others took rows of it
            let (first, last) = s.dirty?;
            let offset = s.addr as i64 - texture.addr as i64;
            let other_across = (s.width / 8) as i64;
            let run = across.min(other_across);
            let (from, to) = ((offset / tile + first as i64 / 8 * other_across).max(0), (offset / tile + last as i64 / 8 * other_across).min(tiles));
            let fits = s.kind == kind
                && s.tiled
                && s.width % 8 == 0
                && first % 8 == 0
                && last % 8 == 0
                && offset % tile == 0
                && (other_across % across == 0 || across % other_across == 0)
                && from % run == 0
                && to % run == 0
                && (from - offset / tile) % run == 0;
            if !fits {
                apart.push(index);
                continue;
            }
            pieces.push((Some(index), offset / tile, from, to));
        }
        if pieces.is_empty() {
            return None;
        }
        // the whole texture, a piece after another
        pieces.sort_by_key(|piece| piece.2);
        let mut whole = Vec::with_capacity(pieces.len() + 1);
        let mut at = 0;
        for piece in pieces.into_iter().chain([(None, 0, tiles, tiles)]) {
            if piece.2 < at {
                return None;
            }
            if piece.2 > at {
                if at % across != 0 || piece.2 % across != 0 {
                    return None;
                }
                whole.push((None, 0, at, piece.2));
            }
            if piece.0.is_some() {
                at = piece.3;
                whole.push(piece);
            }
        }
        let start = texture.addr as i64;
        let inside_memory = |s: &Surface| {
            let (from, to) = ((s.addr as i64 - start).max(0) / tile, ((s.addr as i64 + s.size() as i64 - start).min(len as i64) + tile - 1) / tile);
            whole.iter().any(|piece| piece.0.is_none() && piece.2 <= from && to <= piece.3)
        };
        apart.iter().all(|&index| inside_memory(&self.surfaces[index])).then_some((whole, apart))
    }

    /// the surface a drawn texture is the whole of, as it is, which a draw
    /// into another surface samples in place, upside down, rather than a copy.
    fn whole_surface(&self, texture: &DrawnTexture) -> Option<usize> {
        static COPIED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *COPIED.get_or_init(|| crate::switch("ZAKURO_NO_IN_PLACE", "drawn textures copied, not sampled in place")) {
            return None;
        }
        let (index, row) = self.texture_source(texture)?;
        let s = &self.surfaces[index];
        (texture.format == ColorFormat::Rgba8 && s.kind == Kind::Color(ColorFormat::Rgba8) && row == 0 && s.height == texture.height).then_some(index)
    }

    pub(crate) fn holds(&self, texture: &DrawnTexture) -> bool {
        static FROM_MEMORY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *FROM_MEMORY.get_or_init(|| crate::switch("ZAKURO_NO_GPU_TEXTURES", "drawn textures read from memory")) {
            return false;
        }
        self.texture_source(texture).is_some_and(|(index, row)| drawn_over(&self.surfaces[index], row, texture.height)) || self.texture_over_drawing(texture).is_some() || crate::exact_with(crate::speedup::TILES) && self.retiled_sources(texture).is_some()
    }

    fn copy_objects(&mut self, texture: &DrawnTexture, q: (u32, u32)) -> Result<(([glow::Program; 3], glow::VertexArray), (glow::Texture, glow::Framebuffer)), String> {
        let copiers = match self.copiers {
            Some(copiers) => copiers,
            None if !self.worker.here() => {
                let worker = self.worker.clone();
                wait_from("copy_objects");
                return worker.run(|| self.copy_objects(texture, q));
            }
            None => {
                disturb();
                let programs = match () {
                    #[cfg(feature = "vulkan")]
                    () if vulkan() => {
                        let depth = vk(|vk| vk.compute(vk::COPY_DEPTH_COMPUTE_SOURCE))?;
                        [vk(|vk| vk.compute(vk::COPY_COMPUTE_SOURCE))?, depth, depth]
                    }
                    () => [
                        self.graphics(PACK_VERTEX_SOURCE, COPY_COLOR_SOURCE)?,
                        self.graphics(PACK_VERTEX_SOURCE, COPY_DEPTH_SOURCE)?,
                        self.graphics(PACK_VERTEX_SOURCE, COPY_STENCIL_SOURCE)?,
                    ],
                };
                // SAFETY: on the GL thread
                let empty = unsafe { self.gl.create_vertex_array()? };
                self.copiers = Some((programs, empty));
                (programs, empty)
            }
        };
        if let Some(&(tex, fb, cq)) = self.copies.get(texture) {
            if cq == q {
                return Ok((copiers, (tex, fb)));
            }
            self.copies.remove(texture);
            self.copied.remove(texture);
            self.over_drawing.remove(texture);
            let gl = self.gl;
            self.worker.post_keeping(move || {
                disturb();
                unsafe {
                    delete_framebuffer(&gl, fb);
                    delete_texture(&gl, tex);
                }
            });
        }
        let (copy, framebuffer) = (self.texture_name()?, self.framebuffer_name()?);
        let (gl, width, height) = (self.gl, (texture.width * q.0 / 4) as i32, (texture.height * q.1 / 4) as i32);
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                if let Err(error) = vk(|vk| vk.storage(copy, glow::RGBA8, (width as u32, height as u32), 1, false, None).and_then(|_| vk.make_target(framebuffer, Some(copy), None, None))) {
                    log::error!("Vulkan could not make a texture's copy, {error}");
                }
                return;
            }
            disturb();
            // SAFETY: on the GL thread, the names are new and the copy is the
            // texture's size
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(copy));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, width, height);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(copy), 0);
            }
        });
        self.copies.insert(*texture, (copy, framebuffer, q));
        Ok((copiers, (copy, framebuffer)))
    }

    /// lets go of the surfaces nothing drew into or read for a while, written
    /// back first, with their framebuffers and copies. no surface index is held
    /// between draws, so they can move.
    fn retire<M: GpuMemory>(&mut self, memory: &mut M) -> Result<(), String> {
        self.retire_at = self.flushes + RETIRE_EVERY;
        let flushes = self.flushes;
        // drawn bigger, the surfaces are most of what the driver holds: with
        // memory short the ones not used for a moment go too
        let keep = if self.scaled() && self.room_made.is_some_and(|at| flushes - at < RETIRE_EVERY) { ROOM_KEEP_FLUSHES } else { SURFACE_KEEP_FLUSHES };
        let old: Vec<usize> = (0..self.surfaces.len()).filter(|&i| flushes - self.surfaces[i].used > keep).collect();
        if old.is_empty() {
            return Ok(());
        }
        self.let_go_of(memory, &old)?;
        log::debug!("let go of {} surfaces nothing used for {keep} batches, {} left", old.len(), self.surfaces.len());
        Ok(())
    }

    /// as many quarter steps under the set resolution as smaller() asks for.
    pub(crate) fn follow_scale(&mut self) -> Result<(), String> {
        let quarters = self.set_quarters.saturating_sub(crate::SMALLER.load(std::sync::atomic::Ordering::Relaxed)).max(self.set_quarters.min(4));
        if quarters == self.quarters {
            return Ok(());
        }
        crate::QUARTERS.store(quarters, std::sync::atomic::Ordering::Relaxed);
        log::info!("drawing at {}x from now on", quarters as f32 / 4.0);
        self.resize_surfaces(quarters)
    }

    fn desired_quarters(&self, addr: u32, width: u32, height: u32, tiled: bool) -> (u32, u32) {
        if !tiled || self.aa_forbidden.contains(&(addr, width, height)) {
            return (self.quarters, self.quarters);
        }
        match self.aa_div.get(&(addr, width, height)) {
            Some(&(dx, dy)) => aa_effective_quarters(self.quarters, dx, dy, aa_cap_active()),
            None => (self.quarters, self.quarters),
        }
    }

    fn resize_surface(&mut self, index: usize, want: (u32, u32)) -> Result<(), String> {
        let (old, kind, from, to) = {
            let s = &self.surfaces[index];
            if (s.qx, s.qy) == want {
                return Ok(());
            }
            (
                s.texture,
                s.kind,
                (s.phys_x(s.width) as i32, s.phys_y(s.height) as i32),
                ((s.width * want.0 / 4) as i32, (s.height * want.1 / 4) as i32),
            )
        };
        let gl = self.gl;
        let worker = self.worker.clone();
        let new_tex = match () {
            #[cfg(feature = "vulkan")]
            () if vulkan() => worker.run(|| -> Result<glow::Texture, String> {
                vk(|vk| {
                    let internal = match kind {
                        Kind::Color(_) => glow::RGBA8,
                        Kind::Depth(_) => glow::DEPTH24_STENCIL8,
                    };
                    let texture = vk.reserve_texture();
                    if let Err(error) = vk
                        .storage(texture, internal, (to.0 as u32, to.1 as u32), 1, false, None)
                        .and_then(|()| vk.blit(old, texture, &[[0, 0, from.0, from.1, 0, 0, to.0, to.1]]))
                    {
                        vk.delete_texture(texture);
                        return Err(error);
                    }
                    Ok(texture)
                })
            })?,
            () => worker.run(|| -> Result<glow::Texture, String> {
                disturb();
                // SAFETY: on the GL thread after every draw into the surface, blit inside both textures
                unsafe {
                    let (read, draw) = (gl.create_framebuffer()?, gl.create_framebuffer()?);
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
                    gl.disable(glow::SCISSOR_TEST);
                    gl.color_mask(true, true, true, true);
                    gl.depth_mask(true);
                    gl.stencil_mask(0xFF);
                    let (format, attachment, mask, filter) = match kind {
                        Kind::Color(_) => (glow::RGBA8, glow::COLOR_ATTACHMENT0, glow::COLOR_BUFFER_BIT, glow::LINEAR),
                        Kind::Depth(_) => (glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT, glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT, glow::NEAREST),
                    };
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, format, to.0, to.1);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, attachment, glow::TEXTURE_2D, Some(old), 0);
                    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, attachment, glow::TEXTURE_2D, Some(texture), 0);
                    rest(&gl);
                    gl.blit_framebuffer(0, 0, from.0, from.1, 0, 0, to.0, to.1, mask, filter);
                    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, attachment, glow::TEXTURE_2D, None, 0);
                    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, attachment, glow::TEXTURE_2D, None, 0);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    gl.delete_framebuffer(read);
                    gl.delete_framebuffer(draw);
                    Ok(texture)
                }
            })?,
        };
        let (mut textures, mut framebuffers): (Vec<_>, Vec<_>) = self.copies.drain().map(|(_, (t, f, _))| (t, f)).unzip();
        let drop_keys: Vec<_> = self.framebuffers.keys().copied().filter(|&(c, d)| c == Some(index) || d == Some(index)).collect();
        for key in drop_keys {
            if let Some(fb) = self.framebuffers.remove(&key) {
                framebuffers.push(fb);
            }
        }
        self.copied.clear();
        self.over_drawing.clear();
        let s = &mut self.surfaces[index];
        for (old_tex, old_fb) in [s.upright.take(), s.packed.take()].into_iter().flatten() {
            textures.push(old_tex);
            framebuffers.push(old_fb);
        }
        s.version = next_version();
        log::info!("aa_cap: {:X} ({:?}) {}x{} -> {}x{} (q={:?})", s.addr, kind, from.0, from.1, to.0, to.1, want);
        s.qx = want.0;
        s.qy = want.1;
        textures.push(std::mem::replace(&mut s.texture, new_tex));
        self.worker.post_keeping(move || {
            disturb();
            // SAFETY: on the GL thread, after every draw that used them
            unsafe {
                for framebuffer in framebuffers {
                    delete_framebuffer(&gl, framebuffer);
                }
                for texture in textures {
                    delete_texture(&gl, texture);
                }
            }
        });
        Ok(())
    }

    fn ensure_uniform_surface(&mut self, index: usize, forbid: bool) -> Result<(), String> {
        if forbid {
            let key = (self.surfaces[index].addr, self.surfaces[index].width, self.surfaces[index].height);
            self.aa_forbidden.insert(key);
            self.aa_div.remove(&key);
        }
        self.resize_surface(index, (self.quarters, self.quarters))
    }

    /// every surface copied on the GPU to its size at quarters, nothing read back.
    fn resize_surfaces(&mut self, quarters: u32) -> Result<(), String> {
        let (mut textures, mut framebuffers): (Vec<_>, Vec<_>) = self.copies.drain().map(|(_, (t, f, _))| (t, f)).unzip();
        framebuffers.extend(self.framebuffers.drain().map(|(_, framebuffer)| framebuffer));
        self.copied.clear();
        self.over_drawing.clear();
        let mut jobs = Vec::new();
        let mut targets_q = Vec::with_capacity(self.surfaces.len());
        let cap_on = aa_cap_active();
        for s in &mut self.surfaces {
            for (texture, framebuffer) in [s.upright.take(), s.packed.take()].into_iter().flatten() {
                textures.push(texture);
                framebuffers.push(framebuffer);
            }
            s.version = next_version();
            let to_q = if s.tiled && !self.aa_forbidden.contains(&(s.addr, s.width, s.height)) {
                self.aa_div.get(&(s.addr, s.width, s.height)).map_or((quarters, quarters), |&(dx, dy)| aa_effective_quarters(quarters, dx, dy, cap_on))
            } else {
                (quarters, quarters)
            };
            let from = (s.phys_x(s.width) as i32, s.phys_y(s.height) as i32);
            let to = ((s.width * to_q.0 / 4) as i32, (s.height * to_q.1 / 4) as i32);
            jobs.push((s.texture, s.kind, from, to));
            targets_q.push(to_q);
        }
        let gl = self.gl;
        let worker = self.worker.clone();
        let made = worker.run(|| -> Result<Vec<glow::Texture>, String> {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                return vk(|vk| {
                    let mut made = Vec::new();
                    for (old, kind, from, to) in jobs {
                        let internal = if matches!(kind, Kind::Color(_)) { glow::RGBA8 } else { glow::DEPTH24_STENCIL8 };
                        let texture = vk.reserve_texture();
                        made.push(texture);
                        let resized = vk.storage(texture, internal, (to.0 as u32, to.1 as u32), 1, false, None).and_then(|()| vk.blit(old, texture, &[[0, 0, from.0, from.1, 0, 0, to.0, to.1]]));
                        if let Err(error) = resized {
                            made.into_iter().for_each(|texture| vk.delete_texture(texture));
                            return Err(error);
                        }
                    }
                    Ok(made)
                });
            }
            disturb();
            // SAFETY: on the GL thread after every draw into the surfaces,
            // each blit inside both textures
            unsafe {
                let (read, draw) = (gl.create_framebuffer()?, gl.create_framebuffer()?);
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                gl.depth_mask(true);
                gl.stencil_mask(0xFF);
                let mut made = Vec::new();
                for (old, kind, from, to) in jobs {
                    let (format, attachment, mask, filter) = match kind {
                        Kind::Color(_) => (glow::RGBA8, glow::COLOR_ATTACHMENT0, glow::COLOR_BUFFER_BIT, glow::LINEAR),
                        Kind::Depth(_) => (glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT, glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT, glow::NEAREST),
                    };
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, format, to.0, to.1);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, attachment, glow::TEXTURE_2D, Some(old), 0);
                    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, attachment, glow::TEXTURE_2D, Some(texture), 0);
                    rest(&gl);
                    gl.blit_framebuffer(0, 0, from.0, from.1, 0, 0, to.0, to.1, mask, filter);
                    gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, attachment, glow::TEXTURE_2D, None, 0);
                    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, attachment, glow::TEXTURE_2D, None, 0);
                    made.push(texture);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.delete_framebuffer(read);
                gl.delete_framebuffer(draw);
                Ok(made)
            }
        })?;
        for ((s, texture), (qx, qy)) in self.surfaces.iter_mut().zip(made).zip(targets_q) {
            s.qx = qx;
            s.qy = qy;
            textures.push(std::mem::replace(&mut s.texture, texture));
        }
        self.quarters = quarters;
        self.worker.post_keeping(move || {
            disturb();
            // SAFETY: on the GL thread, after every draw that used them
            unsafe {
                for framebuffer in framebuffers {
                    delete_framebuffer(&gl, framebuffer);
                }
                for texture in textures {
                    delete_texture(&gl, texture);
                }
            }
        });
        Ok(())
    }

    /// every surface written back and let go of, and from the next draw on
    /// drawn at quarters.
    #[cfg(feature = "vulkan")]
    fn rescale<M: GpuMemory>(&mut self, memory: &mut M, quarters: u32) -> Result<(), String> {
        let all: Vec<usize> = (0..self.surfaces.len()).collect();
        self.let_go_of(memory, &all)?;
        self.aa_div.clear();
        self.aa_forbidden.clear();
        self.quarters = quarters;
        crate::QUARTERS.store(quarters, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Vulkan out of memory: room made, and when it runs out again soon
    /// after, the surfaces drawn a whole step smaller.
    #[cfg(feature = "vulkan")]
    fn out_of_memory<M: GpuMemory>(&mut self, memory: &mut M) -> Result<(), String> {
        if self.scaled() && self.room_made.is_some_and(|at| self.flushes - at < RETIRE_EVERY) {
            let quarters = ((self.quarters - 1) / 4 * 4).max(self.quarters.min(4));
            log::warn!("Vulkan ran out of memory drawing at {}x, drawing at {}x from now on", self.quarters as f32 / 4.0, quarters / 4);
            self.set_quarters = quarters;
            return self.rescale(memory, quarters);
        }
        self.make_room("Vulkan ran out of memory");
        Ok(())
    }

    /// the surfaces written back and let go of, with their framebuffers and
    /// the copies made from them.
    fn let_go_of<M: GpuMemory>(&mut self, memory: &mut M, old: &[usize]) -> Result<(), String> {
        let dirty = old.iter().copied().filter(|&i| self.surfaces[i].dirty.is_some()).collect();
        self.write_back(memory, dirty)?;
        let mut remap = vec![None; self.surfaces.len()];
        let mut kept = 0;
        for (i, slot) in remap.iter_mut().enumerate() {
            if !old.contains(&i) {
                *slot = Some(kept);
                kept += 1;
            }
        }
        let (mut textures, mut framebuffers) = (Vec::new(), Vec::new());
        let mut ranges = Vec::new();
        for &i in old {
            let s = &self.surfaces[i];
            textures.push(s.texture);
            for (texture, framebuffer) in [s.upright, s.packed].into_iter().flatten() {
                textures.push(texture);
                framebuffers.push(framebuffer);
            }
            ranges.push((s.addr, s.size()));
        }
        let made_from = |t: &DrawnTexture| {
            let size = t.width * t.height * t.format.bytes_per_pixel() as u32;
            ranges.iter().any(|&(addr, len)| t.addr < addr + len && addr < t.addr + size)
        };
        self.copies.retain(|t, &mut (texture, framebuffer, _)| {
            let keep = !made_from(t);
            if !keep {
                textures.push(texture);
                framebuffers.push(framebuffer);
            }
            keep
        });
        self.copied.retain(|t, _| !made_from(t));
        self.over_drawing.retain(|t, _| !made_from(t));
        self.drawn_into = None;
        for ((color, depth), framebuffer) in std::mem::take(&mut self.framebuffers) {
            let (color, depth) = (color.map(|i| remap[i]), depth.map(|i| remap[i]));
            match (color, depth) {
                (Some(None), _) | (_, Some(None)) => framebuffers.push(framebuffer),
                _ => {
                    self.framebuffers.insert((color.flatten(), depth.flatten()), framebuffer);
                }
            }
        }
        let retired_keys: Vec<(u32, u32, u32)> = old.iter().map(|&i| {
            let s = &self.surfaces[i];
            (s.addr, s.width, s.height)
        }).collect();
        let mut i = 0;
        self.surfaces.retain(|_| {
            i += 1;
            remap[i - 1].is_some()
        });
        for key in retired_keys {
            if !self.surfaces.iter().any(|s| (s.addr, s.width, s.height) == key) {
                self.aa_div.remove(&key);
                self.aa_forbidden.remove(&key);
            }
        }
        let gl = self.gl;
        self.worker.post_keeping(move || {
            disturb();
            // SAFETY: on the GL thread, after every draw that used them
            unsafe {
                for framebuffer in framebuffers {
                    delete_framebuffer(&gl, framebuffer);
                }
                for texture in textures {
                    delete_texture(&gl, texture);
                }
            }
        });
        Ok(())
    }

    /// the drawing a texture is read from takes the tiles others have there. in
    /// fast mode only over what it drew itself, for Resident Evil.
    fn take_others<M: GpuMemory>(&mut self, memory: &mut M, texture: &DrawnTexture) -> Result<(), String> {
        let Some((index, row)) = self.texture_source(texture) else { return Ok(()) };
        let s = &self.surfaces[index];
        let Some((first, last)) = s.dirty else { return Ok(()) };
        let (mut from, mut to) = (row, (row + texture.height).min(s.height));
        if crate::fast_with(crate::speedup::CLEARS) {
            (from, to) = (from.max(first), to.min(last));
        }
        if from >= to {
            return Ok(());
        }
        let range = (s.addr + from * s.row_bytes(), s.addr + to * s.row_bytes());
        let mut others = (0..self.surfaces.len()).filter(|&i| i != index && self.surfaces[i].dirty_overlaps(range.0, range.1 - range.0) && !s.over(&self.surfaces[i], range)).peekable();
        if others.peek().is_some() && others.all(|i| self.same_tiles(index, i)) {
            let (addr, size, kind, tiled) = (s.addr, (s.width, s.height), s.kind, s.tiled);
            self.surface_rows(memory, addr, size, kind, tiled, Some((from, to)))?;
        }
        Ok(())
    }

    fn copy_texture<M: GpuMemory>(&mut self, memory: &mut M, texture: &DrawnTexture) -> Result<glow::Texture, String> {
        self.take_others(memory, texture)?;
        if !self.texture_source(texture).is_some_and(|(index, row)| drawn_over(&self.surfaces[index], row, texture.height)) {
            if let Some((pieces, apart)) = self.retiled_sources(texture) {
                self.write_back(memory, apart)?;
                return self.copy_retiled(memory, texture, pieces);
            }
        }
        if self.texture_source(texture).is_none() {
            if let Some((source, lead)) = self.texture_over_drawing(texture) {
                return self.copy_over_drawing(memory, texture, source, lead);
            }
        }
        let (source, row) = self.texture_source(texture).ok_or("the buffer a texture was drawn into is gone")?;
        if matches!(self.surfaces[source].kind, Kind::Depth(_)) {
            self.ensure_uniform_surface(source, true)?;
        }
        let src_q = (self.surfaces[source].qx, self.surfaces[source].qy);
        self.surfaces[source].used = self.flushes;
        let (([color, depth, stencil], empty), (copy, framebuffer)) = self.copy_objects(texture, src_q)?;
        let surface = &self.surfaces[source];
        let stamp = (surface.texture, surface.version, row);
        if self.copied.insert(*texture, stamp) == Some(stamp) {
            return Ok(copy);
        }
        let (kind, image) = (surface.kind, surface.texture);
        let base = (surface.height * src_q.1 / 4) as i32 - 1 - (row * src_q.1 / 4) as i32;
        let (width, height) = ((texture.width * src_q.0 / 4) as i32, (texture.height * src_q.1 / 4) as i32);
        let opaque = matches!(texture.format, ColorFormat::Rgb8 | ColorFormat::Rgb565) as i32;
        let levels = match texture.format {
            ColorFormat::Rgba8 | ColorFormat::Rgb8 => [255.0; 4],
            ColorFormat::Rgb565 => [31.0, 63.0, 31.0, 255.0],
            ColorFormat::Rgb5A1 => [31.0, 31.0, 31.0, 1.0],
            ColorFormat::Rgba4 => [15.0; 4],
        };
        let gl = self.gl;
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let _ = (stencil, empty, framebuffer);
                let l = levels.map(|level| level as i32);
                let groups = ((width as u32).div_ceil(8), (height as u32).div_ceil(8));
                let copied = match kind {
                    Kind::Color(_) => {
                        let values: [(&str, &[i32]); 5] = [("size", &[width, height]), ("base", &[base]), ("opaque", &[opaque]), ("levels_rg", &l[..2]), ("levels_ba", &l[2..])];
                        vk(|vk| vk.dispatch(color, [image, copy], &values, groups, [0, 0, width, height]))
                    }
                    Kind::Depth(bytes) => vk(|vk| vk.dispatch(depth, [image, copy], &[("size", &[width, height]), ("base", &[base]), ("with_stencil", &[(bytes == 4) as i32])], groups, [0, 0, width, height])),
                };
                if let Err(error) = copied {
                    log::error!("Vulkan could not copy a drawn texture, {error}");
                }
                return;
            }
            flush_clears(Some(image));
            disturb();
            // SAFETY: on the GL thread, the copy is the texture's size and
            // only rows of the surface are read
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                // the copy is drawn whole, what it held needn't be loaded
                gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::COLOR_ATTACHMENT0]);
                gl.viewport(0, 0, width, height);
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                gl.disable(glow::DEPTH_TEST);
                gl.disable(glow::STENCIL_TEST);
                gl.disable(glow::CULL_FACE);
                gl.bind_vertex_array(Some(empty));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_sampler(0, None);
                gl.bind_texture(glow::TEXTURE_2D, Some(image));
                gl.color_mask(true, true, true, true);
                match kind {
                    Kind::Color(_) => {
                        gl.use_program(Some(color));
                        gl.uniform_1_i32(gl.get_uniform_location(color, "source").as_ref(), 0);
                        gl.uniform_1_i32(gl.get_uniform_location(color, "base").as_ref(), base);
                        gl.uniform_1_i32(gl.get_uniform_location(color, "opaque").as_ref(), opaque);
                        gl.uniform_4_f32_slice(gl.get_uniform_location(color, "levels").as_ref(), &levels);
                        gl.draw_arrays(glow::TRIANGLES, 0, 3);
                    }
                    Kind::Depth(bytes) => {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::DEPTH_COMPONENT as i32);
                        gl.use_program(Some(depth));
                        gl.uniform_1_i32(gl.get_uniform_location(depth, "depth").as_ref(), 0);
                        gl.uniform_1_i32(gl.get_uniform_location(depth, "base").as_ref(), base);
                        gl.uniform_1_i32(gl.get_uniform_location(depth, "stencil").as_ref(), (bytes == 4) as i32);
                        gl.draw_arrays(glow::TRIANGLES, 0, 3);
                        if bytes == 4 {
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::STENCIL_INDEX as i32);
                            gl.use_program(Some(stencil));
                            gl.uniform_1_i32(gl.get_uniform_location(stencil, "stencil").as_ref(), 0);
                            gl.uniform_1_i32(gl.get_uniform_location(stencil, "base").as_ref(), base);
                            gl.color_mask(true, false, false, false);
                            gl.draw_arrays(glow::TRIANGLES, 0, 3);
                            gl.color_mask(true, true, true, true);
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::DEPTH_COMPONENT as i32);
                        }
                    }
                }
            }
        });
        Ok(copy)
    }

    /// the copy of a texture inside drawings of other widths, their tiles
    /// blitted over from each a run at a time as adopt does, and the rows no
    /// drawing holds uploaded from memory.
    fn copy_retiled<M: GpuMemory>(&mut self, memory: &mut M, texture: &DrawnTexture, pieces: Vec<(Option<usize>, i64, i64, i64)>) -> Result<glow::Texture, String> {
        let (_, (copy, framebuffer)) = self.copy_objects(texture, (self.quarters, self.quarters))?;
        let (width, across) = (texture.width, (texture.width / 8) as i64);
        let row_bytes = (width * 4) as usize;
        let (mut runs, mut rows, mut bytes) = (Vec::with_capacity(pieces.len()), Vec::new(), Vec::new());
        for (index, offset, from, to) in pieces {
            let Some(index) = index else {
                let (first, last) = ((from / across * 8) as u32, (to / across * 8) as u32);
                let start = bytes.len();
                bytes.resize(start + (last - first) as usize * row_bytes, 0);
                memory.read(texture.addr + first * row_bytes as u32, &mut bytes[start..]);
                rows.push((first, last, start));
                continue;
            };
            self.ensure_uniform_surface(index, true)?;
            self.surfaces[index].used = self.flushes;
            let read = self.framebuffer(Some(index), None)?;
            let s = &self.surfaces[index];
            runs.push((read, s.texture, s.version, (s.width / 8) as i64, s.height as i64, offset, from, to));
        }
        let version = runs.iter().fold(0, |hash: u64, run| hash.rotate_left(17) ^ run.2);
        let stamp = (runs[0].1, version, 0x8000_0000 | runs.len() as u32);
        let drawn_again = self.copied.insert(*texture, stamp) != Some(stamp);
        let unchanged = self.over_drawing.get(texture).is_some_and(|before| *before == bytes);
        if !drawn_again && unchanged {
            return Ok(copy);
        }
        // memory's rows the right way up, as the copy is
        let q = self.quarters;
        let decoded: Vec<(u32, u32, Vec<u8>)> = rows
            .iter()
            .map(|&(first, last, start)| {
                let mut out = vec![0u8; (last - first) as usize * row_bytes];
                for y in first..last {
                    for x in 0..width {
                        let at = start + pixel_offset(true, x, y - first, width, 4);
                        let o = ((y - first) * width + x) as usize * 4;
                        out[o..o + 4].copy_from_slice(&ColorFormat::Rgba8.decode(&bytes[at..at + 4]));
                    }
                }
                (first * q / 4, last * q / 4, enlarged(out, width, (q, q)))
            })
            .collect();
        let (width, texture_height) = (width * q / 4, texture.height as i64);
        self.over_drawing.insert(*texture, bytes);
        let (quarters, gl) = (self.quarters as i64, self.gl);
        let up = move |length: i64| (length * quarters / 4) as i32;
        // the drawing upside down, the copy the right way up
        let rects = move |&(_, _, _, other_across, height, offset, from, to): &(glow::Framebuffer, glow::Texture, u64, i64, i64, i64, i64, i64)| -> Vec<[i32; 6]> {
            let run = across.min(other_across);
            let place = |at: i64| {
                let (x, y) = ((at - offset) % other_across * 8, (at - offset) / other_across * 8);
                [up(x), up(height - y - 8), up(at % across * 8), up(at / across * 8), up(run * 8), up(8)]
            };
            (from..to).step_by(run as usize).map(place).collect()
        };
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let mut done = Ok(());
                for run in &runs {
                    done = done.and_then(|_| vk(|vk| vk.flip_rects(run.1, copy, &rects(run))));
                }
                for (first, last, out) in &decoded {
                    done = done.and_then(|_| vk(|vk| vk.upload_to(copy, 0, 0, (0, *first, width, last - first), out)));
                }
                if let Err(error) = done {
                    log::error!("Vulkan could not copy a texture's drawings, {error}");
                }
                return;
            }
            for run in &runs {
                flush_clears(Some(run.1));
            }
            disturb();
            // SAFETY: on the GL thread, every run lies inside both the
            // drawing and the copy, and the rows uploaded inside the copy
            unsafe {
                let size = (width as i32, up(texture_height));
                for run in &runs {
                    let rects = rects(run);
                    if draw_rects(&gl, run.1, framebuffer, size, &rects, true) {
                        continue;
                    }
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(run.0));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(framebuffer));
                    gl.disable(glow::SCISSOR_TEST);
                    gl.color_mask(true, true, true, true);
                    for [x, y, to_x, to_y, wide, high] in rects {
                        rest(&gl);
                        gl.blit_framebuffer(x, y, x + wide, y + high, to_x, to_y + high, to_x + wide, to_y, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                    }
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                if !decoded.is_empty() {
                    gl.bind_texture(glow::TEXTURE_2D, Some(copy));
                    for (first, last, out) in &decoded {
                        rest(&gl);
                        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, *first as i32, width as i32, (last - first) as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(out)));
                    }
                }
            }
        });
        Ok(copy)
    }

    /// the copy of a texture whose first rows are memory and the rest a
    /// drawing: the drawing's rows drawn in on the GPU as copy_texture does,
    /// the rows before them uploaded from memory.
    fn copy_over_drawing<M: GpuMemory>(&mut self, memory: &mut M, texture: &DrawnTexture, source: usize, lead: u32) -> Result<glow::Texture, String> {
        self.ensure_uniform_surface(source, true)?;
        self.surfaces[source].used = self.flushes;
        let (([color, _, _], empty), (copy, framebuffer)) = self.copy_objects(texture, (self.quarters, self.quarters))?;
        let (width, height) = (texture.width, texture.height);
        let bpp = texture.format.bytes_per_pixel();
        let length = (lead * width) as usize * bpp;
        // the memory rows, compared with what they were rather than hashed,
        // which a byte at a time took a fifth of the GPU thread's time
        let unchanged = match (memory.slice(texture.addr, length), self.over_drawing.get(texture)) {
            (Some(now), Some(before)) => now == &before[..],
            (None, Some(before)) => {
                let mut now = vec![0u8; length];
                memory.read(texture.addr, &mut now);
                now == *before
            }
            (_, None) => false,
        };
        let surface = &self.surfaces[source];
        let stamp = (surface.texture, surface.version, u32::MAX - lead);
        let drawn_again = self.copied.insert(*texture, stamp) != Some(stamp);
        if unchanged && !drawn_again {
            return Ok(copy);
        }
        let mut bytes = vec![0u8; length];
        memory.read(texture.addr, &mut bytes);
        let image = surface.texture;
        // the copy's row y is the texture's row y, the drawing's first row
        // the texture's row lead
        let q = self.quarters;
        let base = ((surface.height + lead) * q / 4) as i32 - 1;
        let opaque = matches!(texture.format, ColorFormat::Rgb8 | ColorFormat::Rgb565) as i32;
        let levels = match texture.format {
            ColorFormat::Rgba8 | ColorFormat::Rgb8 => [255.0; 4],
            ColorFormat::Rgb565 => [31.0, 63.0, 31.0, 255.0],
            ColorFormat::Rgb5A1 => [31.0, 31.0, 31.0, 1.0],
            ColorFormat::Rgba4 => [15.0; 4],
        };
        // Vulkan's copy goes over the whole texture, these rows too
        let rows = (!unchanged || vulkan()).then(|| {
            let mut rows = vec![0u8; (lead * width * 4) as usize];
            for y in 0..lead {
                for x in 0..width {
                    let at = pixel_offset(true, x, y, width, bpp as u32);
                    let out = ((y * width + x) * 4) as usize;
                    rows[out..out + 4].copy_from_slice(&texture.format.decode(&bytes[at..at + bpp]));
                }
            }
            enlarged(rows, width, (q, q))
        });
        let [width, height, lead] = [width, height, lead].map(|length| length * q / 4);
        self.over_drawing.insert(*texture, bytes);
        let gl = self.gl;
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let l = levels.map(|level| level as i32);
                let values: [(&str, &[i32]); 5] = [("size", &[width as i32, height as i32]), ("base", &[base]), ("opaque", &[opaque]), ("levels_rg", &l[..2]), ("levels_ba", &l[2..])];
                let done = vk(|vk| vk.dispatch(color, [image, copy], &values, (width.div_ceil(8), height.div_ceil(8)), [0, 0, width as i32, height as i32]));
                let rows = rows.unwrap_or_default();
                if let Err(error) = done.and_then(|_| vk(|vk| vk.upload_to(copy, 0, 0, (0, 0, width, lead), &rows))) {
                    log::error!("Vulkan could not copy a texture over a drawing, {error}");
                }
                return;
            }
            flush_clears(Some(image));
            disturb();
            // SAFETY: on the GL thread, the copy is the texture's size, the
            // drawing's rows are read inside it and the upload covers the
            // rows before them
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.viewport(0, 0, width as i32, height as i32);
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(0, lead as i32, width as i32, (height - lead) as i32);
                gl.disable(glow::BLEND);
                gl.disable(glow::DEPTH_TEST);
                gl.disable(glow::STENCIL_TEST);
                gl.disable(glow::CULL_FACE);
                gl.bind_vertex_array(Some(empty));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_sampler(0, None);
                gl.bind_texture(glow::TEXTURE_2D, Some(image));
                gl.color_mask(true, true, true, true);
                gl.use_program(Some(color));
                gl.uniform_1_i32(gl.get_uniform_location(color, "source").as_ref(), 0);
                gl.uniform_1_i32(gl.get_uniform_location(color, "base").as_ref(), base);
                gl.uniform_1_i32(gl.get_uniform_location(color, "opaque").as_ref(), opaque);
                gl.uniform_4_f32_slice(gl.get_uniform_location(color, "levels").as_ref(), &levels);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.disable(glow::SCISSOR_TEST);
                if let Some(rows) = &rows {
                    gl.bind_texture(glow::TEXTURE_2D, Some(copy));
                    rest(&gl);
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, width as i32, lead as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(rows)));
                }
            }
        });
        Ok(copy)
    }

    /// a texture copy of whole rows of tiles the GPU drew, done there as a
    /// display transfer that keeps the layout and format. false leaves it to
    /// the CPU. widths and skips are in bytes.
    pub(crate) fn texture_copy<M: GpuMemory>(&mut self, memory: &mut M, input: u32, output: u32, size: u32, input_lines: (u32, u32), output_lines: (u32, u32)) -> Result<bool, String> {
        let done = self.texture_copy_on_gpu(memory, input, output, size, input_lines, output_lines)?;
        if !done {
            let details = format!("to {output:08X}, lines of (bytes, skip) {input_lines:?} into {output_lines:?}");
            left_to_cpu("a texture copy", input, size, details, &self.surfaces);
        }
        Ok(done)
    }

    fn texture_copy_on_gpu<M: GpuMemory>(&mut self, memory: &mut M, input: u32, output: u32, size: u32, input_lines: (u32, u32), output_lines: (u32, u32)) -> Result<bool, String> {
        static CPU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // Drawn texture copies set to Memory in the menu leaves these to the
        // CPU too, the way out if one goes wrong
        let cpu = || std::env::var_os("ZAKURO_NO_GPU_TEXTURES").is_some() || crate::switch("ZAKURO_CPU_TEXTURE_COPIES", "texture copies on the CPU");
        if *CPU.get_or_init(cpu) {
            return Ok(false);
        }
        if size == 0 {
            return Ok(false);
        }
        let Some((addr, width, column, copy, output_width, format)) = self.surfaces.iter().find_map(|s| {
            let Kind::Color(format) = s.kind else { return None };
            if !s.tiled || s.dirty.is_none() {
                return None;
            }
            let bpp = s.kind.bytes();
            let (tile, tile_row) = (64 * bpp, 8 * s.row_bytes());
            let offset = input.checked_sub(s.addr)?;
            if offset >= s.size() || !offset.is_multiple_of(tile) {
                return None;
            }
            // a line of the input is whole rows of tiles, or the same few
            // tiles of each row of tiles, part of the picture's width
            let line = match input_lines {
                (0, _) | (_, 0) => tile_row,
                (bytes, skip) if bytes + skip == tile_row => bytes,
                _ => return None,
            };
            // whole rows of tiles can run on past the drawing into memory,
            // as Federation Force copies 64 rows out of 56
            if offset + size > s.size() && line != tile_row {
                return None;
            }
            let start = offset % tile_row;
            if !line.is_multiple_of(tile) || !size.is_multiple_of(line) || start + line > tile_row || (line == tile_row && start != 0) {
                return None;
            }
            let (row, column) = (offset / tile_row * 8, start / tile * 8);
            // the output one run of bytes, a texture just as wide, or lines
            // as long as the input's with whole tiles between them, the
            // left of a wider texture's rows of tiles
            let output_width = match output_lines {
                (0, _) | (_, 0) => line / bpp / 8,
                (bytes, skip) if bytes == line && skip.is_multiple_of(tile) => (bytes + skip) / bpp / 8,
                _ => return None,
            };
            Some((s.addr + row / 8 * tile_row, s.width, column, (line / bpp / 8, size / line * 8), output_width, format))
        }) else {
            if self.texture_copy_depth_tiles(memory, input, output, size, input_lines, output_lines)? || self.texture_copy_linear(memory, input, output, size, input_lines, output_lines)? {
                return Ok(true);
            }
            return Ok(self.copy_into_drawing(memory, input, output, size, input_lines, output_lines));
        };
        let transfer = Transfer {
            input: addr,
            output,
            input_width: width,
            input_height: copy.1,
            output_width,
            output_height: copy.1,
            copy,
            scale: (1, 1),
            flip: false,
            input_linear: false,
            output_tiled: true,
            input_format: format,
            output_format: format,
            column,
            target_column: 0,
        };
        self.display_transfer_on_gpu(memory, &transfer)
    }

    /// a texture copy of rows from one linear picture into another, as Luigi's
    /// Mansion 2 puts its screens together (#121).
    fn texture_copy_linear<M: GpuMemory>(&mut self, memory: &mut M, input: u32, output: u32, size: u32, input_lines: (u32, u32), output_lines: (u32, u32)) -> Result<bool, String> {
        // no width on either side is one run on both, as copy_lines has it
        let (input_lines, output_lines) = if input_lines.0 == 0 || output_lines.0 == 0 { ((0, 0), (0, 0)) } else { (input_lines, output_lines) };
        let Some((addr, (width, height), format, row, column, line)) = self.surfaces.iter().find_map(|s| {
            let Kind::Color(format) = s.kind else { return None };
            let (bpp, stride) = (s.kind.bytes(), s.row_bytes());
            let line = match input_lines {
                (0, _) | (_, 0) => stride,
                (bytes, skip) if bytes + skip == stride => bytes,
                _ => return None,
            };
            let offset = input.checked_sub(s.addr)?;
            let (row, start) = (offset / stride, offset % stride);
            let whole = start.is_multiple_of(bpp) && line.is_multiple_of(bpp) && size.is_multiple_of(line) && start + line <= stride;
            (!s.tiled && whole && row + size / line <= s.height && drawn_over(s, row, size / line)).then_some((s.addr, (s.width, s.height), format, row, start / bpp, line))
        }) else {
            return Ok(false);
        };
        let (kind, lines) = (Kind::Color(format), size / line);
        let bpp = kind.bytes();
        let stride = match output_lines {
            (0, _) | (_, 0) => line,
            (bytes, skip) if bytes == line => bytes + skip,
            _ => return Ok(false),
        };
        if !stride.is_multiple_of(bpp) {
            return Ok(false);
        }
        // the picture it goes into, else one starting where its buffer should:
        // in VRAM the 0x80 bytes drawings there start on
        let known = self.surfaces.iter().find_map(|s| {
            let offset = output.checked_sub(s.addr)?;
            let fits = !s.tiled && s.kind == kind && s.row_bytes() == stride && (offset % stride).is_multiple_of(bpp) && offset % stride + line <= stride && offset / stride + lines <= s.height;
            fits.then_some((s.addr, s.height))
        });
        let (base, target_height) = known.unwrap_or_else(|| {
            let start = if (0x1F00_0000..0x1F60_0000).contains(&output) { output % 0x80 } else { 0 };
            (if start.is_multiple_of(bpp) && start + line <= stride { output - start } else { output }, lines)
        });
        let offset = output - base;
        // between whole scales a part's edges have to fall on pixels
        let edges = [row, lines, column, line / bpp, offset / stride, offset % stride / bpp, height, target_height];
        if edges.iter().any(|edge| !(edge * self.quarters).is_multiple_of(4)) {
            return Ok(false);
        }
        let end = |addr: u32, size: u32| addr as u64 + size as u64;
        if (addr as u64) < end(base, target_height * stride) && (base as u64) < end(addr, width * height * bpp) {
            return Ok(false);
        }
        self.current()?;
        let (source, target) = loop {
            let source = self.surface_rows(memory, addr, (width, height), kind, false, Some((row, row + lines)))?;
            let target = self.surface_rows(memory, base, (stride / bpp, target_height), kind, false, None)?;
            if self.surfaces[source].checked && self.surfaces[target].checked {
                break (source, target);
            }
        };
        self.pictures += 1;
        let transfer = Transfer {
            input: addr,
            output: base,
            input_width: width,
            input_height: height,
            output_width: stride / bpp,
            output_height: target_height,
            copy: (line / bpp, lines),
            scale: (1, 1),
            flip: false,
            input_linear: true,
            output_tiled: false,
            input_format: format,
            output_format: format,
            column,
            target_column: offset % stride / bpp,
        };
        let src_q = (self.surfaces[source].qx, self.surfaces[source].qy);
        let source = (self.surfaces[source].texture, height, row, offset / stride, lines);
        self.run_transfer(&transfer, vec![source], target, src_q)?;
        Ok(true)
    }

    /// a few tiles of a drawn depth buffer copied out, as MK7 looks at the
    /// depth where the sun is for its lens flare: only those tiles read back,
    /// not the whole buffer.
    fn texture_copy_depth_tiles<M: GpuMemory>(&mut self, memory: &mut M, input: u32, output: u32, size: u32, input_lines: (u32, u32), output_lines: (u32, u32)) -> Result<bool, String> {
        let contiguous = |lines: (u32, u32)| lines.0 == 0 || lines.1 == 0;
        if size == 0 || size > 4096 || !contiguous(input_lines) || !contiguous(output_lines) || self.surfaces.iter().any(|s| s.dirty_overlaps(output, size)) {
            return Ok(false);
        }
        let Some((index, sample, tile, tiles, col, row)) = self.surfaces.iter().enumerate().find_map(|(index, s)| {
            let Kind::Depth(sample) = s.kind else { return None };
            if !s.tiled || s.width % 8 != 0 || s.height % 8 != 0 {
                return None;
            }
            let (first, last) = s.dirty?;
            let (tile, tile_row) = (64 * sample, 8 * s.row_bytes());
            let offset = input.checked_sub(s.addr)?;
            if offset + size > s.size() || !offset.is_multiple_of(tile) || !size.is_multiple_of(tile) || offset % tile_row + size > tile_row {
                return None;
            }
            let row = offset / tile_row * 8;
            if row < first || row + 8 > last {
                return None;
            }
            let at = offset as usize..(offset + size) as usize;
            if s.shadow.len() == s.size() as usize && memory.slice(input, size as usize).is_some_and(|now| now != &s.shadow[at]) {
                return None;
            }
            Some((index, sample, tile, size / tile, offset % tile_row / tile * 8, row))
        }) else {
            return Ok(false);
        };
        if !self.worker.here() {
            let worker = self.worker.clone();
            return worker.run(|| self.texture_copy_depth_tiles(memory, input, output, size, input_lines, output_lines));
        }
        let _timed = timed(4);
        self.current()?;
        let (width, gl_y) = (tiles * 8, self.surfaces[index].height - (row + 8));
        // SAFETY: on the GL thread
        let native = if self.scaled() { Some(unsafe { self.through_native(index, false, &[(gl_y, 8)])? }.0) } else { None };
        let data = match () {
            #[cfg(feature = "vulkan")]
            () if vulkan() => vk(|vk| vk.read_depth_rect(native.unwrap_or(self.surfaces[index].texture), (col, gl_y, width, 8)))?,
            () => {
                let mut data = vec![0u8; (width * 8 * 4) as usize];
                self.read_depth(index, native, (col as i32, gl_y as i32, width as i32, 8), &mut data)?;
                data
            }
        };
        let mut bytes = vec![0u8; size as usize];
        for t in 0..tiles {
            for y in 0..8 {
                for x in 0..8 {
                    let at = (((7 - y) * width + t * 8 + x) * 4) as usize;
                    let out = (t * tile + morton_offset(x, y, 8, sample)) as usize;
                    let d24 = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], 0]);
                    match sample {
                        2 => {
                            let d16 = ((d24 as u64 * 0xFFFF + 0x7F_FFFF) / 0xFF_FFFF) as u16;
                            bytes[out..out + 2].copy_from_slice(&d16.to_le_bytes());
                        }
                        3 => bytes[out..out + 3].copy_from_slice(&d24.to_le_bytes()[..3]),
                        _ => bytes[out..out + 4].copy_from_slice(&(d24 | (data[at + 3] as u32) << 24).to_le_bytes()),
                    }
                }
            }
        }
        memory.write(output, &bytes);
        self.surfaces.iter_mut().filter(|s| s.overlaps(output, size)).for_each(|s| s.checked = false);
        self.surfaces[index].used = self.flushes;
        Ok(true)
    }

    /// a copy from memory nothing drew into part of a drawing, Federation
    /// Force's strip beside its 240 wide picture: done in memory, and the
    /// tiles it wrote go up into the drawing instead of reading it back.
    fn copy_into_drawing<M: GpuMemory>(&mut self, memory: &mut M, input: u32, output: u32, size: u32, input_lines: (u32, u32), output_lines: (u32, u32)) -> bool {
        let span = |lines| crate::copy_span(size, lines);
        if self.surfaces.iter().any(|s| s.dirty_overlaps(input, span(input_lines))) {
            return false;
        }
        let drawn = (0..self.surfaces.len()).filter(|&i| self.surfaces[i].dirty_overlaps(output, span(output_lines)));
        let (colours, depths): (Vec<usize>, Vec<usize>) = drawn.partition(|&i| matches!(self.surfaces[i].kind, Kind::Color(_)));
        let &[index] = &colours[..] else { return false };
        let s = &self.surfaces[index];
        let Kind::Color(format) = s.kind else { return false };
        let bpp = s.kind.bytes();
        let (tile, tile_row) = (64 * bpp, 8 * s.row_bytes());
        let line = match output_lines {
            (0, _) | (_, 0) => tile_row,
            (bytes, skip) if bytes + skip == tile_row => bytes,
            _ => return false,
        };
        let Some(offset) = output.checked_sub(s.addr) else { return false };
        let start = offset % tile_row;
        let (qx, qy) = (s.qx, s.qy);
        if !s.tiled || !offset.is_multiple_of(tile) || !line.is_multiple_of(tile) || !size.is_multiple_of(line) || start + line > tile_row || offset - start + size / line * tile_row > s.size() {
            return false;
        }
        // the scene's depth, which the picture beside the strip is drawn over
        if !self.drop_gone(memory, index, depths).is_empty() {
            return false;
        }
        let s = &self.surfaces[index];
        crate::copy_lines(memory, input, output, size, input_lines, output_lines);
        let (first, count, column, across) = (offset / tile_row * 8, size / line * 8, start / tile * 8, line / bpp / 8);
        let (addr, width, height, texture) = (s.addr, s.width, s.height, s.texture);
        let mut bytes = vec![0u8; (count / 8 * tile_row) as usize];
        memory.read(addr + first / 8 * tile_row, &mut bytes);
        let mut staging = vec![0u8; (across * count * 4) as usize];
        for y in 0..count {
            for x in 0..across {
                let at = pixel_offset(true, column + x, y, width, bpp);
                let out = (((count - 1 - y) * across + x) * 4) as usize;
                staging[out..out + 4].copy_from_slice(&format.decode(&bytes[at..at + bpp as usize]));
            }
        }
        let s = &mut self.surfaces[index];
        if s.shadow.len() == s.size() as usize {
            for row in 0..count / 8 {
                let at = (row * tile_row + start) as usize;
                let to = (first / 8 * tile_row) as usize + at;
                s.shadow[to..to + line as usize].copy_from_slice(&bytes[at..at + line as usize]);
            }
        }
        (s.picture, s.version, s.uniform_clear, s.border_clear) = (None, next_version(), None, None);
        for (_, o) in self.surfaces.iter_mut().enumerate().filter(|(i, o)| *i != index && o.overlaps(output, span(output_lines))) {
            o.checked = false;
        }
        let (gl, top) = (self.gl, ((height - first - count) * qy / 4) as i32);
        let staging = enlarged(staging, across, (qx, qy));
        let (column, across, count) = (column * qx / 4, across * qx / 4, count * qy / 4);
        self.worker.post_keeping(move || {
            flush_clears(Some(texture));
            #[cfg(feature = "vulkan")]
            if vulkan() {
                if let Err(error) = vk(|vk| vk.upload_to(texture, 0, 0, (column, top as u32, across, count), &staging)) {
                    log::error!("Vulkan could not upload a copy into a drawing, {error}");
                }
                return;
            }
            disturb();
            // SAFETY: on the GL thread, the rows and columns are inside the texture
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                rest(&gl);
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, column as i32, top, across as i32, count as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&staging)));
            }
        });
        true
    }

    pub(crate) fn display_transfer<M: GpuMemory>(&mut self, memory: &mut M, transfer: &Transfer) -> Result<bool, String> {
        let done = self.display_transfer_on_gpu(memory, transfer)?;
        if !done {
            let t = transfer;
            let len = t.input_width * t.input_height * Kind::Color(t.input_format).bytes();
            let details = format!(
                "{}x{} {:?} {} to {:08X} {}x{} {:?} {}, copying {:?} scaled {:?}{}",
                t.input_width,
                t.input_height,
                t.input_format,
                if t.input_linear { "linear" } else { "tiled" },
                t.output,
                t.output_width,
                t.output_height,
                t.output_format,
                if t.output_tiled { "tiled" } else { "linear" },
                t.copy,
                t.scale,
                if t.flip { " flipped" } else { "" }
            );
            left_to_cpu("a display transfer", t.input, len, details, &self.surfaces);
        }
        Ok(done)
    }

    fn display_transfer_on_gpu<M: GpuMemory>(&mut self, memory: &mut M, transfer: &Transfer) -> Result<bool, String> {
        let _timed = timed(0);
        self.pictures += 1;
        let t = transfer;
        let input_kind = Kind::Color(t.input_format);
        let output_kind = Kind::Color(t.output_format);
        static CPU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // flipped, an input shorter than the output fills the output's last
        // rows, which the CPU puts where they go
        let short = t.flip && t.copy.1 < t.output_height;
        if t.copy.0 == 0 || t.copy.1 == 0 || short || *CPU.get_or_init(|| crate::switch("ZAKURO_CPU_TRANSFERS", "display transfers on the CPU")) {
            return Ok(false);
        }
        // the input rows read, from the first
        let rows = t.copy.1 * t.scale.1;
        // a linear input is a picture an earlier transfer left linear, as
        // Paper Mario's, read the same way, row by row rather than eight
        let tiled = !t.input_linear;
        let step = if tiled { 8 } else { 1 };
        let tile_rows = step * t.input_width * input_kind.bytes();
        let row_in = |s: &Surface| {
            let offset = t.input.checked_sub(s.addr).filter(|offset| offset % tile_rows == 0)? / tile_rows * step;
            (offset + rows <= s.height).then_some(offset)
        };
        let output_len = t.output_width * t.output_height * output_kind.bytes();
        let Some((addr, input_size, row, drawn_under)) = self
            .surfaces
            .iter()
            .filter(|s| s.kind == input_kind && s.tiled == tiled && s.width == t.input_width)
            .filter_map(|s| Some((s, row_in(s)?)))
            .max_by_key(|(s, _)| (s.dirty.is_some(), s.height))
            .map(|(s, row)| (s.addr, (s.width, s.height), row, s.dirty_overlaps(t.output, output_len)))
        else {
            return Ok(self.transfer_depth(memory, t)? || self.transfer_below_memory(memory, t)?);
        };
        let input_end = addr as u64 + (input_size.0 * input_size.1 * input_kind.bytes()) as u64;
        let output_end = t.output as u64 + output_len as u64;
        // a tiled output wider than the copy has its last row of tiles' end
        // left as it was, which may be the input's start: Yo-kai Watch 2
        // copies its 240 wide top screen into a texture 256 wide just before it
        let gap = if t.output_tiled && t.copy.0 < t.output_width && t.copy.1 == t.output_height { ((t.output_width - t.copy.0) * 8 * output_kind.bytes()) as u64 } else { 0 };
        // or the output takes rows of the drawing nothing drew and the copy
        // doesn't read, as RE:R and MH3U put their bottom screen just
        // before the rows of the drawing they copy to it
        let read = (addr as u64 + (row / step * tile_rows) as u64, addr as u64 + ((row + rows).div_ceil(step) * tile_rows) as u64);
        let beside = !drawn_under && (read.1 <= t.output as u64 || output_end <= read.0);
        if !beside && (addr as u64) < output_end - gap && (t.output as u64) < input_end {
            return Ok(false);
        }
        let tail = (!beside && (addr as u64) < output_end && (t.output as u64) < input_end).then_some(gap as u32);
        // into the taller drawing already there, as Federation Force copies 400
        // rows into its 416, rather than one of its own it would take after
        let height = if t.output_tiled && tail.is_none() { self.taller(t.output, output_kind, t.output_width, t.output_height) } else { t.output_height };
        // from rows of a drawing to others of the same one: it can't be read
        // while it's drawn into
        if (addr, input_size, input_kind, tiled) == (t.output, (t.output_width, height), output_kind, t.output_tiled) {
            return Ok(false);
        }
        self.current()?;
        let (source, target) = loop {
            let source = self.surface_rows(memory, addr, input_size, input_kind, tiled, Some((row, row + rows)))?;
            if tail.is_none() && t.target_column == 0 && crate::fast_with(crate::speedup::CLEARS) && t.copy == (t.output_width, t.output_height) {
                self.takes_rows(t.output, (t.output_width, height), output_kind, t.output_tiled, (0, t.output_height), true);
            }
            let rows = (0, t.output_height - if tail.is_some() { 8 } else { 0 });
            let target = self.surface_rows(memory, t.output, (t.output_width, height), output_kind, t.output_tiled, Some(rows))?;
            if let Some(gap) = tail {
                self.surfaces[target].tail_gap = gap;
            }
            if self.surfaces[source].checked && self.surfaces[target].checked {
                break (source, target);
            }
        };
        self.ensure_uniform_surface(target, false)?;
        let mut src_q = (self.surfaces[source].qx, self.surfaces[source].qy);
        let dst_q = (self.surfaces[target].qx, self.surfaces[target].qy);
        if !(t.scale.0 * src_q.0).is_multiple_of(dst_q.0) || !(t.scale.1 * src_q.1).is_multiple_of(dst_q.1) || (t.scale == (1, 1) && src_q != dst_q) {
            self.ensure_uniform_surface(source, true)?;
            src_q = (self.quarters, self.quarters);
        }
        if (t.scale.0 > 1 || t.scale.1 > 1)
            && tiled
            && matches!(input_kind, Kind::Color(_))
            && t.column == 0
            && t.copy.0 * t.scale.0 <= input_size.0
            && t.copy.0 * t.scale.0 * 2 >= input_size.0
            && input_size.0 % 8 == 0
            && input_size.1 % 8 == 0
        {
            let key = (addr, input_size.0, input_size.1);
            if !self.aa_forbidden.contains(&key) {
                match self.aa_div.get(&key).copied() {
                    Some(prev) if prev != t.scale => {
                        self.aa_div.remove(&key);
                        self.aa_forbidden.insert(key);
                        self.ensure_uniform_surface(source, true)?;
                        src_q = (self.quarters, self.quarters);
                    }
                    None => {
                        if self.aa_div.len() >= 256 { self.aa_div.clear(); }
                        self.aa_div.insert(key, t.scale);
                    }
                    _ => {}
                }
            }
        }
        let source = &self.surfaces[source];
        self.run_transfer(t, vec![(source.texture, source.height, row, 0, t.copy.1)], target, src_q)?;
        Ok(true)
    }

    /// a drawn depth buffer sent on as the colours its bytes make, as Ace
    /// Combat sends its own to linear memory four times a picture: from the
    /// copy a texture over it gets, which is the right way up.
    fn transfer_depth<M: GpuMemory>(&mut self, memory: &mut M, t: &Transfer) -> Result<bool, String> {
        let rows = t.copy.1 * t.scale.1;
        let texture = DrawnTexture { addr: t.input, width: t.input_width, height: rows, format: t.input_format };
        if t.input_linear || t.column != 0 || !crate::exact_with(crate::speedup::TILES) {
            return Ok(false);
        }
        let Some((source, row)) = self.texture_source(&texture) else { return Ok(false) };
        let s = &self.surfaces[source];
        let (addr, size, kind, len) = (s.addr, (s.width, s.height), s.kind, s.size());
        let output_len = t.output_width * t.output_height * Kind::Color(t.output_format).bytes();
        if !matches!(kind, Kind::Depth(_)) || !drawn_over(s, row, rows) || (addr < t.output.saturating_add(output_len) && t.output < addr + len) {
            return Ok(false);
        }
        self.current()?;
        let target = loop {
            let source = self.surface_rows(memory, addr, size, kind, true, Some((row, row + rows)))?;
            let target = self.surface_rows(memory, t.output, (t.output_width, t.output_height), Kind::Color(t.output_format), t.output_tiled, None)?;
            if self.surfaces[source].checked && self.surfaces[target].checked {
                break target;
            }
        };
        let copy = self.copy_texture(memory, &texture)?;
        self.ensure_uniform_surface(target, true)?;
        self.run_transfer(&Transfer { flip: !t.flip, ..t.clone() }, vec![(copy, rows, 0, 0, t.copy.1)], target, (self.quarters, self.quarters))?;
        Ok(true)
    }

    /// the transfer into a surface, from each part's texture, how many rows
    /// it has, the first one read, and the output rows it fills, from and
    /// how many.
    fn run_transfer(&mut self, t: &Transfer, parts: Vec<(glow::Texture, u32, u32, u32, u32)>, target: usize, src_q: (u32, u32)) -> Result<(), String> {
        let dst_q = (self.surfaces[target].qx, self.surfaces[target].qy);
        let eff_sx = t.scale.0 * src_q.0 / dst_q.0;
        let eff_sy = t.scale.1 * src_q.1 / dst_q.1;
        let key = if vulkan() { Default::default() } else { ((eff_sx, eff_sy), format_index(t.input_format), format_index(t.output_format)) };
        let program = match self.transfers.get(&key) {
            Some(&program) => program,
            None => {
                let worker = self.worker.clone();
                let program = worker.run(|| if vulkan() { self.compute(TRANSFER_SOURCE) } else { {
                    let (vertex, fragment) = transfer_sources(key);
                    self.graphics(vertex, &fragment)
                } })?;
                self.transfers.insert(key, program);
                program
            }
        };
        let gl = self.gl;
        let (t, t_height) = (t.clone(), t.output_height);
        let rows = t.copy.1 * t.scale.1;
        let (target_texture, height, width) = (self.surfaces[target].texture, self.surfaces[target].height, self.surfaces[target].width);
        let framebuffer = if vulkan() { None } else { Some(self.framebuffer(Some(target), None)?) };
        let placed = if vulkan() { None } else { placed(key) };
        let between = match placed {
            Some(true) => Some(self.sampler(true, Wrap::ClampToEdge, Wrap::ClampToEdge, Lod::default(), false)?),
            _ => None,
        };
        // in the surfaces' pixels: the copy, the rows, and where it reads
        let up_sx = move |length: u32| length * src_q.0 / 4;
        let up_sy = move |length: u32| length * src_q.1 / 4;
        let up_dx = move |length: u32| length * dst_q.0 / 4;
        let up_dy = move |length: u32| length * dst_q.1 / 4;
        self.worker.post_keeping(move || {
            for (source, source_height, source_row, target_row, count) in parts {
                if count == 0 {
                    continue;
                }
                let area = [up_dx(t.target_column) as i32, (up_dy(height) - up_dy(target_row) - up_dy(count)) as i32, up_dx(t.copy.0) as i32, up_dy(count) as i32];
                let pairs = [("size", [up_dx(t.copy.0) as i32, up_dy(count) as i32]), ("scale", [eff_sx as i32, eff_sy as i32])];
                let values = [
                    // a flip turns the rows read over, not the whole input
                    ("input_height", up_sy(rows) as i32),
                    ("output_height", up_dy(height) as i32),
                    ("flip", t.flip as i32),
                    ("input_format", format_index(t.input_format)),
                    ("output_format", format_index(t.output_format)),
                    ("source_row", up_sy(source_row) as i32),
                    ("source_column", up_sx(t.column) as i32),
                    ("target_column", up_dx(t.target_column) as i32),
                    ("target_row", up_dy(target_row) as i32),
                    ("source_height", up_sy(source_height) as i32),
                ];
                #[cfg(feature = "vulkan")]
                if vulkan() {
                    let values: Vec<(&str, &[i32])> = pairs.iter().map(|(name, pair)| (*name, &pair[..])).chain(values.iter().map(|(name, value)| (*name, std::slice::from_ref(value)))).collect();
                    let groups = (up_dx(t.copy.0).div_ceil(8), up_dy(count).div_ceil(8));
                    if let Err(error) = vk(|vk| vk.dispatch(program, [source, target_texture], &values, groups, area)) {
                        log::error!("Vulkan could not run a display transfer, {error}");
                    }
                    continue;
                }
                flush_clears(Some(source));
                flush_clears(Some(target_texture));
                disturb();
                // SAFETY: on the GL thread, the framebuffer is the target's
                // and the area stays inside it
                unsafe {
                    let whole = area == [0, 0, up_dx(width) as i32, up_dy(height) as i32];
                    pixels_into(&gl, program, source, framebuffer, area, whole);
                    if placed.is_some() {
                        gl.bind_sampler(0, between);
                        // the lowest row written comes from here, and up or,
                        // flipped, down from it
                        let (across, down) = (area[2] * eff_sx as i32, area[3] * eff_sy as i32);
                        let (below, up) = match t.flip {
                            true => (down - up_sy(rows) as i32, -down),
                            false => (-down, down),
                        };
                        let first = up_sy(source_height) as i32 - up_sy(source_row) as i32 + below;
                        gl.uniform_4_i32(gl.get_uniform_location(program, "from").as_ref(), up_sx(t.column) as i32, first, across, up);
                        gl.draw_arrays(glow::TRIANGLES, 0, 3);
                        continue;
                    }
                    for (name, [x, y]) in pairs {
                        gl.uniform_2_i32(gl.get_uniform_location(program, name).as_ref(), x, y);
                    }
                    for (name, value) in values {
                        gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), value);
                    }
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
        });
        let target = &mut self.surfaces[target];
        target.drew((0, t_height));
        target.screen_batch += 1;
        // a screen's goes to the GPU with the panel's picture
        if !vulkan() || t.output_tiled {
            self.send_batch();
        }
        self.batch_over();
        Ok(())
    }

    /// a display transfer whose input is part drawing, part rows nothing drew,
    /// as Fire Emblem Awakening and Metroid Samus Returns shrink their
    /// pictures: each goes through it on the GPU, into its part of the output.
    fn transfer_below_memory<M: GpuMemory>(&mut self, memory: &mut M, t: &Transfer) -> Result<bool, String> {
        if t.flip || t.input_linear || t.column != 0 {
            return Ok(false);
        }
        let (input_kind, output_kind) = (Kind::Color(t.input_format), Kind::Color(t.output_format));
        let tile_rows = 8 * t.input_width * input_kind.bytes();
        let rows = t.copy.1 * t.scale.1;
        // the drawing, its size, and the rows of memory before or after it
        let Some((addr, size, lead, before)) = self.surfaces.iter().find_map(|s| {
            if s.kind != input_kind || !s.tiled || s.width != t.input_width || s.dirty.is_none() {
                return None;
            }
            match s.addr.checked_sub(t.input).filter(|&offset| offset % tile_rows == 0) {
                Some(0) => (s.height < rows && s.height % 8 == 0 && s.height.is_multiple_of(t.scale.1)).then_some((s.addr, (s.width, s.height), rows - s.height, false)),
                Some(offset) => {
                    let lead = offset / tile_rows * 8;
                    (lead < rows && lead.is_multiple_of(t.scale.1) && rows <= lead + s.height).then_some((s.addr, (s.width, s.height), lead, true))
                }
                None => None,
            }
        }) else {
            return Ok(false);
        };
        // the rows of memory come as they are, which another drawing there
        // would make a read back again
        let rest = if before { t.input } else { addr + size.1 / 8 * tile_rows };
        if self.surfaces.iter().any(|s| s.dirty_overlaps(rest, lead / 8 * tile_rows)) {
            return Ok(false);
        }
        let input_end = (t.input as u64 + (rows.div_ceil(8) * tile_rows) as u64).max(addr as u64 + (size.0 * size.1 * input_kind.bytes()) as u64);
        let output_end = t.output as u64 + (t.output_width * t.output_height * output_kind.bytes()) as u64;
        if (t.input as u64) < output_end && (t.output as u64) < input_end {
            return Ok(false);
        }
        self.current()?;
        let (memory_rows, drawing, target) = loop {
            let memory_rows = self.surface_rows(memory, rest, (t.input_width, lead), input_kind, true, None)?;
            let drawing = self.surface_rows(memory, addr, size, input_kind, true, None)?;
            let target = self.surface_rows(memory, t.output, (t.output_width, t.output_height), output_kind, t.output_tiled, None)?;
            if [memory_rows, drawing, target].iter().all(|&i| self.surfaces[i].checked) {
                break (memory_rows, drawing, target);
            }
        };
        self.ensure_uniform_surface(memory_rows, true)?;
        self.ensure_uniform_surface(drawing, true)?;
        self.ensure_uniform_surface(target, true)?;
        let (memory_rows, drawing) = ((self.surfaces[memory_rows].texture, lead), (self.surfaces[drawing].texture, size.1));
        let [(a, a_height), (b, b_height)] = if before { [memory_rows, drawing] } else { [drawing, memory_rows] };
        let split = a_height / t.scale.1;
        self.run_transfer(t, vec![(a, a_height, 0, 0, split), (b, b_height, 0, split, t.copy.1 - split)], target, (self.quarters, self.quarters))?;
        Ok(true)
    }

    fn reinterpret_program(&self) -> Result<glow::Program, String> {
        match vulkan() {
            true => self.compute(REINTERPRET_SOURCE),
            false => self.graphics(PACK_VERTEX_SOURCE, &drawn(REINTERPRET_SOURCE, REINTERPRET_AT)),
        }
    }

    fn compute(&self, source: &str) -> Result<glow::Program, String> {
        #[cfg(feature = "vulkan")]
        if vulkan() {
            return vk(|vk| vk.compute(source));
        }
        let gl = &self.gl;
        let _compiling = compiler_lock();
        let _watched = Watched;
        at_compiler([source, ""]);
        // SAFETY: the context is current, the shader is deleted once linked
        unsafe {
            let program = gl.create_program()?;
            let shader = gl.create_shader(glow::COMPUTE_SHADER)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let error = format!("could not compile a compute shader, {}", gl.get_shader_info_log(shader));
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(error);
            }
            gl.attach_shader(program, shader);
            gl.link_program(program);
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
            if !gl.get_program_link_status(program) {
                let error = format!("could not link a compute program, {}", gl.get_program_info_log(program));
                gl.delete_program(program);
                return Err(error);
            }
            Ok(program)
        }
    }

    pub(crate) fn screen(&mut self, addr: u32, (width, height): (u32, u32), stride: u32, format: ColorFormat, guest: &[u8]) -> Option<ScreenRef> {
        let row_bytes = stride * Kind::Color(format).bytes();
        let found = self.surfaces.iter().position(|s| {
            s.kind == Kind::Color(format)
                && !s.tiled
                && s.width == stride
                && stride >= width
                && addr >= s.addr
                && (addr - s.addr).is_multiple_of(row_bytes)
                && (addr - s.addr) / row_bytes + height <= s.height
                && s.screen_batch > 0
        })?;
        let s = &self.surfaces[found];
        let first = (addr - s.addr) / row_bytes;
        let shown = s.shadow.get((first * row_bytes) as usize..((first + height) * row_bytes) as usize);
        if s.dirty.is_none() && (s.stale || !shown.is_some_and(|shown| same(guest, shown, addr))) {
            return None;
        }
        Some(ScreenRef { addr: s.addr, size: (s.width, s.height), format, batch: s.screen_batch, rows: (first, height), columns: width })
    }

    pub(crate) fn picture(&mut self, screen: ScreenRef) -> Result<Option<Picture>, String> {
        if !self.worker.here() {
            let worker = self.worker.clone();
            wait_from("picture");
            return worker.run_keeping(|| self.picture(screen));
        }
        let _timed = timed(1);
        let (width, height) = screen.size;
        let Some(index) = self.surfaces.iter().position(|s| {
            s.addr == screen.addr && s.width == width && s.height == height && s.kind == Kind::Color(screen.format) && !s.tiled
        }) else {
            return Ok(None);
        };
        if let Some((batch, image)) = &self.surfaces[index].picture {
            if *batch == screen.batch {
                return Ok(Some((crop(image.clone(), screen), 1)));
            }
        }
        if self.surfaces[index].screen_batch != screen.batch {
            return Ok(None);
        }
        // the screen's clear only, the others wait for their draws
        flush_clears(Some(self.surfaces[index].texture));
        #[cfg(feature = "vulkan")]
        if vulkan() {
            // drawn bigger, it comes down to the console's size first
            let texture = match self.scaled() {
                // SAFETY: on the GL thread
                true => unsafe { self.through_native(index, false, &[(0, height)])? }.0,
                false => self.surfaces[index].texture,
            };
            let surface = &mut self.surfaces[index];
            let data = vk(|vk| vk.read(texture, 4))?;
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            for (r, row) in pixels.chunks_exact_mut(height as usize * 4).enumerate() {
                for (c, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let at = ((height as usize - 1 - c) * width as usize + width as usize - 1 - r) * 4;
                    pixel.copy_from_slice(&data[at..at + 4]);
                }
            }
            let image = Arc::new(pixels);
            surface.picture = Some((screen.batch, image.clone()));
            return Ok(Some((crop(image, screen), 1)));
        }
        self.current()?;
        let program = match self.upright {
            Some(program) => program,
            None => {
                let program = self.compute(UPRIGHT_SOURCE)?;
                self.upright = Some(program);
                program
            }
        };
        let (up_width, up_height) = (height, width);
        let quarters = self.quarters;
        disturb();
        let gl = &self.gl;
        let surface = &mut self.surfaces[index];
        let mut pixels = vec![0u8; (up_width * up_height * 4) as usize];
        // SAFETY: the context is current, the upright texture is made the
        // size the dispatch and the read cover
        unsafe {
            let (texture, framebuffer) = match surface.upright {
                Some(made) => made,
                None => {
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, up_width as i32, up_height as i32);
                    let framebuffer = gl.create_framebuffer()?;
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                    surface.upright = Some((texture, framebuffer));
                    (texture, framebuffer)
                }
            };
            gl.use_program(Some(program));
            gl.uniform_2_i32(gl.get_uniform_location(program, "size").as_ref(), up_width as i32, up_height as i32);
            gl.uniform_1_i32(gl.get_uniform_location(program, "quarters").as_ref(), quarters as i32);
            gl.bind_image_texture(0, Some(surface.texture), 0, false, 0, glow::READ_ONLY, glow::RGBA8);
            gl.bind_image_texture(1, Some(texture), 0, false, 0, glow::WRITE_ONLY, glow::RGBA8);
            gl.dispatch_compute(up_width.div_ceil(8), up_height.div_ceil(8), 1);
            gl.memory_barrier(glow::ALL_BARRIER_BITS);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.read_pixels(0, 0, up_width as i32, up_height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
        let image = Arc::new(pixels);
        surface.picture = Some((screen.batch, image.clone()));
        Ok(Some((crop(image, screen), 1)))
    }

    fn current(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// the program for a draw, none while the compiler thread is still
    /// making it, unless wait.
    fn program(&mut self, constants: &[u32; FRAGMENT_CONSTANTS], writes_depth: bool, lighting: &[u32], vertex: u64, wait: bool, inputs: Option<&dyn Fn() -> String>) -> Result<Option<glow::Program>, String> {
        let key = (*constants, writes_depth, lighting.to_vec(), vertex);
        if let Some(&program) = self.programs.get(&key) {
            if !self.precached.is_empty() && !self.preloading {
                if let Some(setup) = self.precached.remove(&key) {
                    self.inputs.insert(key.clone(), setup);
                    self.note_program(&key);
                }
            }
            return Ok(Some(program));
        }
        // a precached one left as a saved copy, loaded on its first use
        if !self.preloading {
            if let Some(setup) = self.precached.remove(&key) {
                self.inputs.insert(key.clone(), setup);
            }
        }
        // what the compiler finished, still compiles or could not, and what
        // it is given, are seen to here, only a program built here and now
        // waits on the GL thread
        self.take_compiled(false);
        if let Some(&program) = self.programs.get(&key) {
            return Ok(Some(program));
        }
        if let Some(compiler) = self.compiler.as_mut() {
            if let Some(error) = compiler.failed.get(&key) {
                return Err(error.clone());
            }
            if compiler.pending.contains(&key) {
                if !self.preloading && compiler.bumped.insert(key.clone()) {
                    compiler.jobs.bump(&key);
                }
                // its stages built for others before its turn came
                if !self.preloading {
                    if let Some(program) = self.together(&key) {
                        return Ok(Some(program));
                    }
                }
                if !wait {
                    return Ok(None);
                }
                while self.compiler.as_ref().is_some_and(|compiler| compiler.pending.contains(&key)) {
                    self.take_compiled(true);
                }
                if let Some(&program) = self.programs.get(&key) {
                    return Ok(Some(program));
                }
                // one a skip or the precache let go is built here, an error
                // would leave its vertex program on the CPU for good
                if let Some(error) = self.compiler.as_ref().map_or(Some("the compiler thread stopped".to_owned()), |compiler| compiler.failed.get(&key).cloned()) {
                    return Err(error);
                }
            }
        }
        let (compiled, fragment) = self.sources(&key)?;
        let (halves, texts) = programs::halves(&compiled, &fragment);
        let fingerprint = hash_of(&texts);
        if [texts[0], halves[1], fingerprint, halves[0]].iter().any(|fingerprint| self.crashed.contains(fingerprint)) {
            if super::first_time(&format!("crashed {fingerprint:x}")) {
                log::warn!("the driver crashed on this program before, its draws go through the software paths:\n{compiled}\n{fragment}");
            }
            return Err("the driver crashed on its program before".to_owned());
        }
        #[cfg(feature = "vulkan")]
        if let Some(path) = vk::warmed_path(fingerprint).filter(|_| vulkan() && self.precaching) {
            self.precache_saved.extend(packed::name_of(&path));
            if packed::holds(&path) {
                return Err(SAVED.to_owned());
            }
        }
        let cached = if vulkan() { None } else { program_cache_path(&self.name, texts) };
        if let Some(inputs) = inputs {
            self.inputs.insert(key.clone(), inputs());
        }
        if separable() {
            self.halves.insert(key.clone(), (halves, fingerprint));
            if let Some(program) = (!self.precaching).then(|| self.together(&key)).flatten() {
                return Ok(Some(program));
            }
        }
        if !wait && !self.spirv_ready.contains(&key) {
            if let Some(compiler) = self.compiler.as_mut() {
                compiler.pending.insert(key.clone());
                let saved: Vec<_> = if separable() { programs::stage_paths(halves) } else { cached.iter().cloned().collect() };
                let load = !saved.is_empty() && saved.iter().all(|path| packed::holds(path));
                if self.precaching {
                    self.precache_saved.extend(saved.iter().filter_map(|path| packed::name_of(path)));
                }
                if load {
                    self.loads.insert(key.clone());
                } else {
                    BUILDING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                self.fingerprints.0.insert(key.clone(), fingerprint);
                if compiler.jobs.send(Compile { key, vertex: compiled, fragment, cached, preload: self.preloading, saved: self.precaching, load }).is_err() {
                    BUILDING.store(0, std::sync::atomic::Ordering::Relaxed);
                    BUILDING_STAND_INS.store(0, std::sync::atomic::Ordering::Relaxed);
                    self.compiler = None;
                }
                return Ok(None);
            }
        }
        // built on the GL thread from the sources made here, where making
        // them again there doubled the string work of every program
        let build = |this: &mut Self| {
            if let Some(&program) = this.programs.get(&key) {
                return Ok(Some(program));
            }
            disturb();
            let program = match make_program(&this.gl, &compiled, &fragment, cached.as_deref()) {
                Ok(program) => program,
                Err(error) if error != REFUSED && this.retried.insert(key.clone()) => {
                    log::warn!("{error}");
                    this.make_room("the driver could not build a program");
                    make_program(&this.gl, &compiled, &fragment, cached.as_deref())?
                }
                Err(error) => return Err(error),
            };
            this.spirv_ready.remove(&key);
            this.programs.insert(key.clone(), program);
            this.fingerprints.1.insert(program, fingerprint);
            let _name = this.note_program(&key);
            #[cfg(feature = "vulkan")]
            if let Some(name) = this.lines.get(&key).copied().or(_name).filter(|_| vulkan()) {
                vk(|vk| vk.name_program(program, name));
            }
            this.cap_programs(&key);
            Ok(Some(program))
        };
        if !self.worker.here() {
            let worker = self.worker.clone();
            wait_from("program");
            return worker.run(|| build(self));
        }
        build(self)
    }

    /// a program's vertex and fragment shader.
    fn sources(&self, key: &ProgramKey) -> Result<(String, String), String> {
        let mut debug_constants = key.0;
        let debug = std::env::var("ZAKURO_FS_DEBUG").unwrap_or_default();
        if debug == "nolight" {
            debug_constants[26] = 0;
        }
        let fragment = if debug == "trivial" {
            "#version 310 es\nprecision highp float;\nlayout(location = 0) in vec4 in_color;\nlayout(location = 0) out vec4 out_color;\nvoid main() { out_color = clamp(in_color, 0.0, 1.0); }\n".to_owned()
        } else {
            fragment_source(&debug_constants, key.1, &key.2)
        };
        let compiled = match key.3 {
            0 => with_multiplies(VERTEX_SOURCE.to_owned()),
            hash => self.vertex_sources.get(&hash).cloned().ok_or("a vertex program that was never translated")?,
        };
        Ok((compiled, fragment))
    }

    /// a program with split shaders whose stages happen to be built, asking
    /// for none that isn't.
    fn ready(&mut self, key: ProgramKey) -> Option<glow::Program> {
        if let Some(&program) = self.programs.get(&key) {
            return Some(program);
        }
        if !self.halves.contains_key(&key) {
            let (vertex, fragment) = self.sources(&key).ok()?;
            let (halves, texts) = programs::halves(&vertex, &fragment);
            self.halves.insert(key.clone(), (halves, hash_of(&texts)));
        }
        self.together(&key)
    }

    /// with split shaders, what a draw goes with while its own program builds:
    /// its vertex program whole, else the generic one. that takes a handheld's
    /// GPU many times as long, so a draw that may be left out is.
    fn meanwhile(&mut self, constants: &[u32; FRAGMENT_CONSTANTS], writes_depth: bool, lighting: &[u32], vertex: u64, whole: Option<u64>, skippable: bool, fills: u32) -> Option<(glow::Program, bool)> {
        let own = (*constants, writes_depth, lighting.to_vec(), vertex);
        let own_stage = |this: &mut Self| whole.and_then(|whole| this.ready((*constants, writes_depth, lighting.to_vec(), whole))).map(|program| (program, false));
        if let Some(program) = own_stage(self) {
            return Some(program);
        }
        if skippable {
            return None;
        }
        // a lit stand-in over all of a screen hung the RG DS's GPU by itself
        while self.stood_in.get(&own).map_or(0, |&pixels| pixels) + fills > STAND_IN_WORTH && self.compiler.as_ref().is_some_and(|compiler| compiler.pending.contains(&own)) {
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.take_compiled(false);
            if let Some(program) = self.programs.get(&own).map(|&program| (program, false)).or_else(|| own_stage(self)) {
                return Some(program);
            }
        }
        let generic = generic_constants(constants);
        let program = match whole.and_then(|whole| self.ready((generic, writes_depth, Vec::new(), whole))) {
            Some(program) => program,
            None => self.program(&generic, writes_depth, &[], vertex, false, None).ok().flatten()?,
        };
        Some((program, true))
    }

    /// a program whose stages are both built, with split shaders: nothing is
    /// left for the driver to do.
    fn together(&mut self, key: &ProgramKey) -> Option<glow::Program> {
        let &(halves, fingerprint) = self.halves.get(key)?;
        let program = programs::put_together(self.group, halves)?;
        self.programs.insert(key.clone(), program);
        self.fingerprints.1.insert(program, fingerprint);
        self.note_program(key);
        self.cap_programs(key);
        Some(program)
    }

    /// past the cap, the programs drawn with longest ago let go of, down to
    /// four fifths of it, but for the one just built and those the batch
    /// being made draws with: their binaries stay cached, so one needed
    /// again links quickly.
    fn cap_programs(&mut self, kept: &ProgramKey) {
        if self.program_cap == 0 {
            return;
        }
        // one built and not drawn with yet counts as the newest
        if let Some(&program) = self.programs.get(kept) {
            self.program_used.entry(program).or_insert(self.flushes);
        }
        if self.programs.len() <= self.program_cap {
            return;
        }
        let mut oldest: Vec<(u64, ProgramKey)> = self.programs.iter().filter(|(key, _)| *key != kept).map(|(key, program)| (self.program_used.get(program).copied().unwrap_or(0), key.clone())).collect();
        oldest.sort_unstable_by_key(|(at, _)| *at);
        let mut programs = Vec::new();
        for (at, key) in oldest.into_iter().take(self.programs.len() - self.program_cap * 4 / 5) {
            if at == self.flushes {
                break;
            }
            if let Some(program) = self.programs.remove(&key) {
                self.program_used.remove(&program);
                self.fingerprints.1.remove(&program);
                programs.push(program);
            }
        }
        if programs.is_empty() {
            return;
        }
        self.fragment = None;
        self.stamped = None;
        log::info!("let go of {} programs, keeping {} at most for this driver", programs.len(), self.program_cap);
        let gl = self.gl;
        self.worker.post_keeping(move || {
            programs.into_iter().for_each(|program| delete_program(&gl, program));
            if programs::low_ram() {
                // Vulkan pipelines retire with the recorder serial.
                if !vulkan() {
                    // SAFETY: on the GL thread, the driver taking their memory back
                    unsafe { gl.finish() };
                }
                programs::trim_heap();
            }
        });
    }

    /// takes up what the compiler thread finished, waiting for one when
    /// block.
    fn take_compiled(&mut self, block: bool) {
        let Some(compiler) = self.compiler.as_mut() else { return };
        let first = if block { compiler.done.recv().ok() } else { compiler.done.try_recv().ok() };
        // with none left to come, the precache list is still to be noted
        if first.is_none() && (block || self.precache_stamp.is_none()) {
            if block {
                self.compiler = None;
            }
            return;
        }
        let mut finished: Vec<_> = first.into_iter().collect();
        finished.extend(compiler.done.try_iter());
        for (key, result) in finished {
            let compiler = self.compiler.as_mut().expect("the compiler is still there");
            compiler.pending.remove(&key);
            compiler.bumped.remove(&key);
            self.loads.remove(&key);
            self.stood_in.remove(&key);
            let fingerprint = self.fingerprints.0.remove(&key);
            match result {
                // put together already, its stages built for others meanwhile
                Ok(program) if separable() && self.programs.contains_key(&key) => programs::forget(self.group, program),
                Ok(program) => {
                    self.programs.insert(key.clone(), program);
                    if let Some(fingerprint) = fingerprint {
                        self.fingerprints.1.insert(program, fingerprint);
                    }
                    self.note_program(&key);
                    self.cap_programs(&key);
                }
                Err(error) if error == SAVED => {}
                Err(error) if error == TRANSLATED => {
                    self.spirv_ready.insert(key);
                }
                Err(error) if error == SKIPPED => {
                    self.inputs.remove(&key);
                    self.precached.remove(&key);
                    self.precache_stamp = None;
                }
                Err(error) => {
                    // the driver out of memory, most likely: the next draw
                    // that needs it tries again once room is made
                    if error != REFUSED {
                        log::warn!("{error}");
                        if self.retried.insert(key.clone()) {
                            self.make_room("the driver could not build a program");
                            continue;
                        }
                    }
                    self.inputs.remove(&key);
                    if key.3 != 0 {
                        for translation in self.translated.values_mut() {
                            if *translation == Some(key.3) {
                                *translation = None;
                            }
                        }
                    }
                    self.compiler.as_mut().expect("the compiler is still there").failed.insert(key, error);
                }
            }
        }
        // through Vulkan, once the driver has its shaders too
        #[cfg(feature = "vulkan")]
        let warming = self.kept_pipelines.is_some();
        #[cfg(not(feature = "vulkan"))]
        let warming = false;
        if !warming && self.compiler.as_ref().is_some_and(|compiler| compiler.pending.is_empty()) {
            if let Some(path) = self.precache_stamp.take() {
                if let Err(error) = packed::note_held(&path, &std::mem::take(&mut self.precache_saved)) {
                    log::warn!("could not note the precache list built in {}, {error}", path.display());
                }
            }
        }
    }

    /// writes a new program the title used into the manifest, for the next
    /// run to prepare at startup.
    fn note_program(&mut self, key: &ProgramKey) -> Option<u64> {
        let inputs = self.inputs.remove(key)?;
        if key.0[29] != 0 {
            return None;
        }
        let new = !self.preloading && self.noted.insert(key.clone());
        let vertex = match key.3 {
            0 => "0".to_owned(),
            hash => {
                let ((fingerprint, entry, semantics), uploaded, switches) = self.vertex_inputs.get(&hash)?;
                let fields = [*fingerprint, *entry as u64].into_iter().chain(semantics.iter().map(|&value| value as u64)).chain(*uploaded).map(|value| format!("{value:x}"));
                fields.chain(switches.map(|switches| format!("s{switches:x}"))).collect::<Vec<_>>().join(":")
            }
        };
        let line = format!("{vertex} {inputs}");
        let path = manifest_path().filter(|_| new);
        let Some(path) = path else { return Some(fnv(&[&line])) };
        let hash = fnv(&[&line]);
        zakuro_common::behind::write(move || {
            let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
                use std::io::Write;
                let new = !path.exists();
                std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut file| {
                    if new {
                        writeln!(file, "{MANIFEST_HEADER}")?;
                    }
                    writeln!(file, "{line}")
                })
            });
            if let Err(error) = written {
                log::warn!("could not add a shader to {}, {error}", path.display());
            }
        });
        Some(hash)
    }

    fn framebuffer(&mut self, color: Option<usize>, depth: Option<usize>) -> Result<glow::Framebuffer, String> {
        if let Some(&framebuffer) = self.framebuffers.get(&(color, depth)) {
            return Ok(framebuffer);
        }
        let framebuffer = self.framebuffer_name()?;
        let (gl, color_texture, depth_texture) = (self.gl, color.map(|color| self.surfaces[color].texture), depth.map(|depth| self.surfaces[depth].texture));
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                if let Err(error) = vk(|vk| vk.make_target(framebuffer, color_texture, depth_texture, None)) {
                    log::error!("Vulkan could not make a framebuffer, {error}");
                }
                return;
            }
            disturb();
            // SAFETY: on the GL thread, the textures are the surfaces'
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                match color_texture {
                    Some(texture) => gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0),
                    None => gl.draw_buffers(&[glow::NONE]),
                }
                if let Some(texture) = depth_texture {
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::TEXTURE_2D, Some(texture), 0);
                }
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    log::error!("framebuffer incomplete, 0x{status:X}");
                }
            }
        });
        self.framebuffers.insert((color, depth), framebuffer);
        Ok(framebuffer)
    }

    /// a framebuffer with nothing attached the size of a color surface, for
    /// drawing a shadow map into it as an image. kept as one that has the
    /// surface for depth would be, so it goes when the surface does.
    fn bare_framebuffer(&mut self, color: usize) -> Result<glow::Framebuffer, String> {
        if let Some(&framebuffer) = self.framebuffers.get(&(None, Some(color))) {
            return Ok(framebuffer);
        }
        #[cfg(feature = "vulkan")]
        if vulkan() {
            let framebuffer = self.framebuffer_name()?;
            let size = (self.up(self.surfaces[color].width) as u32, self.up(self.surfaces[color].height) as u32);
            self.worker.post_keeping(move || {
                if let Err(error) = vk(|vk| vk.make_target(framebuffer, None, None, Some(size))) {
                    log::error!("Vulkan could not make a framebuffer for a shadow map, {error}");
                }
            });
            self.framebuffers.insert((None, Some(color)), framebuffer);
            return Ok(framebuffer);
        }
        let parameter = FRAMEBUFFER_PARAMETER.load(std::sync::atomic::Ordering::Relaxed);
        if parameter == 0 {
            return Err("the driver has no glFramebufferParameteri".to_owned());
        }
        let framebuffer = self.framebuffer_name()?;
        let (gl, width, height) = (self.gl, self.up(self.surfaces[color].width) as i32, self.up(self.surfaces[color].height) as i32);
        self.worker.post_keeping(move || {
            disturb();
            // SAFETY: on the GL thread, the address is the loader's
            // glFramebufferParameteri
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                let set: extern "C" fn(u32, u32, i32) = std::mem::transmute(parameter);
                set(glow::FRAMEBUFFER, glow::FRAMEBUFFER_DEFAULT_WIDTH, width);
                set(glow::FRAMEBUFFER, glow::FRAMEBUFFER_DEFAULT_HEIGHT, height);
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    log::error!("framebuffer for a shadow map incomplete, 0x{status:X}");
                }
            }
        });
        self.framebuffers.insert((None, Some(color)), framebuffer);
        Ok(framebuffer)
    }

    fn texture_name(&mut self) -> Result<glow::Texture, String> {
        // SAFETY: on the GL thread, which makes the names
        pooled(&self.worker, self.gl, (&mut self.texture_names, &mut self.names_coming), |gl| match vulkan() {
            #[cfg(feature = "vulkan")]
            true => Some(vk(|vk| vk.reserve_texture())),
            _ => unsafe { gl.create_texture() }.ok(),
        }, "texture")
    }

    fn framebuffer_name(&mut self) -> Result<glow::Framebuffer, String> {
        // SAFETY: on the GL thread, which makes the names
        pooled(&self.worker, self.gl, (&mut self.framebuffer_names, &mut self.framebuffers_coming), |gl| match vulkan() {
            #[cfg(feature = "vulkan")]
            true => Some(vk(|vk| vk.reserve_framebuffer())),
            _ => unsafe { gl.create_framebuffer() }.ok(),
        }, "framebuffer")
    }

    fn taller(&self, addr: u32, kind: Kind, width: u32, height: u32) -> u32 {
        self.surfaces
            .iter()
            .filter(|s| s.addr == addr && s.kind == kind && s.tiled && s.width == width)
            .map(|s| s.height)
            .fold(height, u32::max)
    }

    fn surface_rows<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        addr: u32,
        (width, height): (u32, u32),
        kind: Kind,
        tiled: bool,
        rows: Option<(u32, u32)>,
    ) -> Result<usize, String> {
        let _timed = timed(10);
        let found = self
            .surfaces
            .iter()
            .position(|s| s.addr == addr && s.width == width && s.height == height && s.kind == kind && s.tiled == tiled);
        if let Some(index) = found {
            self.surfaces[index].used = self.flushes;
        }
        let ready = |s: &Surface| s.checked && s.settled.0 <= rows.map_or(0, |rows| rows.0) && rows.map_or(height, |rows| rows.1) <= s.settled.1;
        if found.is_none_or(|index| !ready(&self.surfaces[index])) && !self.worker.here() {
            if let Some(index) = found {
                self.surfaces[index].checked = false;
                let size = self.surfaces[index].size();
                // what others drew there comes over without waiting on the GL thread
                let others = self.adopt_all(memory, index, rows)?;
                if self.drop_gone(memory, index, others).is_empty() {
                    self.settle(index, rows);
                    let (from, to) = self.surfaces[index].settled;
                    let row = self.surfaces[index].row_bytes();
                    // memory nothing wrote over since it held the shadow
                    // still does, it is compared again now and then all the
                    // same in case a write went past the journal
                    let (stamp, batch) = self.surfaces[index].matched;
                    let (written, now) = crate::journal::written_since(stamp, addr + from * row, (to - from) * row);
                    if self.surfaces[index].holds() && written == crate::journal::Written::Nothing && self.flushes - batch < SURFACE_TRUSTED_FLUSHES {
                        let surface = &mut self.surfaces[index];
                        (surface.checked, surface.stale) = (true, false);
                        if (from, to) == (0, height) {
                            surface.matched.0 = now;
                        }
                        return Ok(index);
                    }
                    let same = self.surfaces[index].holds() && match memory.slice(addr, size as usize) {
                        Some(bytes) => same(bytes, &self.surfaces[index].shadow, addr),
                        None => {
                            let mut bytes = vec![0; size as usize];
                            memory.read(addr, &mut bytes);
                            bytes == self.surfaces[index].shadow
                        }
                    };
                    if same {
                        let flushes = self.flushes;
                        let surface = &mut self.surfaces[index];
                        (surface.checked, surface.stale, surface.matched) = (true, false, (now, flushes));
                        return Ok(index);
                    }
                    // all of it drawn, as after taking another's tiles, no
                    // row of memory goes up: memory is only kept as the GL
                    // thread would
                    if self.surfaces[index].dirty == Some((0, height)) {
                        let mut bytes = vec![0; size as usize];
                        memory.read(addr, &mut bytes);
                        let flushes = self.flushes;
                        let surface = &mut self.surfaces[index];
                        (surface.shadow, surface.picture, surface.checked, surface.stale, surface.matched) = (bytes, None, true, false, (now, flushes));
                        return Ok(index);
                    }
                }
            }
            let worker = self.worker.clone();
            return worker.run(|| self.surface_rows(memory, addr, (width, height), kind, tiled, rows));
        }
        let index = match found {
            Some(index) => index,
            None => {
                let (qx, qy) = self.desired_quarters(addr, width, height, tiled);
                let (drawn_width, drawn_height) = ((width * qx / 4) as i32, (height * qy / 4) as i32);
                let gl = &self.gl;
                // SAFETY: the context is current
                let texture = match () {
                    #[cfg(feature = "vulkan")]
                    () if vulkan() => vk(|vk| {
                        let texture = vk.reserve_texture();
                        let format = if matches!(kind, Kind::Depth(_)) { glow::DEPTH24_STENCIL8 } else { glow::RGBA8 };
                        vk.storage(texture, format, (drawn_width as u32, drawn_height as u32), 1, false, None).map(|_| texture)
                    })?,
                    () => unsafe {
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    let format = match kind {
                        Kind::Color(_) => glow::RGBA8,
                        Kind::Depth(_) => glow::DEPTH24_STENCIL8,
                    };
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, format, drawn_width, drawn_height);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
                    texture
                    },
                };
                self.surfaces.push(Surface {
                    texture,
                    addr,
                    width,
                    height,
                    qx,
                    qy,
                    kind,
                    tiled,
                    shadow: Vec::new(),
                    checked: false,
                    settled: (0, 0),
                    alone: false,
                    dirty: None,
                    screen_batch: 0,
                    picture: None,
                    upright: None,
                    packed: None,
                    version: next_version(),
                    stale: false,
                    lost: false,
                    used: self.flushes,
                    matched: (0, 0),
                    tail_gap: 0,
                    uniform_clear: None,
                    border_clear: None,
                });
                self.surfaces.len() - 1
            }
        };
        if ready(&self.surfaces[index]) {
            return Ok(index);
        }
        let size = self.surfaces[index].size();
        let others = self.adopt_all(memory, index, rows)?;
        let others = self.drop_gone(memory, index, others);
        if !others.is_empty() {
            self.write_back(memory, others)?;
        }
        self.settle(index, rows);
        let holds = self.surfaces[index].holds();
        if holds && memory.slice(addr, size as usize).is_some_and(|bytes| same(bytes, &self.surfaces[index].shadow, addr)) {
            (self.surfaces[index].checked, self.surfaces[index].stale) = (true, false);
            return Ok(index);
        }
        let mut bytes = vec![0; size as usize];
        memory.read(addr, &mut bytes);
        if !holds || bytes != self.surfaces[index].shadow {
            let ranges: Vec<(u32, u32)> = match self.surfaces[index].dirty {
                Some((start, end)) => [(0, start), (end, self.surfaces[index].height)].into_iter().filter(|(from, to)| from < to).collect(),
                None => vec![(0, self.surfaces[index].height)],
            };
            self.upload(index, &bytes, &ranges);
            self.surfaces[index].shadow = bytes;
            self.surfaces[index].picture = None;
            self.surfaces[index].lost = false;
        }
        self.surfaces[index].checked = true;
        self.surfaces[index].stale = false;
        Ok(index)
    }

    /// of the others drawn over a surface's memory, those it leaves as they
    /// are: a depth buffer under a newer colour buffer, as in Kid Icarus, and a
    /// colour buffer inside a newer depth buffer, as in Smash.
    fn drop_gone<M: GpuMemory>(&mut self, memory: &mut M, index: usize, others: Vec<usize>) -> Vec<usize> {
        if others.is_empty() || !crate::fast_with(crate::speedup::CLEARS) {
            return others;
        }
        let target = &self.surfaces[index];
        let (depth, start, end) = (matches!(target.kind, Kind::Depth(_)), target.addr as u64, target.addr as u64 + target.size() as u64);
        let gone = |s: &Surface| matches!(s.kind, Kind::Depth(_)) != depth && (!depth || (start <= s.addr as u64 && s.addr as u64 + s.size() as u64 <= end));
        let (dropped, kept): (Vec<usize>, Vec<usize>) = others.into_iter().partition(|&other| gone(&self.surfaces[other]));
        for other in dropped {
            let s = &mut self.surfaces[other];
            s.shadow.resize(s.size() as usize, 0);
            memory.read(s.addr, &mut s.shadow);
            (s.dirty, s.checked, s.picture) = (None, false, None);
        }
        kept
    }

    /// the rows of a surface a draw needs right, all of them without: what lies
    /// between counts as drawn after it.
    fn rows_needed(&self, index: usize, rows: Option<(u32, u32)>) -> (u32, u32) {
        let s = &self.surfaces[index];
        let Some((from, to)) = rows else { return (0, s.height) };
        let (from, to) = s.dirty.map_or((from, to), |(first, last)| (from.min(first), to.max(last)));
        (from / 8 * 8, to.next_multiple_of(8).min(s.height))
    }

    /// a surface has what others drew in the rows it needs.
    fn settle(&mut self, index: usize, rows: Option<(u32, u32)>) {
        let settled = self.rows_needed(index, rows);
        let s = &mut self.surfaces[index];
        s.settled = settled;
        let (addr, len) = (s.addr + settled.0 * s.row_bytes(), (settled.1 - settled.0) * s.row_bytes());
        for (_, o) in self.surfaces.iter_mut().enumerate().filter(|(i, o)| *i == index || o.overlaps(addr, len)) {
            o.alone = false;
        }
    }

    /// rows of a surface were drawn: others over them look again before
    /// they are drawn or read, but for the one drawn along with it.
    fn drew(&mut self, index: usize, rows: (u32, u32), along: Option<usize>) {
        let s = &mut self.surfaces[index];
        s.drew(rows);
        if !std::mem::replace(&mut s.alone, true) {
            let (addr, len) = (s.addr + s.settled.0 * s.row_bytes(), (s.settled.1 - s.settled.0) * s.row_bytes());
            for (_, o) in self.surfaces.iter_mut().enumerate().filter(|(i, o)| *i != index && Some(*i) != along && o.overlaps(addr, len)) {
                o.checked = false;
            }
        }
    }

    /// the surfaces drawn over these rows whose tiles could not come over, for
    /// memory to take them.
    fn adopt_all<M: GpuMemory>(&mut self, memory: &mut M, index: usize, rows: Option<(u32, u32)>) -> Result<Vec<usize>, String> {
        let needed = self.rows_needed(index, rows);
        let s = &self.surfaces[index];
        let range = (s.addr + needed.0 * s.row_bytes(), s.addr + needed.1 * s.row_bytes());
        let mut others: Vec<usize> = (0..self.surfaces.len()).filter(|&i| i != index && self.surfaces[i].dirty_overlaps(range.0, range.1 - range.0) && !s.over(&self.surfaces[i], range)).collect();
        // one the CPU wrote over since has nothing to give, as when it is
        // written back
        others.retain(|&other| {
            let (addr, end) = self.surfaces[other].drawn().unwrap_or_default();
            let written = crate::journal::written_since(self.surfaces[other].matched.0, addr, end - addr).0 == crate::journal::Written::Something && self.written_over(memory, other);
            if written {
                let o = &mut self.surfaces[other];
                (o.dirty, o.checked, o.picture) = (None, false, None);
            }
            !written
        });
        // the oldest first, a row two share comes over from the newer last
        others.sort_by_key(|&i| self.surfaces[i].version);
        for &other in &others {
            let s = &self.surfaces[index];
            if let Some((addr, size)) = self.past_middle((s.addr, s.size(), s.kind), other) {
                let (kind, tiled) = (self.surfaces[other].kind, self.surfaces[other].tiled);
                self.surface_rows(memory, addr, size, kind, tiled, None)?;
            }
        }
        // memory may have some by now, the rows past those as well
        others.retain(|&i| self.surfaces[i].dirty_overlaps(range.0, range.1 - range.0));
        loop {
            let (before, s) = (others.len(), &self.surfaces[index]);
            // over rows of its drawing since, which only go to memory together
            let shares = |i: &usize| self.surfaces[*i].version > s.version && s.drawn().is_some_and(|(from, to)| self.surfaces[*i].dirty_overlaps(from, to - from));
            let (alike, left): (Vec<usize>, Vec<usize>) = others.into_iter().partition(|&i| self.same_tiles(index, i));
            let (stuck, shared) = (left.iter().any(shares), alike.iter().any(shares));
            let adopted = !stuck && self.adopt_tiles(memory, index, &alike, rows)?;
            if stuck || shared && !adopted {
                return Ok(alike.into_iter().chain(left).chain([index]).collect());
            }
            others = if adopted { Vec::new() } else { alike };
            for other in left {
                if !self.reinterpret(index, other)? {
                    others.push(other);
                }
            }
            if others.is_empty() || others.len() == before {
                return Ok(others);
            }
        }
    }

    /// two surfaces whose tiles are the same bytes in both, starting at the
    /// same places of memory.
    fn same_tiles(&self, index: usize, other: usize) -> bool {
        let (s, o) = (&self.surfaces[index], &self.surfaces[other]);
        let whole = |s: &Surface| s.tiled && s.tail_gap == 0 && s.width % 8 == 0 && s.height % 8 == 0 && s.dirty.is_none_or(|(first, last)| first % 8 == 0 && last % 8 == 0);
        s.kind == o.kind && (s.qx, s.qy) == (o.qx, o.qy) && whole(s) && whole(o) && s.addr.abs_diff(o.addr) % (64 * s.kind.bytes()) == 0 && crate::exact_with(crate::speedup::TILES)
    }

    /// the tiles others drew over a surface's memory come over on the GPU, each
    /// from the newest drawing of it, as Kid Icarus and Resident Evil draw
    /// theirs. a row they fill in part has the rest from memory first.
    fn adopt_tiles<M: GpuMemory>(&mut self, memory: &mut M, index: usize, others: &[usize], rows: Option<(u32, u32)>) -> Result<bool, String> {
        if others.is_empty() {
            return Ok(true);
        }
        let s = &self.surfaces[index];
        let (kind, addr, size, texture, height) = (s.kind, s.addr, s.size(), s.texture, s.height as i64);
        let (across, tile) = ((s.width / 8) as i64, 64 * s.kind.bytes() as i64);
        // another's first tile in this one's, and its drawn ones that are
        let place = |o: &Surface| (o.addr as i64 - addr as i64) / tile;
        let span = |o: &Surface| {
            let (first, last) = o.dirty.unwrap_or_default();
            let row = (o.width / 8) as i64;
            ((place(o) + first as i64 / 8 * row).max(0), (place(o) + last as i64 / 8 * row).min(height / 8 * across))
        };
        let mut layers = others.to_vec();
        let (first, last) = loop {
            let (first, last) = layers.iter().map(|&i| span(&self.surfaces[i])).chain(s.dirty.map(|_| span(s))).fold((i64::MAX, 0), |(first, last), (from, to)| (first.min(from / across), last.max((to + across - 1) / across)));
            let range = (addr + (first * across * tile) as u32, addr + (last * across * tile) as u32);
            let more = (0..self.surfaces.len()).find(|i| *i != index && !layers.contains(i) && self.surfaces[*i].dirty_overlaps(range.0, range.1 - range.0) && !s.over(&self.surfaces[*i], range));
            match more {
                None => break (first, last),
                Some(other) if self.same_tiles(index, other) => layers.push(other),
                Some(_) => return Ok(false),
            }
        };
        layers.push(index);
        layers.sort_by_key(|&i| self.surfaces[i].version);
        let mut from = vec![None; ((last - first) * across) as usize];
        for &layer in &layers {
            let (start, end) = span(&self.surfaces[layer]);
            from[(start - first * across).max(0) as usize..(end - first * across).max(0) as usize].fill(Some(layer));
        }
        let mut bare: Vec<(u32, u32)> = Vec::new();
        for (row, tiles) in from.chunks(across as usize).enumerate() {
            let row = (first as u32 + row as u32) * 8;
            if tiles.iter().all(|tile| tile.is_some()) {
                continue;
            }
            if tiles.iter().all(|tile| tile.is_none()) && !rows.is_some_and(|(from, to)| from <= row && row + 8 <= to) {
                return Ok(false);
            }
            match bare.last_mut() {
                Some(last) if last.1 == row => last.1 += 8,
                _ => bare.push((row, row + 8)),
            }
        }
        if !bare.is_empty() {
            if !self.worker.here() {
                return Ok(false);
            }
            let mut bytes = vec![0; size as usize];
            memory.read(addr, &mut bytes);
            flush_clears(Some(texture));
            self.upload(index, &bytes, &bare);
        }
        // a clear of all of it is one here too, rather than a copy
        let only = from[0].filter(|only| *only != index && vulkan() && matches!(kind, Kind::Color(_)) && from.len() as i64 == height / 8 * across && from.iter().all(|&tile| tile == Some(*only)));
        let cleared = only.and_then(|only| self.surfaces[only].uniform_clear.clone());
        if let Some(pixel) = cleared.clone() {
            self.worker.post_keeping(move || {
                #[cfg(feature = "vulkan")]
                vk(|vk| vk.clear(texture, kind, &pixel));
                let _ = &pixel;
            });
        }
        for &other in layers.iter().filter(|&&layer| layer != index) {
            let o = &self.surfaces[other];
            let (offset, other_across, other_height) = (place(o), (o.width / 8) as i64, o.height as i64);
            // from a column and row of tiles, to a column and row, as many
            // across and down
            let mut runs: Vec<[i64; 6]> = Vec::new();
            for (at, _) in from.iter().enumerate().filter(|(_, tile)| **tile == Some(other)) {
                let at = first * across + at as i64;
                let (x, y, to_x, to_y) = ((at - offset) % other_across, (at - offset) / other_across, at % across, at / across);
                match runs.last_mut() {
                    Some(run) if run[5] == 1 && [run[0] + run[4], run[1], run[2] + run[4], run[3]] == [x, y, to_x, to_y] => run[4] += 1,
                    _ => runs.push([x, y, to_x, to_y, 1, 1]),
                }
            }
            runs.dedup_by(|run, before| {
                let below = [before[0], before[1] + before[5], before[2], before[3] + before[5], before[4], 1] == *run;
                before[5] += below as i64;
                below
            });
            if cleared.is_none() && !runs.is_empty() {
                self.blit_tiles(other, index, (other_height, height), &runs)?;
            }
            // the rows of its own this one has now, all of them
            let o = &mut self.surfaces[other];
            let (Some((a, b)), start, end) = (o.dirty, -offset, height / 8 * across - offset) else { continue };
            let (gone, kept) = ((((start + other_across - 1).div_euclid(other_across) * 8).max(a as i64) as u32), ((end.div_euclid(other_across) * 8).min(b as i64)).max(0) as u32);
            let left = match (a < gone, kept < b) {
                // no whole row, or rows in its middle: its own to keep, the
                // older of the two
                _ if gone >= kept => continue,
                (true, true) => continue,
                (true, false) => Some((a, gone)),
                (false, true) => Some((kept, b)),
                (false, false) => None,
            };
            (o.dirty, o.stale, o.lost, o.picture) = (left, true, true, None);
        }
        for &layer in &layers {
            self.surfaces[layer].checked = false;
        }
        let s = &mut self.surfaces[index];
        (s.dirty, s.picture, s.version) = (Some((first as u32 * 8, last as u32 * 8)), None, next_version());
        (s.border_clear, s.uniform_clear) = (cleared.clone().map(|pixel| (None, pixel)), cleared);
        Ok(true)
    }

    /// runs of tiles of one surface into another of its kind and scale.
    fn blit_tiles(&mut self, other: usize, index: usize, (other_height, height): (i64, i64), runs: &[[i64; 6]]) -> Result<(), String> {
        let kind = self.surfaces[index].kind;
        let framebuffers = match kind {
            _ if vulkan() => None,
            Kind::Color(_) => Some((self.framebuffer(Some(other), None)?, self.framebuffer(Some(index), None)?, glow::COLOR_BUFFER_BIT)),
            Kind::Depth(_) => Some((self.framebuffer(None, Some(other))?, self.framebuffer(None, Some(index))?, glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT)),
        };
        let s = &self.surfaces[index];
        let size = (s.phys_x(s.width) as i32, s.phys_y(s.height) as i32);
        // in the surfaces' pixels, whole for tiles at any scale: from x, y,
        // to x, y, width and height
        let (qx, qy) = (self.surfaces[index].qx as i64, self.surfaces[index].qy as i64);
        let up_x = |length: i64| (length * qx / 4) as i32;
        let up_y = |length: i64| (length * qy / 4) as i32;
        let rects: Vec<[i32; 6]> = runs
            .iter()
            .map(|run| run.map(|tiles| tiles * 8))
            .map(|[x, y, to_x, to_y, wide, high]| [up_x(x), up_y(other_height - y - high), up_x(to_x), up_y(height - to_y - high), up_x(wide), up_y(high)])
            .collect();
        let gl = self.gl;
        let textures = (self.surfaces[other].texture, self.surfaces[index].texture);
        // from the GPU thread as well, the draws before it go first
        self.worker.post_keeping(move || {
            let Some((source, target, mask)) = framebuffers else {
                #[cfg(feature = "vulkan")]
                if let Err(error) = vk(|vk| vk.copy_rects(textures.0, textures.1, &rects)) {
                    log::error!("Vulkan could not take a drawing's tiles, {error}");
                }
                return;
            };
            // what either was cleared to is in before tiles go over
            flush_clears(Some(textures.0));
            flush_clears(Some(textures.1));
            disturb();
            // SAFETY: on the GL thread, every tile copied lies inside both
            // surfaces
            unsafe {
                if mask == glow::COLOR_BUFFER_BIT && draw_rects(&gl, textures.0, target, size, &rects, false) {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    return;
                }
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(source));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target));
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                gl.depth_mask(true);
                gl.stencil_mask(0xFF);
                for [x, y, to_x, to_y, wide, high] in rects {
                    rest(&gl);
                    gl.blit_framebuffer(x, y, x + wide, y + high, to_x, to_y, to_x + wide, to_y + high, mask, glow::NEAREST);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            }
        });
        Ok(())
    }

    /// where a target lies in the middle of another's drawn rows, the rows past
    /// it: they get a surface of their own. Paper Mario draws its bottom screen
    /// in its top one's.
    fn past_middle(&self, (addr, size, kind): (u32, u32, Kind), other: usize) -> Option<(u32, (u32, u32))> {
        let o = &self.surfaces[other];
        let (first, last) = o.dirty?;
        let rows = if o.tiled { 8 } else { 1 };
        let unit = o.row_bytes() * rows;
        let takes = kind == o.kind || matches!((kind, o.kind), (Kind::Color(_), Kind::Color(_)));
        let (from, to) = (addr.checked_sub(o.addr)?, addr.checked_sub(o.addr)? + size);
        if !takes || !crate::exact_with(crate::speedup::TILES) || from % unit != 0 || to % unit != 0 || o.height % rows != 0 {
            return None;
        }
        let (from, to) = (from / unit * rows, to / unit * rows);
        (first < from && to < last).then(|| (o.addr + to * o.row_bytes(), (o.width, o.height - to)))
    }

    /// The bottom draw in Luigi's Mansion 2 needs the previous contents of
    /// three disjoint views. Their boundaries are whole tiles, not whole
    /// rows of the new picture. Never infer an overwrite from the scissor.
    #[cfg(feature = "vulkan")]
    fn adopt_bottom<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, size: (u32, u32), kind: Kind, rows: (u32, u32)) -> Result<Option<usize>, String> {
        let rgba = Kind::Color(ColorFormat::Rgba8);
        if addr != 0x1f00_0000 || size != (240, 320) || kind != rgba || rows != (0, 320)
            || !vulkan() || !crate::exact_with(crate::speedup::TILES)
        {
            return Ok(None);
        }
        let mut target = None;
        let (mut wide, mut linear, mut rgb) = (None, None, None);
        for (i, s) in self.surfaces.iter().enumerate() {
            if (s.addr, s.width, s.height, s.kind, s.tiled) == (addr, 240, 320, rgba, true) {
                if s.dirty.is_some() || s.checked || s.tail_gap != 0 || s.qx < 4 || s.qy < 4 {
                    return Ok(None);
                }
                target = Some(i);
                continue;
            }
            if !s.dirty_overlaps(addr, 0x68000) {
                continue;
            }
            if s.addr != addr || s.tail_gap != 0 || s.shadow.len() != s.size() as usize || s.qx < 4 || s.qy < 4 {
                return Ok(None);
            }
            match (s.width, s.height, s.kind, s.tiled, s.dirty) {
                (256, 416, Kind::Color(ColorFormat::Rgba8), true, Some((208, 416))) => wide = Some(i),
                (128, 416, Kind::Color(ColorFormat::Rgba8), false, Some((312, 416))) => linear = Some(i),
                (128, 416, Kind::Color(ColorFormat::Rgb8), false, Some((0, 416))) => rgb = Some(i),
                _ => return Ok(None),
            }
        }
        let (Some(index), Some(wide), Some(linear), Some(rgb)) = (target, wide, linear, rgb) else { return Ok(None) };
        // As in write_back_why, CPU writes take precedence over each drawing.
        if [wide, linear, rgb].into_iter().any(|i| self.written_over(memory, i)) {
            return Ok(None);
        }
        let worker = self.worker.clone();
        if !worker.run(|| self.assemble_bottom(index, wide, linear, rgb))? {
            return Ok(None);
        }
        // 0x4b000 splits tile row 37. Keep its second half by retaining
        // the whole older row. over() and the ordered write-back mask its
        // first half with the newer 240-wide surface.
        for i in [wide, linear, rgb] {
            let s = &mut self.surfaces[i];
            s.dirty = (i == wide).then_some((296, 416));
            (s.checked, s.stale, s.lost, s.picture, s.uniform_clear, s.border_clear) = (false, true, true, None, None, None);
        }
        self.settle(index, Some(rows));
        let s = &mut self.surfaces[index];
        s.shadow.resize(s.size() as usize, 0);
        memory.read(addr, &mut s.shadow);
        s.matched = (crate::journal::now(), self.flushes);
        s.used = self.flushes;
        (s.dirty, s.version, s.checked, s.stale, s.lost) = (Some(rows), next_version(), true, false, false);
        (s.picture, s.uniform_clear, s.border_clear) = (None, None, None);
        Ok(Some(index))
    }

    #[cfg(feature = "vulkan")]
    fn assemble_bottom(&mut self, index: usize, wide: usize, linear: usize, rgb: usize) -> Result<bool, String> {
        let dst = &self.surfaces[index];
        let source = |i: usize, mode, first, end| {
            let s = &self.surfaces[i];
            (s.texture, (s.qx, s.qy), mode, first, end)
        };
        vk(|v| v.assemble_bottom_fast(dst.texture, (dst.qx, dst.qy), [
            source(rgb, 0, 0, 624), source(linear, 1, 624, 832), source(wide, 2, 832, 1200),
        ]))
    }

    /// the rows another colour surface drew over this one's memory in another
    /// format, as Kingdom Hearts 3D does: converted on the GPU through memory's
    /// bytes, at the console's size.
    fn reinterpret(&mut self, index: usize, other: usize) -> Result<bool, String> {
        let (s, o) = (&self.surfaces[index], &self.surfaces[other]);
        if !matches!((s.kind, o.kind), (Kind::Color(_), Kind::Color(_))) || s.kind == o.kind && s.tiled == o.tiled || !crate::exact_with(crate::speedup::TILES) {
            return Ok(false);
        }
        // drawn bigger, both go through their console-size twins, which only
        // the GL thread has and those of one size share
        let bigger = [s.qx, s.qy, o.qx, o.qy] != [4; 4];
        if bigger && (!self.worker.here() || (s.width, s.height) == (o.width, o.height)) {
            return Ok(false);
        }
        let (Some((first, last)), Some((lo, hi))) = (o.dirty, o.drawn()) else { return Ok(false) };
        let unit = |x: &Surface| x.row_bytes() * if x.tiled { 8 } else { 1 };
        let (lo, hi) = (lo.max(s.addr), hi.min(s.addr + s.size()));
        // what a third drew there since, or this one, is not the other's to give
        let newer = |(i, x): (usize, &Surface)| i != other && x.version > o.version && x.drawn().is_some_and(|(from, to)| from < hi && lo < to);
        if self.surfaces.iter().enumerate().any(newer) {
            return Ok(false);
        }
        if lo >= hi || (lo - s.addr) % unit(s) != 0 || (hi - s.addr) % unit(s) != 0 {
            return Ok(false);
        }
        let (from, to) = ((lo - s.addr) / s.row_bytes(), (hi - s.addr) / s.row_bytes());
        let of_its = unit(o) / o.row_bytes();
        let (read_from, read_to) = ((lo - o.addr) / unit(o) * of_its, (hi - o.addr).div_ceil(unit(o)) * of_its);
        let (gone_from, gone_to) = ((lo - o.addr).div_ceil(unit(o)) * of_its, (hi - o.addr) / unit(o) * of_its);
        let left = match (first < gone_from, gone_to < last) {
            _ if gone_from >= gone_to => o.dirty,
            (true, true) => o.dirty,
            (true, false) => Some((first, gone_from)),
            (false, true) => Some((gone_to, last)),
            (false, false) => None,
        };
        let merged = match s.dirty {
            None => (from, to),
            Some((a, b)) if b >= from && to >= a => (a.min(from), b.max(to)),
            Some(_) => return Ok(false),
        };
        let shape = |x: &Surface| {
            let Kind::Color(format) = x.kind else { unreachable!() };
            ([x.width as i32, x.height as i32, x.kind.bytes() as i32, format_index(format)], x.tiled as i32, x.texture)
        };
        let ((target_shape, target_tiled, mut target), (source_shape, source_tiled, mut source)) = (shape(s), shape(o));
        let delta = (lo - o.addr) as i32 - (from * s.row_bytes()) as i32;
        let program = match self.reinterpreter {
            Some(program) => program,
            None => {
                let program = if self.worker.here() {
                    self.reinterpret_program()?
                } else {
                    let worker = self.worker.clone();
                    worker.run(|| self.reinterpret_program())?
                };
                self.reinterpreter = Some(program);
                program
            }
        };
        let mut framebuffer = None;
        if bigger {
            flush_clears(Some(source));
            flush_clears(Some(target));
            let high = source_shape[1] as u32;
            // SAFETY: on the GL thread
            unsafe {
                source = self.through_native(other, false, &[(high - read_to, read_to - read_from)])?.0;
                (target, framebuffer) = self.native(false, target_shape[0] as u32, target_shape[1] as u32).map(|(texture, framebuffer)| (texture, Some(framebuffer)))?;
            }
        } else if !vulkan() {
            framebuffer = Some(self.framebuffer(Some(index), None)?);
        }
        let area = [0, target_shape[1] - to as i32, target_shape[0], (to - from) as i32];
        let gl = self.gl;
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let values: [(&str, &[i32]); 5] = [("target_shape", &target_shape), ("source_shape", &source_shape), ("tiled", &[target_tiled, source_tiled]), ("rows", &[from as i32, (to - from) as i32]), ("delta", &[delta])];
                if let Err(error) = vk(|vk| vk.dispatch(program, [source, target], &values, ((target_shape[0] as u32).div_ceil(8), (to - from).div_ceil(8)), area)) {
                    log::error!("Vulkan could not reinterpret a drawing, {error}");
                }
                return;
            }
            flush_clears(Some(source));
            flush_clears(Some(target));
            disturb();
            // SAFETY: on the GL thread, the framebuffer is the target's and
            // every pixel read and written lies inside them
            unsafe {
                pixels_into(&gl, program, source, framebuffer, area, area[3] == target_shape[1]);
                let location = |name: &str| gl.get_uniform_location(program, name);
                gl.uniform_4_i32_slice(location("target_shape").as_ref(), &target_shape);
                gl.uniform_4_i32_slice(location("source_shape").as_ref(), &source_shape);
                gl.uniform_2_i32(location("tiled").as_ref(), target_tiled, source_tiled);
                gl.uniform_2_i32(location("rows").as_ref(), from as i32, (to - from) as i32);
                gl.uniform_1_i32(location("delta").as_ref(), delta);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
        });
        if bigger {
            self.up_from_native(index, &[(from, to)]);
        }
        let o = &mut self.surfaces[other];
        (o.dirty, o.checked, o.stale, o.lost, o.picture, o.uniform_clear, o.border_clear) = (left, false, true, true, None, None, None);
        let s = &mut self.surfaces[index];
        (s.dirty, s.picture, s.version, s.uniform_clear, s.border_clear) = (Some(merged), None, next_version(), None, None);
        Ok(true)
    }

    fn upload(&mut self, index: usize, bytes: &[u8], ranges: &[(u32, u32)]) {
        self.surfaces[index].uniform_clear = None;
        self.surfaces[index].border_clear = None;
        let _timed = timed(2);
        self.surfaces[index].version = next_version();
        let s = &self.surfaces[index];
        let (width, height, kind, tiled, mut texture) = (s.width, s.height, s.kind, s.tiled, s.texture);
        // drawn bigger, the pixels go into the console-size twin first
        if self.scaled() {
            // SAFETY: on the GL thread, as uploads are
            match unsafe { self.native(matches!(kind, Kind::Depth(_)), width, height) } {
                Ok((native, _)) => texture = native,
                Err(error) => log::error!("could not upload a surface drawn bigger, {error}"),
            }
        }
        let pixels = (width * height) as usize;
        let part = |(from, to): (u32, u32)| ((height - to) as i32, (to - from) as i32, (height - to) as usize * width as usize * 4..(height - from) as usize * width as usize * 4);
        disturb();
        let gl = &self.gl;
        match kind {
            Kind::Color(format) => {
                let mut staging = vec![0u8; pixels * 4];
                for &range in ranges {
                    let load = (bytes, &mut staging[..], width, height, tiled, range);
                    match format {
                        ColorFormat::Rgba8 => load_rows::<4>(load, |p| ColorFormat::Rgba8.decode(&p)),
                        ColorFormat::Rgb8 => load_rows::<3>(load, |p| ColorFormat::Rgb8.decode(&p)),
                        ColorFormat::Rgb565 => load_rows::<2>(load, |p| ColorFormat::Rgb565.decode(&p)),
                        ColorFormat::Rgb5A1 => load_rows::<2>(load, |p| ColorFormat::Rgb5A1.decode(&p)),
                        ColorFormat::Rgba4 => load_rows::<2>(load, |p| ColorFormat::Rgba4.decode(&p)),
                    }
                }
                #[cfg(feature = "vulkan")]
                if vulkan() {
                    for &range in ranges {
                        let (top, count, rows) = part(range);
                        let rows = &staging[rows];
                        if let Err(error) = vk(|vk| vk.upload_to(texture, 0, 0, (0, top as u32, width, count as u32), rows)) {
                            log::error!("Vulkan could not upload a surface, {error}");
                        }
                    }
                    return self.up_from_native(index, ranges);
                }
                // SAFETY: the context is current and the staging covers the texture
                unsafe {
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    for &range in ranges {
                        let (top, count, rows) = part(range);
                        let rows = &staging[rows];
                        rest(&gl);
                        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, top, width as i32, count, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(rows)));
                    }
                }
            }
            Kind::Depth(sample) => {
                let mut staging = vec![0u8; pixels * 4];
                for &range in ranges {
                    load_depth(sample, (bytes, &mut staging[..], width, height, true, range));
                }
                #[cfg(feature = "vulkan")]
                if vulkan() {
                    for &range in ranges {
                        let (top, count, rows) = part(range);
                        let rows = &staging[rows];
                        if let Err(error) = vk(|vk| vk.upload_depth(texture, top as u32, (width, count as u32), rows)) {
                            log::error!("Vulkan could not upload a depth surface, {error}");
                        }
                    }
                    return self.up_from_native(index, ranges);
                }
                // Panfrost reads a little past the end of its own copy, which
                // fails where a 240 wide one fills its last page (Mesa 25.0.7).
                // the last row goes by itself
                let panfrost = RENDERER.get().is_some_and(|renderer| renderer.contains("Panfrost"));
                let apart = |&(from, to): &(u32, u32)| {
                    let cut = if panfrost && (to - from) * width * 4 % 4096 == 0 { to - 1 } else { to };
                    [(from, cut), (cut, to)].into_iter().filter(|(from, to)| from < to)
                };
                // SAFETY: as above
                unsafe {
                    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    for range in ranges.iter().flat_map(apart) {
                        let (top, count, rows) = part(range);
                        let rows = &staging[rows];
                        rest(&gl);
                        gl.tex_sub_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            0,
                            top,
                            width as i32,
                            count,
                            glow::DEPTH_STENCIL,
                            glow::UNSIGNED_INT_24_8,
                            glow::PixelUnpackData::Slice(Some(rows)),
                        );
                    }
                }
            }
        }
        self.up_from_native(index, ranges);
    }

    /// rows just uploaded into a surface drawn bigger's console-size twin,
    /// drawn up into it.
    fn up_from_native(&mut self, index: usize, ranges: &[(u32, u32)]) {
        if self.scaled() {
            let height = self.surfaces[index].height;
            let rows: Vec<(u32, u32)> = ranges.iter().map(|&(from, to)| (height - to, to - from)).collect();
            // SAFETY: on the GL thread, as uploads are
            if let Err(error) = unsafe { self.through_native(index, true, &rows) } {
                log::error!("could not upload a surface drawn bigger, {error}");
            }
        }
    }

    fn clear(&mut self, index: usize, pixel: &[u8]) -> Result<(), String> {
        let _timed = timed(3);
        let (addr, width, height, tiled, cur_q) = {
            let s = &self.surfaces[index];
            (s.addr, s.width, s.height, s.tiled, (s.qx, s.qy))
        };
        if tiled {
            let want = self.desired_quarters(addr, width, height, tiled);
            if want != cur_q {
                self.resize_surface(index, want)?;
            }
        }
        self.surfaces[index].version = next_version();
        let kind = self.surfaces[index].kind;
        let framebuffer = match kind {
            Kind::Color(_) => self.framebuffer(Some(index), None)?,
            Kind::Depth(_) => self.framebuffer(None, Some(index))?,
        };
        let (texture, pixel) = (self.surfaces[index].texture, pixel.to_vec());
        let gl = self.gl;
        let deferred = !self.worker.here();
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let _ = (deferred, framebuffer);
                vk(|vk| vk.clear(texture, kind, &pixel));
                return;
            }
            local(|local| {
                local.clears.retain(|clear| clear.texture != texture);
                if deferred {
                    local.clears.push(Clear { texture, framebuffer, kind, pixel });
                    return;
                }
                local.disturbed = true;
                // SAFETY: on the GL thread, the framebuffer holds the surface
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    clear_bound(&gl, kind, &pixel);
                }
            })
        });
        Ok(())
    }

    pub(crate) fn filled(&mut self, addr: u32, bytes: &[u8]) -> Result<(), String> {
        let _timed = timed(11);
        self.current()?;
        let end = addr as u64 + bytes.len() as u64;
        for index in 0..self.surfaces.len() {
            let surface = &self.surfaces[index];
            if !surface.overlaps(addr, bytes.len() as u32) {
                continue;
            }
            let size = surface.size() as usize;
            if surface.addr < addr || surface.addr as u64 + size as u64 > end {
                self.surfaces[index].checked = false;
                continue;
            }
            let offset = (surface.addr - addr) as usize;
            let filled = &bytes[offset..offset + size];
            let bpp = surface.kind.bytes() as usize;
            let uniform = filled.iter().enumerate().take(12).all(|(i, &b)| b == filled[i % bpp]);
            if !uniform {
                let surface = &mut self.surfaces[index];
                surface.dirty = None;
                surface.checked = false;
                continue;
            }
            let pixel = filled[..bpp].to_vec();
            self.clear(index, &pixel)?;
            let surface = &mut self.surfaces[index];
            surface.uniform_clear = matches!(surface.kind, Kind::Color(_)).then(|| pixel.clone());
            surface.border_clear = matches!(surface.kind, Kind::Color(_)).then(|| (None, pixel));
            surface.shadow.clear();
            surface.shadow.extend_from_slice(&bytes[offset..offset + size]);
            surface.dirty = None;
            (surface.stale, surface.lost) = (false, false);
            surface.checked = false;
            surface.picture = None;
        }
        Ok(())
    }

    /// whether memory still holds what a surface keeps of it, nothing wrote
    /// there since it was looked at.
    fn keeps(&self, index: usize) -> bool {
        let s = &self.surfaces[index];
        s.shadow.len() == s.size() as usize && crate::journal::written_since(s.matched.0, s.addr, s.size()).0 == crate::journal::Written::Nothing
    }

    /// the surfaces in the range that do.
    pub(crate) fn keeping(&self, addr: u32, len: u32) -> Vec<usize> {
        (0..self.surfaces.len()).filter(|&index| self.surfaces[index].overlaps(addr, len) && self.keeps(index)).collect()
    }

    /// memory under a surface as it is now, once the surface is drawn whole:
    /// what the CPU wrote there before is older.
    fn remember<M: GpuMemory>(&mut self, memory: &mut M, index: usize) {
        let (now, flushes) = (crate::journal::now(), self.flushes);
        // looked at in half the time others trust it for, so before they doubt it
        let kept = flushes - self.surfaces[index].matched.1 < SURFACE_TRUSTED_FLUSHES / 2 && self.keeps(index);
        let s = &mut self.surfaces[index];
        if !s.checked && !kept {
            s.shadow.resize(s.size() as usize, 0);
            memory.read(s.addr, &mut s.shadow);
            s.matched = (now, flushes);
        }
        (s.checked, s.stale, s.settled, s.alone) = (true, false, (0, s.height), false);
    }

    /// a fill of exactly a surface with one value, in fast mode, clears it
    /// on the GPU alone and leaves the memory to its next write back, so those
    /// in keeping still do.
    pub(crate) fn fill_only<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32, pattern: &[u8], keeping: &[usize]) -> Result<bool, String> {
        if !crate::fast_with(crate::speedup::CLEARS) {
            return Ok(false);
        }
        let Some(index) = self.surfaces.iter().position(|s| s.addr == addr && s.size() == len) else { return Ok(false) };
        let bpp = self.surfaces[index].kind.bytes() as usize;
        if !bpp.is_multiple_of(pattern.len()) {
            return Ok(false);
        }
        let pixel: Vec<u8> = pattern.iter().copied().cycle().take(bpp).collect();
        self.current()?;
        self.clear(index, &pixel)?;
        let surface = &mut self.surfaces[index];
        surface.uniform_clear = matches!(surface.kind, Kind::Color(_)).then(|| pixel.clone());
        surface.border_clear = matches!(surface.kind, Kind::Color(_)).then(|| (None, pixel));
        crate::mark_drawn(surface.addr, surface.size());
        (surface.dirty, surface.checked, surface.picture) = (Some((0, surface.height)), false, None);
        let now = crate::journal::now();
        keeping.iter().for_each(|&kept| self.surfaces[kept].matched.0 = now);
        self.remember(memory, index);
        // what the surfaces inside the fill drew before it is gone
        let end = addr as u64 + len as u64;
        for (other, s) in self.surfaces.iter_mut().enumerate() {
            if other != index && s.dirty.is_some() && s.addr >= addr && s.addr as u64 + s.size() as u64 <= end {
                (s.dirty, s.checked, s.stale, s.lost, s.shadow, s.picture, s.uniform_clear, s.border_clear) = (None, false, true, true, Vec::new(), None, None, None);
            }
        }
        Ok(true)
    }

    pub(crate) fn prepare_read<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32, texture: Option<&crate::raster::DrawnTexture>) -> Result<(), String> {
        if self.surfaces.iter().any(|s| s.dirty_overlaps(addr, len)) {
            let details = match texture {
                Some(t) => format!("a {}x{} {:?} texture", t.width, t.height, t.format),
                None => "a texture in a format no drawing has".to_owned(),
            };
            left_to_cpu("a texture read", addr, len, details, &self.surfaces);
            sync_why("sync to read");
            self.sync(memory, addr, len)?;
        }
        Ok(())
    }

    pub(crate) fn before_fill<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32, width: u32) -> Result<(), String> {
        let end = addr as u64 + len as u64;
        let (dropped, mut partial): (Vec<usize>, Vec<usize>) = (0..self.surfaces.len())
            .filter(|&i| {
                let s = &self.surfaces[i];
                s.dirty_overlaps(addr, len) && (s.addr < addr || s.addr as u64 + s.size() as u64 > end)
            })
            .partition(|&i| matches!(self.surfaces[i].kind, Kind::Depth(_)) && crate::fast_with(crate::speedup::CLEARS));
        // a depth buffer a fill runs over in part is another buffer's memory
        // by now, its depth past the fill went with the frame that drew it:
        // Smash clears its bottom screen over the top screen's depth
        for index in dropped {
            let s = &mut self.surfaces[index];
            s.shadow.resize(s.size() as usize, 0);
            memory.read(s.addr, &mut s.shadow);
            (s.dirty, s.checked, s.picture) = (None, false, None);
        }
        // a fill takes the first or last rows of a drawing from it, instead of
        // sending the drawing to memory, as Smash and Kid Icarus clear theirs.
        // the row it ends in the middle of goes too.
        let gpu_only = crate::fast_with(crate::speedup::CLEARS) && self.surfaces.iter().find(|s| s.addr == addr && s.size() == len).is_some_and(|s| s.kind.bytes().is_multiple_of(width));
        partial.retain(|&index| {
            let took = self.fill_takes_rows(index, addr, end, crate::fast_with(crate::speedup::CLEARS));
            let s = &mut self.surfaces[index];
            s.lost |= took;
            if took && !gpu_only {
                (s.stale, s.checked) = (true, false);
            }
            !took
        });
        if !partial.is_empty() {
            self.write_back(memory, partial)?;
        }
        Ok(())
    }

    /// rows a transfer or a draw is about to fill: nothing there has to come
    /// over or go to memory first, as in Paper Mario's top picture. torn takes
    /// rows covered in part too.
    fn takes_rows(&mut self, start: u32, (width, height): (u32, u32), kind: Kind, tiled: bool, rows: (u32, u32), torn: bool) {
        let own = |s: &Surface| s.addr == start && s.width == width && s.height == height && s.kind == kind && s.tiled == tiled;
        let merged = match self.surfaces.iter().find(|s| own(s)).map(|s| s.dirty) {
            Some(Some((first, last))) if rows.0 <= last && first <= rows.1 => (rows.0.min(first), rows.1.max(last)),
            Some(None) => rows,
            _ if rows == (0, height) => rows,
            _ => return,
        };
        let row = width * kind.bytes();
        let (addr, end) = (start + rows.0 * row, (start + rows.1 * row) as u64);
        // one drawn since over other rows of its drawing stays the newer there
        let newer = |s: &Surface, (from, to): (u32, u32)| self.surfaces.iter().any(|o| o.version > s.version && from < to && o.dirty_overlaps(from, to - from));
        if self.surfaces.iter().find(|s| own(s)).is_some_and(|s| s.drawn().is_some_and(|(from, to)| newer(s, (from, addr.min(to))) || newer(s, (from.max(end as u32), to)))) {
            return;
        }
        for index in 0..self.surfaces.len() {
            let s = &self.surfaces[index];
            if own(s) {
                // newer than what others keep of rows it covers in part
                (self.surfaces[index].dirty, self.surfaces[index].version) = (Some(merged), next_version());
            } else if s.dirty_overlaps(addr, (end - addr as u64) as u32) {
                let taken = self.fill_takes_rows(index, addr, end, torn);
                let s = &mut self.surfaces[index];
                s.checked = false;
                if taken {
                    (s.stale, s.lost, s.picture, s.uniform_clear, s.border_clear) = (true, true, None, None, None);
                }
            }
        }
    }

    /// a drawing's dirty rows without the whole ones at their start or end that
    /// a fill covers. torn takes rows covered in part too.
    fn fill_takes_rows(&mut self, index: usize, addr: u32, end: u64, torn: bool) -> bool {
        let s = &mut self.surfaces[index];
        let Some((first, last)) = s.dirty else { return false };
        let (rows, size) = (if s.tiled { 8 } else { 1 }, s.size() as i64);
        let unit = (s.row_bytes() * rows) as i64;
        let (mut from, mut to) = (addr as i64 - s.addr as i64, end as i64 - s.addr as i64);
        if torn {
            (from, to) = (from.div_euclid(unit) * unit, (to + unit - 1).div_euclid(unit) * unit);
        }
        if !matches!(s.kind, Kind::Color(_)) || (from > 0 && from % unit != 0) || (to < size && to % unit != 0) {
            return false;
        }
        let (from, to) = (from.max(0) as u32 / unit as u32 * rows, if to >= size { s.height } else { to as u32 / unit as u32 * rows });
        s.dirty = match (from <= first, to >= last) {
            (true, true) => None,
            (true, false) if to > first => Some((to, last)),
            (false, true) if from < last => Some((first, from)),
            _ => return false,
        };
        true
    }

    /// the ranges that are a drawing's, whole, not written back yet.
    pub(crate) fn drawn_over(&self, ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
        self.surfaces.iter().filter(|s| s.dirty.is_some()).map(|s| (s.addr, s.size())).filter(|range| ranges.contains(range)).collect()
    }

    /// memory replaced whole, as by a loaded state: the surfaces go without
    /// being written back, with the copies made from them.
    pub(crate) fn forget<M: GpuMemory>(&mut self, memory: &mut M) -> Result<(), String> {
        self.surfaces.iter_mut().for_each(|s| s.dirty = None);
        let all: Vec<usize> = (0..self.surfaces.len()).collect();
        self.let_go_of(memory, &all)?;
        self.aa_div.clear();
        self.aa_forbidden.clear();
        (self.fragment, self.stamped, self.tables) = (None, None, None);
        #[cfg(feature = "vulkan")]
        if vulkan() {
            self.worker.post_keeping(|| {
                let _ = vk(|vk| -> Result<(), String> {
                    vk.purge_resident();
                    Ok(())
                });
            });
        }
        Ok(())
    }

    pub(crate) fn before_overwrite<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32) -> Result<(), String> {
        let end = addr as u64 + len as u64;
        for s in &mut self.surfaces {
            let Some((start, stop)) = s.dirty else { continue };
            let (from, to) = (s.addr as u64 + (start * s.row_bytes()) as u64, s.addr as u64 + (stop * s.row_bytes()) as u64);
            if addr as u64 <= from && to <= end {
                s.dirty = None;
                s.shadow = Vec::new();
                s.picture = None;
                s.uniform_clear = None;
                s.border_clear = None;
            }
        }
        sync_why("sync before overwriting");
        self.sync(memory, addr, len)
    }

    pub(crate) fn flush<M: GpuMemory>(&mut self, memory: &mut M) -> Result<(), String> {
        if !self.worker.here() {
            let worker = self.worker.clone();
            wait_from("flush");
            return worker.run(|| self.flush(memory));
        }
        let dirty = (0..self.surfaces.len()).filter(|&i| self.surfaces[i].dirty.is_some()).collect();
        self.write_back(memory, dirty)?;
        self.end_batch();
        Ok(())
    }

    fn end_batch(&mut self) {
        self.send_batch();
        self.batch_over();
    }

    /// the batch to the GPU now, as GL's driver sends it, rather than when
    /// something waits for it: a GPU left idle meanwhile clocks down.
    fn send_batch(&mut self) {
        #[cfg(feature = "vulkan")]
        if vulkan() {
            self.worker.post_keeping(|| {
                if let Err(error) = vk(|vk| vk.send()) {
                    log::error!("Vulkan could not send a batch, {error}");
                }
            });
        }
    }

    /// what nothing uses any more goes, and more than that with memory short.
    fn batch_over(&mut self) {
        for surface in &mut self.surfaces {
            surface.checked = false;
        }
        self.flushes += 1;
        let flushes = self.flushes;
        if flushes.is_multiple_of(60) && std::env::var_os("ZAKURO_GLES_TIMES").is_some() {
            report_times();
        }
        if flushes.is_multiple_of(600) {
            log::debug!("{} surfaces, {} textures, {} programs", self.surfaces.len(), self.textures.len(), self.programs.len());
        }
        // the system near killing the program for its memory, on a handheld
        // whose driver keeps what each new shader took: Miku on an RG DS
        // Plus climbed to 740 MiB over a few songs
        if flushes.is_multiple_of(120) && self.room_made.is_none_or(|at| flushes - at > self.room_wait) {
            if let Some((available, low)) = memory_available_mib().filter(|&(mib, low)| mib < low) {
                // the driver keeping what it took, a purge gives little back,
                // and one every few seconds is a hitch every few seconds. next
                // to nothing left, it's that or the system ending the game
                let most = if programs::low_ram() && available < 64 { 600 } else { 9600 };
                self.room_wait = if self.room_made.is_some() && available < self.room_left + 32 { (self.room_wait * 2).min(most) } else { 600 };
                self.room_left = available;
                self.make_room(&format!("{available} MiB of memory left, under {low}"));
            }
        }
        let mut gone = Vec::new();
        self.textures.retain(|_, texture| {
            // one whose texels the cache let go of, for new ones at the same
            // place, is never asked for again: a video's every picture would
            // stay its 600 batches otherwise, memory running out on a 1 GB
            // handheld
            let replaced = Arc::strong_count(&texture.token) == 1;
            let keep = flushes - texture.used < TEXTURE_KEEP_FLUSHES && !replaced;
            if !keep {
                gone.extend([Some(texture.texture), texture.alpha].into_iter().flatten());
            }
            keep
        });
        if !gone.is_empty() {
            let gl = self.gl;
            self.worker.post_keeping(move || {
                disturb();
                for texture in gone {
                    // SAFETY: on the GL thread, after every draw that used it
                    unsafe { delete_texture(&gl, texture) };
                }
            });
        }
    }

    /// lets go of what the driver holds that can be made again when a build
    /// failed or memory runs low: textures, vertex arrays and programs not
    /// drawn with for a while. once a batch at most.
    fn make_room(&mut self, why: &str) {
        if self.room_made == Some(self.flushes) {
            return;
        }
        self.room_made = Some(self.flushes);
        // drawn bigger, the next draw lets go of surfaces, writing them back
        if self.scaled() {
            self.retire_at = self.flushes;
        }
        // the batch being made keeps what its draws already took
        let mut textures = Vec::new();
        let flushes = self.flushes;
        self.textures.retain(|_, texture| {
            let keep = texture.used == flushes;
            if !keep {
                textures.extend([Some(texture.texture), texture.alpha].into_iter().flatten());
            }
            keep
        });
        let recent = self.flushes.saturating_sub(PROGRAM_KEEP_FLUSHES);
        let mut programs = Vec::new();
        let used = &self.program_used;
        self.programs.retain(|_, program| {
            let keep = used.get(program).is_some_and(|&at| at >= recent);
            if !keep {
                programs.push(*program);
            }
            keep
        });
        for program in &programs {
            self.program_used.remove(program);
            self.fingerprints.1.remove(program);
        }
        self.fragment = None;
        self.stamped = None;
        log::warn!("{why}: letting go of {} textures, {} programs and the vertex arrays kept on the GPU", textures.len(), programs.len());
        let gl = self.gl;
        self.worker.post_keeping(move || {
            disturb();
            local(|local| {
                local.resident.buffers.clear();
                for (buffer, _, _) in local.resident.slabs.drain(..) {
                    // SAFETY: on the GL thread, after every draw that used it
                    unsafe { gl.delete_buffer(buffer) };
                }
                (local.resident.bytes, local.resident.filled) = (0, 0);
                (local.cache.resident, local.cache.stride) = (None, None);
            });
            // SAFETY: on the GL thread, after every draw that used them, the
            // finish letting the driver take their memory back
            unsafe {
                textures.into_iter().for_each(|texture| delete_texture(&gl, texture));
                programs.into_iter().for_each(|program| delete_program(&gl, program));
                if !vulkan() {
                    gl.finish();
                }
            }
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let _ = vk(|vk| -> Result<(), String> {
                    vk.purge_resident();
                    Ok(())
                });
            }
            programs::trim_heap();
        });
    }

    pub(crate) fn cpu_wrote(&mut self, addr: u32, len: u32) {
        self.surfaces.iter_mut().filter(|s| s.overlaps(addr, len)).for_each(|s| s.checked = false);
    }

    pub(crate) fn sync<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32) -> Result<(), String> {
        if !self.surfaces.iter().any(|s| s.dirty_overlaps(addr, len)) {
            self.surfaces.iter_mut().filter(|s| s.overlaps(addr, len)).for_each(|s| s.checked = false);
            return Ok(());
        }
        if !self.worker.here() {
            let worker = self.worker.clone();
            wait_from(SYNC_WHY.with(|cell| cell.replace("sync")));
            return worker.run(|| self.sync(memory, addr, len));
        }
        let overlapping: Vec<usize> = (0..self.surfaces.len()).filter(|&i| self.surfaces[i].overlaps(addr, len)).collect();
        let dirty: Vec<usize> = overlapping.iter().copied().filter(|&i| self.surfaces[i].dirty_overlaps(addr, len)).collect();
        self.write_back(memory, dirty)?;
        for i in overlapping {
            self.surfaces[i].checked = false;
        }
        Ok(())
    }

    fn graphics(&self, vertex: &str, fragment: &str) -> Result<glow::Program, String> {
        link(&self.gl, vertex, fragment)
    }

    pub(crate) fn present(&mut self, shown: [Option<(crate::PanelImage, [i32; 4])>; 2], cursor: Option<(i32, i32)>, overlays: Vec<Arc<crate::Overlay>>, smooth: bool, interpolate: Option<crate::Timing>, frames: u32) {
        if self.precache.is_some() {
            self.precache_some(std::time::Duration::from_millis(100));
        } else if self.precache_stamp.is_some() {
            self.take_compiled(false);
        }
        #[cfg(feature = "vulkan")]
        if self.kept_pipelines.is_some() {
            self.make_kept_pipelines(std::time::Duration::from_millis(100));
        }
        let mut parts = Vec::new();
        for (index, item) in shown.into_iter().enumerate() {
            let Some((image, area)) = item else { continue };
            match image {
                crate::PanelImage::Gpu(screen) => {
                    let (width, height) = screen.size;
                    let found = self.surfaces.iter().find(|s| {
                        s.addr == screen.addr && s.width == width && s.height == height && s.kind == Kind::Color(screen.format) && !s.tiled
                    });
                    if let Some(s) = found {
                        let up = |length: u32| self.up(length) as i32;
                        let full = s.width == screen.columns && screen.rows.0 == 0 && screen.rows.1 == s.height;
                        let screen = [up(screen.rows.1), up(screen.columns), up(s.height), up(screen.rows.0)];
                        let top = index == 0;
                        // the bottom screen too once it is drawn bigger, its pixels no longer the console's
                        let smooth = smooth && (top || self.scaled());
                        let mid = self.mids.iter().flatten().find(|mid| top && mid.addr == s.addr && mid.version == Some(s.version)).map(|mid| mid.texture);
                        parts.push(Part::Surface { texture: s.texture, screen, area, smooth, top, full, picture: interpolate.filter(|_| top).map(|timing| (s.version, timing)), mid });
                    }
                }
                crate::PanelImage::Pixels(pixels, width, height) => parts.push(Part::Pixels { index, pixels, width, height, area, smooth: smooth && index == 0 }),
            }
        }
        if let Some((x, y)) = cursor {
            parts.push(Part::Cursor { x, y });
        }
        parts.extend(overlays.into_iter().map(Part::Overlay));
        // with two waiting for the panel already, this one waits its turn:
        // dropped, its frame would have been drawn for nothing, where held
        // up, the title falls behind and skips drawing frames instead
        let held = std::time::Instant::now();
        while self.presenting.load(std::sync::atomic::Ordering::Acquire) >= 2 {
            std::thread::park_timeout(std::time::Duration::from_millis(2));
        }
        crate::PANEL_HELD.fetch_add(held.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        self.presenting.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let (presenting, waiter) = (self.presenting.clone(), std::thread::current());
        let gl = self.gl;
        self.worker.post_now(move || {
            let mut parts = parts;
            // the shown screens' clears, those of pictures still being drawn
            // wait for their draws
            #[cfg(feature = "vulkan")]
            let mut reads = Vec::new();
            for (_index, part) in parts.iter_mut().enumerate() {
                if let Part::Surface { texture, .. } = part {
                    flush_clears(Some(*texture));
                }
                // read back for the panel's GL where that has no way into Vulkan's images
                #[cfg(feature = "vulkan")]
                if let (true, Part::Surface { texture, top, .. }) = (vulkan(), part) {
                    // SAFETY: on the GL thread
                    match unsafe { mirrored(&gl, *texture, !*top as usize) } {
                        Some(mirror) => *texture = mirror,
                        None => match unsafe { plane_later(&gl, *texture) } {
                            Some((read, plane)) => reads.push((_index, read, Some(plane))),
                            None => match vk(|vk| vk.read_later(*texture)) {
                                Ok(read) => reads.push((_index, read, None)),
                                Err(error) => log::error!("Vulkan could not show a screen, {error}"),
                            },
                        },
                    }
                }
            }
            sim_present(&gl);
            #[cfg(feature = "vulkan")]
            if !reads.is_empty() || late_done().is_some() {
                if let Err(error) = vk(|vk| vk.send()) {
                    log::error!("Vulkan could not send its work, {error}");
                }
                LATE.with_borrow_mut(|late| late.push_back(Late { parts, reads, frames, presenting, waiter }));
                return;
            }
            show_counted(gl, parts, frames, &presenting, &waiter);
        });
    }

    /// a depth surface's depth and stencil packed into color and read, from
    /// its console-size twin when it is drawn bigger.
    fn read_depth(&mut self, index: usize, native: Option<glow::Texture>, (x, y, w, h): (i32, i32, i32, i32), data: &mut [u8]) -> Result<(), String> {
        let _timed = timed(4);
        disturb();
        let (depth, stencil, empty) = match self.packers {
            Some(packers) => packers,
            None => {
                let depth = self.graphics(PACK_VERTEX_SOURCE, PACK_DEPTH_SOURCE)?;
                let stencil = self.graphics(PACK_VERTEX_SOURCE, PACK_STENCIL_SOURCE)?;
                // SAFETY: the context is current
                let empty = unsafe { self.gl.create_vertex_array()? };
                self.packers = Some((depth, stencil, empty));
                (depth, stencil, empty)
            }
        };
        let gl = &self.gl;
        let surface = &mut self.surfaces[index];
        let (width, height, texture) = (surface.width as i32, surface.height as i32, native.unwrap_or(surface.texture));
        let with_stencil = surface.kind == Kind::Depth(4);
        // SAFETY: the context is current, the packed texture is the size of
        // the surface and the buffer covers it
        unsafe {
            let (_, framebuffer) = match surface.packed {
                Some(made) => made,
                None => {
                    let packed = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(packed));
                    gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, width, height);
                    let framebuffer = gl.create_framebuffer()?;
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(packed), 0);
                    surface.packed = Some((packed, framebuffer));
                    (packed, framebuffer)
                }
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            gl.viewport(0, 0, width, height);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(x, y, w, h);
            gl.disable(glow::BLEND);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::STENCIL_TEST);
            gl.bind_vertex_array(Some(empty));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_sampler(0, None);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.color_mask(true, true, true, true);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0; 4]);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::DEPTH_COMPONENT as i32);
            // the finishes only split the timings: GL keeps the passes in
            // order and the read waits on them
            let pending = timed(15);
            if pending.is_some() {
                gl.finish();
            }
            drop(pending);
            let pass = timed(12);
            gl.use_program(Some(depth));
            gl.uniform_1_i32(gl.get_uniform_location(depth, "depth").as_ref(), 0);
            gl.color_mask(true, true, true, false);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            if pass.is_some() {
                gl.finish();
            }
            drop(pass);
            if with_stencil {
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::STENCIL_INDEX as i32);
                let pass = timed(13);
                gl.use_program(Some(stencil));
                gl.uniform_1_i32(gl.get_uniform_location(stencil, "stencil").as_ref(), 0);
                gl.color_mask(false, false, false, true);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::DEPTH_STENCIL_TEXTURE_MODE, glow::DEPTH_COMPONENT as i32);
                if pass.is_some() {
                    gl.finish();
                }
                drop(pass);
            }
            let _pass = timed(14);
            gl.disable(glow::SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.read_pixels(x, y, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(data)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
        Ok(())
    }

    /// whether the CPU wrote here since the GPU last looked: a title may keep
    /// its heap in a freed buffer, so the rows that would go out are compared.
    fn written_over<M: GpuMemory>(&self, memory: &mut M, index: usize) -> bool {
        let s = &self.surfaces[index];
        let Some((from, to)) = s.drawn().filter(|_| s.shadow.len() == s.size() as usize) else { return false };
        let shadow = &s.shadow[(from - s.addr) as usize..(to - s.addr) as usize];
        match memory.slice(from, shadow.len()) {
            Some(now) => now != shadow,
            None => {
                let mut now = vec![0u8; shadow.len()];
                memory.read(from, &mut now);
                now != shadow
            }
        }
    }

    fn write_back<M: GpuMemory>(&mut self, memory: &mut M, mut dirty: Vec<usize>) -> Result<(), String> {
        dirty.retain(|&i| self.surfaces[i].dirty.is_some());
        // nothing to write, the GL thread's work needn't be waited on
        if dirty.is_empty() {
            return Ok(());
        }
        if !self.worker.here() {
            let worker = self.worker.clone();
            wait_from("write_back");
            return worker.run(|| self.write_back(memory, dirty));
        }
        let _timed = timed(5);
        sim_wait(&self.gl);
        self.current()?;
        // an older drawing of a row one shares goes too, or it would be all
        // that is left of the row
        while let Some(older) = (0..self.surfaces.len()).find(|older| {
            let o = &self.surfaces[*older];
            !dirty.contains(older) && dirty.iter().any(|&i| self.surfaces[i].version > o.version && self.surfaces[i].drawn().is_some_and(|(from, to)| o.dirty_overlaps(from, to - from)))
        }) {
            dirty.push(older);
        }
        // a row two drawings share goes out from the newer last
        dirty.sort_by_key(|&i| self.surfaces[i].version);
        for index in dirty {
            let s = &self.surfaces[index];
            let (width, height, tiled, kind, texture) = (s.width, s.height, s.tiled, s.kind, s.texture);
            let (addr, (first, last)) = (s.addr, s.dirty.unwrap_or((0, height)));
            let written = self.written_over(memory, index);
            if written {
                log::debug!("the CPU wrote over 0x{addr:08X} since it was drawn, the drawing stays out of memory");
                let surface = &mut self.surfaces[index];
                (surface.dirty, surface.checked, surface.picture) = (None, false, None);
                continue;
            }
            let mut data = vec![0u8; (width * height * 4) as usize];
            // drawn bigger, it comes down to the console's size first
            // SAFETY: on the GL thread, as write backs are
            let native = if self.scaled() { Some(unsafe { self.through_native(index, false, &[(0, height)])? }) } else { None };
            let _ = texture;
            match kind {
                #[cfg(feature = "vulkan")]
                Kind::Color(_) if vulkan() => data = vk(|vk| vk.read(native.map_or(texture, |(native, _)| native), 4))?,
                #[cfg(feature = "vulkan")]
                Kind::Depth(_) if vulkan() => data = vk(|vk| vk.read_depth(native.map_or(texture, |(native, _)| native)))?,
                Kind::Color(_) => {
                    let framebuffer = match native {
                        Some((_, framebuffer)) => framebuffer,
                        None => self.framebuffer(Some(index), None)?,
                    };
                    disturb();
                    let gl = &self.gl;
                    // SAFETY: the context is current, the buffer covers the surface
                    unsafe {
                        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
                        gl.read_buffer(glow::COLOR_ATTACHMENT0);
                        gl.read_pixels(0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut data)));
                        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                    }
                }
                Kind::Depth(_) => self.read_depth(index, native.map(|(texture, _)| texture), (0, 0, width as i32, height as i32), &mut data)?,
            }
            let s = &self.surfaces[index];
            let bpp = kind.bytes() as usize;
            let mut bytes = vec![0u8; (width * height) as usize * bpp];
            let rows = (first, last);
            match kind {
                Kind::Color(ColorFormat::Rgba8) => store_rows::<4>(&data, &mut bytes, width, height, tiled, rows, |p| [p[3], p[2], p[1], p[0]]),
                Kind::Color(ColorFormat::Rgb8) => store_rows::<3>(&data, &mut bytes, width, height, tiled, rows, |p| [p[2], p[1], p[0]]),
                Kind::Color(format) => store_rows::<2>(&data, &mut bytes, width, height, tiled, rows, |p| {
                    let mut out = [0; 2];
                    format.encode(p, &mut out);
                    out
                }),
                Kind::Depth(sample) => {
                    for y in first..last {
                        for x in 0..width {
                            let at = (((height - 1 - y) * width + x) * 4) as usize;
                            let out = morton_offset(x, y, width, sample) as usize;
                            let d24 = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], 0]);
                            match sample {
                                2 => {
                                    let d16 = ((d24 as u64 * 0xFFFF + 0x7F_FFFF) / 0xFF_FFFF) as u16;
                                    bytes[out..out + 2].copy_from_slice(&d16.to_le_bytes());
                                }
                                3 => bytes[out..out + 3].copy_from_slice(&d24.to_le_bytes()[..3]),
                                _ => bytes[out..out + 4].copy_from_slice(&(d24 | (data[at + 3] as u32) << 24).to_le_bytes()),
                            }
                        }
                    }
                }
            }
            let row = s.row_bytes() as usize;
            let end = (last as usize * row).min(bytes.len() - s.tail_gap as usize);
            let out = first as usize * row..end;
            memory.write(addr + out.start as u32, &bytes[out.clone()]);
            crate::journal::note(addr + out.start as u32, out.len() as u32);
            // and what another drawing there keeps of memory has it, it is no write of the CPU's
            let (written, to) = (addr as usize + first as usize * row, addr as usize + end);
            for (i, x) in self.surfaces.iter_mut().enumerate() {
                let (at, row) = (x.addr as usize, x.row_bytes() as usize);
                let Some((a, b)) = x.dirty.filter(|_| i != index && x.shadow.len() == x.size() as usize) else { continue };
                let (from, until) = (written.max(at + a as usize * row), to.min(at + b as usize * row));
                if from < until {
                    x.shadow[from - at..until - at].copy_from_slice(&bytes[from - addr as usize..until - addr as usize]);
                }
            }
            // memory holds what was just written. around it the texture has
            // what the shadow says, which others may have written over since
            let (now, flushes) = (crate::journal::now(), self.flushes);
            let surface = &mut self.surfaces[index];
            if (first, last) == (0, height) {
                (surface.shadow, surface.matched) = (bytes, (now, flushes));
            } else if surface.shadow.len() == bytes.len() {
                surface.shadow[first as usize * row..end].copy_from_slice(&bytes[first as usize * row..end]);
            } else {
                surface.lost = true;
            }
            surface.dirty = None;
        }
        self.end_batch();
        Ok(())
    }

    fn texture(&mut self, bound: &BoundTexture) -> Result<(glow::Texture, Option<glow::Texture>), String> {
        let _timed = timed(6);
        if let Some(material) = &bound.replacement {
            if let Some(texture) = self.replacement(material)? {
                return Ok((texture, None));
            }
        }
        let key = Arc::as_ptr(&bound.token) as usize;
        if let Some(texture) = self.textures.get_mut(&key) {
            texture.used = self.flushes;
            return Ok((texture.texture, texture.alpha));
        }
        if bound.texels.is_empty() && bound.packed.is_none() {
            return Err("the texture's bytes were let go of".into());
        }
        // its texels go up after the draws before
        let texture = self.texture_name()?;
        let alpha = match bound.packed {
            Some((Packing::Etc1A4, _)) => Some(self.texture_name()?),
            _ => None,
        };
        let (gl, texels, packed, width, height, levels, cube) = (self.gl, bound.texels.clone(), bound.packed.clone(), bound.width as i32, bound.height as i32, bound.levels as i32, bound.cube);
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                use glow::{GREEN, ONE, RED, ZERO};
                if let Some((Packing::Etc1 | Packing::Etc1A4, blocks)) = &packed {
                    let (width, height, levels) = (width as u32, height as u32, levels as u32);
                    let (mut colors, mut alphas, mut at) = (Vec::new(), Vec::new(), 0);
                    for level in 0..levels {
                        let (width, height) = (width >> level, height >> level);
                        colors.push((level, 0, width, height, at));
                        at += (width * height / 2) as usize;
                        if alpha.is_some() {
                            alphas.push((level, 0, width, height, at));
                            at += (width * height) as usize;
                        }
                    }
                    let mut made = vk(|vk| vk.storage(texture, glow::COMPRESSED_RGB8_ETC2, (width, height), levels, false, None).and_then(|_| vk.upload_levels(texture, &blocks[..at], &colors)));
                    if let Some(alpha) = alpha {
                        made = made.and_then(|_| vk(|vk| vk.storage(alpha, glow::R8, (width, height), levels, false, None).and_then(|_| vk.upload_levels(alpha, &blocks[..at], &alphas))));
                    }
                    if let Err(error) = made {
                        log::error!("Vulkan could not make a compressed texture, {error}");
                    }
                    return;
                }
                let (internal, swizzle, bytes_each, bytes) = match &packed {
                    Some((Packing::Rgb565, bytes)) => (glow::RGB565, None, 2, &bytes[..]),
                    Some((Packing::Rgba5551, bytes)) => (glow::RGB5_A1, None, 2, &bytes[..]),
                    Some((Packing::Rgba4, bytes)) => (glow::RGBA4, None, 2, &bytes[..]),
                    Some((Packing::Luminance, bytes)) => (glow::R8, Some([RED, RED, RED, ONE]), 1, &bytes[..]),
                    Some((Packing::Alpha, bytes)) => (glow::R8, Some([ZERO, ZERO, ZERO, RED]), 1, &bytes[..]),
                    Some((Packing::LuminanceAlpha, bytes)) => (glow::RG8, Some([RED, RED, RED, GREEN]), 2, &bytes[..]),
                    Some((Packing::Hilo, bytes)) => (glow::RG8, Some([ZERO, RED, GREEN, ONE]), 2, &bytes[..]),
                    Some((Packing::Etc1 | Packing::Etc1A4, _)) => unreachable!(),
                    None => (glow::RGBA8, None, 4, texels.as_flattened()),
                };
                let (width, height, levels) = (width as u32, height as u32, levels as u32);
                let mut parts = Vec::new();
                let mut at = 0;
                for layer in 0..if cube { 6 } else { 1 } {
                    for level in 0..levels {
                        let (width, height) = (width >> level, height >> level);
                        parts.push((level, layer, width, height, at));
                        at += (width * height) as usize * bytes_each;
                    }
                }
                if let Err(error) = vk(|vk| vk.storage(texture, internal, (width, height), levels, cube, swizzle).and_then(|_| vk.upload_levels(texture, &bytes[..at], &parts))) {
                    log::error!("Vulkan could not make a texture, {error}");
                }
                return;
            }
            disturb();
            // SAFETY: on the GL thread, the name is new and the texels cover
            // the texture
            unsafe {
                rest(&gl);
                gl.bind_texture(if cube { glow::TEXTURE_CUBE_MAP } else { glow::TEXTURE_2D }, Some(texture));
                match packed {
                    Some((packing @ (Packing::Etc1 | Packing::Etc1A4), blocks)) => {
                        // each size's blocks, then with ETC1A4 its alphas.
                        // ETC1 is ETC2 too, whose storage takes every size,
                        // where ETC1's own way drew the smaller ones wrong
                        gl.tex_storage_2d(glow::TEXTURE_2D, levels, glow::COMPRESSED_RGB8_ETC2, width, height);
                        if let (Packing::Etc1A4, Some(alpha)) = (packing, alpha) {
                            gl.bind_texture(glow::TEXTURE_2D, Some(alpha));
                            gl.tex_storage_2d(glow::TEXTURE_2D, levels, glow::R8, width, height);
                        }
                        let mut at = 0;
                        for level in 0..levels {
                            let (width, height) = (width >> level, height >> level);
                            let (size, alphas) = ((width * height / 2) as usize, (width * height) as usize);
                            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                            gl.compressed_tex_sub_image_2d(glow::TEXTURE_2D, level, 0, 0, width, height, glow::COMPRESSED_RGB8_ETC2, glow::CompressedPixelUnpackData::Slice(&blocks[at..at + size]));
                            at += size;
                            if let (Packing::Etc1A4, Some(alpha)) = (packing, alpha) {
                                gl.bind_texture(glow::TEXTURE_2D, Some(alpha));
                                gl.tex_sub_image_2d(glow::TEXTURE_2D, level, 0, 0, width, height, glow::RED, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&blocks[at..at + alphas])));
                                at += alphas;
                            }
                        }
                    }
                    Some((packing, bytes)) => {
                        use glow::{GREEN, ONE, RED, ZERO};
                        let (internal, format, kind, swizzle, bytes_each) = match packing {
                            Packing::Rgb565 => (glow::RGB565, glow::RGB, glow::UNSIGNED_SHORT_5_6_5, None, 2),
                            Packing::Rgba5551 => (glow::RGB5_A1, glow::RGBA, glow::UNSIGNED_SHORT_5_5_5_1, None, 2),
                            Packing::Rgba4 => (glow::RGBA4, glow::RGBA, glow::UNSIGNED_SHORT_4_4_4_4, None, 2),
                            Packing::Luminance => (glow::R8, glow::RED, glow::UNSIGNED_BYTE, Some([RED, RED, RED, ONE]), 1),
                            Packing::Alpha => (glow::R8, glow::RED, glow::UNSIGNED_BYTE, Some([ZERO, ZERO, ZERO, RED]), 1),
                            Packing::LuminanceAlpha => (glow::RG8, glow::RG, glow::UNSIGNED_BYTE, Some([RED, RED, RED, GREEN]), 2),
                            Packing::Hilo => (glow::RG8, glow::RG, glow::UNSIGNED_BYTE, Some([ZERO, RED, GREEN, ONE]), 2),
                            Packing::Etc1 | Packing::Etc1A4 => unreachable!(),
                        };
                        if let Some(swizzle) = swizzle {
                            for (parameter, source) in [glow::TEXTURE_SWIZZLE_R, glow::TEXTURE_SWIZZLE_G, glow::TEXTURE_SWIZZLE_B, glow::TEXTURE_SWIZZLE_A].into_iter().zip(swizzle) {
                                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, source as i32);
                            }
                        }
                        gl.tex_storage_2d(glow::TEXTURE_2D, levels, internal, width, height);
                        let mut at = 0;
                        for level in 0..levels {
                            let (width, height) = (width >> level, height >> level);
                            let size = (width * height) as usize * bytes_each;
                            gl.tex_sub_image_2d(glow::TEXTURE_2D, level, 0, 0, width, height, format, kind, glow::PixelUnpackData::Slice(Some(&bytes[at..at + size])));
                            at += size;
                        }
                    }
                    None if cube => {
                        gl.tex_storage_2d(glow::TEXTURE_CUBE_MAP, levels, glow::RGBA8, width, height);
                        let mut at = 0;
                        for face in 0..6 {
                            for level in 0..levels {
                                let (width, height) = (width >> level, height >> level);
                                let size = (width * height) as usize;
                                gl.tex_sub_image_2d(glow::TEXTURE_CUBE_MAP_POSITIVE_X + face, level, 0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(texels[at..at + size].as_flattened())));
                                at += size;
                            }
                        }
                    }
                    None => {
                        gl.tex_storage_2d(glow::TEXTURE_2D, levels, glow::RGBA8, width, height);
                        let mut at = 0;
                        for level in 0..levels {
                            let (width, height) = (width >> level, height >> level);
                            let size = (width * height) as usize;
                            gl.tex_sub_image_2d(glow::TEXTURE_2D, level, 0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(texels[at..at + size].as_flattened())));
                            at += size;
                        }
                    }
                }
            }
        });
        self.textures.insert(key, Texture { texture, alpha, token: bound.token.clone(), used: self.flushes });
        Ok((texture, alpha))
    }

    /// a texture pack's picture on the GPU, once it has been read, none
    /// until then, the texture drawing as it is meanwhile.
    fn replacement(&mut self, material: &Arc<crate::pack::Material>) -> Result<Option<glow::Texture>, String> {
        if let Some(&texture) = self.replaced.get(&material.hash()) {
            return Ok(Some(texture));
        }
        // read in the background, asked for again by each draw until it is
        let Some(picture) = material.picture(4096) else { return Ok(None) };
        let texture = self.texture_name()?;
        let gl = self.gl;
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                let parts: Vec<_> = picture.levels.iter().enumerate().map(|(index, level)| (index as u32, 0, level.width, level.height, level.offset)).collect();
                if let Err(error) = vk(|vk| vk.storage(texture, glow::RGBA8, (picture.width, picture.height), parts.len() as u32, false, None).and_then(|_| vk.upload_levels(texture, &picture.texels, &parts))) {
                    log::error!("Vulkan could not make a texture pack's picture, {error}");
                }
                return;
            }
            disturb();
            // SAFETY: on the GL thread, the name is new and each level's
            // texels lie inside the picture's
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_storage_2d(glow::TEXTURE_2D, picture.levels.len() as i32, glow::RGBA8, picture.width as i32, picture.height as i32);
                for (index, level) in picture.levels.iter().enumerate() {
                    let bytes = &picture.texels[level.offset..level.offset + (level.width * level.height * 4) as usize];
                    rest(&gl);
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, index as i32, 0, 0, level.width as i32, level.height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(bytes)));
                }
            }
        });
        // the GPU's copy is the one kept, read again should it go
        material.release();
        self.replaced.insert(material.hash(), texture);
        Ok(Some(texture))
    }

    /// a sampler magnifying bilinear or not, minifying as lod has it,
    /// between sizes when there are some.
    fn sampler(&mut self, linear: bool, s: Wrap, t: Wrap, lod: Lod, sizes: bool) -> Result<glow::Sampler, String> {
        let lod = Lod { bias: 0, ..lod };
        let lod = if sizes { lod } else { Lod { min: 0, max: 0, between: false, ..lod } };
        if let Some(&sampler) = self.samplers.get(&(linear, s, t, lod, sizes)) {
            return Ok(sampler);
        }
        let mode = |wrap: Wrap| match wrap {
            Wrap::Repeat => glow::REPEAT,
            Wrap::MirroredRepeat => glow::MIRRORED_REPEAT,
            _ => glow::CLAMP_TO_EDGE,
        } as i32;
        let filter = if linear { glow::LINEAR } else { glow::NEAREST } as i32;
        let minify = match (sizes, lod.linear, lod.between) {
            (false, false, _) => glow::NEAREST,
            (false, true, _) => glow::LINEAR,
            (true, false, false) => glow::NEAREST_MIPMAP_NEAREST,
            (true, true, false) => glow::LINEAR_MIPMAP_NEAREST,
            (true, false, true) => glow::NEAREST_MIPMAP_LINEAR,
            (true, true, true) => glow::LINEAR_MIPMAP_LINEAR,
        } as i32;
        // SAFETY: on the GL thread, which makes the names
        let sampler = pooled(&self.worker, self.gl, (&mut self.sampler_names, &mut self.samplers_coming), |gl| match vulkan() {
            #[cfg(feature = "vulkan")]
            true => Some(vk(|vk| vk.reserve_sampler())),
            _ => unsafe { gl.create_sampler() }.ok(),
        }, "sampler")?;
        let (gl, wrap_s, wrap_t) = (self.gl, mode(s), mode(t));
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                if let Err(error) = vk(|vk| vk.make_sampler(sampler, minify as u32, filter as u32, (lod.min as f32, lod.max as f32), (wrap_s as u32, wrap_t as u32))) {
                    log::error!("Vulkan could not make a sampler, {error}");
                }
                return;
            }
            // SAFETY: on the GL thread, the name is new
            unsafe {
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_MIN_FILTER, minify);
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_MAG_FILTER, filter);
                gl.sampler_parameter_f32(sampler, glow::TEXTURE_MIN_LOD, lod.min as f32);
                gl.sampler_parameter_f32(sampler, glow::TEXTURE_MAX_LOD, lod.max as f32);
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_S, wrap_s);
                gl.sampler_parameter_i32(sampler, glow::TEXTURE_WRAP_T, wrap_t);
            }
        });
        self.samplers.insert((linear, s, t, lod, sizes), sampler);
        Ok(sampler)
    }

    fn upload_tables(&mut self, tables: &Tables, procedural: &proctex::Tables, fog: &crate::fog::Table) {
        let _timed = timed(7);
        use std::hash::Hasher;
        let generation = (tables.generation(), procedural.generation(), fog.generation());
        if self.tables == Some(generation) {
            return;
        }
        self.tables = Some(generation);
        let mut key = [0u64; 26];
        for (table, (changed, hash)) in self.table_hashes.iter_mut().enumerate() {
            if *changed != tables.changed()[table] {
                let mut hasher = rustc_hash::FxHasher::default();
                tables.entries()[table].iter().for_each(|[value, step]| hasher.write_u64((value.to_bits() as u64) << 32 | step.to_bits() as u64));
                *hash = hasher.finish();
                *changed = tables.changed()[table];
            }
            key[table] = *hash;
        }
        key[24] = procedural.generation();
        key[25] = fog.generation();
        if self.table_sets.len() > 256 {
            self.table_sets.clear();
        }
        let (id, bytes) = match self.table_sets.get(&key) {
            Some((id, bytes)) => (*id, bytes.clone()),
            None => {
                let (colors, steps) = procedural.colors();
                let parts = [
                    tables.entries().as_flattened().as_flattened(),
                    procedural.maps().as_flattened().as_flattened(),
                    colors.as_flattened(),
                    steps.as_flattened(),
                    fog.entries().as_flattened(),
                ];
                let mut bytes = Vec::with_capacity(TABLES_SIZE);
                for part in parts {
                    for value in part {
                        bytes.extend_from_slice(&value.to_le_bytes());
                    }
                }
                bytes.resize(TABLES_SIZE, 0);
                let bytes: Arc<[u8]> = bytes.into();
                self.table_set_ids += 1;
                self.table_sets.insert(key, (self.table_set_ids, bytes.clone()));
                (self.table_set_ids, bytes)
            }
        };
        // they go with the next draw rather than on their own, which would
        // send the draws held so far off early
        self.tables_due = Some((id, bytes));
    }

    fn triangles(triangles: &[[Screen; 3]], (width, height): (f32, f32), depth_map: DepthMap) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(triangles.len() * 3 * VERTEX_SIZE);
        for v in triangles.iter().flatten() {
            let w = 1.0 / v.inv_w;
            let x = v.x / width * 2.0 - 1.0;
            let y = v.y / height * 2.0 - 1.0;
            let depth = v.z * depth_map.scale + depth_map.offset;
            let (c, t, q, view) = (v.color_over_w, v.texcoords_over_w, v.quaternion_over_w, v.view_over_w);
            let values: [f32; 24] = [
                x * w,
                y * w,
                0.0,
                w,
                c[0] * w,
                c[1] * w,
                c[2] * w,
                c[3] * w,
                t[0][0] * w,
                t[0][1] * w,
                t[1][0] * w,
                t[1][1] * w,
                t[2][0] * w,
                t[2][1] * w,
                depth,
                0.0,
                q[0] * w,
                q[1] * w,
                q[2] * w,
                q[3] * w,
                view[0] * w,
                view[1] * w,
                view[2] * w,
                view[3] * w,
            ];
            for value in values {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes
    }

    /// whether a 6 vertex draw is a quad over all of the screen and of its
    /// scissor box, nothing of it clipped or culled.
    fn covers_scissor_quad(draw: &Draw, [left, bottom, right, top]: [i32; 4], flip: bool) -> bool {
        let (sc_x, sc_y, sc_w, sc_h) = (left as f32, bottom as f32, (right - left) as f32, (top - bottom) as f32);
        match draw.geometry {
            Geometry::Triangles(tris) => {
                if tris.len() != 2 || left != 0 || bottom != 0 || right != draw.width as i32 || top != draw.height as i32 {
                    return false;
                }
                let mut pts = [[0.0f32; 2]; 6];
                for (ti, tri) in tris.iter().enumerate() {
                    for (vi, v) in tri.iter().enumerate() {
                        if !v.inv_w.is_finite() || v.inv_w <= 0.0 { return false; }
                        pts[ti * 3 + vi] = [v.x / sc_w * 2.0 - 1.0, v.y / sc_h * 2.0 - 1.0];
                    }
                }
                Self::two_tris_cover_ndc(&pts, 0)
            }
            Geometry::Shaded(shading) => {
                if shading.indices.len() != 6 || shading.wide != (0.0, 0.0) {
                    return false;
                }
                let (vx, vy, vw, vh) = shading.viewport;
                let vy = if flip { draw.height as f32 - vy - vh } else { vy };
                if (vx - sc_x).abs() > 0.01 || (vy - sc_y).abs() > 0.01 || (vw - sc_w).abs() > 0.01 || (vh - sc_h).abs() > 0.01 {
                    return false;
                }
                let mut pts = [[0.0f32; 2]; 6];
                let mut state = crate::shader::ShaderState::new();
                for (k, &raw_idx) in shading.indices.iter().enumerate() {
                    let input = if let Some(fetched) = shading.fetched {
                        let rel = raw_idx;
                        let mut regs = [[0.0f32; 4]; crate::shader::INPUT_REGISTERS];
                        for (reg, spec) in fetched.inputs.iter().enumerate() {
                            match *spec {
                                Input::Constant(val) => regs[reg] = val,
                                Input::Array { array, offset, ty, count } => {
                                    let arr = &fetched.arrays[array];
                                    let base = rel as usize * arr.stride as usize + offset as usize;
                                    let csize = match ty { 0 | 1 => 1, 2 => 2, _ => 4 };
                                    let mut v = [0.0, 0.0, 0.0, 1.0];
                                    for c in 0..(count as usize).min(4) {
                                        let p = base + c * csize;
                                        if p + csize > arr.bytes.len() { return false; }
                                        v[c] = match ty {
                                            0 => arr.bytes[p] as i8 as f32,
                                            1 => arr.bytes[p] as f32,
                                            2 => i16::from_le_bytes([arr.bytes[p], arr.bytes[p + 1]]) as f32,
                                            _ => f32::from_bits(u32::from_le_bytes([arr.bytes[p], arr.bytes[p + 1], arr.bytes[p + 2], arr.bytes[p + 3]])),
                                        };
                                    }
                                    regs[reg] = v;
                                }
                            }
                        }
                        regs
                    } else {
                        let Some(&regs) = shading.inputs.get(raw_idx as usize) else { return false };
                        regs
                    };
                    state.input = input;
                    crate::shader::run(shading.unit, &mut state);
                    let get_comp = |slot: u32| -> f32 {
                        if slot == u32::MAX || slot >= 64 { 0.0 } else { state.output[(slot >> 2) as usize][(slot & 3) as usize] }
                    };
                    let (x, y, z, w) = (
                        get_comp(shading.semantics[0]),
                        get_comp(shading.semantics[1]),
                        get_comp(shading.semantics[2]),
                        get_comp(shading.semantics[3]),
                    );
                    if !w.is_finite() || w <= 0.0 || !x.is_finite() || !y.is_finite() || !z.is_finite() {
                        return false;
                    }
                    if z < -w - 1e-4 || z > 1e-4 {
                        return false;
                    }
                    pts[k] = [x / w, if flip { -y / w } else { y / w }];
                    // no corner of the target's, as most sprites' first
                    if pts[k].iter().any(|at| at.abs() < 1.0 - 1e-3) {
                        return false;
                    }
                }
                let cull = shading.cull | ((flip as u32) << 2);
                Self::two_tris_cover_ndc(&pts, cull)
            }
        }
    }

    fn two_tris_cover_ndc(pts: &[[f32; 2]; 6], cull: u32) -> bool {
        let area = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let a0 = area(pts[0], pts[1], pts[2]);
        let a1 = area(pts[3], pts[4], pts[5]);
        if a0.abs() < 1.0 || a1.abs() < 1.0 { return false; }
        let cull_mode = cull & 3;
        if cull_mode != 0 {
            let ccw_front = (cull & 4) != 0;
            for a in [a0, a1] {
                let is_front = if ccw_front { a > 0.0 } else { a < 0.0 };
                if (cull_mode == 1 && is_front) || (cull_mode == 2 && !is_front) { return false; }
            }
        }
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
        for &[x, y] in pts {
            min_x = min_x.min(x); max_x = max_x.max(x);
            min_y = min_y.min(y); max_y = max_y.max(y);
        }
        if min_x > -1.0 + 1e-3 || max_x < 1.0 - 1e-3 || min_y > -1.0 + 1e-3 || max_y < 1.0 - 1e-3 {
            return false;
        }
        let eps = 1e-3;
        for &[x, y] in pts {
            if ((x - min_x).abs() > eps && (x - max_x).abs() > eps) || ((y - min_y).abs() > eps && (y - max_y).abs() > eps) {
                return false;
            }
        }
        let rect_area = (max_x - min_x) * (max_y - min_y);
        if (a0.abs() - rect_area).abs() > eps * rect_area || (a1.abs() - rect_area).abs() > eps * rect_area {
            return false;
        }
        let c0 = [(pts[0][0] + pts[1][0] + pts[2][0]) / 3.0, (pts[0][1] + pts[1][1] + pts[2][1]) / 3.0];
        let c1 = [(pts[3][0] + pts[4][0] + pts[5][0]) / 3.0, (pts[3][1] + pts[4][1] + pts[5][1]) / 3.0];
        (c0[0] - c1[0]).abs() + (c0[1] - c1[1]).abs() > 0.1
    }

    pub(super) fn draw<M: GpuMemory>(&mut self, memory: &mut M, draw: &Draw) -> Result<(), String> {
        let _timed = timed(8);
        let empty = match draw.geometry {
            Geometry::Triangles(triangles) => triangles.is_empty(),
            Geometry::Shaded(shading) => shading.indices.is_empty(),
        };
        let [left, bottom, right, top] = draw.scissor;
        let (left, bottom) = (left.max(0), bottom.max(0));
        let (right, top) = (right.min(draw.width as i32), top.min(draw.height as i32));
        if empty || right <= left || top <= bottom {
            return Ok(());
        }
        #[cfg(feature = "vulkan")]
        if vulkan() && crate::raster::vulkan::SHORT.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.out_of_memory(memory)?;
        }
        if self.flushes >= self.retire_at {
            self.retire(memory)?;
        }
        self.current()?;
        let vertex = match draw.geometry {
            Geometry::Shaded(shading) => self.drawn_vertex_stage(shading.unit, shading.semantics)?,
            Geometry::Triangles(_) => 0,
        };
        // a buffer upside down: its vertex program's own variant, y turned
        // over, the viewport mirrored and the winding with it. the CPU placed
        // its own triangles that way already
        let flip = matches!(draw.geometry, Geometry::Shaded(_)) && super::upside_down(draw.registers);
        let vertex = if flip { self.flipped(vertex) } else { vertex };

        let (cull, count) = match draw.geometry {
            Geometry::Shaded(shading) => (shading.cull | (flip as u32) << 2, shading.indices.len()),
            Geometry::Triangles(triangles) => (0, triangles.len() * 3),
        };
        let r = draw.registers;
        // ending in the address of the mesh's indices, which tells one
        // mesh of the scenery from another
        let mesh = (r[crate::registers::REG_ATTRIBUTE_BASE] << 3).wrapping_add(r[crate::registers::REG_INDEX_ARRAY] & 0x0FFF_FFFF);
        let signature = || format!("{vertex:016x}/{cull}/{:x}/{:x}/{}x{}/{mesh:x}", r[REG_DEPTH_COLOR_MASK] & 0x1F01, draw.target, draw.width, draw.height);
        let (dropped, thin) = draw_filter(signature, count);
        if dropped || (count <= 6 && drops().depth.iter().any(|prefix| signature().starts_with(prefix.as_str())) && draw.textures.iter().flatten().filter_map(|texture| texture.drawn.as_ref()).any(|drawn| self.texture_source(drawn).is_some_and(|(index, _)| matches!(self.surfaces[index].kind, Kind::Depth(_))))) {
            return Ok(());
        }
        let rows = ((draw.height as i32 - top) as u32, (draw.height as i32 - bottom) as u32);
        // a shadow map is drawn into the color buffer as depths, with no
        // depth buffer. one the driver can't draw stays as it was, lit
        let shadow_write = r[REG_COLOR_OPERATION] & 3 == 3;
        if shadow_write && (draw.format != ColorFormat::Rgba8 || !SHADOW_WRITES.load(std::sync::atomic::Ordering::Relaxed) || !vulkan() && display::FRAMEBUFFER_PARAMETER.load(std::sync::atomic::Ordering::Relaxed) == 0) {
            return Ok(());
        }
        let draw_depth = draw.depth.filter(|_| !shadow_write);
        let height = self.taller(draw.target, Kind::Color(draw.format), draw.width, draw.height);
        let height = match draw_depth {
            Some((addr, bytes)) if self.taller(addr, Kind::Depth(bytes), draw.width, draw.height) != height => draw.height,
            _ => height,
        };
        let raise = (height - draw.height) as i32;

        // Convert a full-surface solid-color clear quad into a deferred GPU clear.
        let pre_color_mask = if r[REG_COLOR_BUFFER_WRITE] != 0 { (r[REG_DEPTH_COLOR_MASK] >> 8) & 0xF } else { 0 };
        let pre_blend = (r[REG_COLOR_OPERATION] & 0x100 != 0).then_some(r[REG_BLEND_FUNC]);
        let pre_opaque = pre_blend.is_none_or(|c| (c & 0xFFFF_0707) == 0x0101_0000);
        // an opaque quad over all of the scissor, and over all of the target
        let covers = draw_depth.is_none()
            && !shadow_write
            && pre_color_mask == 0xF
            && pre_opaque
            && matches!(LogicOp::read(r), None | Some(LogicOp::Copy))
            && (r[REG_ALPHA_TEST] & 1) == 0
            && (r[REG_UPDATE_BUFFER] & 7) != 5
            && Self::covers_scissor_quad(draw, [left, bottom, right, top], flip);
        let whole = covers && (left, bottom, right, top) == (0, 0, draw.width as i32, draw.height as i32) && height == draw.height;
        if vulkan() && whole && !draw.fog {
            if let Some(rgba) = crate::tev::TexEnv::read(r).constant_color() {
                let kind = Kind::Color(draw.format);
                let size = draw.width * height * kind.bytes();
                let addr = draw.target;
                let end = addr as u64 + size as u64;
                let found = self.surfaces.iter().position(|s| s.addr == addr && s.width == draw.width && s.height == height && s.kind == kind && s.tiled);
                let safe_overlap = self.surfaces.iter().enumerate().all(|(i, s)| {
                    Some(i) == found
                        || !s.dirty_overlaps(addr, size)
                        || (s.addr >= addr && s.addr as u64 + s.size() as u64 <= end)
                });
                if let (Some(index), true) = (found, safe_overlap) {
                    let mut pixel = vec![0u8; kind.bytes() as usize];
                    draw.format.encode(rgba, &mut pixel);
                    self.clear(index, &pixel)?;
                    self.remember(memory, index);
                    let s = &mut self.surfaces[index];
                    crate::mark_drawn(s.addr, s.size());
                    s.dirty = Some((0, height));
                    s.picture = None;
                    s.used = self.flushes;
                    s.version = next_version();
                    s.uniform_clear = Some(pixel.clone());
                    s.border_clear = Some((None, pixel));
                    for (other, o) in self.surfaces.iter_mut().enumerate() {
                        if other != index && o.dirty.is_some() && o.addr >= addr && o.addr as u64 + o.size() as u64 <= end {
                            o.dirty = None;
                            o.checked = false;
                            (o.stale, o.lost) = (true, true);
                            o.picture = None;
                            o.uniform_clear = None;
                            o.border_clear = None;
                        }
                    }
                    return Ok(());
                }
            }
        }
        // nothing older of the target is needed then, unless the draw reads it,
        // nor the rest of a row it covers more than half of
        let kind = Kind::Color(draw.format);
        let covered = match covers && left == 0 && right as u32 * 2 > draw.width {
            _ if whole => (0, height),
            true => (rows.0.next_multiple_of(8), rows.1 / 8 * 8),
            false => (0, 0),
        };
        if covered.0 < covered.1 && crate::fast_with(crate::speedup::CLEARS) {
            let (addr, size) = (draw.target + covered.0 * draw.width * kind.bytes(), (covered.1 - covered.0) * draw.width * kind.bytes());
            let reads = |drawn: &DrawnTexture| drawn.addr < addr + size && drawn.addr + drawn.width * drawn.height * Kind::Color(drawn.format).bytes() > addr;
            let of_its_shape = |s: &Surface| s.width == draw.width && s.kind == kind && (s.addr != draw.target || s.height != height) && s.dirty_overlaps(addr, size);
            if !draw.textures.iter().flatten().filter_map(|texture| texture.drawn.as_ref()).any(reads) && (whole || !self.surfaces.iter().any(of_its_shape)) {
                for other in 0..self.surfaces.len() {
                    if let Some((addr, size)) = self.past_middle((addr, size, kind), other).filter(|_| (self.surfaces[other].addr, self.surfaces[other].width) != (draw.target, draw.width)) {
                        let (kind, tiled) = (self.surfaces[other].kind, self.surfaces[other].tiled);
                        self.surface_rows(memory, addr, size, kind, tiled, None)?;
                    }
                }
                self.takes_rows(draw.target, (draw.width, height), kind, true, covered, false);
            }
        }
        let (color, depth) = loop {
            let size = (draw.width, height);
            #[cfg(feature = "vulkan")]
            let adopted = if draw.target == 0x1f00_0000 && size == (240, 320) {
                // A bound texture may still need the original scaled drawing.
                let reads_alias = draw.textures.iter().flatten().filter_map(|t| t.drawn.as_ref()).any(|t| {
                    t.addr < draw.target + 0x68000 && t.addr as u64 + t.width as u64 * t.height as u64 * Kind::Color(t.format).bytes() as u64 > draw.target as u64
                });
                if reads_alias { None } else { self.adopt_bottom(memory, draw.target, size, kind, rows)? }
            } else {
                None
            };
            #[cfg(not(feature = "vulkan"))]
            let adopted = None;
            let color = match adopted {
                Some(index) => index,
                None => self.surface_rows(memory, draw.target, size, kind, true, Some(rows))?,
            };
            let depth = match draw_depth {
                Some((addr, bytes)) => Some(self.surface_rows(memory, addr, size, Kind::Depth(bytes), true, Some(rows))?),
                None => None,
            };
            if self.surfaces[color].checked && depth.is_none_or(|d| self.surfaces[d].checked) {
                break (color, depth);
            }
        };
        let (bottom, top) = (bottom + raise, top + raise);

        let mut bound = [(self.blank, None); 6];
        let mut cube = None;
        let mut sources = [None; 3];
        let (mut enabled, mut split) = (0, 0);
        for (unit, texture) in draw.textures.iter().enumerate() {
            if let Some(texture) = texture {
                let sampler = self.sampler(texture.linear, texture.wrap_s, texture.wrap_t, texture.lod, texture.levels > 1 && texture.drawn.is_none())?;
                let image = match &texture.drawn {
                    Some(drawn) => match self.whole_surface(drawn).filter(|&index| index != color && self.surfaces[index].dirty.is_some()) {
                        Some(index) => {
                            self.take_others(memory, drawn)?;
                            self.surfaces[index].used = self.flushes;
                            sources[unit] = Some(self.surfaces[index].texture);
                            self.surfaces[index].texture
                        }
                        None => self.copy_texture(memory, drawn)?,
                    },
                    None => {
                        let (image, alpha) = self.texture(texture)?;
                        if let Some(alpha) = alpha {
                            bound[3 + unit] = (alpha, Some(sampler));
                            split |= 1 << unit;
                        }
                        image
                    }
                };
                match texture.cube {
                    true => cube = Some((image, sampler)),
                    false => bound[unit] = (image, Some(sampler)),
                }
                enabled |= 1 << unit;
            }
        }
        if draw.lighting.is_some() || draw.proctex || draw.fog {
            self.upload_tables(draw.tables, draw.proctex_tables, draw.fog_table);
        }

        let depth_map = draw.depth_map;
        let shaded = matches!(draw.geometry, Geometry::Shaded(_));
        let mapped = (depth_map.offset, depth_map.offset - depth_map.scale);
        let (writes_depth, depth_range) = match draw.geometry {
            _ if depth_map.w_buffer => (true, (0.0, 1.0)),
            Geometry::Triangles(_) => (false, (0.0, 1.0)),
            Geometry::Shaded(_) if [mapped.0, mapped.1].iter().all(|d| (0.0..=1.0).contains(d)) => (false, mapped),
            Geometry::Shaded(_) => (true, (0.0, 1.0)),
        };

        let worded = timed(19);
        // most draws' fragment registers are the last one's, as they stay set
        // on the console until a list changes them, and so are the words
        static CHECK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let check = *CHECK.get_or_init(|| crate::switch("ZAKURO_CHECK_REUSE", "reused colour words checked"));
        let key = (draw.fragment_state, enabled | split << 4, sources.map(|source| source.is_some()), shaded, writes_depth, vertex);
        let same = self.fragment.as_ref().is_some_and(|(last, ..)| *last == key);
        let (mut generic, mut stood_in) = (false, None);
        let (words, program, hash) = if same && !check {
            let (_, last, program, hash) = self.fragment.as_ref().expect("the last draw's");
            (last.clone(), *program, *hash)
        } else {
            let mut words = WORDS.take(UNIFORM_WORDS);
            for base in STAGE_REGISTERS {
                words.extend([r[base], r[base + 1], r[base + 2], r[base + 3], r[base + 4], 0, 0, 0]);
            }
            let texture_config = (r[REG_TEXTURE_CONFIG] & !7) | enabled;
            words.extend([r[REG_UPDATE_BUFFER], r[REG_BUFFER_COLOR], r[REG_ALPHA_TEST], texture_config]);
            for (unit, (base, source)) in TEXTURE_UNIT_BASES.into_iter().zip(sources).enumerate() {
                // the bias in the top half of the in place flag's word
                let bias = ((r[base + 3] << 19) as i32 >> 19) as u16 as u32;
                words.extend([r[base + 2], r[base], source.is_some() as u32 | bias << 16, split >> unit & 1]);
            }
            let depth_flags = depth_map.w_buffer as u32 | (shaded as u32) << 1;
            words.extend([depth_flags, draw.lighting.is_some() as u32, depth_map.scale.to_bits(), depth_map.offset.to_bits()]);
            match draw.lighting {
                Some(lighting) => lighting.pack(&mut words),
                None => words.resize(UNIFORM_WORDS - PROCTEX_WORDS - COLOR_WORDS - FOG_WORDS, 0),
            }
            let base = proctex::REG_CONFIG;
            words.extend([r[base], r[base + 1], r[base + 2], r[base + 3], r[base + 4], r[base + 5], 0, 0]);
            words.extend(color_words(r));
            let half = |bits: u32| crate::proctex::half_to_f32(bits as u16).to_bits();
            words.extend([r[crate::fog::REG_COLOR], r[TEXTURE_UNIT_BASES[0] + 10], half(r[REG_SHADOW]), half(r[REG_SHADOW] >> 16)]);

            let sources = sources.map(|source| source.is_some());
            let (mut constants, mut lighting) = fragment_constants(r, enabled, split, sources, depth_flags, writes_depth, draw.lighting.map(|_| &words[LIGHTING_BASE..]));
            if self.generic {
                constants = generic_constants(&constants);
            }
            static GENERIC_LIGHTING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if self.generic || *GENERIC_LIGHTING.get_or_init(|| crate::switch("ZAKURO_GENERIC_LIGHTING", "generic lighting")) {
                lighting.clear();
            }
            // what the manifest keeps of the draw, for a later run to work
            // the program out from again
            let flags = enabled | split << 4 | sources.into_iter().enumerate().map(|(unit, source)| (source as u32) << (8 + unit)).sum::<u32>() | depth_flags << 12 | (writes_depth as u32) << 16 | (draw.lighting.is_some() as u32) << 17;
            let inputs = || std::iter::once(format!("{flags:x}")).chain(key_registers().filter(|&register| r[register] != 0).map(|register| format!("{register:x}={:x}", r[register]))).collect::<Vec<_>>().join(" ");
            let mut exact = true;
            generic = self.generic;
            // a stand-in takes a program of its own only when one was built,
            // its own vertex program comes first and makes it needless
            let built = match draw.stand_in && !shadow_write {
                true => Ok(self.programs.get(&(constants, writes_depth, lighting.clone(), vertex)).copied()),
                false => self.program(&constants, writes_depth, &lighting, vertex, draw.small && !separable() || shadow_write, Some(&inputs)),
            };
            // a saved one is there in a few milliseconds and worth the wait.
            // one that takes longer is missing from the driver's cache, and so
            // are the next, which go as new ones do
            let built = match built {
                Ok(None) if !draw.skippable && BUILDING.load(std::sync::atomic::Ordering::Relaxed) == 0 && self.late_load.is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(10)) => {
                    let key = (constants, writes_depth, lighting.clone(), vertex);
                    let since = std::time::Instant::now();
                    let mut built = Ok(None);
                    while matches!(built, Ok(None)) && self.loads.contains(&key) {
                        if since.elapsed() > LOAD_WAIT {
                            self.late_load = Some(std::time::Instant::now());
                            break;
                        }
                        // asked for again, it is taken next
                        built = self.program(&constants, writes_depth, &lighting, vertex, false, None);
                        if matches!(built, Ok(None)) {
                            std::thread::sleep(std::time::Duration::from_micros(500));
                        }
                    }
                    built
                }
                built => built,
            };
            let program = match built {
                Ok(Some(program)) => program,
                // with split shaders its vertex stage goes with the generic
                // fragment stage meanwhile, no link, else shaded on the CPU
                Ok(None) if vertex != 0 => match (separable() && !shadow_write).then(|| {
                    let whole = match draw.geometry {
                        Geometry::Shaded(shading) if !flip => self.whole_stage(shading.unit, shading.semantics).filter(|&whole| whole != vertex),
                        _ => None,
                    };
                    let [across, up] = [right - left, top - bottom].map(|length| self.up(length as u32) as i32);
                    let fills = stand_in_pixels(&draw.geometry, [0, 0, across, up], (self.quarters * self.quarters) as f32 / 16.0, draw.lighting.is_some());
                    self.meanwhile(&constants, writes_depth, &lighting, vertex, whole, draw.skippable, fills)
                }).flatten() {
                    Some((program, stand_in)) => {
                        (exact, generic) = (false, stand_in);
                        if stand_in {
                            stood_in = Some((constants, writes_depth, lighting.clone(), vertex));
                        }
                        program
                    }
                    _ => return Err(COMPILING.to_owned()),
                },
                Ok(None) if draw.skippable => return Ok(()),
                Ok(None) if shadow_write => return Ok(()),
                Ok(None) => {
                    (exact, generic) = (false, true);
                    self.program(&generic_constants(&constants), writes_depth, &[], 0, true, None)?.ok_or("no generic program")?
                }
                Err(error) => {
                    if vertex != 0 {
                        for translation in self.translated.values_mut() {
                            if *translation == Some(vertex) {
                                *translation = None;
                            }
                        }
                    }
                    return Err(error);
                }
            };
            if same {
                let (_, last, last_program, _) = self.fragment.as_ref().expect("the last draw's");
                if last[..] != words[..] || *last_program != program {
                    let changed: Vec<usize> = (0..words.len()).filter(|&i| last.get(i) != words.get(i)).collect();
                    log::warn!("reused colour words differ at {changed:?}, program the same {}", *last_program == program);
                }
            }
            let hash = words_hash(&words);
            let shared = SHARED.copy(&words);
            WORDS.give(words);
            if exact {
                if let Some((_, old, ..)) = self.fragment.replace((key, shared.clone(), program, hash)) {
                    SHARED.give(old);
                }
            }
            (shared, program, hash)
        };
        if self.stamped != Some((program, self.flushes)) {
            self.stamped = Some((program, self.flushes));
            self.program_used.insert(program, self.flushes);
        }

        drop(worded);
        let color_mask = if r[REG_COLOR_BUFFER_WRITE] != 0 { (r[REG_DEPTH_COLOR_MASK] >> 8) & 0xF } else { 0 };
        let mask = r[REG_DEPTH_COLOR_MASK];
        let writable = r[REG_DEPTH_STENCIL_WRITE] != 0;
        let depth_test = mask & 1 != 0;
        let depth_write = writable && mask & (1 << 12) != 0;
        // the stencil's operations apply with its test's bit clear too, the
        // test then passing always, see Stencil::read
        let stencil_test = draw_depth.is_some_and(|(_, bytes)| bytes == 4) && super::Stencil::read(r, writable).is_some();
        let stencil_compare = match r[REG_STENCIL_TEST] & 1 {
            0 => r[REG_STENCIL_TEST] & !0x70 | 0x10,
            _ => r[REG_STENCIL_TEST],
        };
        let blend = (r[REG_COLOR_OPERATION] & 0x100 != 0).then_some(r[REG_BLEND_FUNC]);
        let mut color_mask = color_mask;
        match LogicOp::read(r) {
            Some(LogicOp::Noop) => color_mask = 0,
            Some(LogicOp::Copy) | None => {}
            Some(op) => {
                if !self.warned_logic_op {
                    log::warn!("OpenGL ES has no logic op {op:?}, drawing as copy");
                    self.warned_logic_op = true;
                }
            }
        }

        let (qx, qy) = if shadow_write {
            self.ensure_uniform_surface(color, true)?;
            (self.quarters, self.quarters)
        } else {
            let (c_addr, c_w, c_h, c_tiled) = {
                let c = &self.surfaces[color];
                (c.addr, c.width, c.height, c.tiled)
            };
            let want = self.desired_quarters(c_addr, c_w, c_h, c_tiled);
            if (self.surfaces[color].qx, self.surfaces[color].qy) != want {
                self.resize_surface(color, want)?;
            }
            if let Some(d) = depth {
                if (self.surfaces[d].qx, self.surfaces[d].qy) != want {
                    self.resize_surface(d, want)?;
                }
                let (d_addr, d_w, d_h, d_tiled) = {
                    let ds = &self.surfaces[d];
                    (ds.addr, ds.width, ds.height, ds.tiled)
                };
                if let Some(&div) = self.aa_div.get(&(c_addr, c_w, c_h)) {
                    if d_tiled && d_w == c_w && d_h == c_h && !self.aa_forbidden.contains(&(d_addr, d_w, d_h)) {
                        self.aa_div.insert((d_addr, d_w, d_h), div);
                    }
                } else {
                    self.aa_div.remove(&(d_addr, d_w, d_h));
                }
            }
            want
        };
        if shadow_write {
            color_mask = 0;
        }
        let mut overwrite_scissor = false;
        if color_mask != 0 || shadow_write {
            let opaque_overwrite = vulkan() && covers && !depth_test && !depth_write && !stencil_test;
            let sc_rect = [left, bottom, right, top];
            let mut border_after = None;
            if opaque_overwrite {
                overwrite_scissor = true;
                let border = self.surfaces[color].border_clear.clone();
                let already_uniform = self.surfaces[color].uniform_clear.is_some();
                if let Some((_, pixel)) = border.filter(|(prev_sc, _)| prev_sc.is_none_or(|p| p == sc_rect)) {
                    if !already_uniform {
                        self.clear(color, &pixel)?;
                    }
                    border_after = Some((Some(sc_rect), pixel));
                }
            }
            self.drew(color, rows, depth);
            self.surfaces[color].border_clear = border_after;
        }
        if let Some(depth) = depth {
            if depth_write || (stencil_test && writable) {
                self.drew(depth, rows, Some(color));
            }
        }
        // a draw without depth stays in the pass of those before it that had one
        let kept = self.drawn_into.filter(|&(last, with)| {
            let alike = |a: &Surface, b: &Surface| (a.width, a.height, a.qx, a.qy) == (b.width, b.height, b.qx, b.qy);
            let same = self.surfaces.get(last).zip(self.surfaces.get(with)).is_some_and(|(a, b)| alike(a, b) && !sources.contains(&Some(b.texture)));
            depth.is_none() && !shadow_write && !vulkan() && last == color && same && self.framebuffers.contains_key(&(Some(last), Some(with)))
        });
        self.drawn_into = depth.or(kept.map(|(_, with)| with)).map(|with| (color, with)).filter(|_| !shadow_write);
        let framebuffer = if shadow_write { self.bare_framebuffer(color)? } else { self.framebuffer(Some(color), depth.or(kept.map(|(_, with)| with)))? };

        // the viewport and scissor in the surfaces' pixels
        let (kx, ky) = (qx as f32 / 4.0, qy as f32 / 4.0);
        let up_x = |length: i32| (length as f32 * kx).round() as i32;
        let up_y = |length: i32| (length as f32 * ky).round() as i32;
        let geometry = match draw.geometry {
            Geometry::Triangles(triangles) => Submit::Triangles {
                viewport: [0, up_y(raise), up_x(draw.width as i32), up_y(draw.height as i32)],
                vertices: Self::triangles(triangles, (draw.width as f32, draw.height as f32), depth_map),
                count: (triangles.len() * 3) as i32,
            },
            Geometry::Shaded(shading) => {
                let (x, y, width, height) = shading.viewport;
                let y = if flip { draw.height as f32 - y - height } else { y };
                let viewport = [(x * kx).round() as i32, ((y + raise as f32) * ky).round() as i32, (width * kx).round() as i32, (height * ky).round() as i32];
                let shaded = timed(16);
                let (uniforms, uniforms_hash, inputs, stride) = Self::shading_bytes(&mut self.vertex_words, shading, depth_map);
                let attributes = match shading.fetched {
                    Some(fetched) if crate::fast_with(crate::speedup::ARRAYS) => {
                        let read = shading.unit.inputs_read();
                        let mut slots = SLOTS.take(INPUT_REGISTERS);
                        slots.extend((0..INPUT_REGISTERS).filter(|r| read & (1 << r) != 0).map(|register| match fetched.inputs[register] {
                            Input::Array { array, offset, ty, count } => (array, Attribute::Array { offset: offset as usize, ty, count, stride: fetched.arrays[array].stride }),
                            Input::Constant(value) => (0, Attribute::Constant(value)),
                        }));
                        let mut arrays = ARRAYS.take(fetched.arrays.len());
                        arrays.extend(fetched.arrays.iter().map(|array| array.bytes.clone()));
                        Attributes::Resident { arrays, slots, streamed: fetched.arrays.iter().enumerate().fold(0, |streamed, (index, array)| streamed | ((array.changed && array.bytes.len() <= STREAMED_BYTES) as u32) << index) }
                    }
                    Some(fetched) => {
                        let mut bytes = BYTES.take(fetched.arrays.iter().map(|array| array.bytes.len() + 16).sum());
                        let mut starts = Vec::with_capacity(fetched.arrays.len());
                        for array in &fetched.arrays {
                            bytes.resize(bytes.len().next_multiple_of(16), 0);
                            starts.push(bytes.len());
                            bytes.extend_from_slice(&array.bytes);
                        }
                        if bytes.is_empty() {
                            bytes.resize(16, 0);
                        }
                        let read = shading.unit.inputs_read();
                        let slots = (0..INPUT_REGISTERS)
                            .filter(|r| read & (1 << r) != 0)
                            .map(|register| match fetched.inputs[register] {
                                Input::Array { array, offset, ty, count } => {
                                    Attribute::Array { offset: starts[array] + offset as usize, ty, count, stride: fetched.arrays[array].stride }
                                }
                                Input::Constant(value) => Attribute::Constant(value),
                            })
                            .collect();
                        Attributes::Fetched { bytes, slots }
                    }
                    None => Attributes::Packed { bytes: inputs, stride },
                };
                let kept = if thin { shading.indices.len() / 6 * 3 } else { shading.indices.len() };
                let (indices, range, resident_indices) = match shading.prepared {
                    Some((bytes, highest)) if !thin && matches!(attributes, Attributes::Resident { .. }) => (Vec::new(), (0, highest), Some(bytes.clone())),
                    _ => {
                        let range = shading.indices[..kept].iter().fold((u32::MAX, 0), |(low, high), &index| (low.min(index), high.max(index)));
                        let mut indices = BYTES.take(kept * 4);
                        put_indices(&mut indices, shading.indices[..kept].iter().copied(), range.1 > 0xFFFF);
                        (indices, range, None)
                    }
                };
                drop(shaded);
                Submit::Shaded { viewport, cull, uniforms_hash, uniforms, attributes, indices, count: kept as i32, range, resident_indices }
            }
        };
        static CULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let culled = crate::fast() && !*CULL.get_or_init(|| crate::switch("ZAKURO_NO_CULL", "culling off")) && count >= 300 && color_mask != 0 && !stencil_test && !shadow_write;
        let scissor = [up_x(left), up_y(bottom), up_x(right) - up_x(left), up_y(top) - up_y(bottom)];
        let stand_in = if generic { stand_in_pixels(&draw.geometry, scissor, kx * ky, draw.lighting.is_some()) } else { 0 };
        if let Some(key) = stood_in {
            *self.stood_in.entry(key).or_default() += stand_in;
        }
        let job = DrawJob {
            // the area too: a mesh drawn for both screens into one buffer, as Pokemon-Amie does, is two
            occlusion: culled.then(|| (mesh as u64 ^ vertex.rotate_left(17) ^ (draw.target as u64) << 32 ^ (left as u64 | (bottom as u64) << 12 | (right as u64) << 24 | (top as u64) << 36).rotate_left(20), self.pictures)),
            framebuffer,
            program,
            fingerprint: self.fingerprints.1.get(&program).copied().unwrap_or(0),
            depth_range,
            scissor,
            color_mask,
            blend: blend.map(|config| (config, r[REG_BLEND_COLOR])),
            depth: if depth.is_some() && (depth_test || depth_write) {
                Some(if depth_test { COMPARES[((mask >> 4) & 7) as usize] } else { glow::ALWAYS })
            } else {
                None
            },
            depth_mask: depth.is_some() && depth_write,
            stencil: stencil_test.then(|| (stencil_compare, r[REG_STENCIL_OP] & 0x777, writable)),
            bound,
            cube,
            uniforms_hash: hash,
            uniforms: words,
            vertex_array: self.vertex_array,
            shaded_array: self.shaded_array,
            geometry,
            targets: [(!shadow_write).then_some(self.surfaces[color].texture), depth.map(|depth| self.surfaces[depth].texture)],
            sources,
            tables: self.tables_due.take(),
            shadow: shadow_write.then_some(self.surfaces[color].texture),
            overwrite_scissor,
            stand_in,
        };
        self.worker.post_draw(job, self.gl);
        Ok(())
    }

    /// lets the compiler thread end after the program it builds, and the GL
    /// thread finish what it was sent, before the process ends: the driver's
    /// exit freeing what a build still used corrupted the heap.
    pub fn stop(&mut self) {
        if let Some(Compiler { jobs, thread, done, .. }) = self.compiler.take() {
            drop((jobs, done));
            let _ = thread.join();
        }
        #[cfg(all(feature = "vulkan", target_os = "android"))]
        {
            let gl = self.gl;
            // SAFETY: run on the GL thread
            self.worker.run(move || unsafe { let_go_buffers(&gl) });
        }
        // a picture still waiting on the GPU would go up as the process ends
        self.worker.run(|| {
            #[cfg(feature = "vulkan")]
            LATE.with_borrow_mut(|late| late.clear());
        });
    }

    /// the surfaces of two eyes' buffers, colour then depth, alike in kind
    /// and size, a copy can go between.
    fn eye_surfaces(&self, first: [(u32, u32); 2], other: [(u32, u32); 2]) -> Option<[(usize, usize); 2]> {
        let find = |(addr, size): (u32, u32), depth: bool| self.surfaces.iter().position(|s| s.addr == addr && s.tiled && s.size() == size && matches!(s.kind, Kind::Depth(_)) == depth);
        let pairs = [(find(first[0], false)?, find(other[0], false)?), (find(first[1], true)?, find(other[1], true)?)];
        let shape = |i: usize| (self.surfaces[i].width, self.surfaces[i].height, self.surfaces[i].kind);
        pairs.iter().all(|&(a, b)| shape(a) == shape(b)).then_some(pairs)
    }

    pub(crate) fn can_mirror(&self, first: [(u32, u32); 2], other: [(u32, u32); 2]) -> bool {
        self.eye_surfaces(first, other).is_some()
    }

    /// copies one eye's colour and depth over the other's, the draws the
    /// other left out as stereo twins.
    pub(crate) fn mirror(&mut self, first: [(u32, u32); 2], other: [(u32, u32); 2]) -> Result<(), String> {
        let pairs = self.eye_surfaces(first, other).ok_or("an eye's buffers are gone")?;
        let mut copies = Vec::new();
        for (i, &(from, to)) in pairs.iter().enumerate() {
            let fq = (self.surfaces[from].qx, self.surfaces[from].qy);
            let tq = (self.surfaces[to].qx, self.surfaces[to].qy);
            if fq != tq {
                self.ensure_uniform_surface(from, true)?;
                self.ensure_uniform_surface(to, true)?;
            }
            let (read, draw) = match i {
                0 => (self.framebuffer(Some(from), None)?, self.framebuffer(Some(to), None)?),
                _ => (self.framebuffer(None, Some(from))?, self.framebuffer(None, Some(to))?),
            };
            let mask = if i == 0 { glow::COLOR_BUFFER_BIT } else { glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT };
            let sf = &self.surfaces[from];
            let size = (sf.phys_x(sf.width) as i32, sf.phys_y(sf.height) as i32);
            copies.push((read, draw, mask, size, sf.texture, self.surfaces[to].texture));
        }
        let gl = self.gl;
        self.worker.post_keeping(move || {
            #[cfg(feature = "vulkan")]
            if vulkan() {
                for &(.., (width, height), from, to) in &copies {
                    if let Err(error) = vk(|vk| vk.copy_rects(from, to, &[[0, 0, 0, 0, width, height]])) {
                        log::error!("Vulkan could not copy an eye over the other, {error}");
                    }
                }
                return;
            }
            for &(.., from, to) in &copies {
                flush_clears(Some(from));
                flush_clears(Some(to));
            }
            disturb();
            // SAFETY: on the GL thread, the framebuffers are the surfaces'
            // and both of a copy the same size
            unsafe {
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                gl.depth_mask(true);
                gl.stencil_mask(0xFF);
                for (read, draw, mask, (width, height), ..) in copies {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw));
                    rest(&gl);
                    gl.blit_framebuffer(0, 0, width, height, 0, 0, width, height, mask, glow::NEAREST);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            }
        });
        for (_, to) in pairs {
            let height = self.surfaces[to].height;
            self.surfaces[to].drew((0, height));
            self.surfaces[to].used = self.flushes;
        }
        Ok(())
    }

    /// sends the draws held back.
    pub fn flush_draws(&self) {
        self.worker.flush();
    }

    /// a draw's vertex program with the on/off uniforms it reads set as the
    /// draw has them, often far shorter to build. one built whole already, or
    /// with eight sets of them, is used whole.
    fn drawn_vertex_stage(&mut self, unit: &ShaderUnit, semantics: [u32; SEMANTICS]) -> Result<u64, String> {
        let read = unit.switches_read();
        // generic shaders: one program a vertex shader, as their list has it
        let program = (unit.fingerprint(), unit.entry_point, semantics);
        let whole = self.generic || switches_kept() && !self.never_whole.contains(&program);
        let switches = (read != 0 && !whole).then_some(unit.bool_uniforms & read);
        if let Some(found) = self.translated.get(&(program, switches)) {
            return found.ok_or_else(|| "the vertex program stays on the CPU".to_owned());
        }
        if switches.is_some() && (self.switch_variants.get(&program).is_some_and(|&sets| sets >= SWITCH_SETS) || self.translated.contains_key(&(program, None))) {
            let found = self.vertex_stage(unit, semantics, None);
            if let Some(&whole) = self.translated.get(&(program, None)) {
                self.translated.insert((program, switches), whole);
                return found;
            }
        }
        // the same one, used whole, from a program memory with other words
        // left after it: the list's or the manifest's, or drawn before
        if switches.is_some() {
            let whole = self.vertex_stage(unit, semantics, None);
            let used = |hash: &u64| self.translated.iter().any(|((other, switches), found)| switches.is_none() && *other != program && *found == Some(*hash));
            if whole.as_ref().is_ok_and(used) {
                self.translated.insert((program, switches), self.translated[&(program, None)]);
                return whole;
            }
            self.translated.remove(&(program, None));
        }
        let built = self.vertex_stage(unit, semantics, switches);
        if switches.is_none() && self.never_whole.contains(&program) {
            return self.vertex_stage(unit, semantics, Some(unit.bool_uniforms & read));
        }
        built
    }

    /// a list's, with the on/off uniforms it has set unless they are kept.
    fn listed_vertex_stage(&mut self, unit: &ShaderUnit, semantics: [u32; SEMANTICS], switches: Option<u16>) -> Result<u64, String> {
        if switches.is_some() && switches_kept() {
            let whole = self.vertex_stage(unit, semantics, None);
            if !self.never_whole.contains(&(unit.fingerprint(), unit.entry_point, semantics)) {
                return whole;
            }
        }
        self.vertex_stage(unit, semantics, switches)
    }

    /// a vertex program whole beside those built for sets of on/off uniforms,
    /// for draws whose own is still to build.
    fn whole_stage(&mut self, unit: &ShaderUnit, semantics: [u32; SEMANTICS]) -> Option<u64> {
        let program = (unit.fingerprint(), unit.entry_point, semantics);
        if let Some(&whole) = self.wholes.get(&program) {
            return whole;
        }
        let taken = self.translated.contains_key(&(program, None));
        let whole = self.vertex_stage(unit, semantics, None).ok();
        if !taken && unit.switches_read() != 0 && !switches_kept() {
            self.translated.remove(&(program, None));
        }
        self.wholes.insert(program, whole);
        whole
    }

    fn vertex_stage(&mut self, unit: &ShaderUnit, semantics: [u32; SEMANTICS], switches: Option<u16>) -> Result<u64, String> {
        // those it reads, a list's from a program memory with more in it
        let read = unit.switches_read();
        let switches = switches.map(|switches| switches & read).filter(|_| read != 0);
        let program = (unit.fingerprint(), unit.entry_point, semantics);
        if let Some(found) = self.translated.get(&(program, switches)) {
            return found.ok_or_else(|| "the vertex program stays on the CPU".to_owned());
        }
        const NEVER_WHOLE: &str = "a dispatch loop whole, built for each draw's switches instead";
        if switches.is_none() && self.never_whole.contains(&program) {
            return Err(NEVER_WHOLE.to_owned());
        }
        if switches.is_some() {
            let sets = self.switch_variants.entry(program).or_default();
            *sets = sets.saturating_add(1);
        }
        let prepared = unit.prepared();
        let uploaded = prepared.as_ref().and_then(|decoded| decoded.key);
        let translated = prepared
            .ok_or_else(|| "the program was not prepared".to_owned())
            .and_then(|decoded| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| glsl::translate(&decoded, program.1, &program.2, switches)))
                    .unwrap_or_else(|_| Err("the translation panicked".to_owned()))
            });
        // Luigi's Mansion 2 went at 4 fps from the list an earlier version left
        if switches.is_none() && read != 0 && !self.generic && translated.as_ref().is_ok_and(|source| glsl::loops(source)) {
            self.never_whole.insert(program);
            return Err(NEVER_WHOLE.to_owned());
        }
        let translated = translated.and_then(|source| vertex_es(&source));
        let result = match translated {
            Ok(source) => {
                let hash = source_hash(&[&source]);
                self.vertex_sources.entry(hash).or_insert_with(|| {
                    let mut source = with_multiplies(source);
                    suit_driver(&mut source);
                    source
                });
                self.vertex_inputs.insert(hash, (program, uploaded, switches));
                // the manifest's lines need it, a vertex shader from the
                // kit's list included
                if let Some(path) = manifest_path() {
                    let file = vertex_path(&path, program.0);
                    let bytes: Vec<u8> = unit.program.iter().chain(unit.descriptors.iter()).flat_map(|word| word.to_le_bytes()).collect();
                    if std::fs::metadata(&file).map(|meta| meta.len()).ok() != Some(bytes.len() as u64) {
                        zakuro_common::behind::write(move || drop(file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, bytes))));
                    }
                }
                Some(hash)
            }
            Err(error) => {
                log::warn!("program {:016X} from {} stays on the CPU, {error}", program.0, program.1);
                None
            }
        };
        self.translated.insert((program, switches), result);
        result.ok_or_else(|| "the vertex program stays on the CPU".to_owned())
    }

    fn shading_bytes(last: &mut Option<(Arc<[u32]>, u64)>, shading: &Shading, depth_map: DepthMap) -> (Arc<[u32]>, u64, Vec<u8>, usize) {
        let unit = shading.unit;
        let read = unit.inputs_read();
        let registers = || (0..INPUT_REGISTERS).filter(move |r| read & (1 << r) != 0);
        let count = registers().count();
        // SAFETY: the floats' own bits
        let floats: &[u32] = unsafe { std::slice::from_raw_parts(unit.float_uniforms.as_ptr().cast(), FLOAT_UNIFORMS * 4) };
        let mut rest = [0; 28];
        for (words, [count, start, step, _]) in rest.as_chunks_mut::<4>().0.iter_mut().zip(unit.int_uniforms) {
            *words = [count as u32, start as u32, step as i8 as u32, 0];
        }
        let (x, y, width, height) = shading.viewport;
        rest[16..].copy_from_slice(&[unit.bool_uniforms as u32, unit.entry_point, count as u32, 0, depth_map.scale.to_bits(), depth_map.offset.to_bits(), shading.wide.0.to_bits(), shading.wide.1.to_bits(), x.to_bits(), y.to_bits(), width.to_bits(), height.to_bits()]);
        // most draws' uniforms are the last one's, kept rather than copied
        // and hashed again
        let (words, hash) = match last {
            Some((words, hash)) if words[..floats.len()] == *floats && words[floats.len()..] == rest => (words.clone(), *hash),
            _ => {
                let mut all = [0; FLOAT_UNIFORMS * 4 + 28];
                all[..floats.len()].copy_from_slice(floats);
                all[floats.len()..].copy_from_slice(&rest);
                let words = SHARED.copy(&all);
                let hash = words_hash(&words);
                if let Some((old, _)) = last.replace((words.clone(), hash)) {
                    SHARED.give(old);
                }
                (words, hash)
            }
        };
        // the vertices the GPU fetches itself have no inputs to pack
        if shading.fetched.is_some() {
            return (words, hash, Vec::new(), count);
        }
        let mut inputs = BYTES.take((shading.inputs.len() * count).max(1) * 16);
        for input in shading.inputs {
            for register in registers() {
                for value in input[register] {
                    inputs.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        if inputs.is_empty() {
            inputs.resize(16, 0);
        }
        (words, hash, inputs, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_are_put_after_what_there_is() {
        let mut out = vec![9];
        put_indices(&mut out, [1u32, 0xFFFF].into_iter(), false);
        put_indices(&mut out, [2u32, 0x1_0003].into_iter(), true);
        put_indices(&mut out, [].into_iter(), true);
        assert_eq!(out, [9, 1, 0, 0xFF, 0xFF, 2, 0, 0, 0, 3, 0, 1, 0]);
    }

    #[test]
    fn load_rows_decodes_as_pixel_by_pixel() {
        for (width, height, tiled) in [(8, 8, true), (16, 24, true), (40, 16, true), (16, 24, false), (12, 10, false)] {
            for format in [ColorFormat::Rgba8, ColorFormat::Rgb8, ColorFormat::Rgb565, ColorFormat::Rgb5A1, ColorFormat::Rgba4] {
                let bpp = format.bytes_per_pixel();
                let bytes: Vec<u8> = (0..width * height * bpp as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 7) as u8).collect();
                let mut want = vec![0u8; (width * height * 4) as usize];
                for y in 3..height {
                    for x in 0..width {
                        let at = pixel_offset(tiled, x, y, width, bpp as u32);
                        let out = (((height - 1 - y) * width + x) * 4) as usize;
                        want[out..out + 4].copy_from_slice(&format.decode(&bytes[at..at + bpp]));
                    }
                }
                let mut got = vec![0u8; want.len()];
                let load = (&bytes[..], &mut got[..], width, height, tiled, (3, height));
                match bpp {
                    4 => load_rows::<4>(load, |p| format.decode(&p)),
                    3 => load_rows::<3>(load, |p| format.decode(&p)),
                    _ => load_rows::<2>(load, |p| format.decode(&p)),
                }
                assert_eq!(got, want, "{width}x{height} tiled {tiled} {format:?}");
            }
        }
    }

    #[test]
    fn load_depth_decodes_as_pixel_by_pixel() {
        for (width, height) in [(8, 8), (16, 24), (40, 16)] {
            for sample in [2u32, 3, 4] {
                let bytes: Vec<u8> = (0..width * height * sample).map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as u8).collect();
                let mut want = vec![0u8; (width * height * 4) as usize];
                for y in 3..height {
                    for x in 0..width {
                        let at = morton_offset(x, y, width, sample) as usize;
                        let (depth, stencil) = match sample {
                            2 => (((u16::from_le_bytes([bytes[at], bytes[at + 1]]) as u64 * 0xFF_FFFF + 0x7FFF) / 0xFFFF) as u32, 0),
                            3 => (u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], 0]), 0),
                            _ => {
                                let word = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
                                (word & 0xFF_FFFF, word >> 24)
                            }
                        };
                        let out = (((height - 1 - y) * width + x) * 4) as usize;
                        want[out..out + 4].copy_from_slice(&(depth << 8 | stencil).to_ne_bytes());
                    }
                }
                let mut got = vec![0u8; want.len()];
                load_depth(sample, (&bytes[..], &mut got[..], width, height, true, (3, height)));
                assert_eq!(got, want, "{width}x{height} depth {sample}");
            }
        }
    }

    #[test]
    fn how_far_uniforms_moved() {
        let bits = |values: [f32; 8]| values.map(f32::to_bits);
        let before = bits([1.0, 0.0, 0.0, 100.0, 0.5, 0.0, 0.0, 0.0]);
        let far = |now: [f32; 8]| moves(&before, &bits(now)).collect::<Vec<_>>();
        assert_eq!(moves(&before, &before).collect::<Vec<_>>(), [0.0, 0.0]);
        assert!((far([1.0, 0.0, 0.0, 98.0, 0.5, 0.0, 0.0, 0.0])[0] - 0.02).abs() < 1e-6);
        assert!((far([1.0, 0.0, 0.0, 98.0, -0.5, 0.0, 0.0, 0.0])[1] - 2.0).abs() < 1e-6);
    }

    #[cfg(feature = "vulkan")]
    #[test]
    fn a_raster_program_draws_the_same_through_vulkan() {
        use super::super::vulkan::{self, Baked, Device};
        use ash::vk;
        const SIZE: i32 = 64;
        let gles = Gles::new().map_err(|error| eprintln!("no OpenGL ES here, Vulkan alone: {error}")).ok();
        let device = match Device::new() {
            Ok(device) => device,
            Err(error) => return eprintln!("no Vulkan here, skipped: {error}"),
        };
        let mut constants = [0u32; FRAGMENT_CONSTANTS];
        constants[0] = 0x00E0_00E0;
        constants[1..6].fill(0x000F_000F);
        constants[12] = 0x0001_0001;
        let mut uniforms = vec![0u32; UNIFORM_WORDS];
        let colors = UNIFORM_WORDS - FOG_WORDS - COLOR_WORDS;
        for (i, c) in [0.75f32, 0.5, 1.0, 0.8].into_iter().enumerate() {
            uniforms[colors + i] = c.to_bits();
        }
        let vertex = |x: f32, y: f32, w: f32, color: [f32; 4]| {
            let mut v = [0f32; 24];
            v[..4].copy_from_slice(&[x * w, y * w, 0.0, w]);
            v[4..8].copy_from_slice(&color);
            v[12..16].copy_from_slice(&[0.0, 0.0, 0.5, 0.0]);
            v
        };
        let vertices: Vec<f32> = [vertex(-0.8, -0.9, 1.0, [1.0, 0.0, 0.0, 1.0]), vertex(0.9, -0.6, 2.0, [0.0, 1.0, 0.0, 0.5]), vertex(-0.3, 0.95, 0.5, [0.0, 0.0, 1.0, 1.0])].concat();
        let vertex_bytes: Vec<u8> = vertices.iter().flat_map(|v| v.to_le_bytes()).collect();
        let fragment = sources::fragment_source(&constants, false, &[]);
        let (gl_fragment, gl_bytes, gl_uniforms) = (fragment.clone(), vertex_bytes.clone(), uniforms.clone());
        let drawn_gl = gles.as_ref().map(|gles| gles.worker.run(move || {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            unsafe {
                let program = link(gl, VERTEX_SOURCE, &gl_fragment).unwrap();
                let texture = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, SIZE, SIZE);
                let framebuffer = gl.create_framebuffer().unwrap();
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                disturb();
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                gl.disable(glow::DEPTH_TEST);
                gl.disable(glow::STENCIL_TEST);
                gl.disable(glow::CULL_FACE);
                gl.color_mask(true, true, true, true);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.viewport(0, 0, SIZE, SIZE);
                bind_program(gl, program);
                let array = gl.create_vertex_array().unwrap();
                gl.bind_vertex_array(Some(array));
                let buffer = gl.create_buffer().unwrap();
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &gl_bytes, glow::STATIC_DRAW);
                for location in 0..6 {
                    gl.enable_vertex_attrib_array(location);
                    gl.vertex_attrib_pointer_f32(location, 4, glow::FLOAT, false, VERTEX_SIZE as i32, (location * 16) as i32);
                }
                let ubo = gl.create_buffer().unwrap();
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo));
                gl.buffer_data_u8_slice(glow::UNIFORM_BUFFER, word_bytes(&gl_uniforms), glow::STATIC_DRAW);
                gl.bind_buffer_base(glow::UNIFORM_BUFFER, 3, Some(ubo));
                let ssbo = gl.create_buffer().unwrap();
                gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(ssbo));
                gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, &vec![0u8; TABLES_SIZE], glow::STATIC_DRAW);
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 4, Some(ssbo));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
                gl.read_pixels(0, 0, SIZE, SIZE, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
                gl.bind_vertex_array(None);
                for name in [buffer, ubo, ssbo] {
                    gl.delete_buffer(name);
                }
                gl.delete_vertex_array(array);
                gl.delete_framebuffer(framebuffer);
                gl.delete_texture(texture);
                delete_program(gl, program);
                disturb();
                pixels
            }
        }));
        let vertex_spirv = vulkan::spirv(naga::ShaderStage::Vertex, &sources::vulkan_glsl(VERTEX_SOURCE)).unwrap();
        let fragment_spirv = vulkan::spirv(naga::ShaderStage::Fragment, &sources::vulkan_glsl(&fragment)).unwrap();
        let size = SIZE as u32;
        let mut image = device.image(vk::Format::R8G8B8A8_UNORM, (size, size), vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::COLOR_ATTACHMENT).unwrap();
        let layout = device.raster_layout().unwrap();
        let pass = device.pass(Some(vk::Format::R8G8B8A8_UNORM), None).unwrap();
        let framebuffer = device.framebuffer(pass, &[image.view], (size, size)).unwrap();
        let (vertex_module, fragment_module) = (device.module(&vertex_spirv).unwrap(), device.module(&fragment_spirv).unwrap());
        let (bindings, attributes) = vulkan::triangles_input();
        let pipeline = device.pipeline(vk::PipelineCache::null(), &layout, pass, vertex_module, fragment_module, Baked { blend: None, color_mask: 0xF, depth_only: false }, (&bindings, &attributes, [0x34; 16])).unwrap();
        let fill = |bytes: &[u8], usage| {
            let buffer = device.buffer(bytes.len() as u64, usage).unwrap();
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.mapped, bytes.len()) };
            buffer
        };
        let vertex_buffer = fill(&vertex_bytes, vk::BufferUsageFlags::VERTEX_BUFFER);
        let draw_buffer = fill(word_bytes(&uniforms), vk::BufferUsageFlags::UNIFORM_BUFFER);
        let tables_buffer = fill(&vec![0u8; TABLES_SIZE], vk::BufferUsageFlags::STORAGE_BUFFER);
        device
            .now(|command| unsafe {
                device.transition(command, &mut image, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
                device.device.cmd_clear_color_image(command, image.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearColorValue { float32: [0.0; 4] }, &[range]);
                device.transition(command, &mut image, vk::ImageLayout::GENERAL);
                let area = vk::Rect2D { offset: vk::Offset2D { x: 0, y: 0 }, extent: vk::Extent2D { width: size, height: size } };
                device.device.cmd_begin_render_pass(command, &vk::RenderPassBeginInfo::default().render_pass(pass).framebuffer(framebuffer).render_area(area), vk::SubpassContents::INLINE);
                device.device.cmd_bind_pipeline(command, vk::PipelineBindPoint::GRAPHICS, pipeline);
                device.device.cmd_set_viewport(command, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: SIZE as f32, height: SIZE as f32, min_depth: 0.0, max_depth: 1.0 }]);
                device.device.cmd_set_scissor(command, 0, &[area]);
                device.device.cmd_set_blend_constants(command, &[0.0; 4]);
                device.device.cmd_set_stencil_compare_mask(command, vk::StencilFaceFlags::FRONT_AND_BACK, 0xFF);
                device.device.cmd_set_stencil_write_mask(command, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
                device.device.cmd_set_stencil_reference(command, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
                let dynamic = device.dynamic.as_ref().unwrap();
                dynamic.cmd_set_cull_mode(command, vk::CullModeFlags::NONE);
                dynamic.cmd_set_front_face(command, vk::FrontFace::CLOCKWISE);
                dynamic.cmd_set_depth_test_enable(command, false);
                dynamic.cmd_set_depth_write_enable(command, false);
                dynamic.cmd_set_depth_compare_op(command, vk::CompareOp::ALWAYS);
                dynamic.cmd_set_stencil_test_enable(command, false);
                dynamic.cmd_set_stencil_op(command, vk::StencilFaceFlags::FRONT_AND_BACK, vk::StencilOp::KEEP, vk::StencilOp::KEEP, vk::StencilOp::KEEP, vk::CompareOp::ALWAYS);
                let draw_info = [vk::DescriptorBufferInfo::default().buffer(draw_buffer.buffer).range(vk::WHOLE_SIZE)];
                let tables_info = [vk::DescriptorBufferInfo::default().buffer(tables_buffer.buffer).range(vk::WHOLE_SIZE)];
                let writes = [
                    vk::WriteDescriptorSet::default().dst_binding(vulkan::DRAW).descriptor_type(vk::DescriptorType::UNIFORM_BUFFER).buffer_info(&draw_info),
                    vk::WriteDescriptorSet::default().dst_binding(vulkan::TABLES).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&tables_info),
                ];
                device.push.as_ref().unwrap().cmd_push_descriptor_set(command, vk::PipelineBindPoint::GRAPHICS, layout.pipeline, 0, &writes);
                dynamic.cmd_bind_vertex_buffers2(command, 0, &[vertex_buffer.buffer], &[0], None, Some(&[vulkan::VERTEX_STRIDE as u64]));
                device.device.cmd_draw(command, 3, 1, 0, 0);
                device.device.cmd_end_render_pass(command);
            })
            .unwrap();
        let drawn_vk = device.read(&mut image, 4).unwrap();
        let gl_name = gles.as_ref().map_or("nothing", |gles| gles.name.as_str());
        let drawn_gl = drawn_gl.unwrap_or_else(|| drawn_vk.clone());
        let differ: Vec<usize> = (0..drawn_gl.len() / 4).filter(|&p| drawn_gl[p * 4..p * 4 + 4] != drawn_vk[p * 4..p * 4 + 4]).collect();
        let worst = (0..drawn_gl.len()).map(|i| drawn_gl[i].abs_diff(drawn_vk[i])).max().unwrap_or(0);
        let covered = drawn_gl.chunks(4).filter(|p| p != &[0, 0, 0, 0]).count();
        eprintln!("vulkan {} vs {}: {covered} px covered, {} differ, worst by {worst}, first {:?}", device.name, gl_name, differ.len(), differ.iter().take(4).map(|&p| (p % SIZE as usize, p / SIZE as usize, &drawn_gl[p * 4..p * 4 + 4], &drawn_vk[p * 4..p * 4 + 4])).collect::<Vec<_>>());
        unsafe {
            device.device.destroy_pipeline(pipeline, None);
            device.device.destroy_shader_module(vertex_module, None);
            device.device.destroy_shader_module(fragment_module, None);
            device.device.destroy_framebuffer(framebuffer, None);
            device.device.destroy_render_pass(pass, None);
            device.device.destroy_pipeline_layout(layout.pipeline, None);
            device.device.destroy_descriptor_set_layout(layout.set, None);
        }
        for buffer in [vertex_buffer, draw_buffer, tables_buffer] {
            device.destroy_buffer(&buffer);
        }
        device.destroy_image(image);
        assert!(covered > 500, "the triangle covers {covered} px");
        assert!(worst <= 1 && differ.len() < 64, "{} px differ, worst by {worst}", differ.len());
    }

    #[test]
    fn aa_cap_effective_quarters_math() {
        assert_eq!(aa_effective_quarters(8, 2, 1, true), (4, 8));
        assert_eq!(aa_effective_quarters(8, 2, 2, true), (4, 4));
        assert_eq!(aa_effective_quarters(12, 2, 1, true), (6, 12));
        assert_eq!(aa_effective_quarters(16, 2, 1, true), (8, 16));
        assert_eq!(aa_effective_quarters(7, 2, 1, true), (7, 7));
        assert_eq!(aa_effective_quarters(4, 2, 1, true), (4, 4));
        assert_eq!(aa_effective_quarters(8, 2, 1, false), (8, 8));
    }

    #[test]
    fn scale_kept_to_the_gpu_and_memory() {
        assert_eq!(most_quarters(16384, None), 64);
        assert_eq!(most_quarters(8192, None), 32);
        assert_eq!(most_quarters(4096, Some(4 << 10)), 16);
        // 256 MiB holds what a title keeps at 5x, 1 GiB at 10x
        assert_eq!(most_quarters(16384, Some(256)), 20);
        assert_eq!(most_quarters(16384, Some(1024)), 40);
        assert_eq!(most_quarters(512, Some(64)), 4);
    }

    #[test]
    fn resident_constants_compare_float_bits() {
        assert!(Attribute::Constant([0.0; 4]) != Attribute::Constant([-0.0, 0.0, 0.0, 0.0]));
        let nan = f32::from_bits(0x7fc0_1234);
        assert!(Attribute::Constant([nan; 4]) == Attribute::Constant([nan; 4]));
        assert!(Attribute::Constant([nan; 4]) != Attribute::Constant([f32::from_bits(0x7fc0_1235); 4]));
        let array = |offset| Attribute::Array { offset, ty: 3, count: 4, stride: 16 };
        assert!(array(0) == array(0));
        assert!(array(0) != array(16));
    }

    #[test]
    fn resident_cache_hits_keep_vertices_alive_for_new_indices() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => { eprintln!("no OpenGL ES here, skipped: {error}"); return; }
        };
        let (vertex_array, shaded_array, blank) = (gles.vertex_array, gles.shaded_array, gles.blank);
        let observed = gles.worker.run(|| {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            // SAFETY: all objects and accesses are on the owning GL thread.
            unsafe {
                eprintln!("resident-lifetime GLES renderer: {}; vendor: {}", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VENDOR));
                let vertex = "#version 310 es\nlayout(location = 0) in vec4 first;\nlayout(location = 0) out vec4 passed;\nvoid main() { vec2 p = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0); gl_Position = vec4(p, 0.0, 1.0); passed = first; }\n";
                let fragment = "#version 310 es\nprecision highp float;\nlayout(location = 0) in vec4 passed;\nlayout(location = 0) out vec4 color;\nvoid main() { color = passed; }\n";
                let program = link(gl, vertex, fragment).unwrap();
                let image = gl.create_renderbuffer().unwrap();
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(image));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, 1, 1);
                let framebuffer = gl.create_framebuffer().unwrap();
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(image));
                assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
                disturb();
                // Exactly the real 64 MiB budget: no fabricated accounting,
                // environment override, or test-only cache implementation.
                let mut bytes = vec![0; RESIDENT_BYTES];
                let red: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0].into_iter().flat_map(f32::to_le_bytes).collect();
                for vertex in bytes[..48].chunks_exact_mut(16) { vertex.copy_from_slice(&red); }
                let vertices: Arc<[u8]> = bytes.into();
                let key = (Arc::as_ptr(&vertices) as *const u8 as usize, vertices.len());
                let index_bytes = || [0u16, 1, 2].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
                let mut observations = Vec::new();
                let mut original_buffer = None;
                for step in 0..3 {
                    gl.clear_color(0.0, 0.0, 0.0, 0.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    let prepared = (step > 0).then(|| Arc::<[u8]>::from(index_bytes()));
                    let geometry = Submit::Shaded {
                        viewport: [0, 0, 1, 1], cull: 0, uniforms: Arc::from([0; 4]), uniforms_hash: words_hash(&[0; 4]),
                        attributes: Attributes::Resident { arrays: vec![vertices.clone()], slots: vec![(0, Attribute::Array { offset: 0, ty: 3, count: 4, stride: 16 })], streamed: 0 },
                        indices: if prepared.is_none() { index_bytes() } else { Vec::new() },
                        count: 3, range: (0, 2), resident_indices: prepared,
                    };
                    let job = DrawJob {
                        occlusion: None, framebuffer, program, fingerprint: 0, depth_range: (0.0, 1.0), scissor: [0, 0, 1, 1], color_mask: 0xF,
                        blend: None, depth: None, depth_mask: false, stencil: None, bound: [(blank, None); 6], cube: None,
                        uniforms: Arc::from([0; 4]), uniforms_hash: words_hash(&[0; 4]), vertex_array, shaded_array, geometry, targets: [None, None], sources: [None; 3], tables: None, shadow: None, overwrite_scissor: false, stand_in: 0,
                    };
                    job.submit(GlRef(gl)).unwrap();
                    let current = local(|local| local.resident.buffers.get(&key).map(|(buffer, _, _, used)| (*buffer, *used == local.resident.draws)));
                    if step == 0 { original_buffer = current.map(|(buffer, _)| buffer); }
                    let alive = original_buffer.is_some_and(|buffer| gl.is_buffer(buffer));
                    let mut pixel = [0u8; 4];
                    gl.read_pixels(0, 0, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixel)));
                    observations.push((current == original_buffer.map(|buffer| (buffer, true)), alive, pixel, gl.get_error()));
                }
                gl.delete_program(program); gl.delete_framebuffer(framebuffer); gl.delete_renderbuffer(image);
                disturb();
                observations
            }
        });
        // Shut down even when a regression assertion below will fail.
        gles.stop();
        assert_eq!(observed.len(), 3);
        for (step, (same_and_current, alive, pixel, error)) in observed.into_iter().enumerate() {
            assert!(same_and_current && alive, "step {step}: cached vertex buffer lost before draw");
            assert_eq!(pixel, [255, 0, 0, 255], "step {step}: current/next cache hit pixels");
            assert_eq!(error, glow::NO_ERROR, "step {step}: GL error");
        }
    }


    /// guest memory as one flat block from address zero.
    struct Flat(Vec<u8>);

    impl GpuMemory for Flat {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            out.copy_from_slice(&self.0[addr as usize..addr as usize + out.len()]);
        }

        fn write(&mut self, addr: u32, data: &[u8]) {
            self.0[addr as usize..addr as usize + data.len()].copy_from_slice(data);
        }
    }

    /// the copy of a drawn texture as the GPU holds it, RGBA rows from the
    /// first, at the console's size.
    fn read_copy(gles: &mut Gles, texture: &DrawnTexture) -> Vec<u8> {
        let ((copy, framebuffer, _), q) = (gles.copies[texture], gles.quarters);
        let across = texture.width * q / 4;
        let read = read_drawn(gles, copy, framebuffer, (across, texture.height * q / 4));
        let middle = |at: u32| (at * 2 + 1) * q / 8;
        let small: Vec<u8> = (0..texture.height * texture.width).flat_map(|i| { let at = ((middle(i / texture.width) * across + middle(i % texture.width)) * 4) as usize; read[at..at + 4].to_vec() }).collect();
        assert!(!q.is_multiple_of(4) || enlarged(small.clone(), texture.width, (q, q)) == read, "a pixel not the same all over");
        small
    }

    fn read_drawn(gles: &Gles, texture: glow::Texture, framebuffer: glow::Framebuffer, (width, height): (u32, u32)) -> Vec<u8> {
        let gl = gles.gl;
        let worker = gles.worker.clone();
        #[cfg(feature = "vulkan")]
        if vulkan() {
            return worker.run(move || vk(|vk| vk.read(texture, 4))).unwrap();
        }
        let _ = texture;
        worker.run(move || unsafe {
            let mut data = vec![0u8; (width * height * 4) as usize];
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.read_pixels(0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut data)));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            data
        })
    }

    /// a program the driver turned down is remembered beside its saved
    /// copy, and the next build of it is turned down without the driver.
    #[test]
    fn a_program_the_driver_turned_down_is_not_built_again() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let dir = std::env::temp_dir().join(format!("zakuro-refused-{}", std::process::id()));
        let cached = dir.join("0.bin");
        let broken = "#version 310 es\nvoid main() { not a shader }\n";
        let build = || gles.worker.run(|| build_program(&gles.gl, broken, broken, Some(&cached)));
        assert!(build().is_err());
        assert!(packed::holds(&cached.with_extension("refused")));
        assert_eq!(build().unwrap_err(), REFUSED);
        packed::write(&cached.with_extension("refused"), b"could not link a program, ");
        assert_ne!(build().unwrap_err(), REFUSED);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_drawn_texture_that_starts_in_memory_is_copied_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        for quarters in [4, 6, 7, 8] {
            (gles.quarters, gles.set_quarters) = (quarters, quarters);
            let format = ColorFormat::Rgba8;
            let (base, width, lead, drawn) = (0x1000u32, 32u32, 16u32, 32u32);
            let mut memory = Flat(vec![0; 0x20000]);
            let bytes = width * (lead + drawn) * 4;
            for (i, byte) in memory.0[base as usize..(base + bytes) as usize].iter_mut().enumerate() {
                *byte = (i * 29 + i / 3) as u8;
            }
            let decoded = |memory: &Flat, addr: u32, rows: u32| {
                let mut out = vec![0u8; (width * rows * 4) as usize];
                for y in 0..rows {
                    for x in 0..width {
                        let at = (addr + pixel_offset(true, x, y, width, 4) as u32) as usize;
                        let o = ((y * width + x) * 4) as usize;
                        out[o..o + 4].copy_from_slice(&format.decode(&memory.0[at..at + 4]));
                    }
                }
                out
            };
            let drawing = base + lead / 8 * 8 * width * 4;
            let index = gles.surface_rows(&mut memory, drawing, (width, drawn), Kind::Color(format), true, None).unwrap();
            gles.surfaces[index].drew((0, drawn));
            // the case that already worked, a texture the drawing is the whole of
            // but for its copy, to check which way up the copy is
            let inside = DrawnTexture { addr: drawing, width, height: drawn, format };
            assert!(gles.holds(&inside));
            gles.copy_texture(&mut memory, &inside).unwrap();
            assert_eq!(read_copy(&mut gles, &inside), decoded(&memory, drawing, drawn));
            // memory's rows first, then the drawing's
            let over = DrawnTexture { addr: base, width, height: lead + drawn, format };
            assert!(gles.holds(&over));
            gles.copy_texture(&mut memory, &over).unwrap();
            assert_eq!(read_copy(&mut gles, &over), decoded(&memory, base, lead + drawn));
            // again unchanged, then with memory's rows changed, which the copy
            // takes up
            gles.copy_texture(&mut memory, &over).unwrap();
            assert_eq!(read_copy(&mut gles, &over), decoded(&memory, base, lead + drawn));
            for byte in &mut memory.0[base as usize..base as usize + 64] {
                *byte ^= 0x5A;
            }
            gles.copy_texture(&mut memory, &over).unwrap();
            assert_eq!(read_copy(&mut gles, &over), decoded(&memory, base, lead + drawn));
            // the drawing stayed on the GPU
            assert!(gles.surfaces.iter().any(|s| s.addr == drawing && s.dirty.is_some()));
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_texture_the_cache_replaced_goes_with_its_batch() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let bound = |texels: Arc<[[u8; 4]]>, token: Arc<()>| BoundTexture { texels, packed: None, replacement: None, token, drawn: None, cube: false, linear: false, wrap_s: Wrap::ClampToEdge, wrap_t: Wrap::ClampToEdge, width: 8, height: 8, border: [0.0; 4], levels: 1, lod: Lod::default() };
        // one the cache keeps, and a video's pictures, each held only until
        // the next takes its place
        let kept = Arc::new(());
        gles.texture(&bound(vec![[1, 2, 3, 4]; 64].into(), kept.clone())).unwrap();
        for picture in 0..50u8 {
            gles.texture(&bound(vec![[picture; 4]; 64].into(), Arc::new(()))).unwrap();
            gles.worker.clone().run(|| ());
            gles.end_batch();
        }
        assert_eq!(gles.textures.len(), 1, "the kept texture alone");
        // and with a game that only shows a screen, frame after frame
        let format = ColorFormat::Rgba8;
        let mut memory = Flat(vec![0; 0x2_0000]);
        let shown = Transfer { input: 0x1000, output: 0x1_0000, input_width: 32, input_height: 48, output_width: 32, output_height: 48, copy: (32, 48), scale: (1, 1), flip: false, input_linear: false, output_tiled: false, input_format: format, output_format: format, column: 0, target_column: 0 };
        for picture in 0..50u8 {
            gles.texture(&bound(vec![[picture; 4]; 64].into(), Arc::new(()))).unwrap();
            let drawing = gles.surface_rows(&mut memory, 0x1000, (32, 48), Kind::Color(format), true, None).unwrap();
            gles.surfaces[drawing].drew((0, 48));
            assert!(gles.display_transfer(&mut memory, &shown).unwrap());
        }
        assert_eq!(gles.textures.len(), 1, "the kept texture alone, after the screens");
        assert!(gles.textures.values().any(|texture| Arc::ptr_eq(&texture.token, &kept)));
    }

    #[test]
    fn a_texture_inside_a_drawing_of_another_width_is_copied_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        for quarters in [4, 6, 7, 8] {
            (gles.quarters, gles.set_quarters) = (quarters, quarters);
            let format = ColorFormat::Rgba8;
            let (base, width, height) = (0x1000u32, 256u32, 128u32);
            let mut memory = Flat(vec![0; 0x40000]);
            for (i, byte) in memory.0[base as usize..(base + width * height * 4) as usize].iter_mut().enumerate() {
                *byte = (i * 31 + i / 7) as u8;
            }
            let index = gles.surface_rows(&mut memory, base, (width, height), Kind::Color(format), true, None).unwrap();
            gles.surfaces[index].drew((0, height));
            // Moon's bloom samples the smaller buffers it drew in the bigger one's memory
            for (offset, w, h) in [(0x10000u32, 64u32, 32u32), (0x8000, 128, 64), (0, 512, 16)] {
                let texture = DrawnTexture { addr: base + offset, width: w, height: h, format };
                assert!(gles.retiled_sources(&texture).is_some());
                gles.copy_texture(&mut memory, &texture).unwrap();
                let mut expected = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let at = (texture.addr + pixel_offset(true, x, y, w, 4) as u32) as usize;
                        let o = ((y * w + x) * 4) as usize;
                        expected[o..o + 4].copy_from_slice(&format.decode(&memory.0[at..at + 4]));
                    }
                }
                assert_eq!(read_copy(&mut gles, &texture), expected, "{w}x{h} at {offset:X}");
            }
            assert!(gles.surfaces[index].dirty.is_some(), "the drawing stayed on the GPU");
            // and over two drawings, as Kingdom Hearts 3D's picture and the glow
            // below it
            let (top, below) = (0x20000u32, 0x20000 + 256 * 64 * 4);
            for (i, byte) in memory.0[top as usize..(top + 0x20000) as usize].iter_mut().enumerate() {
                *byte = (i * 13 + i / 5) as u8;
            }
            crate::journal::note(top, 0x20000);
            for (addr, w, h) in [(top, 256, 64), (below, 128, 64)] {
                let index = gles.surface_rows(&mut memory, addr, (w, h), Kind::Color(format), true, None).unwrap();
                gles.surfaces[index].drew((0, h));
            }
            // and on past them into rows nothing drew, from memory, a small
            // drawing of another kind there written back first
            let small = gles.surface_rows(&mut memory, top + 256 * 112 * 4, (64, 16), Kind::Color(ColorFormat::Rgb5A1), true, None).unwrap();
            gles.surfaces[small].drew((0, 16));
            for (height, pieces, apart) in [(96, 2, 0), (128, 3, 1)] {
                let texture = DrawnTexture { addr: top, width: 256, height, format };
                assert_eq!(gles.retiled_sources(&texture).map(|(pieces, apart)| (pieces.len(), apart.len())), Some((pieces, apart)));
                gles.copy_texture(&mut memory, &texture).unwrap();
                let mut expected = vec![0u8; (256 * height * 4) as usize];
                for y in 0..height {
                    for x in 0..256 {
                        let at = (top + pixel_offset(true, x, y, 256, 4) as u32) as usize;
                        let o = ((y * 256 + x) * 4) as usize;
                        expected[o..o + 4].copy_from_slice(&format.decode(&memory.0[at..at + 4]));
                    }
                }
                assert_eq!(read_copy(&mut gles, &texture), expected, "256x{height} over two drawings");
            }
            assert!(gles.surfaces[small].dirty.is_none(), "the small drawing was written back");
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_texture_past_a_drawing_leaves_drawings_of_other_kinds_below_it_alone() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (base, width, format) = (0x1000u32, 64u32, ColorFormat::Rgba8);
        let mut memory = Flat(vec![0; 0x20000]);
        let index = gles.surface_rows(&mut memory, base, (width, 40), Kind::Color(format), true, None).unwrap();
        gles.surfaces[index].drew((0, 40));
        // Smash's small colour and depth buffers below the picture it reads as 512x512
        let below = base + width * 48 * 4;
        let small = gles.surface_rows(&mut memory, below, (16, 16), Kind::Color(ColorFormat::Rgb5A1), true, None).unwrap();
        gles.surfaces[small].drew((0, 16));
        let depth = gles.surface_rows(&mut memory, below + 16 * 16 * 2, (16, 16), Kind::Depth(4), true, None).unwrap();
        gles.surfaces[depth].drew((0, 16));
        let texture = DrawnTexture { addr: base, width, height: 64, format };
        assert_eq!(gles.texture_source(&texture), Some((index, 0)));
        gles.copy_texture(&mut memory, &texture).unwrap();
        assert!(gles.surfaces[small].dirty.is_some() && gles.surfaces[depth].dirty.is_some(), "nothing was written back");
    }

    #[test]
    fn a_fill_over_a_drawings_first_rows_takes_them_from_it() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let base = 0x1000u32;
        let mut memory = Flat(vec![0; 0x100000]);
        let picture = gles.surface_rows(&mut memory, base, (512, 400), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
        // a 256x320 fill at its start runs over its first 160 rows
        for (from, len, dirty) in [(0, 256 * 320 * 4, Some((160, 400))), (512 * 4 * 8 * 30, 512 * 4 * 8 * 20, Some((0, 240))), (512 * 4 * 8 * 30, 512 * 4 * 8, None), (4, 256 * 320 * 4, None)] {
            gles.surfaces[picture].dirty = Some((0, 400));
            let took = gles.fill_takes_rows(picture, base + from, (base + from + len) as u64, false);
            assert_eq!(took, dirty.is_some());
            assert_eq!(gles.surfaces[picture].dirty, dirty.or(Some((0, 400))));
        }
        gles.surfaces[picture].dirty = Some((160, 240));
        assert!(gles.fill_takes_rows(picture, base, base as u64 + 512 * 4 * 304, false));
        assert_eq!(gles.surfaces[picture].dirty, None);
    }

    /// Paper Mario draws its bottom screen, 256x320, in the middle of its top
    /// one's 512x400, colours in another format and depth alike.
    #[test]
    fn a_drawing_in_the_middle_of_another_leaves_both_its_ends_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (base, len) = (0x1000u32, 512 * 400 * 4usize);
        for (over, kind) in [(Kind::Color(ColorFormat::Rgba8), Kind::Color(ColorFormat::Rgb5A1)), (Kind::Depth(4), Kind::Depth(4))] {
            let mut memory = Flat(vec![0; len + 0x2000]);
            memory.0[base as usize..base as usize + len].iter_mut().enumerate().for_each(|(i, byte)| *byte = (i * 29 + i / 7) as u8);
            let drawn = memory.0.clone();
            let top = gles.surface_rows(&mut memory, base, (512, 400), over, true, None).unwrap();
            gles.surfaces[top].drew((0, 400));
            let bottom = gles.surface_rows(&mut memory, base + 0x64000, (256, 320), kind, true, None).unwrap();
            let end = 200 + 256 * 320 * kind.bytes() / 2048;
            let rest = gles.surfaces.iter().find(|s| s.addr == base + end * 2048 && s.height == 400 - end).expect("the rows past it");
            assert_eq!((gles.surfaces[top].dirty, gles.surfaces[bottom].dirty, rest.dirty), (Some((0, 200)), Some((0, 320)), Some((0, 400 - end))));
            // the drawings, all of them, wherever each part is now
            gles.surfaces.iter_mut().for_each(|s| s.shadow = Vec::new());
            memory.0.fill(0);
            gles.flush(&mut memory).unwrap();
            assert!(memory.0[base as usize..base as usize + len] == drawn[base as usize..base as usize + len], "{kind:?}");
            gles.forget(&mut memory).unwrap();
        }
    }

    /// a drawing's tiles painted as a draw would leave them, and into the bytes
    /// memory should come to.
    fn paint(gles: &mut Gles, memory: &mut Flat, model: &mut [u8], (addr, size, kind): (u32, (u32, u32), Kind), [x0, x1, y0, y1]: [u32; 4], seed: u32) {
        let Kind::Color(format) = kind else { unreachable!() };
        let (rows, bpp) = ((y0 * 8, y1 * 8), kind.bytes());
        let index = gles.surface_rows(memory, addr, size, kind, true, Some(rows)).unwrap();
        gles.drew(index, rows, None);
        let (across, count, q) = ((x1 - x0) * 8, (y1 - y0) * 8, gles.surfaces[index].qx);
        let mut staging = vec![0u8; (across * count * 4) as usize];
        for (y, x) in (0..count).flat_map(|y| (0..across).map(move |x| (y, x))) {
            let bytes = seed.wrapping_mul(0x9E37_79B9).wrapping_add((y * across + x).wrapping_mul(0x0101_4001)).to_le_bytes();
            let bytes = &bytes[..bpp as usize];
            let at = addr as usize + pixel_offset(true, x0 * 8 + x, y0 * 8 + y, size.0, bpp);
            model[at..at + bytes.len()].copy_from_slice(bytes);
            let out = (((count - 1 - y) * across + x) * 4) as usize;
            staging[out..out + 4].copy_from_slice(&format.decode(bytes));
        }
        let (gl, texture, left, top) = (gles.gl, gles.surfaces[index].texture, x0 * 2 * q, (size.1 - rows.1) * q / 4);
        let staging = enlarged(staging, across, (q, q));
        let (across, count) = (across * q / 4, count * q / 4);
        gles.worker.post_keeping(move || {
            flush_clears(Some(texture));
            #[cfg(feature = "vulkan")]
            if vulkan() {
                return vk(|vk| vk.upload_to(texture, 0, 0, (left, top, across, count), &staging)).unwrap();
            }
            disturb();
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, left as i32, top as i32, across as i32, count as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&staging)));
            }
        });
    }

    /// drawings of many shapes over one another, in any order, leave in
    /// memory what a console's would.
    #[test]
    fn drawings_over_one_another_in_any_order_leave_what_the_console_would() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (base, len) = (0x1000u32, 0x6000u32);
        let color = Kind::Color(ColorFormat::Rgba8);
        // a picture and its halves, as games keep blooms, and others across them
        let mut shapes = vec![(0, (64, 64), color), (0, (32, 64), color), (0x2000, (32, 64), color), (0x1400, (32, 32), color)];
        shapes.extend([(0x800, (16, 32), color), (0x1800, (16, 32), color), (0x1000, (8, 16), color), (0x1200, (8, 16), color), (0x2100, (8, 16), color), (0x900, (48, 48), color)]);
        shapes.extend([(0, (64, 64), Kind::Color(ColorFormat::Rgb565)), (0x1000, (32, 32), Kind::Color(ColorFormat::Rgb565))]);
        let runs = std::env::var("ZAKURO_MODEL_RUNS").ok().and_then(|runs| runs.parse().ok()).unwrap_or(300u32);
        let mut wrong = Vec::new();
        for run in 0..runs {
            let mut random = run.wrapping_mul(0x9E37_79B9) | 1;
            let mut next = |below: u32| {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                random % below
            };
            let mut memory = Flat((0..base + len).map(|i| (i * 37 + i / 5) as u8).collect());
            let mut model = memory.0.clone();
            crate::journal::forget();
            // at the console's size, 1.75, twice and 1.5 times that
            gles.quarters = [4, 7, 8, 6][run as usize / 2 % 4];
            gles.set_quarters = gles.quarters;
            // half of them all of one format, whose textures come from the
            // newest drawing
            let shapes = &shapes[..if run % 2 == 0 { 10 } else { shapes.len() }];
            let mut steps = Vec::new();
            for step in 0..2 + run % 12 {
                match next(15) {
                    0 => gles.end_batch(),
                    1 => {
                        // the CPU reads some of it
                        let (from, size) = (next(len / 64) * 64, 64 << next(7));
                        let size = size.min(len - from);
                        steps.push(format!("sync {from:X} +{size:X}"));
                        gles.sync(&mut memory, base + from, size).unwrap();
                        let at = (base + from) as usize..(base + from + size) as usize;
                        if memory.0[at.clone()] != model[at] {
                            steps.push("read wrong".to_owned());
                            break;
                        }
                    }
                    2 => {
                        // a texture of one of them whole
                        let (at, size, kind) = shapes[next(shapes.len() as u32) as usize];
                        steps.push(format!("sample {at:X} {size:?} {kind:?}"));
                        gles.surface_rows(&mut memory, base + at, size, kind, true, None).unwrap();
                    }
                    5 if !crate::fast_with(crate::speedup::CLEARS) => {
                        // a fill of one's memory, or of some rows of it
                        let (at, size, kind) = shapes[next(shapes.len() as u32) as usize];
                        let row = 8 * size.0 * kind.bytes();
                        let (from, value) = (next(size.1 / 8), run * 64 + step);
                        let (from, rows) = if next(2) == 0 { (0, size.1 / 8) } else { (from, 1 + next(size.1 / 8 - from)) };
                        let (addr, len) = (base + at + from * row, rows * row);
                        steps.push(format!("fill {:X} +{len:X}", addr - base));
                        gles.before_fill(&mut memory, addr, len, 4).unwrap();
                        crate::journal::note(addr, len);
                        let bytes: Vec<u8> = (0..len as usize).map(|i| value.wrapping_mul(0x9E37_79B9).to_le_bytes()[i % 4]).collect();
                        memory.write(addr, &bytes);
                        model[addr as usize..(addr + len) as usize].copy_from_slice(&bytes);
                        gles.filled(addr, &bytes).unwrap();
                    }
                    3 | 4 if shapes.len() == 10 => {
                        // a texture of any of it
                        let ((width, height), format) = ([(8, 8), (16, 16), (32, 32), (64, 32), (32, 64), (64, 64)][next(6) as usize], ColorFormat::Rgba8);
                        let size = width * height * 4;
                        let texture = DrawnTexture { addr: base + next((len - size) / 0x100 + 1) * 0x100, width, height, format };
                        steps.push(format!("texture {:X} {width}x{height} {format:?}", texture.addr - base));
                        // one past a shorter drawing repeats its last row
                        let past = |s: &Surface| s.width == width && s.addr <= texture.addr && (texture.addr - s.addr) % (32 * width) == 0 && (s.addr..s.addr + s.size()).contains(&texture.addr) && s.addr + s.size() < texture.addr + size;
                        if gles.surfaces.iter().any(past) {
                            continue;
                        }
                        // in fast mode only what the drawing has itself counts
                        let own = gles.texture_source(&texture).and_then(|(index, row)| gles.surfaces[index].dirty.map(|(first, last)| (first.max(row) - row, last.max(row) - row)));
                        let own = own.filter(|_| crate::fast_with(crate::speedup::CLEARS)).unwrap_or((0, height));
                        let read = if gles.holds(&texture) {
                            gles.copy_texture(&mut memory, &texture).unwrap();
                            Some(read_copy(&mut gles, &texture))
                        } else {
                            gles.prepare_read(&mut memory, texture.addr, size, Some(&texture)).unwrap();
                            None
                        };
                        let right = |x: u32, y: u32| {
                            let at = texture.addr as usize + pixel_offset(true, x, y, width, 4);
                            match &read {
                                Some(_) if !(own.0..own.1).contains(&y) => true,
                                Some(read) => read[((y * width + x) * 4) as usize..][..4] == format.decode(&model[at..at + 4]),
                                None => memory.0[at..at + 4] == model[at..at + 4],
                            }
                        };
                        if !(0..height).all(|y| (0..width).all(|x| right(x, y))) {
                            steps.push("texture wrong".to_owned());
                            wrong.push((steps.len(), run, format!("run {run}: {steps:#?}")));
                            break;
                        }
                    }
                    _ => {
                        let (at, size, kind) = shapes[next(shapes.len() as u32) as usize];
                        let (across, down) = (size.0 / 8, size.1 / 8);
                        let (x0, y0) = (next(across), next(down));
                        let tiles = match next(3) {
                            0 => [0, across, 0, down],
                            1 => [0, across, y0, y0 + 1 + next(down - y0)],
                            _ => [x0, x0 + 1 + next(across - x0), y0, y0 + 1 + next(down - y0)],
                        };
                        steps.push(format!("paint {at:X} {size:?} {kind:?} tiles {tiles:?}"));
                        if tiles[..2] == [0, across] {
                            gles.takes_rows(base + at, size, kind, true, (tiles[2] * 8, tiles[3] * 8), false);
                        }
                        paint(&mut gles, &mut memory, &mut model, (base + at, size, kind), tiles, run * 64 + step);
                    }
                }
            }
            gles.flush(&mut memory).unwrap();
            if memory.0 != model {
                let tiles: Vec<u32> = (0..len / 256).filter(|t| { let at = (base + t * 256) as usize; memory.0[at..at + 256] != model[at..at + 256] }).collect();
                wrong.push((steps.len(), run, format!("run {run}: {steps:#?}, tiles wrong {tiles:?}")));
            }
            gles.forget(&mut memory).unwrap();
        }
        wrong.sort();
        assert!(wrong.is_empty(), "{} of {runs} wrong, the shortest {}", wrong.len(), wrong[0].2);
    }

    #[test]
    fn a_transfer_over_its_whole_output_takes_only_what_it_covers_from_others() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (base, wide, narrow) = (0x1000u32, (256, 400), (240, 400));
        let mut memory = Flat(vec![0; 0x90000]);
        let first = gles.surface_rows(&mut memory, base, wide, Kind::Color(ColorFormat::Rgba8), false, None).unwrap();
        let second = gles.surface_rows(&mut memory, base + 150 * 1024, narrow, Kind::Color(ColorFormat::Rgb8), false, None).unwrap();
        gles.surfaces[first].drew((0, 400));
        gles.takes_rows(base + 150 * 1024, narrow, Kind::Color(ColorFormat::Rgb8), false, (0, 400), true);
        assert_eq!((gles.surfaces[first].dirty, gles.surfaces[second].dirty), (Some((0, 150)), Some((0, 400))));
        // the row it ends in goes too
        gles.takes_rows(base, wide, Kind::Color(ColorFormat::Rgba8), false, (0, 400), true);
        assert_eq!((gles.surfaces[first].dirty, gles.surfaces[second].dirty), (Some((0, 400)), Some((356, 400))));
    }

    #[test]
    fn only_a_drawing_flushed_by_itself_is_read_after() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // a Mii's face, 64x64 in RGBA4
        let (addr, len) = (0x1000u32, 64 * 64 * 2);
        let mut memory = Flat(vec![0; 0x10000]);
        let face = gles.surface_rows(&mut memory, addr, (64, 64), Kind::Color(ColorFormat::Rgba4), true, None).unwrap();
        assert!(gles.drawn_over(&[(addr, len)]).is_empty(), "nothing drawn yet");
        gles.surfaces[face].drew((0, 64));
        assert!(gles.drawn_over(&[(0, 0x10000), (addr, len / 2), (addr + 8, len)]).is_empty(), "flushes of more, less and elsewhere");
        assert_eq!(gles.drawn_over(&[(0, 0x10000), (addr, len)]), [(addr, len)]);
    }

    #[test]
    fn a_depth_buffer_from_memory_goes_back_to_it_as_it_came() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (addr, width, height) = (0x1000u32, 32u32, 16u32);
        let len = (width * height * 4) as usize;
        let mut memory = Flat(vec![0; 0x10000]);
        for (i, byte) in memory.0[addr as usize..addr as usize + len].iter_mut().enumerate() {
            *byte = (i * 37 + i / 5) as u8;
        }
        let came = memory.0.clone();
        let depth = gles.surface_rows(&mut memory, addr, (width, height), Kind::Depth(4), true, None).unwrap();
        gles.surfaces[depth].drew((0, height));
        // only the GPU has it now
        memory.0[addr as usize..addr as usize + len].fill(0);
        gles.surfaces[depth].shadow.fill(0);
        gles.write_back(&mut memory, vec![depth]).unwrap();
        assert!(memory.0 == came, "depth and stencil came back changed");
    }

    #[test]
    fn a_game_program_gets_its_combiners_as_straight_code() {
        let fragment = fragment_source(&[0u32; FRAGMENT_CONSTANTS], false, &[]);
        assert!(!fragment.lines().any(|line| line.trim_start().starts_with("combine_stage(")), "the combiner stages went in as calls");
        assert!(!fragment.contains("#if") && !fragment.contains("combination();"), "a switch or the combination's place was left in");
    }

    #[test]
    fn stand_ins_count_the_pixels_they_fill() {
        let at = |x: f32, y: f32| Screen { x, y, z: 0.0, inv_w: 1.0, color_over_w: [0.0; 4], texcoords_over_w: [[0.0; 2]; 3], quaternion_over_w: [0.0; 4], view_over_w: [0.0; 4] };
        let half = [[at(0.0, 0.0), at(240.0, 0.0), at(0.0, 320.0)]];
        assert_eq!(stand_in_pixels(&Geometry::Triangles(&half), [0, 0, 480, 640], 4.0, false), 153_600);
        assert_eq!(stand_in_pixels(&Geometry::Triangles(&half), [0, 0, 480, 100], 4.0, true), 192_000);
        let far = [[at(-9e6, -9e6), at(9e6, 0.0), at(0.0, 9e6)]];
        assert_eq!(stand_in_pixels(&Geometry::Triangles(&far), [0, 0, 480, 640], 4.0, false), 307_200);
    }

    #[test]
    fn every_generic_stand_in_builds() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let worker = gles.worker.clone();
        let times = worker.run(|| {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            let mut times = Vec::new();
            for writes_depth in [false, true] {
                for unbordered in [0, 0x400] {
                    for lighting in [0, 1] {
                        let mut constants = [0u32; FRAGMENT_CONSTANTS];
                        constants[25] = unbordered;
                        constants[26] = lighting;
                        constants[28] = if writes_depth { WRITES_DEPTH } else { 0 };
                        let fragment = fragment_source(&generic_constants(&constants), writes_depth, &[]);
                        let started = std::time::Instant::now();
                        if let Err(error) = build_program(gl, VERTEX_SOURCE, &fragment, None) {
                            panic!("a stand-in did not build, {error}");
                        }
                        times.push(started.elapsed().as_millis());
                    }
                }
            }
            times
        });
        eprintln!("the stand-ins built in {times:?} ms");
    }

    #[test]
    fn separable_stages_put_together_validate() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        if (0..PIPELINE_FNS.len()).any(|index| pipeline_fn(index) == 0) {
            eprintln!("no program pipelines here, skipped");
            return;
        }
        let worker = gles.worker.clone();
        let failures = worker.run(|| {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            let mut failures = Vec::new();
            for writes_depth in [false, true] {
                for lighting in [0, 1] {
                    let mut constants = [0u32; FRAGMENT_CONSTANTS];
                    constants[26] = lighting;
                    constants[28] = if writes_depth { WRITES_DEPTH } else { 0 };
                    let fragment = fragment_source(&generic_constants(&constants), writes_depth, &[]);
                    let token = build_separable(gl, VERTEX_SOURCE, &fragment).expect("the stages build");
                    let (vertex, fragment) = SEPARATE.lock().unwrap().as_ref().unwrap()[&(SHARE_GROUP.get(), token)];
                    // SAFETY: on the GL thread with its context current
                    unsafe {
                        let generate: extern "system" fn(i32, *mut u32) = std::mem::transmute(pipeline_fn(1));
                        let stages_of: extern "system" fn(u32, u32, u32) = std::mem::transmute(pipeline_fn(3));
                        let mut pipeline = 0u32;
                        generate(1, &mut pipeline);
                        stages_of(pipeline, VERTEX_SHADER_BIT, vertex.0.get());
                        stages_of(pipeline, FRAGMENT_SHADER_BIT, fragment.0.get());
                        let validate: extern "system" fn(u32) = std::mem::transmute(pipeline_fn(5));
                        let status: extern "system" fn(u32, u32, *mut i32) = std::mem::transmute(pipeline_fn(6));
                        let log: extern "system" fn(u32, i32, *mut i32, *mut u8) = std::mem::transmute(pipeline_fn(7));
                        validate(pipeline);
                        let mut valid = 0;
                        status(pipeline, glow::VALIDATE_STATUS, &mut valid);
                        if valid == 0 {
                            let mut text = vec![0u8; 4096];
                            let mut length = 0;
                            log(pipeline, text.len() as i32, &mut length, text.as_mut_ptr());
                            failures.push(format!("depth {writes_depth}, lighting {lighting}: {}", String::from_utf8_lossy(&text[..length.max(0) as usize])));
                        }
                    }
                    delete_program(gl, token);
                }
            }
            failures
        });
        assert!(failures.is_empty(), "pipelines that did not validate: {failures:#?}");
    }

    #[test]
    fn draws_alike_but_for_their_meshes_go_as_one() {
        let name = |n: u32| std::num::NonZeroU32::new(n).unwrap();
        let mesh = |base: u8, vertices: usize, indices: &[u16], prepared: bool, uniform: u32| {
            let positions: Arc<[u8]> = (0..vertices * 8).map(|i| base.wrapping_add(i as u8)).collect::<Vec<u8>>().into();
            let colors: Arc<[u8]> = (0..vertices * 4).map(|i| 200u8.wrapping_add(base).wrapping_add(i as u8)).collect::<Vec<u8>>().into();
            let bytes: Vec<u8> = indices.iter().flat_map(|index| index.to_le_bytes()).collect();
            let low = *indices.iter().min().unwrap() as u32;
            let geometry = Submit::Shaded {
                viewport: [0, 0, 400, 240], cull: 0, uniforms: Arc::from([uniform; 8]), uniforms_hash: words_hash(&[uniform; 8]),
                attributes: Attributes::Resident {
                    arrays: vec![positions, colors],
                    slots: vec![(0, Attribute::Array { offset: 0, ty: 3, count: 2, stride: 8 }), (1, Attribute::Array { offset: 0, ty: 1, count: 4, stride: 4 }), (0, Attribute::Constant([1.0; 4]))],
                    streamed: 0,
                },
                indices: if prepared { Vec::new() } else { bytes.clone() },
                count: indices.len() as i32,
                range: (low, vertices as u32 - 1),
                resident_indices: prepared.then(|| Arc::from(bytes)),
            };
            Held::Draw(
                DrawJob {
                    occlusion: None, framebuffer: glow::NativeFramebuffer(name(1)), program: glow::NativeProgram(name(2)), fingerprint: 0, depth_range: (0.0, 1.0), scissor: [0, 0, 400, 240], color_mask: 0xF,
                    blend: None, depth: Some(glow::LESS), depth_mask: true, stencil: None, bound: [(glow::NativeTexture(name(3)), None); 6], cube: None,
                    uniforms: Arc::from([7; 4]), uniforms_hash: words_hash(&[7; 4]), vertex_array: glow::NativeVertexArray(name(4)), shaded_array: glow::NativeVertexArray(name(5)),
                    geometry, targets: [None, None], sources: [None; 3], tables: None, shadow: None,
                    overwrite_scissor: false,
                    stand_in: 0,
                },
                GlRef(std::ptr::null()),
            )
        };
        // a mesh too big to copy each frame stays apart, in its buffer
        let mut big = vec![mesh(0, 3, &[0, 1, 2], false, 1), mesh(0, MERGED_BYTES / 12, &[0, 1, 2], false, 1)];
        merge_alike(&mut big);
        assert_eq!(big.len(), 2);
        let mut held = vec![mesh(0, 3, &[0, 1, 2], false, 1), mesh(50, 4, &[1, 2, 3], false, 1), mesh(100, 3, &[0, 2, 1], true, 1), mesh(150, 3, &[0, 1, 2], false, 2)];
        merge_alike(&mut held);
        assert_eq!(held.len(), 2, "the three alike go as one, the one with other shading stays apart");
        let Held::Draw(job, _) = &held[0] else { panic!("a draw") };
        let Submit::Shaded { attributes: Attributes::Fetched { bytes, slots }, indices, count, range, resident_indices, .. } = &job.geometry else { panic!("merged into fetched arrays") };
        assert_eq!((*count, *range, resident_indices.is_none()), (9, (0, 9), true));
        let indices: Vec<u16> = indices.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        assert_eq!(indices, [0, 1, 2, 4, 5, 6, 7, 9, 8]);
        // the positions' block, then the colors' at the next 16 bytes past ten vertices of 8
        assert!(slots[0] == Attribute::Array { offset: 0, ty: 3, count: 2, stride: 8 });
        assert!(slots[1] == Attribute::Array { offset: 80, ty: 1, count: 4, stride: 4 });
        assert!(slots[2] == Attribute::Constant([1.0; 4]));
        let expect_positions: Vec<u8> = (0..24).map(|i| i as u8).chain((0..32).map(|i| 50 + i as u8)).chain((0..24).map(|i| 100 + i as u8)).collect();
        assert_eq!(&bytes[..80], &expect_positions[..]);
        let expect_colors: Vec<u8> = (0..12).map(|i| 200 + i as u8).chain((0..16).map(|i| 250u8.wrapping_add(i as u8))).chain((0..12).map(|i| 44 + i as u8)).collect();
        assert_eq!(&bytes[80..120], &expect_colors[..]);
    }

    #[test]
    fn a_separable_stage_goes_with_the_last_program_that_had_it() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        #[cfg(feature = "vulkan")]
        if vulkan() {
            eprintln!("no split programs through Vulkan, skipped");
            return;
        }
        if (0..PIPELINE_FNS.len()).any(|index| pipeline_fn(index) == 0) {
            eprintln!("no program pipelines here, skipped");
            return;
        }
        let worker = gles.worker.clone();
        worker.run(|| {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            let held = |stage: glow::Program| STAGE_PROGRAMS.lock().unwrap().as_ref().unwrap().iter().any(|(&(group, _, _), &kept)| group == SHARE_GROUP.get() && kept == stage);
            let tokens: Vec<glow::Program> = [0, 1]
                .map(|lighting| {
                    let mut constants = [0u32; FRAGMENT_CONSTANTS];
                    constants[26] = lighting;
                    build_separable(gl, VERTEX_SOURCE, &fragment_source(&generic_constants(&constants), false, &[])).expect("the stages build")
                })
                .into();
            let stages: Vec<(glow::Program, glow::Program)> = tokens.iter().map(|token| SEPARATE.lock().unwrap().as_ref().unwrap()[&(SHARE_GROUP.get(), *token)]).collect();
            assert_eq!(stages[0].0, stages[1].0, "the two share their vertex stage");
            delete_program(gl, tokens[0]);
            assert!(held(stages[0].0), "the vertex stage the other program has stays");
            assert!(!held(stages[0].1), "the fragment stage only the first had goes");
            delete_program(gl, tokens[1]);
            assert!(!held(stages[1].0) && !held(stages[1].1), "the last program takes its stages with it");
        });
    }

    #[test]
    fn the_compiler_queue_takes_what_draws_need_before_stand_ins() {
        let job = |name: &str, stand_in: bool| {
            let mut constants = [0u32; FRAGMENT_CONSTANTS];
            constants[29] = stand_in as u32;
            Compile { key: (constants, false, Vec::new(), 0), vertex: name.to_owned(), fragment: String::new(), cached: None, preload: false, saved: false, load: false }
        };
        let queue = Queue::new();
        for (name, stand_in) in [("stand-in 1", true), ("stand-in 2", true), ("draw 1", false), ("stand-in 3", true), ("draw 2", false)] {
            assert!(queue.send(job(name, stand_in)).is_ok());
        }
        let order: Vec<String> = std::iter::from_fn(|| {
            let mut jobs = queue.jobs.lock().unwrap();
            jobs.0.pop_front().or_else(|| jobs.1.pop_front()).map(|job| job.vertex)
        })
        .collect();
        assert_eq!(order, ["draw 1", "draw 2", "stand-in 1", "stand-in 2", "stand-in 3"]);
        // closed, a waiting thread is let go and nothing more is taken
        queue.close();
        assert!(queue.take(|| ()).is_none());
        assert!(queue.send(job("late", false)).is_err());
    }

    #[test]
    fn a_compiler_thread_without_jobs_is_told_once() {
        let queue = Queue::new();
        let told = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let taker = scope.spawn(|| queue.take(|| _ = told.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).is_none());
            std::thread::sleep(std::time::Duration::from_millis(2300));
            queue.close();
            assert!(taker.join().unwrap());
        });
        assert_eq!(told.into_inner(), 1);
    }

    #[test]
    fn the_start_waits_on_builds_and_loads_go_on_behind_the_game() {
        let job = |id: u32, preload: bool, load: bool| {
            let mut constants = [0u32; FRAGMENT_CONSTANTS];
            constants[0] = id;
            Compile { key: (constants, false, Vec::new(), 0), vertex: id.to_string(), fragment: String::new(), cached: None, preload, saved: false, load }
        };
        let queue = Queue::new();
        for (id, preload, load) in [(1, true, true), (2, true, false), (3, true, true), (4, true, false), (5, false, false), (6, false, true)] {
            assert!(queue.send(job(id, preload, load)).is_ok());
        }
        // a draw waiting on one the start loads takes it next
        queue.bump(&job(3, true, true).key);
        let order: Vec<String> = std::iter::from_fn(|| queue.jobs.lock().unwrap().0.pop_front().map(|job| job.vertex)).collect();
        assert_eq!(order, ["3", "5", "6", "2", "4", "1"]);
    }

    /// plain vertex maths never makes an infinity or a NaN of 0 times one, run
    /// on the GPU both ways.
    #[test]
    fn plain_vertex_maths_stays_finite_and_gives_what_the_exact_gives() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        const IDENTITY: u32 = 0xF | 0x1B << 5 | 0x1B << 14;
        const VERTICES: usize = 256;
        const NUMBERS: usize = 17;
        struct Writer(u64, Vec<u32>);
        impl Writer {
            fn below(&mut self, n: u32) -> u32 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((self.0 >> 33) as u32) % n
            }
            fn narrow(&mut self) -> u32 {
                if self.below(4) == 0 { self.below(4) } else { 0x10 + self.below(4) }
            }
            fn two(&mut self, op: u32, to: u32, a: u32, b: u32, descriptor: u32) {
                self.1.push(op << 26 | to << 21 | a << 12 | b << 7 | descriptor);
            }
            fn compared(&mut self) -> u32 {
                let word = 0x2E << 26 | self.below(6) << 24 | self.below(6) << 21 | self.narrow() << 12 | self.narrow() << 7 | self.below(127);
                self.1.push(word);
                self.below(16) << 22
            }
            fn block(&mut self, length: u32, depth: u32) {
                for _ in 0..length {
                    let at = self.1.len();
                    match self.below(if depth < 2 { 16 } else { 12 }) {
                        0..=8 => {
                            let op = [0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x08, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0E, 0x0F, 0x0F, 0x13][self.below(22) as usize];
                            let wide = if self.below(4) == 0 { 0x20 + self.below(8) } else { self.narrow() };
                            let (to, b, descriptor) = (0x10 + self.below(4), self.narrow(), self.below(127));
                            self.two(op, to, wide, b, descriptor);
                        }
                        9 | 10 => {
                            let (to, a, c, descriptor) = (0x10 + self.below(4), self.narrow(), self.narrow(), self.below(32));
                            let wide = if self.below(3) == 0 { 0x20 + self.below(8) } else { self.narrow() };
                            self.1.push(0b111 << 29 | to << 24 | a << 17 | wide << 10 | c << 5 | descriptor);
                        }
                        // a vector by one over its length
                        11 => {
                            let vector = 0x10 + self.below(3);
                            self.two(0x01, 0x13, vector, vector, 127);
                            self.two(0x0F, 0x13, 0x13, 0x13, 127);
                            self.two(0x08, vector, vector, 0x13, 127);
                        }
                        12 | 13 => {
                            let condition = self.compared();
                            self.1.push(0);
                            let (then, other) = (1 + self.below(4), self.below(4));
                            self.block(then, depth + 1);
                            let middle = self.1.len() as u32;
                            self.block(other, depth + 1);
                            self.1[at + 1] = 0x28 << 26 | condition | middle << 10 | (self.1.len() as u32 - middle);
                        }
                        14 => {
                            let condition = self.compared();
                            self.1.push(0);
                            let over = 1 + self.below(4);
                            self.block(over, depth + 1);
                            self.1[at + 1] = 0x2C << 26 | condition | (self.1.len() as u32) << 10;
                        }
                        _ => {
                            self.1.push(0);
                            let body = 1 + self.below(4);
                            self.block(body, depth + 1);
                            if self.below(2) == 0 {
                                let condition = self.compared();
                                self.1.push(0x23 << 26 | condition);
                            }
                            self.two(0x13, 0x10 + self.0 as u32 % 4, 0x11, 0x11, 127);
                            self.1[at] = 0x29 << 26 | (self.1.len() as u32 - 1) << 10;
                        }
                    }
                }
            }
        }
        let mut random = Writer(7, Vec::new());
        let mut programs = Vec::new();
        for _ in 0..200 {
            random.1.clear();
            let length = 4 + random.below(14);
            random.block(length, 0);
            (0..4).for_each(|i| random.two(0x13, i, 0x10 + i, 0, 127));
            random.1.push(0x22 << 26);
            let mut unit = ShaderUnit::new();
            unit.program[..random.1.len()].copy_from_slice(&random.1);
            unit.descriptors.iter_mut().for_each(|descriptor| *descriptor = random.below(1 << 31));
            unit.descriptors[127] = IDENTITY;
            unit.prepare();
            let semantics: [u32; SEMANTICS] = std::array::from_fn(|i| if (4..12).contains(&i) { i as u32 - 4 } else if (14..22).contains(&i) { i as u32 - 6 } else { u32::MAX });
            let source = vertex_es(&glsl::translate(&unit.prepared().unwrap(), 0, &semantics, None).unwrap()).unwrap();
            // the exact one telling whether a NaN came up on the way, which a
            // root of less than zero makes as well
            let exact = source.replace("bvec2 condition;\n", "bvec2 condition;\nfloat odd = 0.0;\nlayout(location = 7) out float out_odd;\n").replace("    run();\n", "    run();\n    out_odd = odd;\n");
            let checked = |line: &str| match line.trim_start().split_once(" = ").filter(|(to, _)| to.starts_with("temp")) {
                Some((to, _)) => {
                    let (register, mask) = to.split_once('.').unwrap_or((to, "xyzw"));
                    let odd: Vec<String> = mask.chars().map(|component| format!("isnan({register}.{component})")).collect();
                    format!("{line}\nif ({}) odd = 1.0;\n", odd.join(" || "))
                }
                None => format!("{line}\n"),
            };
            let exact: String = exact.lines().map(checked).collect();
            programs.push([exact, plain_multiplies(&source.replace("    out_view = ", "    out_odd = 0.0;\n    out_view = ").replace("bvec2 condition;\n", "bvec2 condition;\nlayout(location = 7) out float out_odd;\n"))]);
        }
        let number = |random: &mut Writer| [0.0f32, 0.0, 0.0, 1.0, 1.0, -1.0, 0.5, 2.0][random.below(8) as usize];
        let mut inputs: Vec<f32> = (0..VERTICES * 16).map(|_| number(&mut random)).collect();
        inputs[..16].fill(0.0);
        let mut block = vec![0u32; (96 + 4 + 3) * 4];
        block[..96 * 4].iter_mut().for_each(|word| *word = number(&mut random).to_bits());
        (block[96 * 4], block[96 * 4 + 2]) = (2, 1);
        let gl = gles.gl;
        let results = gles.worker.clone().run(|| unsafe {
            disturb();
            let filled = |target: u32, bytes: &[u8]| {
                let buffer = gl.create_buffer().unwrap();
                gl.bind_buffer(target, Some(buffer));
                gl.buffer_data_u8_slice(target, bytes, glow::STATIC_DRAW);
                buffer
            };
            let array = gl.create_vertex_array().unwrap();
            gl.bind_vertex_array(Some(array));
            let vertices = filled(glow::ARRAY_BUFFER, word_bytes(&inputs.iter().map(|x| x.to_bits()).collect::<Vec<_>>()));
            for slot in 0..4 {
                gl.enable_vertex_attrib_array(slot);
                gl.vertex_attrib_pointer_f32(slot, 4, glow::FLOAT, false, 64, slot as i32 * 16);
            }
            let uniforms = filled(glow::UNIFORM_BUFFER, word_bytes(&block));
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, 6, Some(uniforms));
            let size = VERTICES * NUMBERS * 4;
            let kept = filled(glow::TRANSFORM_FEEDBACK_BUFFER, &vec![0; size]);
            gl.enable(glow::RASTERIZER_DISCARD);
            let results: Vec<[Vec<f32>; 2]> = programs
                .iter()
                .map(|both| {
                    [0, 1].map(|way| {
                        let program = gl.create_program().unwrap();
                        for (kind, source) in [(glow::VERTEX_SHADER, both[way].as_str()), (glow::FRAGMENT_SHADER, "#version 310 es\nvoid main() {}\n")] {
                            let shader = gl.create_shader(kind).unwrap();
                            gl.shader_source(shader, source);
                            gl.compile_shader(shader);
                            assert!(gl.get_shader_compile_status(shader), "{}\n{source}", gl.get_shader_info_log(shader));
                            gl.attach_shader(program, shader);
                            gl.delete_shader(shader);
                        }
                        gl.transform_feedback_varyings(program, &["out_color", "out_texcoords01", "out_quaternion", "out_view", "out_odd"], glow::INTERLEAVED_ATTRIBS);
                        gl.link_program(program);
                        assert!(gl.get_program_link_status(program), "{}", gl.get_program_info_log(program));
                        gl.use_program(Some(program));
                        gl.bind_buffer_base(glow::TRANSFORM_FEEDBACK_BUFFER, 0, Some(kept));
                        gl.begin_transform_feedback(glow::POINTS);
                        gl.draw_arrays(glow::POINTS, 0, VERTICES as i32);
                        gl.end_transform_feedback();
                        gl.finish();
                        let mapped = gl.map_buffer_range(glow::TRANSFORM_FEEDBACK_BUFFER, 0, size as i32, glow::MAP_READ_BIT);
                        assert!(!mapped.is_null());
                        let read = std::slice::from_raw_parts(mapped as *const f32, VERTICES * NUMBERS).to_vec();
                        gl.unmap_buffer(glow::TRANSFORM_FEEDBACK_BUFFER);
                        gl.use_program(None);
                        gl.delete_program(program);
                        read
                    })
                })
                .collect();
            gl.disable(glow::RASTERIZER_DISCARD);
            gl.bind_vertex_array(None);
            gl.delete_vertex_array(array);
            [vertices, uniforms, kept].into_iter().for_each(|buffer| gl.delete_buffer(buffer));
            disturb();
            results
        });
        let (mut wild, mut clean, mut differ) = (0, 0, 0);
        for (number, [exact, plain]) in results.iter().enumerate() {
            let bad = plain.iter().position(|x| !x.is_finite());
            assert!(bad.is_none(), "program {number}, vertex {:?}, exact {:?}, plain {:?}\n{}", bad.map(|at| at / NUMBERS), bad.map(|at| exact[at]), bad.map(|at| plain[at]), programs[number][1]);
            wild += exact.iter().filter(|x| !x.is_finite()).count();
            for (exact, plain) in exact.chunks(NUMBERS).zip(plain.chunks(NUMBERS)).filter(|(exact, _)| exact[16] == 0.0) {
                clean += 1;
                differ += usize::from((0..16).any(|i| exact[i].is_finite() && (exact[i] - plain[i]).abs() > 1e-3 * exact[i].abs().max(1.0)));
            }
        }
        // an infinity times one over another is 0 there and any number here
        assert!(wild > 1000 && clean > 10000 && differ * 100 < clean, "{wild} numbers not finite, {clean} vertices with no NaN, {differ} of them differ");
    }

    /// a draw's vertex program is built for the on/off uniforms it reads
    /// as the draw has them, eight sets of them at most, then whole.
    #[test]
    fn a_vertex_program_is_built_for_the_switches_it_reads() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // four ifs on switches 0-3, each moving another input to o0
        let mut unit = ShaderUnit::new();
        for k in 0..4u32 {
            let at = 3 * k as usize;
            unit.program[at] = 0x27 << 26 | k << 22 | (at as u32 + 2) << 10 | 1;
            unit.program[at + 1] = 0x13 << 26 | k << 12;
            unit.program[at + 2] = 0x13 << 26 | (k + 4) << 12;
        }
        unit.program[12] = 0x22 << 26;
        unit.descriptors[0] = 0xF | 0x1B << 5;
        unit.prepare();
        let semantics: [u32; SEMANTICS] = std::array::from_fn(|i| if i < 4 { i as u32 } else { u32::MAX });
        let mut built = |gles: &mut Gles, bools: u16| {
            unit.bool_uniforms = bools;
            gles.drawn_vertex_stage(&unit, semantics).expect("translated")
        };
        assert_eq!(built(&mut gles, 0b1), built(&mut gles, 0b1_0000_0001));
        let variants: std::collections::HashSet<u64> = (0..8).map(|bools| built(&mut gles, bools)).collect();
        assert_eq!(variants.len(), 8);
        let rest: Vec<u64> = (8..16).map(|bools| built(&mut gles, bools)).collect();
        let whole = gles.vertex_stage(&unit, semantics, None).expect("translated");
        assert!(!variants.contains(&whole));
        assert!(rest.iter().all(|&built| built == whole));
        let mut source = gles.vertex_sources[&whole].clone();
        hold_position(&mut source);
        assert!(source.contains("\ninvariant gl_Position;\n"));
        keep_inputs(&mut source);
        assert!(source.contains("gl_Position += in_0 + in_1 + in_2 + in_3 + in_4 + in_5 + in_6 + in_7;\n    }\n}"), "{source}");
    }

    /// a program only a dispatch loop does whole is built for a draw's
    /// switches, though a list had it whole.
    #[test]
    fn a_vertex_program_that_would_loop_is_never_built_whole() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // a jump on switch 4 into the else of an if on switch 0
        let mut unit = ShaderUnit::new();
        unit.program[0] = 0x2D << 26 | 4 << 22 | 3 << 10;
        unit.program[1] = 0x27 << 26 | 3 << 10 | 1;
        unit.program[2] = 0x13 << 26;
        unit.program[3] = 0x13 << 26 | 1 << 12;
        unit.program[4] = 0x22 << 26;
        unit.descriptors[0] = 0xF | 0x1B << 5;
        unit.prepare();
        let semantics: [u32; SEMANTICS] = std::array::from_fn(|i| if i < 4 { i as u32 } else { u32::MAX });
        assert!(gles.vertex_stage(&unit, semantics, None).is_err(), "the list's, whole");
        let program = (unit.fingerprint(), 0, semantics);
        gles.switch_variants.insert(program, SWITCH_SETS);
        for bools in [0, 1, 0x10, 0x11] {
            unit.bool_uniforms = bools;
            let built = gles.drawn_vertex_stage(&unit, semantics).expect("translated");
            assert!(!glsl::loops(&gles.vertex_sources[&built]), "{bools:b}");
            assert_eq!(gles.drawn_vertex_stage(&unit, semantics), Ok(built));
        }
    }

    #[test]
    fn a_ring_takes_more_than_a_quarter_of_itself() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (size, at, read) = gles.worker.run(|| {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            let mut ring = Ring::new(gl, glow::ARRAY_BUFFER, 1 << 20, 16).unwrap();
            ring.push(gl, glow::ARRAY_BUFFER, &[1; 1000]).unwrap();
            let big: Vec<u8> = (0..600_000u32).map(|k| k as u8).collect();
            let at = ring.push(gl, glow::ARRAY_BUFFER, &big).unwrap();
            // SAFETY: the mapped range holds what was pushed there
            let read = ring.mapped.as_ref().map(|(base, _)| unsafe { std::slice::from_raw_parts(base.add(at), big.len()) } == big.as_slice());
            (ring.size, at, read)
        });
        assert!(size >= 4 * 600_016, "{size}");
        assert!(read != Some(false), "{at}");
    }

    #[test]
    fn programs_sharing_a_vertex_stage_compile_it_once() {
        let gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // separable stages are kept as programs of their own, and loaded
        // from the program cache before any shader is compiled
        if separable() {
            return;
        }
        const VERTEX: &str = "#version 310 es\nvoid main() { gl_Position = vec4(0.0, 0.0, 0.0, 1.0); }\n";
        let fragment = |red: f32| format!("#version 310 es\nprecision mediump float;\nlayout(location = 0) out vec4 color;\nvoid main() {{ color = vec4({red:.1}, 0.0, 0.0, 1.0); }}\n");
        let (first, second) = (fragment(0.5), fragment(1.0));
        let worker = gles.worker.clone();
        let kept = worker.run(move || {
            let gl = GL_CONTEXT.with(|gl| gl.get()).expect("the GL thread's context");
            assert!(build_program(gl, VERTEX, &first, None).is_ok());
            let after_one = SHADERS.with(|shaders| shaders.borrow().len());
            assert!(build_program(gl, VERTEX, &second, None).is_ok());
            // a program whose fragment stage fails leaves what was kept usable
            assert!(build_program(gl, VERTEX, "#version 310 es\nthis is not glsl\n", None).is_err());
            assert!(build_program(gl, VERTEX, &first, None).is_ok());
            (after_one, SHADERS.with(|shaders| shaders.borrow().len()))
        });
        // the vertex stage and the first fragment stage, then only the second
        // fragment stage new
        assert_eq!(kept, (2, 3));
    }

    #[test]
    fn a_shrinking_transfer_from_memory_into_a_drawing_matches_the_console() {
        // memory first, as Fire Emblem Awakening's, or the drawing first, as
        // Metroid Samus Returns'
        shrinking_transfer(false);
        shrinking_transfer(true);
    }

    fn shrinking_transfer(drawing_first: bool) {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let format = ColorFormat::Rgba8;
        let (input, output, width, lead, drawn) = (0x1000u32, 0x10000u32, 32u32, 16u32, 32u32);
        let mut memory = Flat(vec![0; 0x20000]);
        let bytes = width * (lead + drawn) * 4;
        for (i, byte) in memory.0[input as usize..(input + bytes) as usize].iter_mut().enumerate() {
            *byte = (i * 37 + i / 5) as u8;
        }
        // the drawing starts two rows of tiles in, as Fire Emblem Awakening's
        let drawing = if drawing_first { input } else { input + lead / 8 * 8 * width * 4 };
        let index = gles.surface_rows(&mut memory, drawing, (width, drawn), Kind::Color(format), true, None).unwrap();
        gles.surfaces[index].drew((0, drawn));
        let (out_width, out_height) = (width / 2, (lead + drawn) / 2);
        let transfer = Transfer {
            input,
            output,
            input_width: width,
            input_height: lead + drawn,
            output_width: out_width,
            output_height: out_height,
            copy: (out_width, out_height),
            scale: (2, 2),
            flip: false,
            input_linear: false,
            output_tiled: true,
            input_format: format,
            output_format: format,
            column: 0,
            target_column: 0,
        };
        let mut expected = vec![0u8; (out_width * out_height * 4) as usize];
        for y in 0..out_height {
            for x in 0..out_width {
                let mut sum = [0u32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let at = (input + pixel_offset(true, x * 2 + dx, y * 2 + dy, width, 4) as u32) as usize;
                    let pixel = format.decode(&memory.0[at..at + 4]);
                    for c in 0..4 {
                        sum[c] += pixel[c] as u32;
                    }
                }
                let at = pixel_offset(true, x, y, out_width, 4);
                format.encode(sum.map(|c| ((c + 2) / 4) as u8), &mut expected[at..at + 4]);
            }
        }
        assert!(gles.display_transfer(&mut memory, &transfer).unwrap());
        // the drawing stayed on the GPU, nothing read it back
        assert!(gles.surfaces.iter().any(|s| s.addr == drawing && s.dirty.is_some()));
        gles.flush(&mut memory).unwrap();
        assert_eq!(&memory.0[output as usize..output as usize + expected.len()], &expected[..], "drawing first {drawing_first}");
    }

    #[test]
    fn a_transfer_out_of_a_linear_picture_stays_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // a picture an earlier transfer left linear, transferred back into a
        // tiled texture, as Paper Mario: Sticker Star does every frame
        let format = ColorFormat::Rgba8;
        let (input, output, width, height) = (0x1000u32, 0x10000u32, 32u32, 48u32);
        let mut memory = Flat(vec![0; 0x20000]);
        for (i, byte) in memory.0[input as usize..(input + width * height * 4) as usize].iter_mut().enumerate() {
            *byte = (i * 37 + i / 5) as u8;
        }
        for flip in [false, true] {
            let index = gles.surface_rows(&mut memory, input, (width, height), Kind::Color(format), false, None).unwrap();
            gles.surfaces[index].drew((0, height));
            let transfer = Transfer {
                input,
                output,
                input_width: width,
                input_height: height,
                output_width: width,
                output_height: height,
                copy: (width, height),
                scale: (1, 1),
                flip,
                input_linear: true,
                output_tiled: true,
                input_format: format,
                output_format: format,
                column: 0,
                target_column: 0,
            };
            let mut expected = vec![0u8; (width * height * 4) as usize];
            for y in 0..height {
                for x in 0..width {
                    let from = if flip { height - 1 - y } else { y };
                    let at = (input + pixel_offset(false, x, from, width, 4) as u32) as usize;
                    let to = pixel_offset(true, x, y, width, 4);
                    expected[to..to + 4].copy_from_slice(&memory.0[at..at + 4]);
                }
            }
            assert!(gles.display_transfer(&mut memory, &transfer).unwrap());
            assert!(gles.surfaces.iter().any(|s| s.addr == input && !s.tiled && s.dirty.is_some()), "the picture stayed on the GPU");
            gles.flush(&mut memory).unwrap();
            assert_eq!(&memory.0[output as usize..output as usize + expected.len()], &expected[..], "flip {flip}");
        }
    }

    /// the console's arithmetic, over what a drawing's pixels may be: 8 bits a
    /// colour in whatever format it is of.
    #[test]
    fn transfers_come_out_the_same_in_every_format_shrunk_flipped_and_from_a_column_on() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let formats = [ColorFormat::Rgba8, ColorFormat::Rgb8, ColorFormat::Rgb565, ColorFormat::Rgb5A1, ColorFormat::Rgba4];
        let (input, output, width, height) = (0x1000u32, 0x40000u32, 64u32, 64u32);
        let mut memory = Flat(vec![0; 0x80000]);
        let mut random = 1u32;
        let pixels: Vec<u8> = std::iter::repeat_with(|| { random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (random >> 24) as u8 }).take((width * height * 4) as usize).collect();
        let kept = |pixel: [u8; 4], format: ColorFormat| {
            let mut bytes = [0u8; 4];
            format.encode(pixel, &mut bytes[..format.bytes_per_pixel() as usize]);
            format.decode(&bytes[..format.bytes_per_pixel() as usize])
        };
        for (from, to, scale, flip, column) in formats.into_iter().flat_map(|from| formats.map(|to| (from, to))).flat_map(|(from, to)| [((1, 1), false, 0), ((1, 1), true, 0), ((1, 1), false, 8), ((2, 1), false, 0), ((2, 2), false, 8), ((2, 2), true, 0)].map(|(scale, flip, column)| (from, to, scale, flip, column))) {
            let index = gles.surface_rows(&mut memory, input, (width, height), Kind::Color(from), true, None).unwrap();
            gles.surfaces[index].drew((0, height));
            let (gl, texture, data) = (gles.gl, gles.surfaces[index].texture, pixels.clone());
            #[cfg(feature = "vulkan")]
            if vulkan() {
                return;
            }
            gles.worker.run(move || unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, width as i32, height as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&data)));
            });
            let copy = ((width - column) / scale.0 / 8 * 8, 24);
            let transfer = Transfer { input, output, input_width: width, input_height: height, output_width: copy.0, output_height: copy.1, copy, scale, flip, input_linear: false, output_tiled: false, input_format: from, output_format: to, column, target_column: 0 };
            assert!(gles.display_transfer(&mut memory, &transfer).unwrap());
            let target = gles.surfaces.iter().position(|s| s.addr == output && s.kind == Kind::Color(to)).unwrap();
            let framebuffer = gles.framebuffer(Some(target), None).unwrap();
            let read = read_drawn(&gles, gles.surfaces[target].texture, framebuffer, copy);
            for (x, y) in (0..copy.1).flat_map(|y| (0..copy.0).map(move |x| (x, y))) {
                let mut sum = [0u32; 4];
                for (dx, dy) in (0..scale.1).flat_map(|dy| (0..scale.0).map(move |dx| (dx, dy))) {
                    let row = y * scale.1 + dy;
                    let row = if flip { copy.1 * scale.1 - 1 - row } else { row };
                    let at = (((height - 1 - row) * width + column + x * scale.0 + dx) * 4) as usize;
                    let pixel = kept(pixels[at..at + 4].try_into().unwrap(), from);
                    (0..4).for_each(|c| sum[c] += pixel[c] as u32);
                }
                let count = scale.0 * scale.1;
                let at = (((copy.1 - 1 - y) * copy.0 + x) * 4) as usize;
                assert_eq!(read[at..at + 4], kept(sum.map(|c| ((c + count / 2) / count) as u8), to), "{from:?} to {to:?}, scale {scale:?}, flip {flip}, column {column}, at ({x}, {y})");
            }
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_transfer_of_a_drawn_depth_buffer_stays_on_the_gpu_and_sends_its_bytes() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        let (width, height) = (32u32, 48u32);
        // each where nothing was drawn before
        for (case, (flip, output_tiled, first, rows)) in [(true, false, 0, height), (false, false, 0, height), (false, true, 8, 32), (true, true, 16, 32)].into_iter().enumerate() {
            let input = 0x1000 + case as u32 * 0x10000;
            let output = input + 0x8000;
            let mut memory = Flat(vec![0; 0x50000]);
            let size = (width * height * 4) as usize;
            for (i, byte) in memory.0[input as usize..input as usize + size].iter_mut().enumerate() {
                *byte = (i * 37 + i / 5) as u8;
            }
            let start = input + first / 8 * 8 * width * 4;
            let mut expected = vec![0u8; (width * rows * 4) as usize];
            for y in 0..rows {
                for x in 0..width {
                    let from = start as usize + pixel_offset(true, x, y, width, 4);
                    let to = pixel_offset(output_tiled, x, if flip { rows - 1 - y } else { y }, width, 4);
                    expected[to..to + 4].copy_from_slice(&memory.0[from..from + 4]);
                }
            }
            let depth = gles.surface_rows(&mut memory, input, (width, height), Kind::Depth(4), true, None).unwrap();
            gles.surfaces[depth].drew((0, height));
            let transfer = Transfer {
                input: start,
                output,
                input_width: width,
                input_height: rows,
                output_width: width,
                output_height: rows,
                copy: (width, rows),
                scale: (1, 1),
                flip,
                input_linear: false,
                output_tiled,
                input_format: ColorFormat::Rgba8,
                output_format: ColorFormat::Rgba8,
                column: 0,
                target_column: 0,
            };
            assert!(gles.display_transfer(&mut memory, &transfer).unwrap(), "flip {flip}");
            assert!(gles.surfaces.iter().any(|s| s.kind == Kind::Depth(4) && s.dirty.is_some()), "the depth buffer wasn't read back");
            gles.flush(&mut memory).unwrap();
            assert!(memory.0[output as usize..output as usize + expected.len()] == expected[..], "flip {flip} tiled {output_tiled} from {first}");
        }
    }

    #[test]
    fn strips_of_a_linear_picture_are_put_together_on_the_gpu() {
        // as Luigi's Mansion 2 does: a strip's left 112 columns, then all 128,
        // packed into a screen 256 wide
        let (source, height) = (0x1000u32, 16u32);
        for (format, copies) in [
            (ColorFormat::Rgb8, &[(0u32, 0x20010u32, 336u32, (336u32, 48u32), (336u32, 432u32)), (0, 0x20010 + 336, 384, (384, 0), (384, 384))][..]),
            (ColorFormat::Rgba8, &[(448, 0x30000, 64, (64, 448), (64, 0)), (0, 0x38020, 480, (480, 32), (480, 32))][..]),
        ] {
            let mut gles = match Gles::new() {
                Ok(gles) => gles,
                Err(error) => {
                    eprintln!("no OpenGL ES here, skipped: {error}");
                    return;
                }
            };
            let mut memory = Flat((0..0x40000u32).map(|i| (i * 37 + i / 5) as u8).collect());
            let index = gles.surface_rows(&mut memory, source, (128, height), Kind::Color(format), false, None).unwrap();
            let mut expected = Flat(memory.0.clone());
            for &(from, to, line, input_lines, output_lines) in copies {
                gles.surfaces[index].drew((0, height));
                assert!(gles.texture_copy(&mut memory, source + from, to, line * height, input_lines, output_lines).unwrap(), "{format:?} to {to:X}");
                crate::copy_lines(&mut expected, source + from, to, line * height, input_lines, output_lines);
            }
            assert!(gles.surfaces[index].dirty.is_some(), "the picture stayed on the GPU");
            gles.flush(&mut memory).unwrap();
            let wrong = (0..expected.0.len()).find(|&at| memory.0[at] != expected.0[at]);
            assert_eq!(wrong, None, "{format:?}");
        }
    }

    #[test]
    fn program_cap_keeps_the_stamp_if_every_program_is_current() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("no OpenGL ES here, skipped: {error}"),
        };
        let kept = ([0; FRAGMENT_CONSTANTS], false, Vec::new(), 1);
        let other = ([0; FRAGMENT_CONSTANTS], false, Vec::new(), 2);
        let program = glow::NativeProgram(std::num::NonZeroU32::new(1).unwrap());
        // No GL calls are needed for entries used in this flush.
        let saved = std::mem::take(&mut gles.programs);
        gles.programs.insert(kept.clone(), program);
        gles.programs.insert(other, program);
        gles.program_used.insert(program, gles.flushes);
        gles.stamped = Some((program, 42));
        gles.program_cap = 1;
        gles.cap_programs(&kept);
        let count = gles.programs.len();
        gles.programs = saved;
        assert_eq!(count, 2);
        assert_eq!(gles.stamped, Some((program, 42)));
    }

    #[test]
    fn a_scaled_depth_probe_preserves_the_tile_and_the_drawing() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("no OpenGL ES here, skipped: {error}"),
        };
        gles.quarters = 8;
        gles.set_quarters = 8;
        // Mario Kart 7, a 256-byte probe at offset 0x7d00 in a 256x416 drawing.
        let mut memory = Flat(vec![0; 0x81000]);
        let mut expected = [0u8; 256];
        for (i, word) in expected.chunks_exact_mut(4).enumerate() {
            word.copy_from_slice(&(i as u32).wrapping_mul(0x03050709).to_le_bytes());
        }
        memory.0[0x8d00..0x8e00].copy_from_slice(&expected);
        let index = gles.surface_rows(&mut memory, 0x1000, (256, 416), Kind::Depth(4), true, None).unwrap();
        gles.surfaces[index].drew((16, 416));
        assert!(gles.texture_copy(&mut memory, 0x8d00, 0x80000, 256, (256, 0), (256, 0)).unwrap());
        assert!(gles.surfaces[index].dirty.is_some());
        // against the renderer's full write back of the same drawing, low depth
        // bits may differ.
        memory.0[0x8d00..0x8e00].fill(0);
        gles.surfaces[index].shadow.fill(0);
        gles.write_back(&mut memory, vec![index]).unwrap();
        assert_eq!(memory.0[0x80000..0x80100], memory.0[0x8d00..0x8e00]);
        for i in (3..256).step_by(4) {
            assert_eq!(memory.0[0x80000 + i], expected[i]);
        }
    }

    #[test]
    fn a_texture_copy_of_a_drawing_stays_on_the_gpu_and_copies_it_exactly() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        check_color_copy(&mut gles);
    }

    #[cfg(feature = "vulkan")]
    #[test]
    fn lm16_adopt_bottom_matches_write_back_at_q4_q6_q8() {
        const BASE: u32 = 0x1f00_0000;
        const PREFIX: usize = 0x4b000;
        const WIDE: usize = 0x68000;
        struct Vram {
            bytes: Vec<u8>,
            writes: Vec<(u32, usize)>,
        }
        impl GpuMemory for Vram {
            fn read(&mut self, addr: u32, out: &mut [u8]) {
                out.copy_from_slice(&self.bytes[(addr - BASE) as usize..][..out.len()]);
            }
            fn write(&mut self, addr: u32, data: &[u8]) {
                self.writes.push((addr, data.len()));
                self.bytes[(addr - BASE) as usize..][..data.len()].copy_from_slice(data);
            }
        }
        if Gles::new().is_err() {
            return;
        }
        let run = |reference: bool, prefix_first: bool, q: u32| {
            let mut gpu = Gles::new().unwrap();
            let scale = q as f32 / 4.0;
            assert_eq!(gpu.set_scale(scale), scale);
            let mut mem = Vram { bytes: vec![0xa5; WIDE], writes: Vec::new() };
            let rgba = Kind::Color(ColorFormat::Rgba8);
            let shape = (240, 320);
            let target = gpu.surface_rows(&mut mem, BASE, shape, rgba, true, None).unwrap();
            let wide = gpu.surface_rows(&mut mem, BASE, (256, 416), rgba, true, None).unwrap();
            let linear = gpu.surface_rows(&mut mem, BASE, (128, 416), rgba, false, None).unwrap();
            let packed = gpu.surface_rows(&mut mem, BASE, (128, 416), Kind::Color(ColorFormat::Rgb8), false, None).unwrap();
            gpu.resize_surface(wide, (4, q)).unwrap();
            assert_eq!((gpu.surfaces[target].qx, gpu.surfaces[target].qy), (q, q));
            let mut expected = mem.bytes.clone();
            for (index, first, seed) in [(wide, 208, 7), (linear, 312, 23), (packed, 0, 41)] {
                let s = &gpu.surfaces[index];
                let bytes: Vec<_> = (0..s.size()).map(|i| (i.wrapping_mul(0x9e37_79b9) >> 13) as u8 ^ seed).collect();
                let start = (first * s.row_bytes()) as usize;
                expected[start..bytes.len()].copy_from_slice(&bytes[start..]);
                gpu.worker.clone().run(|| gpu.upload(index, &bytes, &[(0, 416)]));
                gpu.drew(index, (first, 416), None);
            }
            gpu.batch_over();
            let rows = (0, 320);
            let accelerated = !reference && vulkan() && gpu.worker.run(|| vk(|v| v.device_paints()));
            if !reference {
                // Neither a CPU write nor a partial request can enter the fast path.
                mem.bytes[0x27000] ^= 1;
                assert_eq!(gpu.adopt_bottom(&mut mem, BASE, shape, rgba, rows).unwrap(), None);
                mem.bytes[0x27000] ^= 1;
                assert_eq!(gpu.adopt_bottom(&mut mem, BASE, shape, rgba, (0, 312)).unwrap(), None);
            }
            // Exercise the original fallback explicitly for the reference.
            // One case compares all pixels *before* drawing. The other enters
            // draw() itself with a full scissor but a red-only half-width quad.
            if reference || !prefix_first {
                if !reference {
                    let got = gpu.adopt_bottom(&mut mem, BASE, shape, rgba, rows).unwrap();
                    assert_eq!(got, accelerated.then_some(target));
                }
                assert_eq!(gpu.surface_rows(&mut mem, BASE, shape, rgba, true, Some(rows)).unwrap(), target);
            }
            if prefix_first {
                let mut r = vec![0u32; 0x300];
                r[REG_COLOR_BUFFER_WRITE] = 0xf;
                r[REG_DEPTH_COLOR_MASK] = 1 << 8;
                r[REG_LOGIC_OP] = 3;
                r[REG_FRAMEBUFFER_DIMENSIONS] = 240 | (319 << 12) | (1 << 24);
                let at = |x, y| Screen {
                    x, y, z: 0.0, inv_w: 1.0, color_over_w: [1.0, 0.0, 0.0, 1.0],
                    texcoords_over_w: [[0.0; 2]; 3], quaternion_over_w: [0.0; 4], view_over_w: [0.0; 4],
                };
                let quad = [
                    [at(0.0, 0.0), at(120.0, 0.0), at(0.0, 320.0)],
                    [at(0.0, 320.0), at(120.0, 0.0), at(120.0, 320.0)],
                ];
                gpu.draw(&mut mem, &Draw {
                    registers: &r, target: BASE, format: ColorFormat::Rgba8, width: 240, height: 320,
                    scissor: [0, 0, 240, 320], depth: None, depth_map: DepthMap::read(&r),
                    geometry: Geometry::Triangles(&quad), textures: &[None, None, None],
                    lighting: None, tables: &Tables::default(), proctex: false, proctex_tables: &proctex::Tables::default(),
                    fog: false, fog_table: &crate::fog::Table::default(), fragment_state: 1,
                    stand_in: false, skippable: false, small: true,
                }).unwrap();
            }
            if accelerated {
                assert!(mem.writes.is_empty(), "unexpected write_back: {:?}", mem.writes);
                assert_eq!(gpu.surfaces[wide].dirty, Some((296, 416)));
                assert_eq!((gpu.surfaces[linear].dirty, gpu.surfaces[packed].dirty), (None, None));
            } else {
                assert_eq!(mem.writes.len(), 3);
                assert!(mem.bytes == expected);
            }
            let fb = gpu.framebuffer(Some(target), None).unwrap();
            let pixels = read_drawn(&gpu, gpu.surfaces[target].texture, fb, (60 * q, 80 * q));
            if prefix_first {
                // The left half changes only R (the last byte of ABGR).
                for y in 0..320 {
                    for x in 0..120 {
                        expected[morton_offset(x, y, 240, 4) as usize + 3] = 255;
                    }
                }
            }
            // Change only the last 8 rows, including the shared tile row.
            let start = PREFIX - 8 * 960;
            expected[start..PREFIX].fill(0x3c);
            gpu.worker.clone().run(|| gpu.upload(target, &expected[..PREFIX], &[(312, 320)]));
            gpu.drew(target, (312, 320), None);
            gpu.batch_over();
            let mut ranges = [(PREFIX, WIDE), (0, PREFIX)];
            if prefix_first {
                ranges.reverse();
            }
            for (from, to) in ranges {
                gpu.sync(&mut mem, BASE + from as u32, (to - from) as u32).unwrap();
                let wrong = (from..to).find(|&i| mem.bytes[i] != expected[i]);
                assert_eq!(wrong.map(|i| (i, mem.bytes[i], expected[i])), None, "offset, actual, expected");
            }
            gpu.flush(&mut mem).unwrap();
            assert_eq!(mem.bytes.iter().zip(&expected).position(|(a, b)| a != b), None, "first wrong VRAM byte");
            (pixels, accelerated)
        };
        for (q, prefix_first) in [(4, false), (4, true), (6, false), (6, true), (8, false), (8, true)] {
            let (reference, _) = run(true, prefix_first, q);
            let (candidate, accelerated) = run(false, prefix_first, q);
            assert_eq!(candidate.len(), reference.len());
            assert_eq!(candidate.len(), (60 * q * 80 * q * 4) as usize);
            let diff = candidate.chunks_exact(4).zip(reference.chunks_exact(4)).filter(|(a, b)| a != b).count();
            if std::env::var_os("ZAKURO_VULKAN").is_some() {
                assert!(accelerated);
            }
            assert_eq!(diff, 0);
        }
    }

    #[test]
    fn drawings_keep_their_pictures_drawn_smaller_and_bigger_again() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("no OpenGL ES here, skipped: {error}"),
        };
        (gles.quarters, gles.set_quarters) = (7, 7);
        let mut memory = Flat(vec![0; 0x90000]);
        // blocks of 8x8 one colour each, which any scale keeps
        for (tile, bytes) in memory.0[..0x80000].chunks_exact_mut(256).enumerate() {
            bytes.chunks_exact_mut(4).for_each(|pixel| pixel.copy_from_slice(&[(tile * 7) as u8, (tile * 13) as u8, (tile * 29) as u8, 0x80]));
        }
        let before = memory.0.clone();
        let sizes = [(0x1000, Kind::Color(ColorFormat::Rgba8)), (0x41000, Kind::Depth(4))];
        let drawn: Vec<usize> = sizes.iter().map(|&(addr, kind)| {
            let index = gles.surface_rows(&mut memory, addr, (128, 256), kind, true, None).unwrap();
            gles.surfaces[index].drew((0, 256));
            index
        }).collect();
        for steps in [1, 3, 2, 0] {
            crate::smaller(steps);
            let followed = gles.follow_scale();
            crate::smaller(0);
            followed.unwrap();
            assert_eq!((gles.quarters, crate::quarters()), (7 - steps, 7 - steps));
            for &index in &drawn {
                assert_eq!((gles.surfaces[index].qx, gles.surfaces[index].qy), (7 - steps, 7 - steps));
            }
        }
        // the CPU sees them come back as they were
        for (&index, (addr, _)) in drawn.iter().zip(sizes) {
            memory.0[addr as usize..][..0x20000].fill(0);
            gles.surfaces[index].shadow.fill(0);
        }
        gles.write_back(&mut memory, drawn).unwrap();
        // GL smooths colours as it scales them, which the middle of a block shows nothing of
        for (tile, (after, before)) in memory.0[0x1000..0x21000].chunks_exact(256).zip(before[0x1000..0x21000].chunks_exact(256)).enumerate() {
            for middle in [15 * 4, 48 * 4] {
                assert_eq!(after[middle..middle + 4], before[middle..middle + 4], "tile {tile}");
            }
        }
        let worst = memory.0[0x41000..0x61000].chunks_exact(4).zip(before[0x41000..0x61000].chunks_exact(4)).map(|(a, b)| {
            let depth = |x: &[u8]| u32::from_le_bytes([x[0], x[1], x[2], 0]);
            if a[3] == b[3] { depth(a).abs_diff(depth(b)) } else { u32::MAX }
        }).max();
        assert!(worst <= Some(1), "depths off by {worst:?}");
    }

    #[test]
    fn a_strip_beside_a_picture_leaves_the_depth_under_it_be() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("no OpenGL ES here, skipped: {error}"),
        };
        if !crate::fast_with(crate::speedup::CLEARS) {
            return;
        }
        // Federation Force: 16 columns of 256 filled over its scene's depth,
        // the picture there drawn in its last rows by then
        let mut memory = Flat(vec![0; 0xA0000]);
        memory.0[0x90000..0x96400].fill(0x55);
        let depth = gles.surface_rows(&mut memory, 0x1000, (240, 400), Kind::Depth(4), true, None).unwrap();
        gles.drew(depth, (0, 400), None);
        let colour = gles.surface_rows(&mut memory, 0x1000, (256, 416), Kind::Color(ColorFormat::Rgba8), true, Some((392, 416))).unwrap();
        gles.drew(colour, (392, 416), None);
        gles.surfaces[depth].dirty = Some((0, 400));
        assert!(gles.texture_copy(&mut memory, 0x90000, 0x1000 + 0x1E00, 25_600, (512, 0), (512, 7680)).unwrap());
        assert_eq!((gles.surfaces[depth].dirty, gles.surfaces[colour].dirty), (None, Some((392, 416))));
        assert!((0..50).all(|row| memory.0[0x1000 + 0x1E00 + row * 0x2000..][..512].iter().all(|&byte| byte == 0x55)));
    }

    #[test]
    fn scaled_rgb5a1_copy_matches_the_packed_tiles() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => return eprintln!("no OpenGL ES here, skipped: {error}"),
        };
        gles.quarters = 8;
        gles.set_quarters = 8;
        // Mario Kart 7 copies a full 64x64 RGB5A1 drawing at 2x.
        let mut memory = Flat(vec![0; 0x10000]);
        for (i, word) in memory.0[0x1000..0x3000].chunks_exact_mut(2).enumerate() {
            word.copy_from_slice(&(i as u16).wrapping_mul(7919).to_le_bytes());
        }
        let kind = Kind::Color(ColorFormat::Rgb5A1);
        let source = gles.surface_rows(&mut memory, 0x1000, (64, 64), kind, true, None).unwrap();
        gles.surfaces[source].drew((0, 64));
        assert!(gles.texture_copy(&mut memory, 0x1000, 0x8000, 8192, (8192, 0), (8192, 0)).unwrap());
        gles.flush(&mut memory).unwrap();
        assert_eq!(memory.0[0x8000..0xa000], memory.0[0x1000..0x3000]);
    }

    #[test]
    fn scaled_color_copies_preserve_tile_columns() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        gles.quarters = 8;
        gles.set_quarters = 8;
        check_color_copy(&mut gles);
    }

    fn check_color_copy(gles: &mut Gles) {
        let (source, target, width, height) = (0x1000u32, 0x8000u32, 32u32, 32u32);
        for format in [ColorFormat::Rgba8, ColorFormat::Rgb565] {
            let size = width * height * format.bytes_per_pixel() as u32;
            let mut memory = Flat(vec![0; 0x20000]);
            for (i, byte) in memory.0[source as usize..(source + size) as usize].iter_mut().enumerate() {
                *byte = (i * 37 + i / 5) as u8;
            }
            let index = gles.surface_rows(&mut memory, source, (width, height), Kind::Color(format), true, None).unwrap();
            gles.surfaces[index].drew((0, height));
            // the second and third rows of tiles, as a game copies part of one
            let tile_rows = 8 * width * format.bytes_per_pixel() as u32;
            assert!(gles.texture_copy(&mut memory, source + tile_rows, target, 2 * tile_rows, (0, 0), (0, 0)).unwrap());
            gles.flush(&mut memory).unwrap();
            let copied = &memory.0[target as usize..(target + 2 * tile_rows) as usize];
            let original = &memory.0[(source + tile_rows) as usize..(source + 3 * tile_rows) as usize];
            assert_eq!(copied, original, "{format:?}");
            // part of the width, the way Fire Emblem Awakening copies a
            // strip of its picture for an effect: lines of a few tiles, the
            // rest of each row of tiles skipped, as the CPU would copy it
            let tile = 64 * format.bytes_per_pixel() as u32;
            for (first_tile, tiles, rows_of_tiles) in [(0u32, 2u32, 3u32), (1, 1, 2), (2, 2, 1)] {
                let start = source + tile_rows + first_tile * tile;
                let (line, skip) = (tiles * tile, tile_rows - tiles * tile);
                let size = line * rows_of_tiles;
                let mut expected = Vec::new();
                for i in 0..rows_of_tiles {
                    let at = (start + i * (line + skip)) as usize;
                    expected.extend_from_slice(&memory.0[at..at + line as usize]);
                }
                let target = 0xC000;
                // drawn again, the last check wrote it back
                let index = gles.surfaces.iter().position(|s| s.addr == source && s.kind == Kind::Color(format)).unwrap();
                gles.surfaces[index].drew((0, height));
                assert!(gles.texture_copy(&mut memory, start, target, size, (line, skip), (line, 0)).unwrap(), "{format:?} {first_tile} {tiles}");
                gles.flush(&mut memory).unwrap();
                assert_eq!(&memory.0[target as usize..(target + size) as usize], &expected[..], "{format:?} {first_tile} {tiles}");
            }
            // into the same layout, gaps and all, as its battles save the
            // picture: the columns between the lines keep what was there
            {
                let index = gles.surfaces.iter().position(|s| s.addr == source && s.kind == Kind::Color(format)).unwrap();
                gles.surfaces[index].drew((0, height));
                let (line, skip) = (tile_rows - tile, tile);
                let size = line * 2;
                let target = 0x14000usize;
                for (i, byte) in memory.0[target..target + 2 * tile_rows as usize].iter_mut().enumerate() {
                    *byte = (i * 11) as u8;
                }
                let mut expected = memory.0[target..target + 2 * tile_rows as usize].to_vec();
                for i in 0..2usize {
                    let from = (source + tile_rows) as usize + i * tile_rows as usize;
                    let to = i * tile_rows as usize;
                    expected[to..to + line as usize].copy_from_slice(&memory.0[from..from + line as usize]);
                }
                assert!(gles.texture_copy(&mut memory, source + tile_rows, target as u32, size, (line, skip), (line, skip)).unwrap(), "{format:?} strided");
                gles.flush(&mut memory).unwrap();
                assert_eq!(&memory.0[target..target + 2 * tile_rows as usize], &expected[..], "{format:?} strided");
            }
            // not starting on a tile is the CPU's
            assert!(!gles.texture_copy(&mut memory, source + 16, target, tile_rows, (0, 0), (0, 0)).unwrap());
        }
    }

    #[test]
    fn a_copy_into_a_wider_texture_whose_padding_holds_the_drawing_stays_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        for quarters in [4, 6, 7, 8] {
            (gles.quarters, gles.set_quarters) = (quarters, quarters);
            // Yo-kai Watch 2's top screen, 240x400, into a texture 256 wide that
            // ends 512 bytes into it
            let (width, height, padded) = (240u32, 400u32, 256u32);
            let source = 0x80000u32;
            let (line, skip) = (8 * width * 4, 8 * (padded - width) * 4);
            let target = source - (height / 8 * (line + skip) - skip);
            let size = width * height * 4;
            let mut memory = Flat(vec![0; 0x100000]);
            for (i, byte) in memory.0[source as usize..(source + size) as usize].iter_mut().enumerate() {
                *byte = (i * 37 + i / 5) as u8;
            }
            let drawn = memory.0[source as usize..(source + size) as usize].to_vec();
            let index = gles.surface_rows(&mut memory, source, (width, height), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
            gles.surfaces[index].drew((0, height));
            assert!(gles.texture_copy(&mut memory, source, target, size, (line, 0), (line, skip)).unwrap());
            assert!(gles.surfaces[index].dirty.is_some(), "the drawing was not read back");
            gles.flush(&mut memory).unwrap();
            for row in 0..height / 8 {
                let at = (target + row * (line + skip)) as usize;
                assert_eq!(&memory.0[at..at + line as usize], &drawn[(row * line) as usize..((row + 1) * line) as usize], "row of tiles {row}");
            }
            assert_eq!(&memory.0[source as usize..(source + size) as usize], &drawn[..], "the drawing under the padding");
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_texture_copy_running_past_a_drawing_takes_the_rest_from_memory() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        for quarters in [4, 6, 7, 8] {
            (gles.quarters, gles.set_quarters) = (quarters, quarters);
            let (source, target, width, height) = (0x1000u32, 0x8000u32, 32u32, 24u32);
            let tile_rows = 8 * width * 4;
            let mut memory = Flat(vec![0; 0x20000]);
            for (i, byte) in memory.0[source as usize..(source + 4 * tile_rows) as usize].iter_mut().enumerate() {
                *byte = (i * 37 + i / 5) as u8;
            }
            let index = gles.surface_rows(&mut memory, source, (width, height), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
            gles.surfaces[index].drew((0, height));
            // a row of tiles more than the drawing has, as Federation Force copies 64 rows out of 56
            assert!(gles.texture_copy(&mut memory, source, target, 4 * tile_rows, (0, 0), (0, 0)).unwrap());
            gles.flush(&mut memory).unwrap();
            assert_eq!(&memory.0[target as usize..(target + 4 * tile_rows) as usize], &memory.0[source as usize..(source + 4 * tile_rows) as usize]);
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_copy_from_memory_into_part_of_a_drawing_keeps_it_on_the_gpu() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        for quarters in [4, 6, 7, 8] {
            (gles.quarters, gles.set_quarters) = (quarters, quarters);
            // Federation Force's strip, 16 wide, into the last two tiles of each
            // row of tiles of a drawing 256 wide
            let (target, source, width, height) = (0x1000u32, 0x40000u32, 256u32, 64u32);
            let tile_row = 8 * width * 4;
            let (line, skip, size) = (512u32, tile_row - 512, 512 * height / 8);
            let mut memory = Flat(vec![0; 0x80000]);
            for (i, byte) in memory.0[source as usize..(source + size) as usize].iter_mut().enumerate() {
                *byte = (i * 37 + i / 5) as u8;
            }
            let index = gles.surface_rows(&mut memory, target, (width, height), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
            gles.current().unwrap();
            gles.clear(index, &[1, 2, 3, 4]).unwrap();
            gles.surfaces[index].drew((0, height));
            // another drawing right after it, which the copy's last gap would be
            let after = gles.surface_rows(&mut memory, target + height / 8 * tile_row, (width, 16), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
            gles.surfaces[after].drew((0, 16));
            assert!(gles.texture_copy(&mut memory, source, target + tile_row - line, size, (line, 0), (line, skip)).unwrap());
            assert!(gles.surfaces[index].dirty.is_some() && gles.surfaces[after].dirty.is_some(), "a drawing was read back");
            gles.flush(&mut memory).unwrap();
            for row in 0..height / 8 {
                let at = (target + row * tile_row) as usize;
                let strip = (source + row * line) as usize;
                assert_eq!(&memory.0[at + skip as usize..at + tile_row as usize], &memory.0[strip..strip + line as usize], "strip, row of tiles {row}");
                assert!(memory.0[at..at + skip as usize].chunks(4).all(|p| p == [1, 2, 3, 4]), "drawing, row of tiles {row}");
            }
            gles.forget(&mut memory).unwrap();
        }
    }

    #[test]
    fn a_fill_in_memory_over_a_drawings_first_rows_takes_only_those() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // Federation Force fills from below a 32x128 drawing into its first
        // half, with what memory held there already
        let (target, width, height) = (0x1000u32, 32u32, 64u32);
        let half = width * 4 * height / 2;
        let mut memory = Flat(vec![0; 0x8000]);
        let index = gles.surface_rows(&mut memory, target, (width, height), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
        gles.current().unwrap();
        gles.clear(index, &[1, 2, 3, 4]).unwrap();
        gles.surfaces[index].drew((0, height));
        let (start, end) = (target - 0x800, target + half);
        gles.before_fill(&mut memory, start, end - start, 4).unwrap();
        assert_eq!(gles.surfaces[index].dirty, Some((height / 2, height)), "the drawing was read back");
        memory.0[start as usize..end as usize].fill(0);
        crate::journal::note(start, end - start);
        gles.filled(start, &memory.0[start as usize..end as usize].to_vec()).unwrap();
        assert_eq!(gles.surface_rows(&mut memory, target, (width, height), Kind::Color(ColorFormat::Rgba8), true, None).unwrap(), index);
        gles.surfaces[index].drew((0, height));
        gles.flush(&mut memory).unwrap();
        assert!(memory.0[target as usize..(target + half) as usize].iter().all(|&b| b == 0), "the fill");
        assert!(memory.0[(target + half) as usize..(target + 2 * half) as usize].chunks(4).all(|p| p == [1, 2, 3, 4]), "the drawing");
    }

    #[test]
    fn a_drawing_s_rows_left_by_another_stay_out_of_what_the_cpu_loads_there() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // Dragon Quest VIII makes its 128x128 pictures where there is room,
        // one where part of an old one was, and loads textures into the rest
        let (old, side) = (0x10000u32, 128u32);
        let (size, half) = (side * side * 4, side * side * 2);
        let rgba8 = Kind::Color(ColorFormat::Rgba8);
        for (kind, width, filled) in [(rgba8, side, true), (rgba8, side, false), (Kind::Color(ColorFormat::Rgba4), side * 2, false)] {
            let mut memory = Flat(vec![0; 0x40000]);
            let index = gles.surface_rows(&mut memory, old, (side, side), rgba8, true, None).unwrap();
            gles.current().unwrap();
            gles.clear(index, &[1, 2, 3, 4]).unwrap();
            gles.surfaces[index].drew((0, side));
            // the new one over the first half, cleared before or not
            let new = old - half;
            if filled {
                gles.before_fill(&mut memory, new, size, 4).unwrap();
                memory.0[new as usize..(new + size) as usize].fill(0);
                crate::journal::note(new, size);
            }
            let other = gles.surface_rows(&mut memory, new, (width, side), kind, true, None).unwrap();
            gles.surfaces[other].drew((0, side));
            assert_eq!(gles.surfaces[index].dirty, Some((side / 2, side)), "{kind:?} filled {filled}");
            let texture = (old + half) as usize..(old + size) as usize;
            memory.0[texture.clone()].fill(0x55);
            gles.sync(&mut memory, texture.start as u32, half).unwrap();
            assert!(memory.0[texture].iter().all(|&byte| byte == 0x55), "{kind:?} filled {filled}, the old picture went over the texture");
            // drawn again, the old one starts from memory
            let again = gles.surface_rows(&mut memory, old, (side, side), rgba8, true, None).unwrap();
            assert_eq!(again, index);
            gles.surfaces[index].drew((0, side));
            let expected = memory.0.clone();
            gles.flush(&mut memory).unwrap();
            assert!(memory.0[(old + half) as usize..] == expected[(old + half) as usize..], "{kind:?} filled {filled}, not what memory held");
            let all: Vec<usize> = (0..gles.surfaces.len()).collect();
            gles.let_go_of(&mut memory, &all).unwrap();
        }
    }

    #[test]
    fn stored_rows_match_encoding_each_pixel() {
        let (width, height) = (24u32, 16u32);
        let data: Vec<u8> = (0..width * height * 4).map(|i| (i * 37 + i / 7) as u8).collect();
        for format in [ColorFormat::Rgba8, ColorFormat::Rgb8, ColorFormat::Rgb565, ColorFormat::Rgb5A1, ColorFormat::Rgba4] {
            let bpp = format.bytes_per_pixel();
            for tiled in [true, false] {
                for rows in [(0, height), (3, 11)] {
                    let mut expected = vec![0u8; (width * height) as usize * bpp];
                    for y in rows.0..rows.1 {
                        for x in 0..width {
                            let at = (((height - 1 - y) * width + x) * 4) as usize;
                            let out = pixel_offset(tiled, x, y, width, bpp as u32);
                            format.encode([data[at], data[at + 1], data[at + 2], data[at + 3]], &mut expected[out..out + bpp]);
                        }
                    }
                    let mut stored = vec![0u8; expected.len()];
                    match bpp {
                        4 => store_rows::<4>(&data, &mut stored, width, height, tiled, rows, |p| [p[3], p[2], p[1], p[0]]),
                        3 => store_rows::<3>(&data, &mut stored, width, height, tiled, rows, |p| [p[2], p[1], p[0]]),
                        _ => store_rows::<2>(&data, &mut stored, width, height, tiled, rows, |p| {
                            let mut out = [0; 2];
                            format.encode(p, &mut out);
                            out
                        }),
                    }
                    assert!(stored == expected, "{format:?}, tiled {tiled}, rows {rows:?}");
                }
            }
        }
    }

    #[test]
    fn a_drawing_in_another_format_over_a_surface_goes_over_through_memory_s_bytes() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // Kingdom Hearts 3D draws the same 128 KiB as 256x256 RGBA4 and as
        // 128x256 RGBA8
        let (addr, len) = (0x1000u32, 0x20000usize);
        let mut memory = Flat(vec![0; 0x30000]);
        let fill = |memory: &mut Flat, seed: usize| {
            for (i, byte) in memory.0[addr as usize..addr as usize + len].iter_mut().enumerate() {
                *byte = (i * seed + i / 7) as u8;
            }
        };
        fill(&mut memory, 11);
        let rgba4 = gles.surface_rows(&mut memory, addr, (256, 256), Kind::Color(ColorFormat::Rgba4), true, None).unwrap();
        fill(&mut memory, 29);
        let drawn = memory.0.clone();
        let rgba8 = gles.surface_rows(&mut memory, addr, (128, 256), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
        gles.surfaces[rgba8].drew((0, 256));
        // memory no longer holds the drawing, only the GPU does
        fill(&mut memory, 3);
        assert!(gles.reinterpret(rgba4, rgba8).unwrap());
        assert_eq!((gles.surfaces[rgba4].dirty, gles.surfaces[rgba8].dirty), (Some((0, 256)), None));
        let framebuffer = gles.framebuffer(Some(rgba4), None).unwrap();
        let read = read_drawn(&gles, gles.surfaces[rgba4].texture, framebuffer, (256, 256));
        for y in 0..256u32 {
            for x in 0..256u32 {
                let at = (addr + pixel_offset(true, x, y, 256, 2) as u32) as usize;
                let o = (((255 - y) * 256 + x) * 4) as usize;
                assert_eq!(read[o..o + 4], ColorFormat::Rgba4.decode(&drawn[at..at + 2]), "at ({x}, {y})");
            }
        }
        // and back, the bytes the RGBA8 drawing had
        assert!(gles.reinterpret(rgba8, rgba4).unwrap());
        let framebuffer = gles.framebuffer(Some(rgba8), None).unwrap();
        let read = read_drawn(&gles, gles.surfaces[rgba8].texture, framebuffer, (128, 256));
        for y in 0..256u32 {
            for x in 0..128u32 {
                let at = (addr + pixel_offset(true, x, y, 128, 4) as u32) as usize;
                let o = (((255 - y) * 128 + x) * 4) as usize;
                assert_eq!(read[o..o + 4], ColorFormat::Rgba8.decode(&drawn[at..at + 4]), "back at ({x}, {y})");
            }
        }
    }
    #[test]
    fn a_drawing_at_the_end_of_a_taller_one_s_memory_is_sampled_from_itself() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(error) => {
                eprintln!("no OpenGL ES here, skipped: {error}");
                return;
            }
        };
        // Emerald's layers: a 256x512 one of the title screen, then 256x256
        // ones of later screens in its memory, the first drawn at its start,
        // which goes into the taller surface, the other at its end
        let format = ColorFormat::Rgba8;
        let (base, width) = (0x1000u32, 256u32);
        let half = width * 256 * 4;
        let mut memory = Flat(vec![0; (base + 2 * half) as usize + 0x1000]);
        for (i, byte) in memory.0[base as usize..(base + 2 * half) as usize].iter_mut().enumerate() {
            *byte = (i * 7 + i / 11) as u8;
        }
        let tall = gles.surface_rows(&mut memory, base, (width, 512), Kind::Color(format), true, None).unwrap();
        gles.surfaces[tall].drew((0, 256));
        // what the later screen has at the end, which the taller one never saw
        for (i, byte) in memory.0[(base + half) as usize..(base + 2 * half) as usize].iter_mut().enumerate() {
            *byte = (i * 13 + 5) as u8;
        }
        let end = gles.surface_rows(&mut memory, base + half, (width, 256), Kind::Color(format), true, None).unwrap();
        gles.surfaces[end].drew((0, 256));
        let decoded = |memory: &Flat, addr: u32| {
            let mut out = vec![0u8; (width * 256 * 4) as usize];
            for y in 0..256 {
                for x in 0..width {
                    let at = (addr + pixel_offset(true, x, y, width, 4) as u32) as usize;
                    let o = ((y * width + x) * 4) as usize;
                    out[o..o + 4].copy_from_slice(&format.decode(&memory.0[at..at + 4]));
                }
            }
            out
        };
        let texture = DrawnTexture { addr: base + half, width, height: 256, format };
        assert!(gles.holds(&texture));
        assert_eq!(gles.texture_source(&texture), Some((end, 0)), "the drawing over its rows, not the taller one");
        gles.copy_texture(&mut memory, &texture).unwrap();
        assert_eq!(read_copy(&mut gles, &texture), decoded(&memory, base + half));
        // the taller one's start, which it drew, is still its own
        let start = DrawnTexture { addr: base, width, height: 256, format };
        assert_eq!(gles.texture_source(&start), Some((tall, 0)));
        // with the end written back, nothing the GPU holds is newer than
        // memory there: the taller one, which drew elsewhere, holds nothing
        gles.write_back(&mut memory, vec![end]).unwrap();
        assert!(!gles.holds(&texture), "read from memory");
    }

    /// with ZAKURO_FAST set, a clear is on the GPU alone otherwise never
    #[test]
    fn a_clear_on_the_gpu_alone_is_newer_than_what_the_cpu_wrote_before_it() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(_) => return,
        };
        let mut memory = Flat(vec![0; 0x4_0000]);
        let (addr, size) = (0x1_0000u32, 64 * 64 * 4u32);
        let kind = Kind::Color(ColorFormat::Rgba8);
        gles.surface_rows(&mut memory, addr, (64, 64), kind, true, None).unwrap();
        let range = addr as usize..(addr + size) as usize;
        memory.0[range.clone()].fill(0x77);
        crate::journal::note(addr, size);
        assert!(gles.keeping(addr, size).is_empty(), "the CPU wrote there");
        if gles.fill_only(&mut memory, addr, size, &[4, 3, 2, 1], &[]).unwrap() {
            assert_eq!(gles.keeping(addr, size), [0], "nothing did since");
            gles.sync(&mut memory, addr, size).unwrap();
            assert!(memory.0[range].chunks(4).all(|p| p == [4, 3, 2, 1]), "the clear was lost");
        }
    }

    #[test]
    fn fill_only_invalidates_shadow_of_contained_dirty_surface() {
        let mut gles = match Gles::new() {
            Ok(gles) => gles,
            Err(_) => return,
        };
        let mut memory = Flat(vec![0; 0x10_0000]);
        let outer_addr = 0x1000u32;
        let inner_addr = 0x1000u32;
        let outer = gles.surface_rows(&mut memory, outer_addr, (64, 64), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
        let inner = gles.surface_rows(&mut memory, inner_addr, (64, 32), Kind::Color(ColorFormat::Rgba8), true, None).unwrap();
        gles.surfaces[inner].dirty = Some((0, 32));
        gles.surfaces[inner].shadow = vec![0xAA; gles.surfaces[inner].size() as usize];
        let outer_len = gles.surfaces[outer].size();
        let _ = gles.fill_only(&mut memory, outer_addr, outer_len, &[0, 0, 0, 255], &[]).unwrap();
        if crate::fast_with(crate::speedup::CLEARS) {
            assert!(gles.surfaces[inner].dirty.is_none());
            assert!(gles.surfaces[inner].shadow.is_empty());
        }
    }
}
