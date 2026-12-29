//! PICA200 GPU emulation.

use serde::{Deserialize, Serialize};

mod overlay;
pub mod blend;
pub mod fog;
pub mod proctex;
pub mod format;
pub mod pack;
pub mod preset;
pub mod journal;
pub mod lighting;
mod mid;
pub mod raster;
pub mod registers;
pub mod renderer;
pub mod shader;
pub mod tev;
pub mod texture;

use format::ColorFormat;
use registers::*;
pub use overlay::{fitted, Overlay, OverlayMesh, OverlayTexture, OverlayVertex};
pub use renderer::{DrawCall, Renderer, SoftwareRenderer};
/// the quarter steps to draw under the set resolution, the GPU falling behind.
static SMALLER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn smaller(steps: u32) {
    SMALLER.store(steps, std::sync::atomic::Ordering::Relaxed);
}

/// the quarters of the console's resolution drawn at, 0 before any are.
static QUARTERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn quarters() -> u32 {
    QUARTERS.load(std::sync::atomic::Ordering::Relaxed)
}

/// the microseconds the GPU was at work so far, 0 where nothing tells.
static GPU_BUSY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn gpu_busy() -> u64 {
    GPU_BUSY.load(std::sync::atomic::Ordering::Relaxed)
}

/// the memory the host's GPU ever drew over, by 64 KiB, for the CPU's side
/// to tell without waiting that a range holds none of its drawings.
static DRAWN: [std::sync::atomic::AtomicU64; 1024] = [const { std::sync::atomic::AtomicU64::new(0) }; 1024];

fn pages(addr: u32, len: u32) -> std::ops::RangeInclusive<usize> {
    (addr >> 16) as usize..=(addr.saturating_add(len.max(1) - 1) >> 16) as usize
}

pub(crate) fn mark_drawn(addr: u32, len: u32) {
    for page in pages(addr, len) {
        if DRAWN[page / 64].load(std::sync::atomic::Ordering::Relaxed) & 1 << (page % 64) == 0 {
            DRAWN[page / 64].fetch_or(1 << (page % 64), std::sync::atomic::Ordering::Release);
        }
    }
}

/// whether a drawing of the host's GPU may be in the range.
pub fn ever_drawn(addr: u32, len: u32) -> bool {
    pages(addr, len).any(|page| DRAWN[page / 64].load(std::sync::atomic::Ordering::Acquire) & 1 << (page % 64) != 0)
}

/// how much narrower the top screen's 3D is drawn, for a screen shown wider
/// than 5:3 to show more at its sides, 1 as the game draws it; and how much
/// lower, for one shown taller to show more above and below.
static WIDE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);
static TALL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

pub fn set_wide((wide, tall): (f32, f32)) {
    WIDE.store(wide.to_bits(), std::sync::atomic::Ordering::Relaxed);
    TALL.store(tall.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// set by the app, which has no game to build programs for.
pub static NO_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// where the titles' shader lists are and the game's title id, before the
/// panel starts.
pub fn title_lists(titles: std::path::PathBuf, id: String) {
    #[cfg(feature = "gles")]
    let _ = raster::gles::TITLES.set((titles, id));
}

/// whether the game drew in perspective where widescreen widens yet, 3D.
static PERSPECTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn drew_in_perspective() -> bool {
    PERSPECTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn saw_perspective() {
    if !PERSPECTIVE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::info!("the game draws in perspective, widescreen widens it");
    }
}

/// what a draw's clip x and y are multiplied by when its vertex is in
/// perspective, w not 1: the long side of a viewport the top screen's shape,
/// (0, 0) for none.
pub(crate) fn widened(width: f32, height: f32) -> (f32, f32) {
    let (wide, tall) = (f32::from_bits(WIDE.load(std::sync::atomic::Ordering::Relaxed)), f32::from_bits(TALL.load(std::sync::atomic::Ordering::Relaxed)));
    match top_shaped(width, height) {
        _ if wide >= 1.0 && tall >= 1.0 => (0.0, 0.0),
        Some(true) => (tall, wide),
        Some(false) => (wide, tall),
        None => (0.0, 0.0),
    }
}

/// whether a viewport has the top screen's shape, at its size or twice it
/// one way, as Ocarina of Time 3D and Smash draw for smoother edges and halve
/// after: its long side the height, or the width.
pub(crate) fn top_shaped(width: f32, height: f32) -> Option<bool> {
    let shaped = |long: f32, short: f32| [(1.0, 1.0), (2.0, 1.0), (1.0, 2.0)].iter().any(|(times_long, times_short)| (long / times_long * 3.0 - short / times_short * 5.0).abs() < 1.0);
    if shaped(height, width) {
        Some(true)
    } else if shaped(width, height) {
        Some(false)
    } else {
        None
    }
}

#[cfg(feature = "gles")]
pub use raster::gles::{set_filter, set_filter_failed, filter_failed, set_look, Look, clipboard, compiling, compiling_stand_ins, preparing, skip_preparing, start_playing, waited_draws, laid_out, layout_scale, layout_size, note_compiler_crash, PanelClock, paste, second_window, set_drops, set_second_shows_top, set_second_stretched, set_second_window, set_stacked, set_top_crop, set_typing, set_window, stacked, stay_off_screen, typed, vulkan_note, vulkan_usable, adreno, choose_vulkan, shown, Typed, VULKAN_BUILT, ask_frame_rate, asked_frame_rate, refresh_rate, set_refresh_rate};

/// when a present goes up, for the top screen's pictures between its last
/// two: the game's frame it goes up in, with the fraction of that frame
/// gone, and the frames from one present to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub at: f64,
    pub step: f64,
}

impl Timing {
    /// past this many of the game's frames between two pictures the newer
    /// goes up as it is.
    pub const LONGEST: f64 = 4.0;
}

/// how the GPU reaches guest memory.
pub trait GpuMemory {
    fn read(&mut self, addr: u32, out: &mut [u8]);
    fn write(&mut self, addr: u32, data: &[u8]);

    /// the bytes read would find at addr, straight from memory when they
    /// sit together there, to look at without copying them.
    fn slice(&mut self, _addr: u32, _len: usize) -> Option<&[u8]> {
        None
    }

    fn slice_mut(&mut self, _addr: u32, _len: usize) -> Option<&mut [u8]> {
        None
    }

    fn read_u32(&mut self, addr: u32) -> u32 {
        let mut buf = [0u8; 4];
        self.read(addr, &mut buf);
        u32::from_le_bytes(buf)
    }

    /// translates a GPU physical address to whatever address read/write
    /// expect. GX commands and registers all carry physical addresses.
    fn translate(&self, paddr: u32) -> u32 {
        paddr
    }
}

/// a buffer, where as transfers and fills name it and how many bytes.
type Span = (u32, u32);

/// a title drawing a stereo picture draw by draw with the 3D slider down, as
/// Metroid: Samus Returns: each such pair is drawn once, and the other eye's
/// buffers take a copy before anything else touches them.
#[derive(Default, Clone, Serialize, Deserialize)]
struct Twins {
    /// buffers filled since anything drew into them, with the value.
    fresh: Vec<(Span, u32)>,
    /// the eye drawn into, colour then depth, the other, and the first's
    /// buffer registers.
    pair: Option<([Span; 2], [Span; 2], [u32; 2])>,
    /// the other eye lacks draws the first took.
    behind: bool,
    /// the coming draw is the twin of the one just drawn.
    skip: bool,
    /// stays off, a copy over failed.
    off: bool,
    seen: bool,
    /// twin_ahead's lists, kept from draw to draw rather than made for each
    #[serde(skip)]
    scratch: (Vec<(usize, u32)>, Vec<u32>, Vec<u16>),
}

fn overlap(a: Span, b: Span) -> bool {
    a.0 < b.0.saturating_add(b.1) && b.0 < a.0.saturating_add(a.1)
}

/// ZAKURO_LIST_STATS: how many command lists, and the draws in them, came again
/// word for word from the last two top pictures', the most a replay could
/// spare.
#[derive(Default, Clone)]
struct ListStats {
    last: [Vec<u64>; 2],
    now: Vec<u64>,
    /// lists, draws, lists again, draws in them, draws in the same start.
    counts: [u64; 5],
    pictures: u32,
}

fn fold(hash: u64, words: &[u32]) -> u64 {
    words.iter().fold(hash, |hash, &word| (hash.rotate_left(5) ^ word as u64).wrapping_mul(0x517c_c1b7_2722_0a95))
}

/// what one LCD controller holds.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct FramebufferConfig {
    pub address_a_left: u32,
    pub address_a_right: u32,
    pub address_b_left: u32,
    pub address_b_right: u32,
    pub stride: u32,
    pub format: u32,
    /// 0 selects the first pair of addresses, 1 the second.
    pub active: u32,
}

impl FramebufferConfig {
    /// address of the buffer currently being scanned out.
    pub fn address_left(&self) -> u32 {
        if self.active == 0 {
            self.address_a_left
        } else {
            self.address_b_left
        }
    }

    pub fn address_right(&self) -> u32 {
        if self.active == 0 {
            self.address_a_right
        } else {
            self.address_b_right
        }
    }

    /// the low three bits of the format register pick the color format, the
    /// rest configures the controller.
    pub fn color_format(&self) -> ColorFormat {
        ColorFormat::from_raw(self.format & 7)
    }

    /// true when the framebuffer is interleaved for stereoscopic output.
    pub fn is_stereo(&self) -> bool {
        let right = self.address_right();
        right != 0 && right != self.address_left()
    }
}

/// vertices a title sends one attribute at a time, by selecting fixed attribute
/// 15 and writing to the fixed attribute data registers.
#[derive(Default, Clone, Serialize, Deserialize)]
struct Immediate {
    /// the vertex being assembled.
    attributes: [shader::Vec4; 16],
    next_attribute: usize,
    /// finished vertices, drawn together before the next change of state.
    vertices: Vec<[shader::Vec4; 16]>,
}

/// a screen's picture, upright RGBA, and the scale it is at.
pub type Picture = (std::sync::Arc<Vec<u8>>, u32);

/// a screen's picture for the panel the GPU shows the screens on itself,
/// microseconds the GPU thread waited for the panel to take a picture.
pub static PANEL_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// the buffer the GPU drew or the screen's pixels upright as RGBA.
pub enum PanelImage {
    Gpu(ScreenRef),
    Pixels(Vec<u8>, u32, u32),
}

/// the picture a display transfer left for a screen, drawn scaled by the
/// host's GPU, to be shown once the GPU finishes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRef {
    /// the buffer the transfer drew, its address and size.
    pub(crate) addr: u32,
    pub(crate) size: (u32, u32),
    pub(crate) format: ColorFormat,
    pub(crate) batch: u64,
    /// the rows of it the screen shows, the first and how many, and how
    /// many pixels of each row, a buffer can have longer rows than the
    /// screen and start the screen a few rows in.
    pub(crate) rows: (u32, u32),
    pub(crate) columns: u32,
}

/// whether ZAKURO_FAST asks for speed over exactness, the GPU's own copy of
/// what it drew trusted over checking guest memory for every change.
pub(crate) fn fast() -> bool {
    static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FAST.get_or_init(|| {
        let fast = std::env::var_os("ZAKURO_FAST").is_some();
        if !fast {
            note("fast mode off");
        }
        fast
    })
}

/// a wait for the GPU. a hang is said after 5 seconds and closes the game after
/// 20, time the program was held doesn't count.
#[cfg(any(feature = "gles", feature = "vulkan"))]
pub(crate) fn wait_for_gpu(mut over: impl FnMut(u64) -> bool) {
    let (mut waited, mut said) = (0.0, false);
    loop {
        let start = std::time::Instant::now();
        if over(1_000_000_000) {
            return;
        }
        waited += start.elapsed().as_secs_f32().min(1.0);
        if waited > 5.0 && !said {
            log::error!("the GPU hasn't answered for 5 seconds");
            said = true;
        }
        if waited > 20.0 {
            log::error!("the GPU hangs, the game is closed");
            log::logger().flush();
            // SAFETY: nothing of the driver's is run at the exit, which would wait for the GPU too
            unsafe { libc::_exit(70) }
        }
    }
}

/// whether a switch is set in the environment, noted in the log the first
/// time it is read set.
pub(crate) fn switch(variable: &str, what: &str) -> bool {
    let set = std::env::var_os(variable).is_some();
    if set {
        note(&format!("{what}, {variable}"));
    }
    set
}

fn note(what: &str) {
    log::info!("switch: {what}");
}

/// fast mode's speed-ups one by one, which ZAKURO_FAST_OFF=name,name turns
/// off while leaving the rest.
pub(crate) mod speedup {
    /// a surface checked against memory from a few spots.
    pub const SPOTS: u32 = 1;
    /// fragment colors at half precision.
    pub const HALF: u32 = 2;
    /// vertex programs multiplying as the host does.
    pub const PLAIN_MATH: u32 = 4;
    /// depth tiles one surface drew over another's taken over on the GPU,
    /// with fast mode off too.
    pub const TILES: u32 = 8;
    /// fills of a whole surface cleared on the GPU alone, and the depth a
    /// fill runs over in part left out of memory.
    pub const CLEARS: u32 = 16;
    /// vertex arrays kept in buffers on the GPU.
    pub const ARRAYS: u32 = 32;
    /// index buffers and vertex arrays trusted for a few command lists.
    pub const MESHES: u32 = 64;
    /// decoded textures trusted for a few command lists.
    pub const TEXTURES: u32 = 128;
    /// a quarter of the decoded texture cache, for a handheld's memory.
    pub const SMALL_CACHE: u32 = 256;
    pub const NAMES: [(&str, u32); 9] = [
        ("spots", SPOTS),
        ("half", HALF),
        ("plain-math", PLAIN_MATH),
        ("tiles", TILES),
        ("clears", CLEARS),
        ("arrays", ARRAYS),
        ("meshes", MESHES),
        ("textures", TEXTURES),
        ("small-cache", SMALL_CACHE),
    ];
}

/// whether fast mode is on with this speed-up.
pub(crate) fn fast_with(speedup: u32) -> bool {
    fast() && !turned_off(speedup)
}

/// a speed-up as exact as the way it saves, on with fast mode off too
pub(crate) fn exact_with(speedup: u32) -> bool {
    !turned_off(speedup)
}

fn turned_off(speedup: u32) -> bool {
    static OFF: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let off = *OFF.get_or_init(|| {
        let names = std::env::var("ZAKURO_FAST_OFF").unwrap_or_default();
        let off = speedup::NAMES.iter().filter(|(name, _)| names.split(',').any(|named| named.trim() == *name)).fold(0, |off, (_, bit)| off | bit);
        if off != 0 {
            note(&format!("fast mode without {names}"));
        }
        off
    });
    off & speedup != 0
}

#[derive(Serialize, Deserialize)]
pub struct Gpu {
    /// external registers, 0x1EF00000 upwards, indexed by word.
    pub external: Box<[u32]>,
    /// PICA internal registers, written by command lists.
    pub internal: Box<[u32]>,
    /// the vertex shader unit, its program, uniforms and upload cursors.
    pub vertex_shader: shader::ShaderUnit,
    /// the unit that runs geometry shaders, when the pipeline uses one.
    pub geometry_shader: shader::ShaderUnit,
    /// values for attributes no array feeds, set through the fixed
    /// attribute registers.
    fixed_attributes: [shader::Vec4; 16],
    fixed_attribute_staging: [u32; 3],
    fixed_attribute_words: usize,
    /// vertices sent through the same registers in immediate mode.
    immediate: Immediate,
    /// where a command list asked execution to continue, as (physical
    /// address, size in bytes), taken once the current command finishes.
    pending_jump: Option<(u32, u32)>,
    #[serde(skip)]
    list: Vec<u32>,

    /// one config per screen, index 0 is the top screen, 1 the bottom.
    pub framebuffers: [FramebufferConfig; 2],
    /// the last few buffers the screens were given, oldest first. a buffer
    /// belongs to the screen given it last, the boot's own often becoming the
    /// other screen's.
    screen_buffers: Vec<(usize, u32, u32)>,
    /// how many were given so far, the third of each above when it last was.
    buffers_given: u32,
    /// each screen's buffers whose last picture was skipped, and the buffer
    /// its last drawn picture went to, shown while the screen is on one of
    /// those instead.
    stale: [Vec<u32>; 2],
    fresh: [Option<u32>; 2],
    /// the screens whose newest picture was drawn over, as in Paper Mario:
    /// their next is never skipped.
    spoiled: [bool; 2],
    /// display transfers into the top screen's buffers the frameskip let
    /// through, the pictures of the title's that are shown.
    pub top_pictures: u64,

    #[serde(skip)]
    list_stats: Option<Box<ListStats>>,
    /// counters for the diagnostics overlay.
    pub command_lists: u64,
    pub draw_calls: u64,
    pub fills: u64,
    pub transfers: u64,
    /// how often something went to a screen's buffer, skipped pictures left
    /// out, and which time was the last for each of the buffers.
    pictures: u64,
    sent: Vec<(u32, u64)>,
    /// what the screens showed when the panel last did.
    pub presented: Option<[(u32, u64); 2]>,
    /// highest monotonic GPU `sent` sequence presented on each screen.
    #[serde(skip)]
    presented_max: [u64; 2],
    /// the presents since, with nothing new to show.
    pub unchanged: u32,
    /// the frame the last picture went up at.
    pub presented_frame: u64,
    /// when the last present that showed something new went up, as Timing
    /// counts, the presents after it going up while pictures between it and
    /// the one before may still be due.
    pub presented_new: f64,
    /// how many times the panel showed the screens.
    pub shown: u64,
    /// vertices actually rasterized, as opposed to draw calls issued, a
    /// draw call with a degenerate vertex count still counts as a call.
    pub vertices_drawn: u64,
    /// host time spent running command lists and display transfers.
    #[serde(skip)]
    pub busy: std::time::Duration,
    /// skips the next frames the title draws while set, their draws and the
    /// display transfers that would show them, for a frontend that cannot
    /// show them in time, a frame at a time from its first draw.
    pub skip_draws: bool,
    /// the most pictures the frontend skips in a row, and how many were.
    most_skipped: u32,
    /// for each screen, offscreen, bottom and top, apart: a title drawing
    /// the bottom screen between two top ones had the kept bottom start
    /// the count over each time, and the top skipped for good
    pictures_skipped: [u32; 3],
    /// whether this frame's are, as its first one was: one a title draws in
    /// several parts is skipped or drawn whole.
    frame_skipped: [Option<bool>; 3],
    /// the frame skips only because the panel will not show it, which
    /// leaves the bottom screen drawn: some titles draw it only in the
    /// frames between their top pictures.
    keep_bottom: bool,
    /// whether the title sent a picture to the top screen this frame, and
    /// in each of the two before it also showed another there.
    top_sent: bool,
    top_sent_before: [bool; 2],
    top_shown: u32,
    skipping: bool,
    drawing: bool,
    /// in fast mode, what the command lists since the last display transfer
    /// hash to, and the last two bottom pictures', which tell a bottom
    /// screen standing still, and how many were skipped since one was drawn.
    picture_hash: u64,
    /// lists of a picture drawing the top screen left out of its hash
    unhashed: bool,
    bottom_hashes: [u64; 2],
    /// the hash at the last bottom picture's first draw, its first command
    /// list read whole by then.
    bottom_first: u64,
    bottom_skipped: u32,
    /// the screens the draws since the last transfer were sized for, 1 the
    /// bottom one and 2 the top one, and whether the frontend skipped them.
    screens_drawn: u8,
    skipping_frame: bool,
    /// the color buffers draws of a skipped picture were left out of, which
    /// a transfer out of copies nothing worth showing.
    skipped_targets: Vec<(u32, u32)>,
    /// the fills over a screen's buffer of a frame being skipped, start, end,
    /// value and width, made once a picture after them is drawn.
    held_fills: Vec<(u32, u32, u32, u32)>,
    /// a title drawing both screens between two transfers, whose bottom
    /// screen is never skipped, as that would take the top one with it.
    both_screens: bool,
    /// a skipped bottom picture went to the top, which holds bottom screen
    /// skipping off until the title draws its top screen again. the third time
    /// soon after the one before turns it off for the title.
    bottom_held: bool,
    misfired_at: u64,
    misfires: u8,
    /// how many bottom pictures in a row the title drew rather than sent
    /// again, a title drawing it once leaves none of its draws out.
    bottom_redraws: u8,
    /// the bottom screen drawn with every picture while it changes, not
    /// every other one.
    pub bottom_full_rate: bool,
    /// whether fast mode may skip the bottom screen's pictures at all.
    pub skip_bottom: bool,
    /// fast mode leaves out the right eye's pictures: top ones drawn into the
    /// buffer the left eye's just left. four in turn start it, a wrong guess
    /// pauses it, longer each time, and the third soon after turns it off.
    pub skip_right_eye: bool,
    right_buffers: Vec<u32>,
    shown_buffers: Vec<u32>,
    twins: Twins,
    stereo: bool,
    left_eye: Option<u32>,
    right_eye_candidate: bool,
    right_eye_seen: u32,
    right_eye_wait: u32,
    right_eye_short: u8,
    /// misses while paused, since the last long run. three, and a picture
    /// sent to what looks like the right eye's own buffer is copied again.
    right_eye_missed: u8,
    /// the color buffer the draws since the last transfer went to, and whether
    /// they were skipped as the bottom screen's, which a transfer to the top
    /// screen shows was wrong.
    period_target: u32,
    skipped_bottom: bool,
    /// the color buffer the last picture the bottom screen showed came from:
    /// only draws into it are left out as the bottom screen's, a pass of the
    /// same size into a texture a title draws once is not, as Metroid Samus
    /// Returns' menus are.
    bottom_from: Option<(u32, u32)>,
    right_eye_wrong: bool,
    /// the host's GPU showing the screens on the panel while the software
    /// rasterizer draws them.
    #[cfg(feature = "gles")]
    #[serde(skip)]
    panel: Option<raster::HostRenderer>,
    /// the transfer count when the frontend last skipped a picture, behind
    /// real time.
    skipped_at: u64,
    /// the bottom buffer drawn last, which the panel shows while the
    /// pictures after it are skipped.
    bottom_shown: Option<u32>,
    /// bottom pictures drawn.
    pub bottom_pictures: u64,
    /// geometry interpolation, while the panel interpolates
    #[serde(skip)]
    mid: Option<Box<mid::Mid>>,
    /// decoded textures and the lighting tables, kept across draws.
    resources: raster::Resources,
}

/// number of external register words we track (0x1EF00000..0x1EF04000).
const EXTERNAL_REGISTER_WORDS: usize = 0x1000;
/// PICA internal register file size.
const INTERNAL_REGISTER_WORDS: usize = 0x300;

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Gpu {
    pub fn new() -> Gpu {
        Gpu {
            external: vec![0; EXTERNAL_REGISTER_WORDS].into_boxed_slice(),
            internal: vec![0; INTERNAL_REGISTER_WORDS].into_boxed_slice(),
            vertex_shader: shader::ShaderUnit::new(),
            geometry_shader: shader::ShaderUnit::new(),
            fixed_attributes: [[0.0, 0.0, 0.0, 1.0]; 16],
            fixed_attribute_staging: [0; 3],
            fixed_attribute_words: 0,
            immediate: Immediate::default(),
            pending_jump: None,
            list: Vec::new(),
            framebuffers: [FramebufferConfig::default(); 2],
            screen_buffers: Vec::new(),
            buffers_given: 0,
            stale: [Vec::new(), Vec::new()],
            fresh: [None, None],
            spoiled: [false; 2],
            top_pictures: 0,
            list_stats: std::env::var_os("ZAKURO_LIST_STATS").map(|_| Box::default()),
            command_lists: 0,
            draw_calls: 0,
            fills: 0,
            transfers: 0,
            pictures: 0,
            sent: Vec::new(),
            unchanged: 0,
            presented: None,
            presented_max: [0; 2],
            presented_frame: 0,
            presented_new: f64::NEG_INFINITY,
            shown: 0,
            vertices_drawn: 0,
            skip_draws: false,
            most_skipped: 3,
            pictures_skipped: [0; 3],
            frame_skipped: [None; 3],
            keep_bottom: false,
            top_sent: false,
            top_sent_before: [false; 2],
            top_shown: 0,
            skipping: false,
            drawing: false,
            picture_hash: 0,
            unhashed: false,
            bottom_hashes: [0, 1],
            bottom_first: 0,
            bottom_skipped: 0,
            screens_drawn: 0,
            skipping_frame: false,
            skipped_targets: Vec::new(),
            held_fills: Vec::new(),
            both_screens: false,
            bottom_held: false,
            misfired_at: 0,
            misfires: 0,
            bottom_redraws: 0,
            bottom_full_rate: false,
            #[cfg(feature = "gles")]
            panel: None,
            skip_bottom: true,
            skip_right_eye: true,
            right_buffers: Vec::new(),
            shown_buffers: Vec::new(),
            twins: Twins::default(),
            stereo: false,
            left_eye: None,
            right_eye_candidate: false,
            right_eye_seen: 0,
            right_eye_wait: 4,
            right_eye_short: 0,
            right_eye_missed: 0,
            period_target: 0,
            skipped_bottom: false,
            bottom_from: None,
            right_eye_wrong: false,
            skipped_at: 0,
            bottom_shown: None,
            bottom_pictures: 0,
            mid: None,
            busy: std::time::Duration::ZERO,
            resources: raster::Resources::default(),
        }
    }

    // -- external registers -------------------------------------------------

    /// offset is the byte offset GSP uses, where zero means 0x1EB00000.
    pub fn write_external(&mut self, gsp_offset: u32, value: u32) {
        let Some(index) = external_index(gsp_offset) else {
            return;
        };
        if index >= self.external.len() {
            return;
        }
        self.external[index] = value;
        let byte_offset = index * 4;
        if log::log_enabled!(log::Level::Trace)
            && (LCD_TOP_BASE..LCD_BOTTOM_BASE + 0x100).contains(&byte_offset)
        {
            log::trace!("GPU reg 0x1EF00{byte_offset:03X} = 0x{value:08X}");
        }
        self.on_external_write(byte_offset, value);
    }

    pub fn read_external(&self, gsp_offset: u32) -> u32 {
        external_index(gsp_offset)
            .and_then(|index| self.external.get(index).copied())
            .unwrap_or(0)
    }

    /// mirrors the LCD registers into our framebuffer state.
    fn on_external_write(&mut self, byte_offset: usize, value: u32) {
        for (screen, base) in [(0usize, LCD_TOP_BASE), (1, LCD_BOTTOM_BASE)] {
            let relative = byte_offset.wrapping_sub(base);
            let the_bottoms = screen == 0 && matches!(relative, LCD_FB_A_RIGHT | LCD_FB_B_RIGHT) && self.screen_buffers.iter().any(|&(of, buffer, _)| of == 1 && buffer == value);
            if matches!(relative, LCD_FB_A_LEFT | LCD_FB_A_RIGHT | LCD_FB_B_LEFT | LCD_FB_B_RIGHT) && value != 0 && !the_bottoms && self.screen_buffers.last().is_none_or(|&(last, buffer, _)| (last, buffer) != (screen, value)) {
                self.buffers_given += 1;
                let given = self.buffers_given;
                // one not given for long is a screen's no more: titles put a
                // depth buffer where their first picture was
                let kept = self.framebuffers.each_ref().map(|config| [config.address_a_left, config.address_a_right, config.address_b_left, config.address_b_right]);
                let buffers = &mut self.screen_buffers;
                buffers.retain(|&(_, buffer, last)| buffer != value && (given - last < 64 || kept.as_flattened().contains(&buffer)));
                if buffers.len() == 16 {
                    buffers.remove(0);
                }
                buffers.push((screen, value, given));
                log::debug!("screen {screen} given buffer 0x{value:08X}");
            }
            // one buffer given to both eyes, or to each in turn, is never the
            // right eye's own: Resident Evil Revelations turns three that way.
            // nor is one the bottom screen shows
            if matches!(relative, LCD_FB_A_LEFT | LCD_FB_B_LEFT) && value != 0 && !self.shown_buffers.contains(&value) {
                if self.shown_buffers.len() == 16 {
                    self.shown_buffers.remove(0);
                }
                self.shown_buffers.push(value);
                self.right_buffers.retain(|&buffer| buffer != value);
            }
            if screen == 0 && matches!(relative, LCD_FB_A_RIGHT | LCD_FB_B_RIGHT) && value != 0 && !self.shown_buffers.contains(&value) && !self.right_buffers.contains(&value) {
                if self.right_buffers.len() == 4 {
                    self.right_buffers.remove(0);
                }
                self.right_buffers.push(value);
            }
            let config = &mut self.framebuffers[screen];
            match relative {
                LCD_FB_A_LEFT => config.address_a_left = value,
                LCD_FB_A_RIGHT => config.address_a_right = value,
                LCD_FB_B_LEFT => config.address_b_left = value,
                LCD_FB_B_RIGHT => config.address_b_right = value,
                LCD_FB_FORMAT => config.format = value,
                LCD_FB_STRIDE => config.stride = value,
                LCD_FB_SELECT => config.active = value & 1,
                _ => {}
            }
        }
    }

    /// gsp::SetBufferSwap.
    pub fn set_framebuffer(
        &mut self,
        screen: u32,
        active: u32,
        left: u32,
        right: u32,
        stride: u32,
        format: u32,
    ) {
        let base = match screen {
            0 => LCD_TOP_BASE,
            1 => LCD_BOTTOM_BASE,
            _ => return,
        };
        let (left_offset, right_offset) = if active == 0 {
            (LCD_FB_A_LEFT, LCD_FB_A_RIGHT)
        } else {
            (LCD_FB_B_LEFT, LCD_FB_B_RIGHT)
        };
        for (offset, value) in [
            (left_offset, left),
            (right_offset, right),
            (LCD_FB_STRIDE, stride),
            (LCD_FB_FORMAT, format),
            (LCD_FB_SELECT, active),
        ] {
            let index = (base + offset) / 4;
            if index < self.external.len() {
                self.external[index] = value;
            }
            self.on_external_write(base + offset, value);
        }
    }

    // -- fill and transfer engines -----------------------------------------

    /// MemoryFill, writes a repeating pattern over a physical range.
    pub fn memory_fill<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        start: u32,
        end: u32,
        value: u32,
        width: u32,
    ) {
        self.mid_record(mid::Op::Fill(start, end, value, width));
        if end <= start {
            return;
        }
        // cleared before a picture that is then skipped, the bottom screen
        // would go black
        if fast() && self.skip_bottom && !self.both_screens && self.bottom_shown.is_some() && self.on_screen(memory, start, end - start).is_some_and(|(screen, _)| screen == 1) {
            log::info!("switch: bottom screen skipping off, the title clears the buffers it shows");
            self.both_screens = true;
        }
        // a skipped frame leaves fills over the screens out too. the most in a
        // row, then one is drawn: Animal Crossing keeps its depth there
        self.held_fills.retain(|&(from, to, ..)| from < start || to > end);
        if self.skip_draws && (self.skipping || !self.drawing) && self.on_screen(memory, start, end - start).is_some_and(|(screen, _)| screen == 0 || !self.keep_bottom) {
            if !self.drawing {
                self.held_fills.push((start, end, value, width));
            }
            self.fills += 1;
            return;
        }
        self.held_fills.retain(|&(from, to, ..)| to <= start || from >= end);
        self.fill(memory, start, end, value, width);
    }

    fn fill<M: GpuMemory>(&mut self, memory: &mut M, start: u32, end: u32, value: u32, width: u32) {
        self.sent(memory, (start, end));
        self.spoil((start, end), None);
        let length = (end - start) as usize;
        let address = memory.translate(start);
        self.twins_touch((address, length as u32), Some(value));
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.before_fill(memory, address, length as u32, if matches!(width, 2 | 3) { width } else { 4 }) {
                log::error!("the GPU could not write back a buffer, {error}");
            }
        }

        #[cfg(feature = "gles")]
        let keeping = self.resources.hardware.as_ref().map_or(Vec::new(), |hardware| hardware.keeping(address, length as u32));
        // after what the drawings there wrote back, which the fill is over
        journal::note(address, length as u32);
        let pattern: Vec<u8> = match width {
            2 => value.to_le_bytes()[..2].to_vec(),
            3 => value.to_le_bytes()[..3].to_vec(),
            _ => value.to_le_bytes().to_vec(),
        };
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            match hardware.fill_only(memory, address, length as u32, &pattern, &keeping) {
                Ok(true) => {
                    self.fills += 1;
                    return;
                }
                Ok(false) => {}
                Err(error) => log::error!("the GPU could not clear a buffer, {error}"),
            }
        }

        if let Some(target) = memory.slice_mut(address, length) {
            let first = pattern.len().min(target.len());
            target[..first].copy_from_slice(&pattern[..first]);
            let mut done = first;
            while done < target.len() {
                let more = done.min(target.len() - done);
                target.copy_within(..more, done);
                done += more;
            }
            self.fills += 1;
            #[cfg(feature = "gles")]
            if let (Some(hardware), Some(bytes)) = (self.resources.hardware.as_mut(), memory.slice(address, length)) {
                if let Err(error) = hardware.filled(address, bytes) {
                    log::error!("the GPU could not clear a buffer, {error}");
                }
            }
            return;
        }
        thread_local! {
            static FILL: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let mut buffer = FILL.with(|fill| std::mem::take(&mut *fill.borrow_mut()));
        buffer.clear();
        buffer.extend_from_slice(&pattern);
        while buffer.len() < length {
            let more = buffer.len().min(length - buffer.len());
            buffer.extend_from_within(..more);
        }
        buffer.truncate(length);
        log::debug!(
            "memory fill: 0x{start:08X}..0x{end:08X} with 0x{value:08X} ({width}-byte pattern)"
        );
        memory.write(address, &buffer);
        self.fills += 1;
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.filled(address, &buffer) {
                log::error!("the GPU could not clear a buffer, {error}");
            }
        }
        FILL.with(|fill| *fill.borrow_mut() = buffer);
    }

    /// DisplayTransfer, copies a rectangle between buffers, converting format
    /// and tiling on the way.
    pub fn display_transfer<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        input_paddr: u32,
        output_paddr: u32,
        input_dimensions: u32,
        output_dimensions: u32,
        flags: u32,
    ) {
        let drew = std::mem::replace(&mut self.drawing, false);
        self.twins_settle();
        // a skipped picture never reaches the screens, transfers anywhere
        // else go on, the title may be waiting for what they bring. a
        // transfer reaches a screen when it overlaps a buffer the screen was
        // given, some titles starting it a few rows before the buffer
        let input_width = input_dimensions & 0xFFFF;
        let input_height = input_dimensions >> 16;

        // flag layout, from the transfer engine's register,
        //   bit 0      flip the input vertically
        //   bit 1      linear to tiled, tiled to linear without it
        //   bit 2      crop the input's lines to the output's width
        //   bit 3      raw copy, no format conversion
        //   bit 5      keep the layout, tiled or linear on both sides
        //   bits 8-10  input color format
        //   bits 12-14 output color format
        //   bits 24-25 downscale
        let flip_vertically = flags & 1 != 0;
        let input_linear = flags & (1 << 1) != 0;
        let output_tiled = input_linear != (flags & (1 << 5) != 0);
        let input_format = ColorFormat::from_raw((flags >> 8) & 7);
        let output_format = ColorFormat::from_raw((flags >> 12) & 7);
        let downscale = (flags >> 24) & 3;

        let input_bpp = input_format.bytes_per_pixel();
        let output_bpp = output_format.bytes_per_pixel();

        let (scale_x, scale_y) = match downscale {
            1 => (2u32, 1u32),
            2 => (2, 2),
            _ => (1, 1),
        };
        // the output's size counts input pixels, a downscale shrinks it
        let output_width = (output_dimensions & 0xFFFF) / scale_x;
        let output_height = (output_dimensions >> 16) / scale_y;

        let copy_width = output_width.min(input_width / scale_x);
        let copy_height = output_height.min(input_height / scale_y);

        // flipped and cropped, the output starts later by the lines cropped off
        // but one, Tales of the Abyss counts on it
        let skew = if flip_vertically && flags & (1 << 2) != 0 {
            input_width.saturating_sub(output_dimensions & 0xFFFF) * output_height.saturating_sub(1) * output_bpp as u32
        } else {
            0
        };
        let destination = output_paddr.wrapping_add(skew);
        let output_bytes = output_width.saturating_mul(output_height).saturating_mul(output_bpp as u32);
        let written = (destination, destination.wrapping_add(output_bytes));
        let reached = self.on_screen(memory, destination, output_bytes);
        // a picture copied to the right eye's own buffer, which the panels
        // never show, as Planet Robobot sends each one to both eyes
        let right_buf = matches!(reached, Some((0, buffer)) if self.right_buffers.contains(&buffer));
        let right_only = fast() && self.skip_right_eye && self.right_eye_known() && right_buf;
        if let Some((screen, buffer)) = reached {
            self.stale[screen].retain(|&stale| stale != buffer);
            if self.skipping || right_only {
                self.stale[screen].push(buffer);
            } else if !(screen == 0 && right_buf) {
                self.fresh[screen] = Some(buffer);
                // one drawn at the other screen's size is only worked on there
                self.spoiled[screen] = drew && self.screens_drawn == 2 >> (1 - screen);
            }
        }
        let shown_on = reached.map(|(screen, _)| screen);
        let mid_top = shown_on == Some(0) && !right_only && self.mid.as_ref().is_some_and(|mid| !mid.replaying);
        if shown_on != Some(0) || right_only {
            self.mid_record(mid::Op::Transfer(input_paddr, output_paddr, input_dimensions, output_dimensions, flags));
        }
        let screen = shown_on.is_some();
        // the draws name their color buffers by physical address, which
        // translate takes where transfers name them
        let input = memory.translate(input_paddr);
        #[cfg(feature = "gles")]
        if shown_on == Some(0) && !self.resources.shown_top.contains(&input) {
            self.resources.shown_top.rotate_right(1);
            self.resources.shown_top[0] = input;
        }
        let input_end = input as u64 + (input_dimensions & 0xFFFF) as u64 * (input_dimensions >> 16) as u64 * 4;
        if shown_on == Some(1) {
            self.bottom_redraws = if drew && self.screens_drawn & 1 != 0 { self.bottom_redraws.saturating_add(1) } else { 0 };
            #[cfg(feature = "gles")]
            {
                self.resources.redrawn_bottom = (self.bottom_redraws >= 8).then_some((input, input_end as u32));
            }
        }
        let from_skipped = self.from_skipped(memory, input, input_end);
        if from_skipped && shown_on != Some(1) {
            self.bottom_missed(if shown_on == Some(0) { "the top screen" } else { "a texture" });
        }
        if let Some((0, buffer)) = reached {
            let right = self.right_buffers.contains(&buffer);
            let drawn_here = memory.translate(self.period_target) == input;
            if self.right_eye_candidate && drawn_here {
                if !right {
                    self.right_eye_off("a picture taken for the right eye's went to the left");
                } else if self.screens_drawn == 2 {
                    self.right_eye_seen = self.right_eye_seen.saturating_add(1);
                    if self.right_eye_seen >= 60 {
                        self.right_eye_missed = 0;
                    }
                }
            }
            if right {
                self.stereo = true;
            } else if drawn_here {
                self.left_eye = Some(self.period_target);
            }
        }
        if shown_on == Some(0) {
            if let Some(stats) = self.list_stats.as_mut() {
                stats.last = [std::mem::take(&mut stats.now), std::mem::take(&mut stats.last[0])];
                stats.pictures += 1;
                if stats.pictures.is_multiple_of(300) {
                    let [lists, draws, again, again_draws, start] = std::mem::take(&mut stats.counts);
                    let share = |part: u64| part as f64 * 100.0 / draws.max(1) as f64;
                    log::info!("command lists {lists}, draws {draws}, sent again word for word {again} lists, {again_draws} draws ({:.0}%), {start} as the picture's start ({:.0}%)", share(again_draws), share(start));
                }
            }
            self.top_sent = true;
            if !self.skipping {
                self.top_pictures += 1;
            }
        }
        if fast() && shown_on == Some(1) {
            // one partly hashed matches none
            let hash = if self.unhashed { !self.bottom_hashes[0] } else { self.picture_hash };
            self.bottom_hashes = [hash, self.bottom_hashes[0]];
            if self.skipping {
                self.bottom_skipped += 1;
            } else {
                let input_end = input.saturating_add((input_dimensions & 0xFFFF) * (input_dimensions >> 16) * 4);
                (self.bottom_skipped, self.bottom_shown, self.bottom_from) = (0, Some(destination), Some((input, input_end)));
                self.bottom_pictures += 1;
            }
        }
        (self.picture_hash, self.unhashed) = (0, false);
        if right_only || self.skipping && (screen || from_skipped) {
            if mid_top {
                if let Some(mid) = self.mid.as_mut() {
                    mid.next();
                }
            }
            if from_skipped && !screen {
                self.skipped_targets.push(written);
            }
            self.transfers += 1;
            return;
        }
        self.sent(memory, written);
        self.written(written, shown_on);
        let output_paddr = destination;
        let (input_base, output_base) = (memory.translate(input_paddr), memory.translate(output_paddr));

        log::debug!(
            "display transfer: 0x{input_paddr:08X} {input_width}x{input_height} \
             {input_format:?} {} -> 0x{output_paddr:08X} {output_width}x{output_height} \
             {output_format:?} {} (flags 0x{flags:08X})",
            if input_linear { "linear" } else { "tiled" },
            if output_tiled { "tiled" } else { "linear" },
        );

        // what the host GPU drew it transfers itself, keeping the output
        #[cfg(feature = "gles")]
        if self.resources.hardware.is_some() {
            let transfer = raster::host::Transfer {
                input: input_base,
                output: output_base,
                input_width,
                input_height,
                output_width,
                output_height,
                copy: (copy_width, copy_height),
                scale: (scale_x, scale_y),
                flip: flip_vertically,
                input_linear,
                output_tiled,
                input_format,
                output_format,
                column: 0,
                target_column: 0,
            };
            let halfway = mid_top && self.mid_replay(memory, &transfer);
            let Some(hardware) = self.resources.hardware.as_mut() else { return };
            match hardware.display_transfer(memory, &transfer) {
                Ok(true) => {
                    if halfway {
                        hardware.tag_mid(transfer.output);
                    }
                    self.transfers += 1;
                    return;
                }
                Ok(false) => {}
                Err(error) => log::error!("the GPU could not transfer a buffer, {error}"),
            }
        }
        // four bytes a pixel covers every format either side uses
        self.sync_memory_for(memory, input_base, input_width * input_height * 4, "sync for a CPU transfer from");
        self.sync_memory_for(memory, output_base, output_width * output_height * 4, "sync for a CPU transfer into");
        if copy_width == 0 || copy_height == 0 {
            return;
        }

        let mut input = vec![0u8; (input_width * input_height) as usize * input_bpp];
        memory.read(input_base, &mut input);
        let mut output = vec![0u8; (output_width * output_height) as usize * output_bpp];
        // preserve whatever was already there outside the copied rectangle.
        memory.read(output_base, &mut output);

        let trace_pixels = std::env::var("ZAKURO_TRACE_PIXELS").is_ok();
        let mut distinct = std::collections::HashSet::new();

        // the input's rows are read from the first, a flip writes them from
        // the output's last row up
        for y in 0..copy_height {
            let out_y = if flip_vertically { output_height - 1 - y } else { y };
            for x in 0..copy_width {
                let dst = if output_tiled {
                    morton(x, out_y, output_width, output_bpp)
                } else {
                    (out_y * output_width + x) as usize * output_bpp
                };
                if dst + output_bpp > output.len() {
                    continue;
                }

                // the same pixels as they are, far quicker than through colours
                if input_format == output_format && (scale_x, scale_y) == (1, 1) && !trace_pixels {
                    let src = if input_linear { (y * input_width + x) as usize * input_bpp } else { morton(x, y, input_width, input_bpp) };
                    if let Some(pixel) = input.get(src..src + input_bpp) {
                        output[dst..dst + output_bpp].copy_from_slice(pixel);
                    }
                    continue;
                }

                // a downscale averages each 2x1 or 2x2 block
                let mut sum = [0u32; 4];
                let mut count = 0u32;
                for dy in 0..scale_y {
                    for dx in 0..scale_x {
                        let src_x = x * scale_x + dx;
                        let src_y = y * scale_y + dy;
                        let src = if input_linear {
                            (src_y * input_width + src_x) as usize * input_bpp
                        } else {
                            morton(src_x, src_y, input_width, input_bpp)
                        };
                        if src + input_bpp > input.len() {
                            continue;
                        }
                        let sample = input_format.decode(&input[src..src + input_bpp]);
                        for (total, value) in sum.iter_mut().zip(sample) {
                            *total += value as u32;
                        }
                        count += 1;
                    }
                }
                if count == 0 {
                    continue;
                }
                let pixel = sum.map(|total| ((total + count / 2) / count) as u8);
                if trace_pixels {
                    distinct.insert(pixel);
                }
                output_format.encode(pixel, &mut output[dst..dst + output_bpp]);
            }
        }
        if trace_pixels {
            log::debug!(
                "display transfer input 0x{input_paddr:08X}: {} distinct pixel(s), sample {:?}",
                distinct.len(),
                distinct.iter().take(5).collect::<Vec<_>>()
            );
        }

        memory.write(output_base, &output);
        self.transfers += 1;
    }

    /// whether a range is part of a picture that was skipped.
    fn from_skipped<M: GpuMemory>(&self, memory: &M, start: u32, end: u64) -> bool {
        self.skipped_targets.iter().any(|&(from, to)| {
            let at = memory.translate(from) as u64;
            (start as u64) < at + (to - from) as u64 && at < end
        })
    }

    /// something other than their own picture goes over screens' buffers.
    fn spoil(&mut self, (start, end): (u32, u32), own: Option<usize>) {
        for &(screen, buffer, _) in &self.screen_buffers {
            let size = self.framebuffers[screen].stride * if screen == 0 { 400 } else { 320 };
            if Some(screen) == own || start >= buffer.saturating_add(size) || buffer >= end {
                continue;
            }
            if self.fresh[screen] == Some(buffer) {
                self.spoiled[screen] = true;
            } else if !self.stale[screen].contains(&buffer) {
                self.stale[screen].push(buffer);
            }
        }
    }

    /// what a skipped picture left out there is something else now, over
    /// what a fill held back would have put there.
    fn written(&mut self, (start, end): (u32, u32), screen: Option<usize>) {
        self.spoil((start, end), screen);
        self.skipped_targets.retain(|&(from, to)| from < start || to > end);
        self.held_fills.retain(|&(from, to, ..)| to <= start || from >= end);
    }

    /// a picture skipped as the bottom screen's went elsewhere, as Art of
    /// Balance's reflection, drawn where its bottom screen is and copied to a
    /// texture.
    fn bottom_missed(&mut self, to: &str) {
        if !self.skipped_bottom || self.both_screens || self.bottom_held {
            return;
        }
        let soon = self.misfires > 0 && self.transfers - self.misfired_at < 60;
        (self.misfires, self.misfired_at) = (if soon { self.misfires + 1 } else { 1 }, self.transfers);
        if self.misfires == 3 {
            log::info!("switch: bottom screen skipping off, skipped pictures kept going to {to}");
            self.both_screens = true;
        } else {
            log::info!("switch: bottom screen skipping held, a skipped picture went to {to}");
            self.bottom_held = true;
        }
    }

    /// TextureCopy, a raw byte copy with a stride, no format conversion.
    pub fn texture_copy<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        input_paddr: u32,
        output_paddr: u32,
        size: u32,
        input_gap: u32,
        output_gap: u32,
    ) {
        self.mid_record(mid::Op::Copy(input_paddr, output_paddr, size, input_gap, output_gap));
        self.twins_settle();
        let input_width = (input_gap & 0xFFFF) * 16;
        let input_skip = (input_gap >> 16) * 16;
        let span = |width: u32, skip: u32| copy_span(size, (width, skip));
        let (input, output) = (memory.translate(input_paddr), memory.translate(output_paddr));
        let output_width = (output_gap & 0xFFFF) * 16;
        let output_skip = (output_gap >> 16) * 16;
        // nothing new to copy, as when Luigi's Mansion 2 copies its picture out
        // in strips
        let output_end = output_paddr.wrapping_add(span(output_width, output_skip));
        let from_skipped = self.skipping && self.from_skipped(memory, input, input as u64 + span(input_width, input_skip) as u64);
        let reached = self.on_screen(memory, output_paddr, output_end.wrapping_sub(output_paddr));
        if let Some((screen, buffer)) = reached.filter(|_| from_skipped || !self.skipping) {
            self.stale[screen].retain(|&stale| stale != buffer);
            if from_skipped {
                self.stale[screen].push(buffer);
            } else if !(screen == 0 && self.right_buffers.contains(&buffer)) {
                (self.fresh[screen], self.spoiled[screen]) = (Some(buffer), false);
            }
        }
        if from_skipped {
            match reached {
                Some((0, _)) => self.bottom_missed("the top screen"),
                Some(_) => {}
                None => {
                    self.bottom_missed("a texture");
                    self.skipped_targets.push((output_paddr, output_end));
                }
            }
            self.transfers += 1;
            return;
        }
        self.sent(memory, (output_paddr, output_end));
        self.written((output_paddr, output_end), reached.map(|(screen, _)| screen));
        // a copy of what the host GPU drew it does itself, without reading
        // the picture back
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            match hardware.texture_copy(memory, input, output, size, (input_width, input_skip), (output_width, output_skip)) {
                Ok(true) => {
                    self.transfers += 1;
                    return;
                }
                Ok(false) => {}
                Err(error) => log::error!("the GPU could not copy a texture, {error}"),
            }
        }
        self.sync_memory_for(memory, input, span(input_width, input_skip), "sync for a copy from");
        self.sync_memory_for(memory, output, span(output_width, output_skip), "sync for a copy into");

        log::debug!(
            "texture copy: 0x{input_paddr:08X} -> 0x{output_paddr:08X} size 0x{size:X}"
        );

        copy_lines(memory, input, output, size, (input_width, input_skip), (output_width, output_skip));
        self.transfers += 1;
    }

    fn mid_record(&mut self, op: mid::Op) {
        if self.mid.as_ref().is_none_or(|mid| mid.replaying) {
            return;
        }
        if self.mid.as_ref().is_some_and(|mid| mid.start.is_none()) {
            let book = Box::new(self.book());
            if let Some(mid) = self.mid.as_mut() {
                mid.start = Some(book);
            }
        }
        if let Some(mid) = self.mid.as_mut() {
            mid.ops.push(op);
        }
    }

    fn mid_run<M: GpuMemory>(&mut self, memory: &mut M, ops: &[mid::Op]) {
        let mut renderer = SoftwareRenderer::default();
        for op in ops {
            match op {
                mid::Op::List(paddr, size, words) => {
                    if let Some(mid) = self.mid.as_mut() {
                        mid.words = Some(words.clone());
                    }
                    self.process_command_list(memory, &mut renderer, *paddr, *size);
                }
                &mid::Op::Fill(start, end, value, width) => self.memory_fill(memory, start, end, value, width),
                &mid::Op::Copy(input, output, size, input_gap, output_gap) => self.texture_copy(memory, input, output, size, input_gap, output_gap),
                &mid::Op::Transfer(input, output, input_dims, output_dims, flags) => self.display_transfer(memory, input, output, input_dims, output_dims, flags),
            }
        }
    }

    /// the top picture's work again, blended halfway to the picture before and kept as the picture between, then
    /// as it is so the title's buffers hold it, whether there is a picture between
    #[cfg(feature = "gles")]
    fn mid_replay<M: GpuMemory>(&mut self, memory: &mut M, transfer: &raster::host::Transfer) -> bool {
        let Some(mut mid) = self.mid.take() else { return false };
        let worth = mid.worth();
        let ops = std::mem::take(&mut mid.ops);
        let start = mid.start.take();
        self.mid = Some(mid);
        if let (true, Some(start)) = (worth, start) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| log::info!("switch: frame interpolation draws the pictures between from the geometry"));
            let end = self.book();
            for blend in [true, false] {
                if let Some(mid) = self.mid.as_mut() {
                    mid.blend(blend);
                }
                self.rebook(&start);
                self.mid_run(memory, &ops);
                if blend {
                    if let Some(hardware) = self.resources.hardware.as_mut() {
                        let _ = hardware.display_transfer(memory, transfer);
                        if let Err(error) = hardware.keep_mid(transfer.output) {
                            log::warn!("no picture between, {error}");
                        }
                    }
                }
            }
            self.rebook(&end);
        }
        if let Some(mid) = self.mid.as_mut() {
            mid.next();
        }
        worth
    }

    // -- command lists ------------------------------------------------------

    /// walks a command list, applying its register writes and dispatching any
    /// draw it triggers to the software rasterizer.
    pub fn process_command_list<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        renderer: &mut dyn Renderer,
        paddr: u32,
        size: u32,
    ) {
        if self.mid.as_ref().is_some_and(|mid| !mid.replaying) {
            let mut words = Vec::new();
            read_command_buffer(memory, paddr, size, &mut words);
            self.mid_record(mid::Op::List(paddr, size, words));
        }
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.follow_scale() {
                log::error!("could not change the resolution, {error}");
            }
        }
        let start = std::time::Instant::now();
        self.resources.textures.begin_list();
        self.run_command_list(memory, renderer, paddr, size);
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_ref() {
            hardware.flush_draws();
        }
        self.busy += start.elapsed();
    }

    /// draws on the host's GPU from now on, and says which GPU that is. scale
    /// is how many times the console's resolution it draws at.
    #[cfg(feature = "gles")]
    pub fn enable_hardware_renderer(&mut self, scale: f32) -> Result<String, String> {
        let mut hardware = raster::gles::Gles::new()?;
        let scale = hardware.set_scale(scale);
        let shaded = if hardware.shades() { "" } else { ", vertices shaded on the CPU," };
        let name = format!("{} at {scale}x{shaded}", hardware.name());
        self.resources.hardware = Some(hardware);
        Ok(name)
    }

    /// draws the texture pack's pictures in place of the textures they
    /// replace, or no pack's. only the host's GPU draws them, so a pack waits
    /// for enable_hardware_renderer, and says whether it is drawn.
    pub fn set_texture_pack(&mut self, pack: Option<std::sync::Arc<pack::Pack>>) -> bool {
        #[cfg(feature = "gles")]
        let pack = pack.filter(|_| self.resources.hardware.is_some());
        #[cfg(not(feature = "gles"))]
        let pack = pack.filter(|_| false);
        let drawn = pack.is_some();
        self.resources.textures.set_pack(pack);
        drawn
    }

    /// the host's GPU for the panel alone, every draw left to the software
    /// rasterizer.
    #[cfg(feature = "gles")]
    pub fn enable_panel(&mut self) -> Result<(), String> {
        self.panel = Some(raster::HostRenderer::new()?);
        Ok(())
    }

    /// shows the screens on the panel the GPU drives itself, each in its area,
    /// left, top, width and height in pixels, the overlays over them.
    pub fn present_panel(&mut self, shown: [Option<(PanelImage, [i32; 4])>; 2], cursor: Option<(i32, i32)>, overlays: Vec<std::sync::Arc<Overlay>>, smooth: bool, interpolate: Option<Timing>, frames: u32) {
        #[cfg(feature = "gles")]
        {
            // the geometry drawn twice more a picture costs more than the frames it fills, so only when asked for
            static GEOMETRY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let geometry = *GEOMETRY.get_or_init(|| switch("ZAKURO_GEOMETRY_BETWEEN", "frame interpolation may draw the pictures between from the geometry"));
            match self.mid.as_mut() {
                _ if interpolate.is_some() && self.resources.hardware.as_ref().is_some_and(|hardware| hardware.keeps_mid()) && geometry => {
                    let mid = self.mid.get_or_insert_with(Default::default);
                    (mid.idle, mid.presents) = (0, mid.presents + 1);
                }
                Some(mid) if mid.idle < 120 => mid.idle += 1,
                _ => self.mid = None,
            }
        }
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut().or(self.panel.as_mut()) {
            hardware.present(shown, cursor, overlays, smooth, interpolate, frames);
        }
        #[cfg(not(feature = "gles"))]
        let _ = (shown, cursor, overlays, smooth, interpolate, frames);
    }

    /// lets the host GPU's threads finish, for the process to end.
    pub fn stop_hardware(&mut self) {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut().or(self.panel.as_mut()) {
            hardware.stop();
        }
    }

    /// how many times the console's resolution the host's GPU draws at, 1
    /// when drawing in software.
    pub fn scale(&self) -> u32 {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_ref() {
            return hardware.scale();
        }
        1
    }

    /// the newest picture the host's GPU drew for a screen's buffer, while
    /// guest memory still holds the same one. size is the pixels of a row shown
    /// and the rows, stride the pixels a row takes in memory.
    pub fn scaled_screen(&mut self, addr: u32, size: (u32, u32), stride: u32, format: ColorFormat, guest: &[u8]) -> Option<ScreenRef> {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            return hardware.screen(addr, size, stride, format, guest);
        }
        #[cfg(not(feature = "gles"))]
        let _ = (addr, size, stride, format, guest);
        None
    }

    /// a screen's picture upright, RGBA the way the screen shows it, and the
    /// scale it is at, once the GPU finished it.
    pub fn scaled_picture(&mut self, screen: ScreenRef) -> Option<Picture> {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            match hardware.picture(screen) {
                Ok(picture) => return picture,
                Err(error) => log::error!("the GPU could not show a screen, {error}"),
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = screen;
        None
    }

    /// makes guest memory right over a range something other than a draw
    /// is about to read or write, the host GPU keeps what it draws until then.
    pub fn sync_memory<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32) {
        self.sync_memory_for(memory, addr, len, "sync");
    }

    /// sync_memory, saying what for, which the GL waits in the log name.
    pub fn sync_memory_for<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32, why: &'static str) {
        self.twins_touch((addr, len), None);
        #[cfg(feature = "gles")]
        raster::gles::sync_why(why);
        #[cfg(not(feature = "gles"))]
        let _ = why;
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.sync(memory, addr, len) {
                log::error!("the GPU could not write back a buffer, {error}");
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = (memory, addr, len);
    }

    /// writes back the pictures just drawn over memory the title flushed
    /// right before, exactly theirs: it did so to read them with its CPU,
    /// as Miis' faces are, which a title keeps the drawn parts of.
    pub fn write_back_flushed<M: GpuMemory>(&mut self, memory: &mut M, flushed: &[(u32, u32)]) {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_ref() {
            for (addr, len) in hardware.drawn_over(flushed) {
                self.sync_memory_for(memory, addr, len, "sync for the title's CPU to read");
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = (memory, flushed);
    }

    /// writes back everything the host's GPU drew, so that memory holds
    /// the pictures, as a saved state needs.
    pub fn write_back_all<M: GpuMemory>(&mut self, memory: &mut M) {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.flush(memory) {
                log::error!("the GPU could not write back its buffers, {error}");
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = memory;
    }

    /// takes the place of before, a loaded state's, keeping what is the
    /// host's: its GPU, the panel, the texture pack.
    pub fn take_host(&mut self, before: &mut Gpu) {
        self.resources.take_host(&mut before.resources);
        #[cfg(feature = "gles")]
        {
            self.panel = before.panel.take();
        }
        self.list_stats = before.list_stats.take();
        self.busy = before.busy;
    }

    /// memory replaced whole, as by a loaded state: what the host's GPU
    /// drew goes without being written back, and every write since any
    /// stamp counts.
    pub fn forget_memory<M: GpuMemory>(&mut self, memory: &mut M) {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.forget(memory) {
                log::error!("the GPU could not let go of its buffers, {error}");
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = memory;
        journal::forget();
    }

    /// the CPU wrote a range none of the host's drawings are in: what the
    /// host holds from there is compared with memory again.
    pub fn cpu_wrote(&mut self, addr: u32, len: u32) {
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            hardware.cpu_wrote(addr, len);
        }
        #[cfg(not(feature = "gles"))]
        let _ = (addr, len);
    }

    pub fn before_overwrite<M: GpuMemory>(&mut self, memory: &mut M, addr: u32, len: u32) {
        self.twins_touch((addr, len), None);
        self.held_fills.retain(|&(from, to, ..)| memory.translate(from) >= addr.saturating_add(len) || memory.translate(from).saturating_add(to - from) <= addr);
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.before_overwrite(memory, addr, len) {
                log::error!("the GPU could not write back a buffer, {error}");
            }
        }
        #[cfg(not(feature = "gles"))]
        let _ = (memory, addr, len);
    }

    fn run_command_list<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        renderer: &mut dyn Renderer,
        paddr: u32,
        size: u32,
    ) {
        let mut words = std::mem::take(&mut self.list);
        match self.mid.as_mut().and_then(|mid| mid.words.take()) {
            Some(recorded) => words = recorded,
            None => read_command_buffer(memory, paddr, size, &mut words),
        }
        self.hash_words(&words);
        let (drawn, mut hash) = (self.draw_calls, self.list_stats.as_ref().map(|_| fold(0, &words)));
        // buffers jump into each other, and a buffer jumping to itself
        // would never end, real lists stay far below this.
        let mut jumps = 0u32;
        self.pending_jump = None;

        let mut index = 0usize;
        while index + 1 < words.len() {
            let data = words[index];
            let header = words[index + 1];
            index += 2;

            let register = (header & 0xFFFF) as usize;
            let mask = (header >> 16) & 0xF;
            let extra = ((header >> 20) & 0xFF) as usize;
            let consecutive = header & 0x8000_0000 != 0;

            // no real PICA register lives anywhere near this index (the whole
            // internal file is 0x300 words), seeing one would mean a desync in
            // the parsing above.
            if register >= self.internal.len() {
                log::debug!(
                    "command list stops at word {}/{}: register 0x{register:04X} is out of range",
                    index - 2,
                    words.len()
                );
                break;
            }

            if extra == 0 && matches!(register, REG_DRAW_ARRAYS | REG_DRAW_ELEMENTS) && self.twin_draw(memory, renderer, register, data, mask, &words, index) {
                continue;
            }
            self.write_internal(memory, renderer, register, data, mask);

            // a burst into one register, uniforms, program words and light
            // tables the most of what a list carries, goes to the units
            // directly
            let offset = register.wrapping_sub(REG_VS_BLOCK);
            let uniforms = matches!(offset, SHADER_UNIFORM_DATA..=SHADER_UNIFORM_DATA_END);
            let program = matches!(offset, SHADER_PROGRAM_DATA..=SHADER_PROGRAM_DATA_END);
            let table = (lighting::REG_TABLE_DATA..=lighting::REG_TABLE_DATA_END).contains(&register);
            if extra > 0 && !consecutive && mask == 0xF && (uniforms || program || table || !ACTS[register]) && self.immediate.vertices.is_empty() {
                let end = (index + extra).min(words.len());
                let burst = &words[index..end];
                if uniforms {
                    self.vertex_shader.upload_float_uniforms(burst);
                } else if program {
                    self.vertex_shader.upload_programs(burst);
                    if self.internal[REG_VS_COM_MODE] & 1 == 0 {
                        self.geometry_shader.upload_programs(burst);
                    }
                } else if table {
                    self.resources.light_tables.write(&mut self.internal, burst);
                }
                if let Some(&last) = burst.last() {
                    self.resources.fragment_state += (FRAGMENT[register] && self.internal[register] != last) as u64;
                    self.internal[register] = last;
                }
                index = end;
                if !extra.is_multiple_of(2) {
                    index += 1;
                }
                index = index.min(words.len());
                continue;
            }

            for i in 0..extra {
                if index >= words.len() {
                    break;
                }
                let value = words[index];
                index += 1;
                let target = if consecutive { register + i + 1 } else { register };
                self.write_internal(memory, renderer, target, value, mask);
            }

            // each command is padded so its total length (the base pair plus
            // extra words) is a multiple of two, an odd extra needs one
            // more word to reach that, an even one is already there.
            if !extra.is_multiple_of(2) {
                index += 1;
            }
            index = index.min(words.len());

            // a jump replaces the list being executed.
            if let Some((address, size)) = self.pending_jump.take() {
                jumps += 1;
                if jumps > 0x10000 {
                    log::warn!("command list jumps more than {jumps} times; stopping");
                    break;
                }
                read_command_buffer(memory, address, size, &mut words);
                self.hash_words(&words);
                hash = hash.map(|hash| fold(hash, &words));
                index = 0;
            }
        }

        self.list = words;
        self.flush_immediate(memory);
        self.command_lists += 1;
        if let (Some(stats), Some(hash)) = (self.list_stats.as_mut(), hash) {
            let draws = self.draw_calls - drawn;
            let again = stats.last.iter().any(|last| last.contains(&hash)) as u64;
            let at = stats.now.len();
            let start = stats.last.iter().any(|last| last.get(at) == Some(&hash) && last[..at] == stats.now[..]) as u64;
            for (count, add) in stats.counts.iter_mut().zip([1, draws, again, again * draws, start * draws]) {
                *count += add;
            }
            stats.now.push(hash);
        }
    }

    /// draws a draw of a stereo pair into the first eye and leaves its twin
    /// out, or lets the other eye catch up before any other draw; true when
    /// the draw needs nothing more.
    fn twin_draw<M: GpuMemory>(&mut self, memory: &mut M, renderer: &mut dyn Renderer, register: usize, data: u32, mask: u32, words: &[u32], index: usize) -> bool {
        if std::mem::take(&mut self.twins.skip) {
            return true;
        }
        #[cfg(feature = "gles")]
        let hardware = self.resources.hardware.is_some();
        #[cfg(not(feature = "gles"))]
        let hardware = false;
        if !hardware || self.twins.off || !self.immediate.vertices.is_empty() {
            return false;
        }
        if self.twins.pair.is_none() && self.twins.fresh.is_empty() {
            self.twins.behind = false;
            return false;
        }
        let here = self.draw_buffers(memory);
        let maybe = match self.twins.pair {
            Some((first, other, _)) => here == first || here == other,
            None => here.iter().all(|&span| self.twins.fresh.iter().any(|&(fill, _)| fill == span)),
        };
        let mut scratch = std::mem::take(&mut self.twins.scratch);
        let ahead = maybe.then(|| self.twin_ahead(memory, words, index, register, &mut scratch)).flatten();
        self.twins.scratch = scratch;
        let pair = ahead.and_then(|next| self.twin_pair(here, next));
        let Some((_, _, first)) = pair else {
            self.twins_settle();
            if self.twins.pair.is_some_and(|(first, other, _)| first.iter().chain(&other).any(|&span| here.iter().any(|&drawn| overlap(span, drawn)))) {
                self.twins.pair = None;
            }
            self.twins.fresh.retain(|&(span, _)| !here.iter().any(|&drawn| overlap(span, drawn)));
            return false;
        };
        let kept = (self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]);
        (self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]) = (first[0], first[1]);
        self.write_internal(memory, renderer, register, data, mask);
        (self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]) = kept;
        (self.twins.skip, self.twins.behind) = (true, true);
        true
    }

    /// the colour and depth buffers the registers name.
    fn draw_buffers<M: GpuMemory>(&self, memory: &M) -> [Span; 2] {
        let r = &self.internal;
        let dimensions = r[REG_FRAMEBUFFER_DIMENSIONS];
        let pixels = (dimensions & 0x7FF) * (((dimensions >> 12) & 0x3FF) + 1);
        let color = ColorFormat::from_color_buffer((r[REG_COLOR_BUFFER_FORMAT] >> 16) & 7).bytes_per_pixel() as u32;
        let depth = match r[REG_DEPTH_BUFFER_FORMAT] & 3 {
            0 => 2,
            2 => 3,
            _ => 4,
        };
        [(memory.translate(r[REG_COLOR_BUFFER_ADDRESS] << 3), pixels * color), (memory.translate(r[REG_DEPTH_BUFFER_ADDRESS] << 3), pixels * depth)]
    }

    /// the buffers the next draw goes to, when the commands up to it change
    /// nothing else: the same draw into other buffers.
    fn twin_ahead<M: GpuMemory>(&self, memory: &M, words: &[u32], mut index: usize, draw: usize, (plain, uniform_words, places): &mut (Vec<(usize, u32)>, Vec<u32>, Vec<u16>)) -> Option<[Span; 2]> {
        let mut buffers = (self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]);
        // what plain registers hold by the next draw, which must be what
        // they hold now, a register set and set back changing nothing; where
        // each is in plain, one past
        places.resize(INTERNAL_REGISTER_WORDS, 0);
        for &(register, _) in plain.iter() {
            places[register] = 0;
        }
        plain.clear();
        uniform_words.clear();
        let mut uniforms: Option<u32> = None;
        let uniform_data = REG_VS_BLOCK + SHADER_UNIFORM_DATA..=REG_VS_BLOCK + SHADER_UNIFORM_DATA_END;
        let same_uniforms = |uniforms: Option<u32>, words: &[u32]| uniforms.is_none_or(|raw| self.vertex_shader.uploads_nothing_new(raw, words));
        while index + 1 < words.len() {
            let header = words[index + 1];
            let (register, mask, extra, consecutive) = ((header & 0xFFFF) as usize, (header >> 16) & 0xF, ((header >> 20) & 0xFF) as usize, header & 0x8000_0000 != 0);
            let values = std::iter::once(words[index]).chain(words[index + 2..(index + 2 + extra).min(words.len())].iter().copied());
            for (i, value) in values.enumerate() {
                let register = if consecutive { register + i } else { register };
                if !uniform_data.contains(&register) && !same_uniforms(uniforms, uniform_words) {
                    return None;
                }
                if !uniform_data.contains(&register) {
                    uniforms = None;
                }
                let bytes = (0..4).filter(|byte| mask & (1 << byte) != 0).fold(0u32, |bytes, byte| bytes | 0xFF << (byte * 8));
                let written = |old: u32| (old & !bytes) | (value & bytes);
                match register {
                    REG_DRAW_ARRAYS | REG_DRAW_ELEMENTS => {
                        let here = self.draw_buffers(memory);
                        let unchanged = plain.iter().all(|&(register, value)| self.internal[register] == value);
                        return (register == draw && unchanged && buffers != (self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]))
                            .then_some([(memory.translate(buffers.0 << 3), here[0].1), (memory.translate(buffers.1 << 3), here[1].1)]);
                    }
                    REG_COLOR_BUFFER_ADDRESS => buffers.0 = written(buffers.0),
                    REG_DEPTH_BUFFER_ADDRESS => buffers.1 = written(buffers.1),
                    // the framebuffer flush and invalidate triggers
                    0x110 | 0x111 => {}
                    _ if register == REG_VS_BLOCK + SHADER_UNIFORM_INDEX => {
                        uniforms = Some(value);
                        uniform_words.clear();
                    }
                    _ if uniform_data.contains(&register) => match uniforms {
                        Some(_) => uniform_words.push(value),
                        None => return None,
                    },
                    _ if register >= INTERNAL_REGISTER_WORDS => return None,
                    // a shader unit's settings written again as they are change
                    // nothing, its uploads always might
                    _ if ACTS[register] => {
                        let block = if register >= REG_VS_BLOCK { REG_VS_BLOCK } else { REG_GS_BLOCK };
                        let in_block = (REG_GS_BLOCK..=REG_GS_BLOCK_END).contains(&register) || (REG_VS_BLOCK..=REG_VS_BLOCK_END).contains(&register);
                        if !in_block || register - block >= SHADER_UNIFORM_INDEX || written(self.internal[register]) != self.internal[register] {
                            return None;
                        }
                    }
                    _ => match places[register] {
                        0 => {
                            plain.push((register, written(self.internal[register])));
                            places[register] = plain.len() as u16;
                        }
                        place => plain[place as usize - 1].1 = written(plain[place as usize - 1].1),
                    },
                }
            }
            index += 2 + extra + extra % 2;
        }
        None
    }

    /// the eyes a draw and its twin go to, the pair already known, or both
    /// eyes' buffers filled alike since anything drew into them.
    fn twin_pair(&mut self, here: [Span; 2], next: [Span; 2]) -> Option<([Span; 2], [Span; 2], [u32; 2])> {
        if let Some((first, other, registers)) = self.twins.pair {
            return ((here, next) == (first, other) || (here, next) == (other, first)).then_some((first, other, registers));
        }
        let filled = |span: Span| self.twins.fresh.iter().find(|&&(fill, _)| fill == span).map(|&(_, value)| value);
        let alike = |a: Span, b: Span| a != b && filled(a).is_some() && filled(a) == filled(b);
        if !(alike(here[0], next[0]) && alike(here[1], next[1])) {
            return None;
        }
        #[cfg(feature = "gles")]
        if !self.resources.hardware.as_ref().is_some_and(|hardware| hardware.can_mirror(here, next)) {
            return None;
        }
        if self.twins.pair.is_none() && !std::mem::replace(&mut self.twins.seen, true) {
            log::info!("switch: stereo twins, the eyes at {:08X} and {:08X} drawn once", here[0].0, next[0].0);
        }
        self.twins.pair = Some((here, next, [self.internal[REG_COLOR_BUFFER_ADDRESS], self.internal[REG_DEPTH_BUFFER_ADDRESS]]));
        self.twins.fresh.retain(|&(span, _)| !here.iter().chain(&next).any(|&eye| overlap(span, eye)));
        self.twins.pair
    }

    /// the other eye takes a copy of the first, the draws it left out.
    fn twins_settle(&mut self) {
        if !std::mem::take(&mut self.twins.behind) {
            return;
        }
        let Some((first, other, _)) = self.twins.pair else { return };
        #[cfg(feature = "gles")]
        if let Some(hardware) = self.resources.hardware.as_mut() {
            if let Err(error) = hardware.mirror(first, other) {
                log::error!("switch: stereo twins off, the other eye could not take a copy, {error}");
                (self.twins.off, self.twins.pair) = (true, None);
            }
        }
        for (addr, size) in other {
            self.resources.textures.wrote(addr, size);
        }
    }

    /// anything but a draw touching memory: the other eye catches up, and a
    /// fill over either eye ends the pair, the next fills may start one.
    fn twins_touch(&mut self, span: Span, fill: Option<u32>) {
        self.twins_settle();
        if let Some(value) = fill {
            if self.twins.pair.is_some_and(|(first, other, _)| first.iter().chain(&other).any(|&eye| overlap(eye, span))) {
                self.twins.pair = None;
            }
            self.twins.fresh.retain(|&(old, _)| !overlap(old, span));
            self.twins.fresh.push((span, value));
            if self.twins.fresh.len() > 16 {
                self.twins.fresh.remove(0);
            }
        }
    }

    /// decodes the programs a draw runs. the geometry unit gets the vertex
    /// shader's uploads too, and decoding hashes a whole program, so it is
    /// left alone while the geometry stage is off.
    fn prepare_shaders(&mut self) {
        self.vertex_shader.prepare();
        if self.internal[REG_GEOSTAGE_CONFIG] & 0x3 == 2 {
            self.geometry_shader.prepare();
        }
    }

    /// folds a command list into the picture's hash, in fast mode, while
    /// bottom screen skipping can still use it. four lanes at once.
    fn hash_words(&mut self, words: &[u32]) {
        if !fast() || !self.skip_bottom || self.both_screens {
            return;
        }
        // a top screen picture's hash goes unused
        if self.drawing && self.screens_drawn == 2 {
            self.unhashed = true;
            return;
        }
        // two words a step
        let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
        let (blocks, rest) = words.as_chunks::<8>();
        let mut lanes = [self.picture_hash, 1, 2, 3];
        for block in blocks {
            for (lane, &[low, high]) in lanes.iter_mut().zip(block.as_chunks::<2>().0) {
                *lane = step(*lane, low as u64 | (high as u64) << 32);
            }
        }
        let hash = lanes.into_iter().fold(0, step);
        self.picture_hash = rest.iter().fold(hash, |hash, &word| step(hash, word as u64));
    }

    /// the screen and the buffer of it a range of memory overlaps most, of
    /// the last few the screens were given, the one given last of those
    /// that tie.
    fn on_screen<M: GpuMemory>(&self, memory: &M, start: u32, length: u32) -> Option<(usize, u32)> {
        self.screens_at(memory, start, length).max_by_key(|&(key, _)| key).map(|(_, found)| found)
    }

    /// the screens' buffers a range reaches, by how much of each.
    fn screens_at<'a, M: GpuMemory>(&'a self, memory: &'a M, start: u32, length: u32) -> impl Iterator<Item = ((u64, usize), (usize, u32))> + use<'a, M> {
        let start = memory.translate(start) as u64;
        let end = start + length as u64;
        self.screen_buffers.iter().enumerate().filter_map(move |(given, &(screen, buffer, _))| {
            let at = memory.translate(buffer) as u64;
            let size = self.framebuffers[screen].stride as u64 * if screen == 0 { 400 } else { 320 };
            let overlap = end.min(at + size).saturating_sub(start.max(at));
            (overlap > 0).then_some(((overlap, given), (screen, buffer)))
        })
    }

    /// something new went to a range, into screens' buffers perhaps.
    pub fn sent<M: GpuMemory>(&mut self, memory: &M, (start, end): (u32, u32)) {
        let reached: Vec<u32> = self.screens_at(memory, start, end.saturating_sub(start)).map(|(_, (_, buffer))| buffer).collect();
        if !reached.is_empty() {
            self.pictures += 1;
            self.sent.retain(|(buffer, _)| !reached.contains(buffer) && self.screen_buffers.iter().any(|(_, given, _)| given == buffer));
            self.sent.extend(reached.into_iter().map(|buffer| (buffer, self.pictures)));
        }
    }

    /// what the screens show, the buffer and what went there last. a picture
    /// in a buffer not shown yet is nothing new.
    pub fn showing<M: GpuMemory>(&self, memory: &mut M) -> [(u32, u64); 2] {
        [0, 1].map(|screen| {
            let shown = self.shown_address(screen);
            let last = self.sent.iter().find(|&&(buffer, _)| buffer == shown).map(|&(_, last)| last);
            (shown, last.unwrap_or_else(|| self.painted(memory, screen, shown)))
        })
    }

    /// Records a non-black panel presentation and returns true only when at
    /// least one screen actually advanced to a newer picture (strictly higher
    /// GPU `sent` sequence, or changed CPU-painted address/hash). Prevents
    /// double-buffer ping-ponging back to an older frame from inflating FPS.
    pub fn note_presented(&mut self, state: [(u32, u64); 2], prev: Option<[(u32, u64); 2]>) -> [bool; 2] {
        let mut advanced = [false; 2];
        for screen in 0..2 {
            let (addr, _) = state[screen];
            if addr == 0 {
                continue;
            }
            if let Some(&(_, seq)) = self.sent.iter().find(|&&(buffer, _)| buffer == addr) {
                if seq > self.presented_max[screen] {
                    self.presented_max[screen] = seq;
                    advanced[screen] = true;
                }
            } else if prev.is_none_or(|p| p[screen] != state[screen]) {
                advanced[screen] = true;
            }
        }
        advanced
    }

    /// a hash of a screen the CPU paints itself, a boot logo, as nothing
    /// tells when it does.
    fn painted<M: GpuMemory>(&self, memory: &mut M, screen: usize, shown: u32) -> u64 {
        let size = self.framebuffers[screen].stride * if screen == 0 { 400 } else { 320 };
        let at = memory.translate(shown);
        let bytes = if shown == 0 { None } else { memory.slice(at, size as usize) };
        bytes.map_or(0, |bytes| bytes.as_chunks::<8>().0.iter().fold(0u64, |hash, &word| (hash.rotate_left(5) ^ u64::from_le_bytes(word)).wrapping_mul(0x517C_C1B7_2722_0A95)))
    }

    /// a frame of the title's begins, skipped when the frontend is behind, or
    /// when the panel will not show it and the title made a top picture in each
    /// of the two frames before. one making 30 a second may send them in parts.
    pub fn next_frame(&mut self, behind: bool, unshown: bool, most: u32) {
        let shown = self.framebuffers[0].address_left();
        self.top_sent_before = [self.top_sent_before[1], self.top_sent && shown != self.top_shown];
        self.top_shown = shown;
        self.top_sent = false;
        self.skip_draws = behind || (unshown && self.top_sent_before == [true, true]);
        self.keep_bottom = !behind;
        self.most_skipped = most;
        self.frame_skipped = [None; 3];
    }

    /// whether the buffers taken for the right eye's own have held up. Naruto
    /// Powerful Shippuden and Azure Striker Gunvolt keep missing.
    fn right_eye_known(&self) -> bool {
        !self.right_eye_wrong && self.right_eye_missed < 3
    }

    fn right_eye_off(&mut self, why: &str) {
        if self.right_eye_wrong {
            return;
        }
        // still paused it skipped nothing: Shantae and Mario Party missed
        // thrice in a second at a scene change and drew both eyes from then on
        if self.right_eye_seen < self.right_eye_wait {
            (self.right_eye_seen, self.right_eye_candidate) = (0, false);
            self.right_eye_missed = self.right_eye_missed.saturating_add(1);
            if self.right_eye_missed == 3 {
                log::info!("right eye's copies kept, {why}");
            }
            return;
        }
        let run = self.right_eye_seen - self.right_eye_wait;
        self.right_eye_short = if run < 56 { self.right_eye_short + 1 } else { 0 };
        // each miss is a picture lost: Cave Story 3D missed 31 times in a
        // session, seldom enough to go on
        self.right_eye_wait = if run < 3600 { (self.right_eye_wait * 2).min(1 << 14) } else { 4 };
        if self.right_eye_short < 3 {
            log::info!("right eye skipping paused after {} pictures, {why}", self.right_eye_seen);
            (self.right_eye_seen, self.right_eye_candidate) = (0, false);
        } else {
            log::info!("switch: right eye skipping off, {why}");
            (self.right_eye_wrong, self.right_eye_candidate) = (true, false);
        }
    }

    /// whether the frame being drawn is skipped, decided at its first draw.
    fn skips<M: GpuMemory>(&mut self, memory: &mut M) -> bool {
        let height = (raster::read_float24(&self.internal, registers::REG_VIEWPORT_HEIGHT) * 2.0).round();
        let screen = if height == 320.0 { 1 } else if height == 400.0 { 2 } else { 0 };
        if screen == 2 && self.bottom_held {
            log::info!("switch: bottom screen skipping back on");
            self.bottom_held = false;
        }
        if !self.drawing {
            self.drawing = true;
            // a picture is drawn after the most the frontend skips in a row,
            // whichever of its frames it starts in: a title making one every
            // other frame started each in a skipped one, Pokémon Moon on an
            // H700 showing one picture from then on
            let spoiled = screen != 0 && self.spoiled[screen as usize % 2];
            if spoiled {
                (self.frame_skipped[screen as usize], self.pictures_skipped[screen as usize]) = (Some(false), 0);
            }
            let skip_draws = self.frame_skipped[screen as usize].unwrap_or_else(|| {
                let skip = self.skip_draws && !(screen == 1 && self.keep_bottom) && self.pictures_skipped[screen as usize] < self.most_skipped.max(1);
                self.pictures_skipped[screen as usize] = if skip { self.pictures_skipped[screen as usize] + 1 } else { 0 };
                self.frame_skipped[screen as usize] = Some(skip);
                skip
            });
            if skip_draws {
                self.skipped_at = self.transfers;
            }
            (self.screens_drawn, self.skipping_frame) = (screen, skip_draws);
            let target = self.internal[REG_COLOR_BUFFER_ADDRESS] << 3;
            self.right_eye_candidate = screen == 2 && self.stereo && !self.right_eye_wrong && self.left_eye == Some(target);
            let right_eye = self.right_eye_candidate && fast() && self.skip_right_eye && self.right_eye_seen >= self.right_eye_wait;
            if screen == 2 {
                self.left_eye = None;
            }
            self.period_target = target;
            let dimensions = self.internal[REG_FRAMEBUFFER_DIMENSIONS];
            let drawn = memory.translate(target);
            let drawn = (drawn, drawn.saturating_add((dimensions & 0x7FF) * (((dimensions >> 12) & 0x3FF) + 1) * 4));
            self.skipped_bottom = screen == 1 && self.bottom_from.is_some_and(|(start, end)| drawn.0 < end && start < drawn.1) && self.skips_bottom() && !spoiled;
            self.skipping = skip_draws || right_eye || self.skipped_bottom;
            self.skipped_targets.clear();
            for (start, end, value, width) in std::mem::take(&mut self.held_fills) {
                // not over a picture shown since
                if !self.skipping && !self.fresh.iter().flatten().any(|fresh| (start..end).contains(fresh)) {
                    self.fill(memory, start, end, value, width);
                }
            }
        } else if self.screens_drawn | screen != self.screens_drawn {
            if self.screens_drawn == 0 && screen == 2 {
                self.period_target = self.internal[REG_COLOR_BUFFER_ADDRESS] << 3;
            }
            self.screens_drawn |= screen;
            if self.screens_drawn == 3 {
                if self.right_eye_candidate {
                    self.right_eye_off("a picture taken for the right eye's drew the bottom screen too");
                }
                if !self.both_screens {
                    log::info!("switch: bottom screen skipping off, the title drew both screens between two transfers");
                }
                self.both_screens = true;
                self.skipped_bottom = false;
                if self.skipping && !self.skipping_frame {
                    self.skipping = false;
                    self.skipped_targets.clear();
                }
            }
        }
        if self.skipping {
            let dimensions = self.internal[REG_FRAMEBUFFER_DIMENSIONS];
            let bytes = match ColorFormat::from_color_buffer((self.internal[REG_COLOR_BUFFER_FORMAT] >> 16) & 7) {
                ColorFormat::Rgba8 => 4,
                ColorFormat::Rgb8 => 3,
                _ => 2,
            };
            let start = self.internal[REG_COLOR_BUFFER_ADDRESS] << 3;
            let target = (start, start + (dimensions & 0x7FF) * (((dimensions >> 12) & 0x3FF) + 1) * bytes);
            if !self.skipped_targets.contains(&target) {
                self.skipped_targets.push(target);
            }
        }
        self.skipping
    }

    /// in fast mode the bottom screen is drawn every other picture while it
    /// changes, every third while the frontend skips pictures, and one in six
    /// while it stands still. none is skipped before the title hands it a
    /// picture by display transfer, nor for a title drawing both screens
    /// between transfers.
    fn skips_bottom(&mut self) -> bool {
        if !fast() || !self.skip_bottom || self.bottom_shown.is_none() || self.both_screens || self.bottom_held {
            return false;
        }
        let first = std::mem::replace(&mut self.bottom_first, self.picture_hash) == self.picture_hash;
        if first && self.bottom_hashes[0] == self.bottom_hashes[1] {
            self.bottom_skipped < 5
        } else {
            let behind = self.transfers.saturating_sub(self.skipped_at) < 90;
            // on a panel of its own, as the RG DS's, every change shows
            #[cfg(feature = "gles")]
            let full_rate = self.bottom_full_rate || raster::gles::second_window();
            #[cfg(not(feature = "gles"))]
            let full_rate = self.bottom_full_rate;
            self.bottom_skipped < if full_rate { 0 } else if behind { 2 } else { 1 }
        }
    }

    /// the address of the buffer a screen shows, for the bottom one in fast
    /// mode the one drawn last.
    pub fn shown_address(&self, screen: usize) -> u32 {
        let config = &self.framebuffers[screen];
        let shown = match self.bottom_shown {
            Some(shown) if screen == 1 && self.skip_bottom && !self.both_screens && [config.address_a_left, config.address_b_left].contains(&shown) => shown,
            _ => config.address_left(),
        };
        match self.fresh[screen] {
            Some(fresh) if self.stale[screen].contains(&shown) => fresh,
            _ => shown,
        }
    }

    /// a draw the command list asked for, kept out of the register write
    /// path that runs for every word.
    #[inline(never)]
    fn draw<M: GpuMemory>(&mut self, memory: &mut M, renderer: &mut dyn Renderer, indexed: bool) {
        self.draw_calls += 1;
        renderer.draw(DrawCall {
            indexed,
            registers: &self.internal,
        });
        self.prepare_shaders();
        let blended = match self.mid.as_mut() {
            Some(mid) => mid.uniforms(raster::draw_key(&self.internal, &self.vertex_shader, indexed), &self.vertex_shader.float_uniforms),
            None => None,
        };
        let own = blended.map(|blended| std::mem::replace(&mut self.vertex_shader.float_uniforms, blended));
        let vertices = raster::draw(
            &self.internal,
            &self.vertex_shader,
            &self.geometry_shader,
            &self.fixed_attributes,
            memory,
            &mut self.resources,
            indexed,
        );
        if let Some(own) = own {
            self.vertex_shader.float_uniforms = own;
        }
        self.vertices_drawn += vertices as u64;
    }

    /// draws any immediate-mode vertices still waiting.
    #[inline(never)]
    fn flush_immediate<M: GpuMemory>(&mut self, memory: &mut M) {
        if self.immediate.vertices.is_empty() {
            return;
        }
        let vertices = std::mem::take(&mut self.immediate.vertices);
        self.draw_calls += 1;
        if self.skips(memory) {
            return;
        }
        self.vertices_drawn += vertices.len() as u64;
        self.prepare_shaders();
        raster::draw_immediate(
            &self.internal,
            &self.vertex_shader,
            &self.geometry_shader,
            memory,
            &mut self.resources,
            &vertices,
        );
    }

    #[inline(always)]
    fn write_internal<M: GpuMemory>(
        &mut self,
        memory: &mut M,
        renderer: &mut dyn Renderer,
        register: usize,
        value: u32,
        mask: u32,
    ) {
        if register >= self.internal.len() {
            return;
        }

        // immediate-mode vertices are drawn with the state they were sent
        // under, so anything else touching a register draws them first.
        if !self.immediate.vertices.is_empty() && !(REG_FIXED_ATTRIBUTE_DATA..=REG_FIXED_ATTRIBUTE_DATA_END).contains(&register) {
            self.flush_immediate(memory);
        }

        // the mask selects which bytes of the register the write touches, a set
        // bit writes that byte.
        const BYTES: [u32; 16] = {
            let mut masks = [0u32; 16];
            let mut mask = 0;
            while mask < 16 {
                let mut byte = 0;
                while byte < 4 {
                    if mask & (1 << byte) != 0 {
                        masks[mask] |= 0xFF << (byte * 8);
                    }
                    byte += 1;
                }
                mask += 1;
            }
            masks
        };
        let write_mask = BYTES[(mask & 0xF) as usize];
        let old = self.internal[register];
        let new = (old & !write_mask) | (value & write_mask);
        self.internal[register] = new;
        self.resources.fragment_state += (new != old && FRAGMENT[register]) as u64;
        if ACTS[register] {
            // the vertex shader's registers, written the most, away from
            // act's long prologue
            match register.wrapping_sub(REG_VS_BLOCK) {
                offset @ 0..=VS_BLOCK_LAST => self.configure_vertex_shader(offset, new),
                _ => self.act(memory, renderer, register, new),
            }
        }
    }

    #[inline(never)]
    fn configure_vertex_shader(&mut self, offset: usize, new: u32) {
        configure_shader(&mut self.vertex_shader, offset, new);
        // the geometry shader unit takes the vertex shader's program
        // and descriptors as well, unless the title configures it on
        // its own.
        let program = matches!(
            offset,
            SHADER_PROGRAM_INDEX..=SHADER_PROGRAM_DATA_END
                | SHADER_DESCRIPTOR_INDEX..=SHADER_DESCRIPTOR_DATA_END
        );
        if program && self.internal[REG_VS_COM_MODE] & 1 == 0 {
            configure_shader(&mut self.geometry_shader, offset, new);
        }
    }

    #[inline(never)]
    fn act<M: GpuMemory>(&mut self, memory: &mut M, renderer: &mut dyn Renderer, register: usize, new: u32) {
        match register {
            REG_DRAW_ARRAYS | REG_DRAW_ELEMENTS if self.skips(memory) => {
                self.draw_calls += 1;
            }
            REG_DRAW_ARRAYS | REG_DRAW_ELEMENTS => self.draw(memory, renderer, register == REG_DRAW_ELEMENTS),

            REG_CMDBUF_JUMP0 | REG_CMDBUF_JUMP1 => {
                // every 3D model lives behind one of these jumps. spent way too long
                // wondering why the professor wasn't there, fml
                let channel = register - REG_CMDBUF_JUMP0;
                let size = (self.internal[REG_CMDBUF_SIZE0 + channel] & 0x1F_FFFF) * 8;
                let address = (self.internal[REG_CMDBUF_ADDR0 + channel] & 0x1FFF_FFFF) * 8;
                self.pending_jump = Some((address, size));
            }

            REG_FIXED_ATTRIBUTE_INDEX => {
                self.fixed_attribute_words = 0;
                self.immediate.next_attribute = 0;
            }
            REG_FIXED_ATTRIBUTE_DATA..=REG_FIXED_ATTRIBUTE_DATA_END => {
                self.fixed_attribute_staging[self.fixed_attribute_words] = new;
                self.fixed_attribute_words += 1;
                if self.fixed_attribute_words == 3 {
                    self.fixed_attribute_words = 0;
                    // packed like float uniforms, four 24-bit floats in
                    // three words, w first.
                    let [a, b, c] = self.fixed_attribute_staging;
                    let attribute = [
                        shader::isa::decode_float24(c & 0x00FF_FFFF),
                        shader::isa::decode_float24(((b & 0xFFFF) << 8) | (c >> 24)),
                        shader::isa::decode_float24(((a & 0xFF) << 16) | (b >> 16)),
                        shader::isa::decode_float24(a >> 8),
                    ];
                    let index = (self.internal[REG_FIXED_ATTRIBUTE_INDEX] & 0xF) as usize;
                    if index < 15 {
                        self.fixed_attributes[index] = attribute;
                        // the index moves on so consecutive attributes can
                        // be set in one burst.
                        self.internal[REG_FIXED_ATTRIBUTE_INDEX] =
                            (self.internal[REG_FIXED_ATTRIBUTE_INDEX] & !0xF) | (index as u32 + 1);
                    } else {
                        // immediate mode, attributes arrive in order, and
                        // the last one completes a vertex.
                        let immediate = &mut self.immediate;
                        immediate.attributes[immediate.next_attribute] = attribute;
                        let last = (self.internal[REG_VS_ATTRIBUTE_COUNT] & 0xF) as usize;
                        if immediate.next_attribute < last {
                            immediate.next_attribute += 1;
                        } else {
                            immediate.next_attribute = 0;
                            immediate.vertices.push(immediate.attributes);
                        }
                    }
                }
            }

            lighting::REG_TABLE_DATA..=lighting::REG_TABLE_DATA_END => {
                self.resources.light_tables.write(&mut self.internal, &[new]);
            }
            proctex::REG_TABLE_DATA..=proctex::REG_TABLE_DATA_END => {
                self.resources.proctex_tables.write(&mut self.internal, new);
            }
            fog::REG_TABLE_DATA..=fog::REG_TABLE_DATA_END => {
                self.resources.fog_table.write(&mut self.internal, new);
            }
            REG_GS_BLOCK..=REG_GS_BLOCK_END => {
                configure_shader(&mut self.geometry_shader, register - REG_GS_BLOCK, new);
            }
            _ => {}
        }
    }
}

/// the registers the fragment stages' words come from, but for where the
/// textures are, how big and in what format, which the words don't hold.
const FRAGMENT: [bool; 0x300] = {
    let mut fragment = [false; 0x300];
    let mut register = 0x040;
    while register < 0x200 {
        fragment[register] = !matches!(register, 0x082 | 0x085..=0x08A | 0x08C..=0x08E | 0x092 | 0x095..=0x096 | 0x09A | 0x09D..=0x09E);
        register += 1;
    }
    fragment
};

/// reads a command buffer as words.
fn read_command_buffer<M: GpuMemory>(memory: &mut M, paddr: u32, size: u32, words: &mut Vec<u32>) {
    let addr = memory.translate(paddr);
    words.clear();
    words.resize(size as usize / 4, 0);
    // SAFETY: the words' own bytes
    let bytes = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), words.len() * 4) };
    match memory.slice(addr, bytes.len()) {
        Some(found) => bytes.copy_from_slice(found),
        None => memory.read(addr, bytes),
    }
    for word in words.iter_mut() {
        *word = u32::from_le(*word);
    }
}

const REG_GS_BLOCK_END: usize = REG_GS_BLOCK + SHADER_BLOCK_SIZE - 1;
const REG_VS_BLOCK_END: usize = REG_VS_BLOCK + SHADER_BLOCK_SIZE - 1;

/// the registers a write does more to than store, as act matches them.
const ACTS: [bool; INTERNAL_REGISTER_WORDS] = {
    let mut acts = [false; INTERNAL_REGISTER_WORDS];
    let ranges = [
        (REG_DRAW_ARRAYS, REG_DRAW_ELEMENTS),
        (REG_CMDBUF_JUMP0, REG_CMDBUF_JUMP1),
        (REG_FIXED_ATTRIBUTE_INDEX, REG_FIXED_ATTRIBUTE_DATA_END),
        (lighting::REG_TABLE_DATA, lighting::REG_TABLE_DATA_END),
        (proctex::REG_TABLE_DATA, proctex::REG_TABLE_DATA_END),
        (fog::REG_TABLE_DATA, fog::REG_TABLE_DATA_END),
        (REG_GS_BLOCK, REG_GS_BLOCK_END),
        (REG_VS_BLOCK, REG_VS_BLOCK_END),
    ];
    let mut at = 0;
    while at < ranges.len() {
        let mut register = ranges[at].0;
        while register <= ranges[at].1 {
            acts[register] = true;
            register += 1;
        }
        at += 1;
    }
    acts
};

const VS_BLOCK_LAST: usize = REG_VS_BLOCK_END - REG_VS_BLOCK;

/// applies a write to one of a shader unit's configuration registers.
fn configure_shader(unit: &mut shader::ShaderUnit, offset: usize, value: u32) {
    match offset {
        SHADER_BOOL_UNIFORMS => unit.bool_uniforms = (value & 0xFFFF) as u16,
        SHADER_INT_UNIFORMS..=SHADER_INT_UNIFORMS_END => {
            unit.int_uniforms[offset - SHADER_INT_UNIFORMS] = value.to_le_bytes();
        }
        SHADER_ENTRY_POINT => unit.entry_point = value & (shader::PROGRAM_SIZE as u32 - 1),
        SHADER_UNIFORM_INDEX => unit.set_float_uniform_index(value),
        SHADER_UNIFORM_DATA..=SHADER_UNIFORM_DATA_END => unit.upload_float_uniform(value),
        SHADER_PROGRAM_INDEX => {
            unit.set_program_offset(value as usize & (shader::PROGRAM_SIZE - 1));
        }
        SHADER_PROGRAM_DATA..=SHADER_PROGRAM_DATA_END => unit.upload_program(value),
        SHADER_DESCRIPTOR_INDEX => {
            unit.set_descriptor_offset(value as usize & (shader::DESCRIPTOR_SIZE - 1));
        }
        SHADER_DESCRIPTOR_DATA..=SHADER_DESCRIPTOR_DATA_END => unit.upload_descriptor(value),
        _ => {}
    }
}

#[inline]
fn morton(x: u32, y: u32, width: u32, bytes_per_pixel: usize) -> usize {
    format::morton_offset(x, y, width, bytes_per_pixel as u32) as usize
}

/// converts a GSP register offset to an index into our external register file.
fn external_index(gsp_offset: u32) -> Option<usize> {
    // GSP offsets are relative to 0x1EB00000, but the GPU's registers start at
    // 0x1EF00000, so the first 0x400000 bytes are other hardware.
    let byte_offset = gsp_offset.checked_sub(0x0040_0000)?;
    Some(byte_offset as usize / 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// guest memory as one flat block starting at address zero.
    struct FlatMemory(Vec<u8>);

    impl GpuMemory for FlatMemory {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            let start = addr as usize;
            out.copy_from_slice(&self.0[start..start + out.len()]);
        }

        fn write(&mut self, addr: u32, data: &[u8]) {
            let start = addr as usize;
            self.0[start..start + data.len()].copy_from_slice(data);
        }
    }

    #[test]
    fn a_texture_copy_runs_on_across_lines_of_other_widths() {
        let mut memory = FlatMemory((0..0x4000).map(|i| (i % 251) as u8).collect());
        let mut gpu = Gpu::new();
        // lines of 0x20 bytes into one line of 0x80, then the other way with
        // a gap of 0x10 after each line written
        gpu.texture_copy(&mut memory, 0x0000, 0x1000, 0x80, 0x2, 0x8);
        assert_eq!(memory.0[0x1000..0x1080], memory.0[0x0000..0x0080]);
        assert!(memory.0[0x1080..0x2000].iter().zip(0x1080..).all(|(&b, i)| b == (i % 251) as u8), "nothing written past the copy");
        gpu.texture_copy(&mut memory, 0x2000, 0x3000, 0x40, 0x4, 0x0001_0001);
        assert_eq!(memory.0[0x3000..0x3010], memory.0[0x2000..0x2010]);
        assert_eq!(memory.0[0x3020..0x3030], memory.0[0x2010..0x2020]);
        assert_eq!(memory.0[0x3040..0x3050], memory.0[0x2020..0x2030]);
    }

    /// the inverse of [shader::isa::decode_float24], for normal values.
    fn float24(value: f32) -> u32 {
        if value == 0.0 {
            return 0;
        }
        let bits = value.to_bits();
        let sign = bits >> 31;
        let exponent = ((bits >> 23) & 0xFF) + 63 - 127;
        (sign << 23) | (exponent << 16) | ((bits >> 7) & 0xFFFF)
    }

    /// packs a vector the way the fixed attribute registers take it.
    fn pack(v: [f32; 4]) -> [u32; 3] {
        let [x, y, z, w] = v.map(float24);
        [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x]
    }

    const COLOR_BUFFER: u32 = 0x1000;

    /// A GPU set up to draw an 8x8 RGBA8 target with a shader that passes
    /// v0 through as the position and v1 as the color.
    fn gpu_for_immediate_draws(memory: &mut FlatMemory, renderer: &mut SoftwareRenderer) -> Gpu {
        let mut gpu = Gpu::new();
        let mov = 0x13 << 26;
        gpu.vertex_shader.program[..3]
            .copy_from_slice(&[mov, mov | (1 << 21) | (1 << 12), 0x22 << 26]);
        gpu.vertex_shader.descriptors[0] = 0xF | (0b00_01_10_11 << 5) | (0b00_01_10_11 << 14);

        let mut write = |register: usize, value: u32| {
            gpu.write_internal(memory, renderer, register, value, 0xF)
        };
        write(REG_SHADER_OUTPUT_TOTAL, 2);
        write(REG_SHADER_OUTPUT_MAP, 0x0302_0100); // o0 = position
        write(REG_SHADER_OUTPUT_MAP + 1, 0x0B0A_0908); // o1 = color
        write(REG_VS_INPUT_REGISTER_MAP_LOW, 0x10); // attribute n -> vn
        write(REG_VS_ATTRIBUTE_COUNT, 1); // two attributes per vertex
        write(REG_VIEWPORT_WIDTH, float24(4.0));
        write(REG_VIEWPORT_HEIGHT, float24(4.0));
        write(REG_COLOR_BUFFER_ADDRESS, COLOR_BUFFER >> 3);
        write(REG_FRAMEBUFFER_DIMENSIONS, 8 | (7 << 12) | 1 << 24);
        // color writes allowed, all four channels.
        write(REG_COLOR_BUFFER_WRITE, 0xF);
        write(REG_DEPTH_COLOR_MASK, 0xF << 8);
        write(REG_LOGIC_OP, 3);
        gpu
    }

    fn send_vertex(gpu: &mut Gpu, memory: &mut FlatMemory, renderer: &mut SoftwareRenderer, attributes: &[[f32; 4]]) {
        for attribute in attributes {
            for (i, word) in pack(*attribute).into_iter().enumerate() {
                gpu.write_internal(memory, renderer, REG_FIXED_ATTRIBUTE_DATA + i, word, 0xF);
            }
        }
    }

    #[test]
    fn immediate_mode_vertices_are_drawn() {
        let mut memory = FlatMemory(vec![0; 0x2000]);
        let mut renderer = SoftwareRenderer::default();
        let mut gpu = gpu_for_immediate_draws(&mut memory, &mut renderer);

        gpu.write_internal(&mut memory, &mut renderer, REG_FIXED_ATTRIBUTE_INDEX, 0xF, 0xF);
        let red = [1.0, 0.0, 0.0, 1.0];
        // one triangle big enough to cover the whole target.
        for position in [[-1.0, -1.0, 0.0, 1.0], [3.0, -1.0, 0.0, 1.0], [-1.0, 3.0, 0.0, 1.0]] {
            send_vertex(&mut gpu, &mut memory, &mut renderer, &[position, red]);
        }
        assert_eq!(gpu.draw_calls, 0, "nothing is drawn until the state moves on");

        // leaving immediate mode is an ordinary register write.
        gpu.write_internal(&mut memory, &mut renderer, 0x245, 1, 0xF);
        assert_eq!(gpu.draw_calls, 1);
        assert_eq!(gpu.vertices_drawn, 3);
        for pixel in memory.0[COLOR_BUFFER as usize..][..8 * 8 * 4].chunks(4) {
            assert_eq!(ColorFormat::Rgba8.decode(pixel), [255, 0, 0, 255]);
        }
    }

    #[test]
    fn fixed_attributes_below_fifteen_are_defaults_not_vertices() {
        let mut memory = FlatMemory(vec![0; 0x2000]);
        let mut renderer = SoftwareRenderer::default();
        let mut gpu = gpu_for_immediate_draws(&mut memory, &mut renderer);

        gpu.write_internal(&mut memory, &mut renderer, REG_FIXED_ATTRIBUTE_INDEX, 2, 0xF);
        send_vertex(&mut gpu, &mut memory, &mut renderer, &[[0.5, 0.25, 0.0, 1.0]]);
        assert_eq!(gpu.fixed_attributes[2], [0.5, 0.25, 0.0, 1.0]);
        // the index moves on to the next attribute.
        assert_eq!(gpu.internal[REG_FIXED_ATTRIBUTE_INDEX] & 0xF, 3);
        gpu.write_internal(&mut memory, &mut renderer, 0x245, 1, 0xF);
        assert_eq!(gpu.draw_calls, 0);
    }

    /// a point goes in, the geometry shader emits a triangle covering the
    /// whole target from it, the way particle systems expand their points.
    #[test]
    fn a_geometry_shader_expands_a_point() {
        let mut memory = FlatMemory(vec![0; 0x2000]);
        let mut renderer = SoftwareRenderer::default();
        let mut gpu = gpu_for_immediate_draws(&mut memory, &mut renderer);

        let mov = |dest: u32, source: u32| (0x13 << 26) | (dest << 21) | (source << 12);
        let setemit = |slot: u32, primitive: bool| (0x2B << 26) | (slot << 24) | ((primitive as u32) << 23);
        let emit = 0x2A << 26;
        let program = [
            setemit(0, false),
            mov(0, 0x20), // o0 = c0
            mov(1, 1),    // o1 = v1, the point's color
            emit,
            setemit(1, false),
            mov(0, 0x21),
            emit,
            setemit(2, true),
            mov(0, 0x22),
            emit,
            0x22 << 26,
        ];
        gpu.geometry_shader.program[..program.len()].copy_from_slice(&program);
        gpu.geometry_shader.descriptors[0] = 0xF | (0b00_01_10_11 << 5) | (0b00_01_10_11 << 14);
        gpu.geometry_shader.float_uniforms[0] = [-1.0, -1.0, 0.0, 1.0];
        gpu.geometry_shader.float_uniforms[1] = [3.0, -1.0, 0.0, 1.0];
        gpu.geometry_shader.float_uniforms[2] = [-1.0, 3.0, 0.0, 1.0];

        let mut write = |register: usize, value: u32| {
            gpu.write_internal(&mut memory, &mut renderer, register, value, 0xF)
        };
        write(REG_GEOSTAGE_CONFIG, 2);
        write(REG_VS_COM_MODE, 1);
        write(REG_VS_OUTPUT_TOTAL, 1); // two attributes per vertex
        write(REG_GS_BLOCK + SHADER_INPUT_CONFIG, 1); // one vertex per invocation
        write(REG_GS_BLOCK + SHADER_INPUT_MAP_LOW, 0x10);
        write(REG_PRIMITIVE_CONFIG, 3 << 8);
        write(REG_FIXED_ATTRIBUTE_INDEX, 0xF);

        let green = [0.0, 1.0, 0.0, 1.0];
        send_vertex(&mut gpu, &mut memory, &mut renderer, &[[0.0, 0.0, 0.0, 1.0], green]);
        gpu.write_internal(&mut memory, &mut renderer, 0x245, 1, 0xF);

        for pixel in memory.0[COLOR_BUFFER as usize..][..8 * 8 * 4].chunks(4) {
            assert_eq!(ColorFormat::Rgba8.decode(pixel), [0, 255, 0, 255]);
        }
    }

    /// unless the geometry unit is configured separately, it runs the same
    /// program the vertex shader was given.
    #[test]
    fn the_geometry_unit_mirrors_the_vertex_program_by_default() {
        let mut memory = FlatMemory(vec![0; 0x100]);
        let mut renderer = SoftwareRenderer::default();
        let mut gpu = Gpu::new();
        let mut write = |register: usize, value: u32| {
            gpu.write_internal(&mut memory, &mut renderer, register, value, 0xF)
        };
        write(REG_VS_BLOCK + SHADER_PROGRAM_INDEX, 0);
        write(REG_VS_BLOCK + SHADER_PROGRAM_DATA, 0x1234_5678);
        write(REG_VS_COM_MODE, 1);
        write(REG_VS_BLOCK + SHADER_PROGRAM_DATA, 0x9ABC_DEF0);
        assert_eq!(gpu.vertex_shader.program[..2], [0x1234_5678, 0x9ABC_DEF0]);
        assert_eq!(gpu.geometry_shader.program[..2], [0x1234_5678, 0]);
    }

    /// one register write, as a command list encodes it.
    fn command(register: usize, value: u32) -> [u32; 2] {
        [value, register as u32 | (0xF << 16)]
    }

    /// the main list jumps into a sub-buffer through channel 0, and the
    /// sub-buffer jumps back to the rest of the main list through
    /// channel 1, commands on both sides of the jump run.
    #[test]
    fn command_buffers_jump_into_each_other() {
        const MAIN: u32 = 0x100;
        const RETURN: u32 = 0x140;
        const SUB: u32 = 0x200;
        let mut memory = FlatMemory(vec![0; 0x400]);
        let mut write_words = |address: u32, words: &[u32]| {
            for (i, word) in words.iter().enumerate() {
                let at = address as usize + i * 4;
                memory.0[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        };
        let main: Vec<u32> = [
            command(REG_CMDBUF_ADDR0, SUB >> 3),
            command(REG_CMDBUF_SIZE0, 32 >> 3),
            command(REG_CMDBUF_ADDR0 + 1, RETURN >> 3),
            command(REG_CMDBUF_SIZE0 + 1, 8 >> 3),
            command(REG_CMDBUF_JUMP0, 1),
            // never reached, the jump leaves this list for good.
            command(0x0101, 0xDEAD),
        ]
        .concat();
        write_words(MAIN, &main);
        write_words(RETURN, &command(0x0102, 0x2222));
        let sub: Vec<u32> = [
            command(0x0100, 0x1111),
            command(REG_CMDBUF_JUMP1, 1),
            [0, 0],
            [0, 0],
        ]
        .concat();
        write_words(SUB, &sub);

        let mut gpu = Gpu::new();
        let mut renderer = SoftwareRenderer::default();
        gpu.process_command_list(&mut memory, &mut renderer, MAIN, main.len() as u32 * 4);
        assert_eq!(gpu.internal[0x0100], 0x1111, "the sub-buffer ran");
        assert_eq!(gpu.internal[0x0102], 0x2222, "the jump back ran");
        assert_eq!(gpu.internal[0x0101], 0, "a jump does not return");
    }

    #[test]
    fn a_downscaled_picture_does_not_reach_the_next_buffer() {
        for (scale, width, height) in [(0, 240, 400), (1, 480, 400), (2, 480, 800)] {
            let mut gpu = Gpu::new();
            let mut memory = FlatMemory(Vec::new());
            let start = 0x1000;
            let next = start + 240 * 400 * 3;
            gpu.framebuffers[0].stride = 240 * 3;
            gpu.screen_buffers = vec![(0, start, 0), (0, next, 0)];
            gpu.skipping = true;
            let dimensions = width | (height << 16);
            gpu.display_transfer(&mut memory, 0, start, dimensions, dimensions, (scale << 24) | (1 << 12));
            assert_eq!(gpu.stale[0], [start], "scale {scale}");
        }
    }

    #[test]
    fn a_downscaling_transfer_averages_each_block() {
        let mut memory = FlatMemory(vec![0; 0x200]);
        let reds = [[0u8, 100, 200, 0], [100, 0, 0, 200]];
        for (y, row) in reds.iter().enumerate() {
            for (x, red) in row.iter().enumerate() {
                let at = 0x100 + (y * 4 + x) * 4;
                ColorFormat::Rgba8.encode([*red, 0, 0, 255], &mut memory.0[at..at + 4]);
            }
        }
        let mut gpu = Gpu::new();
        // linear in and out, RGBA8, 2x2 downscale, the output's size counts
        // input pixels
        let flags = (1 << 1) | (1 << 5) | (2 << 24);
        gpu.display_transfer(&mut memory, 0x100, 0x180, 4 | (2 << 16), 4 | (2 << 16), flags);
        let red_at = |i: usize| ColorFormat::Rgba8.decode(&memory.0[0x180 + i * 4..0x184 + i * 4])[0];
        assert_eq!([red_at(0), red_at(1)], [50, 100]);
    }

    #[test]
    fn a_pixel_decoded_and_encoded_again_is_the_same_bytes() {
        for format in [ColorFormat::Rgb565, ColorFormat::Rgb5A1, ColorFormat::Rgba4] {
            for pixel in 0..=u16::MAX {
                let mut bytes = [0; 2];
                format.encode(format.decode(&pixel.to_le_bytes()), &mut bytes);
                assert_eq!(bytes, pixel.to_le_bytes(), "{format:?}");
            }
        }
    }

    /// a flipped transfer cropping its input's lines writes its output as
    /// many bytes later as the cropped lines take but the last, the address
    /// Tales of the Abyss gives is that far before its framebuffer.
    #[test]
    fn a_flipped_cropped_transfer_starts_its_output_later() {
        let mut memory = FlatMemory(vec![0; 0x400]);
        // a 4x2 linear RGBA8 input, its first line red, its second green
        for x in 0..4 {
            ColorFormat::Rgba8.encode([255, 0, 0, 255], &mut memory.0[0x100 + x * 4..0x104 + x * 4]);
            ColorFormat::Rgba8.encode([0, 255, 0, 255], &mut memory.0[0x110 + x * 4..0x114 + x * 4]);
        }
        let mut gpu = Gpu::new();
        // linear in and out, cropped to two pixels a line, flipped, RGB8 out
        let flags = 1 | (1 << 1) | (1 << 2) | (1 << 5) | (1 << 12);
        gpu.framebuffers[0].stride = 6;
        gpu.screen_buffers = vec![(0, 0x200, 0), (0, 0x206, 0)];
        gpu.display_transfer(&mut memory, 0x100, 0x200, 4 | (2 << 16), 2 | (2 << 16), flags);
        assert_eq!(gpu.fresh[0], Some(0x206));
        // two pixels cropped off one line before the last, three bytes each
        let pixel = |at: usize| ColorFormat::Rgb8.decode(&memory.0[at..at + 3]);
        let start = 0x200 + 2 * 3;
        assert_eq!(pixel(start), [0, 255, 0, 255], "the flipped output begins with the input's last line");
        assert_eq!(pixel(start + 2 * 3), [255, 0, 0, 255]);
        assert_eq!(&memory.0[0x200..start], &[0; 6], "nothing before where it starts");
    }

    /// a picture sent to a hidden buffer is new once that is shown, also when
    /// both had one since.
    #[test]
    fn a_picture_is_new_once_its_buffer_is_shown() {
        const BUFFERS: [u32; 2] = [0x200, 0x4000];
        let mut memory = FlatMemory(vec![0; 0x8000]);
        let mut gpu = Gpu::new();
        gpu.framebuffers[0].stride = 6;
        for (at, &buffer) in BUFFERS.iter().enumerate() {
            gpu.set_framebuffer(0, at as u32, buffer, 0, 6, 0);
        }
        let send = |gpu: &mut Gpu, memory: &mut FlatMemory, at: usize| gpu.display_transfer(memory, 0x100, BUFFERS[at], 2 | (2 << 16), 2 | (2 << 16), 1 | (1 << 1) | (1 << 5) | (1 << 12));
        let show = |gpu: &mut Gpu, at: usize| gpu.set_framebuffer(0, at as u32, BUFFERS[at], 0, 6, 0);
        show(&mut gpu, 0);
        let before = gpu.showing(&mut memory);
        send(&mut gpu, &mut memory, 1);
        assert_eq!(gpu.showing(&mut memory), before, "sent, not shown yet");
        show(&mut gpu, 1);
        let shown = gpu.showing(&mut memory);
        assert_ne!(shown, before);
        send(&mut gpu, &mut memory, 0);
        show(&mut gpu, 0);
        send(&mut gpu, &mut memory, 1);
        show(&mut gpu, 1);
        assert_eq!(gpu.showing(&mut memory)[0].0, shown[0].0);
        assert_ne!(gpu.showing(&mut memory), shown, "the same buffer, another picture");
        let shown = gpu.showing(&mut memory);
        send(&mut gpu, &mut memory, 1);
        assert_ne!(gpu.showing(&mut memory), shown, "sent to the one shown");
    }

    /// a title sending something every frame but showing a new picture every
    /// other one is drawn whole.
    #[test]
    fn only_a_picture_every_frame_lets_hidden_ones_go() {
        for (every, left_out) in [(1, true), (2, false)] {
            let mut gpu = Gpu::new();
            for frame in 0..8 {
                gpu.next_frame(false, frame % 2 == 1, 3);
                assert_eq!(gpu.skip_draws, left_out && frame > 2 && frame % 2 == 1, "a picture every {every}, frame {frame}");
                gpu.top_sent = true;
                gpu.set_framebuffer(0, frame / every % 2, 0x10000 + frame / every % 2 * 0x60000, 0, 720, 0);
            }
        }
    }

    /// a frame skipped leaves its fills over the screens' buffers out, but
    /// for a picture drawn in it all the same.
    #[test]
    fn a_picture_drawn_in_a_skipped_frame_gets_its_fills() {
        let mut memory = FlatMemory(vec![0; 0x100000]);
        let mut gpu = Gpu::new();
        gpu.set_framebuffer(0, 0, 0x10000, 0x10000, 720, 0);
        for (frame, drawn) in [false, false, true, false].into_iter().enumerate() {
            memory.0[0x10000..0x10100].fill(0);
            gpu.next_frame(true, false, 2);
            gpu.memory_fill(&mut memory, 0x10000, 0x10100, 0xFFFF_FFFF, 4);
            assert_eq!(memory.0[0x10000], 0, "held back");
            assert_eq!(gpu.skips(&mut memory), !drawn, "frame {frame}");
            assert_eq!(memory.0[0x10000] != 0, drawn, "frame {frame}");
            // a second part of the picture goes as its first did
            gpu.drawing = false;
            assert_eq!(gpu.skips(&mut memory), !drawn, "frame {frame}");
            gpu.drawing = false;
        }
    }

    /// the buffer of the boot's picture is a screen's until the title has long
    /// shown others: Federation Force copies its bloom there, which was shown.
    #[test]
    fn a_buffer_not_shown_for_long_is_no_screens() {
        let memory = FlatMemory(Vec::new());
        let mut gpu = Gpu::new();
        let (boot, below) = (0x10000, 0x200000);
        gpu.set_framebuffer(0, 0, boot, boot, 720, 0);
        gpu.set_framebuffer(1, 0, below, 0, 720, 0);
        gpu.set_framebuffer(1, 1, below, 0, 720, 0);
        for turn in 0..40 {
            let buffer = 0x80000 + turn % 3 * 0x50000;
            gpu.set_framebuffer(0, turn % 2, buffer, buffer, 720, 0);
            assert!(turn > 2 || gpu.on_screen(&memory, boot, 0x100) == Some((0, boot)), "turn {turn}");
        }
        for turn in 0..40 {
            let buffer = 0x80000 + turn % 3 * 0x50000;
            gpu.set_framebuffer(0, turn % 2, buffer, buffer, 720, 0);
        }
        assert_eq!(gpu.on_screen(&memory, boot, 0x100), None);
        assert_eq!(gpu.on_screen(&memory, 0x80000, 0x100), Some((0, 0x80000)));
        assert_eq!(gpu.on_screen(&memory, below, 0x100), Some((1, below)), "given once, shown all along");
    }

    /// Paper Mario works on its top picture in the bottom screen's buffers:
    /// the one shown is drawn anew after it, the other is not shown.
    #[test]
    fn a_picture_worked_on_over_is_drawn_again() {
        let mut memory = FlatMemory(vec![0; 0x100000]);
        let mut gpu = Gpu::new();
        let (shown, top, other) = (0x10000u32, 0x35800u32, 0xA0000u32);
        gpu.set_framebuffer(0, 0, top, top, 480, 2);
        gpu.set_framebuffer(1, 1, other, 0, 480, 2);
        gpu.set_framebuffer(1, 0, shown, 0, 480, 2);
        let mut send = |gpu: &mut Gpu, output| gpu.display_transfer(&mut memory, 0x1000, output, 8 | 8 << 16, 8 | 8 << 16, 1 << 12);
        for output in [top, other, shown] {
            send(&mut gpu, output);
        }
        assert_eq!((gpu.spoiled, gpu.stale[1].len()), ([false; 2], 0), "the screens' own pictures");
        gpu.written((other, other + 64), None);
        assert_eq!((gpu.spoiled, &gpu.stale[1]), ([false; 2], &vec![other]));
        // reaching the top's buffer too, the top's it is
        send(&mut gpu, top - 64);
        assert_eq!(gpu.spoiled, [false, true]);
        gpu.next_frame(true, false, 3);
        gpu.internal[registers::REG_VIEWPORT_HEIGHT] = float24(160.0);
        assert!(!gpu.skips(&mut FlatMemory(vec![0; 64])), "behind, the bottom is drawn all the same");
        send(&mut gpu, shown);
        assert_eq!(gpu.spoiled, [false; 2]);
        // one drawn at the top's size sent there as it is
        (gpu.drawing, gpu.screens_drawn) = (true, 2);
        send(&mut gpu, shown);
        assert_eq!(gpu.spoiled, [false, true]);
    }

    /// a title can name the bottom screen's buffer as the top's right eye.
    #[test]
    fn a_right_eye_takes_no_buffer_from_the_bottom() {
        let mut gpu = Gpu::new();
        gpu.set_framebuffer(1, 0, 0x10000, 0, 480, 2);
        gpu.set_framebuffer(0, 0, 0x60000, 0x10000, 480, 2);
        assert_eq!(gpu.on_screen(&FlatMemory(Vec::new()), 0x10000, 64), Some((1, 0x10000)));
    }

    /// Luigi's Mansion 2 converts its picture into a strip used for another
    /// format before, and copies that to the screen.
    #[test]
    fn a_skipped_picture_put_together_out_of_strips_is_not_shown() {
        let (drawn, strip, shown, next) = (0x1000u32, 0x2000u32, 0x10000u32, 0x80000u32);
        let mut memory = FlatMemory(vec![0; 0x100000]);
        memory.0[strip as usize..0x2100].fill(0xAA);
        let mut gpu = Gpu::new();
        for (turn, buffer) in [shown, next].into_iter().enumerate() {
            gpu.set_framebuffer(0, turn as u32, buffer, buffer, 720, 0);
        }
        // 8x8 RGBA8 to a linear strip of RGB8, then its lines to the buffer
        let picture = |gpu: &mut Gpu, memory: &mut FlatMemory, buffer| {
            gpu.display_transfer(memory, drawn, strip, 8 | 8 << 16, 8 | 8 << 16, 1 << 12);
            gpu.texture_copy(memory, strip, buffer, 192, 0, 0);
        };
        picture(&mut gpu, &mut memory, next);
        assert_eq!(gpu.fresh[0], Some(next));
        memory.0[strip as usize..0x2100].fill(0xAA);
        (gpu.skipping, gpu.skipped_targets) = (true, vec![(drawn, drawn + 256)]);
        picture(&mut gpu, &mut memory, shown);
        gpu.set_framebuffer(0, 0, shown, shown, 720, 0);
        assert_eq!(memory.0[shown as usize..shown as usize + 192], [0; 192], "the strip's old bytes stay out of it");
        assert_eq!(gpu.shown_address(0), next);
        // a texture put where the strip was is copied on as ever
        gpu.texture_copy(&mut memory, 0x3000, strip, 256, 0, 0);
        gpu.texture_copy(&mut memory, strip, 0x4000, 64, 0, 0);
        assert_eq!(gpu.skipped_targets.len(), 1);
        (gpu.skipping, gpu.skipped_targets) = (false, Vec::new());
        picture(&mut gpu, &mut memory, shown);
        assert_eq!(gpu.shown_address(0), shown);
    }

    #[test]
    fn a_buffer_the_left_eye_shows_is_not_the_right_eyes_own() {
        // Resident Evil Revelations, three buffers in turn, each for both eyes
        let mut gpu = Gpu::new();
        for (turn, buffer) in [0x1000, 0x2000, 0x3000, 0x1000].into_iter().enumerate() {
            gpu.set_framebuffer(0, turn as u32 & 1, buffer, buffer, 0, 0);
        }
        assert!(gpu.right_buffers.is_empty());
        // a buffer of its own for each eye, then one taken over by the left
        gpu.set_framebuffer(0, 0, 0x1000, 0x4000, 0, 0);
        assert_eq!(gpu.right_buffers, [0x4000]);
        gpu.set_framebuffer(0, 1, 0x4000, 0x5000, 0, 0);
        assert_eq!(gpu.right_buffers, [0x5000]);
        // the bottom screen's own named as the right eye's
        gpu.set_framebuffer(1, 0, 0x5000, 0, 0, 0);
        assert!(gpu.right_buffers.is_empty());
    }

    #[test]
    fn right_eye_copy_does_not_steal_fresh_left_buffer() {
        let mut memory = FlatMemory(vec![0; 0x200000]);
        let mut gpu = Gpu::new();
        let (left_a, right_a) = (0x10000, 0x60000);
        let (left_b, right_b) = (0xB0000, 0x100000);
        gpu.set_framebuffer(0, 0, left_a, right_a, 720, 0);
        gpu.set_framebuffer(0, 1, left_b, right_b, 720, 0);
        // Simulate right-eye skipping disabled after a miss (as in Kirby: Planet Robobot).
        gpu.skip_right_eye = false;
        let dims = 240 | (400 << 16);
        let flags = 1 << 12;
        // Drawn frame writes left_b then right_b.
        gpu.skipping = false;
        gpu.display_transfer(&mut memory, 0x1000, left_b, dims, dims, flags);
        gpu.display_transfer(&mut memory, 0x1000, right_b, dims, dims, flags);
        assert_eq!(gpu.fresh[0], Some(left_b), "right eye must not overwrite fresh[0]");
        let first = gpu.showing(&mut memory);
        assert_eq!(first[0].0, left_b);
        // Subsequent skipped frames mark left_a and left_b stale; shown_address must stay on left_b.
        gpu.skipping = true;
        gpu.display_transfer(&mut memory, 0x1000, left_a, dims, dims, flags);
        gpu.display_transfer(&mut memory, 0x1000, left_b, dims, dims, flags);
        assert_eq!(gpu.shown_address(0), left_b);
        assert_eq!(gpu.showing(&mut memory), first, "skipped frames must not trigger a phantom right-eye change");
    }

    #[test]
    fn note_presented_ignores_stale_buffer_ping_pong() {
        let mut memory = FlatMemory(vec![0; 0x200000]);
        let mut gpu = Gpu::new();
        let (buf_a, buf_b) = (0x10000, 0x80000);
        gpu.set_framebuffer(0, 0, buf_a, buf_a, 720, 0);
        gpu.set_framebuffer(0, 1, buf_b, buf_b, 720, 0);
        let dims = 240 | (400 << 16);
        let flags = 1 << 12;
        // Frame 1 into buf_a, Frame 2 into buf_b.
        gpu.display_transfer(&mut memory, 0x1000, buf_a, dims, dims, flags);
        gpu.display_transfer(&mut memory, 0x1000, buf_b, dims, dims, flags);
        let s_b = gpu.showing(&mut memory);
        assert_eq!(gpu.note_presented(s_b, None), [true, false]);
        // Flip back to older buf_a without drawing anything new: must NOT count as unique.
        gpu.set_framebuffer(0, 0, buf_a, buf_a, 720, 0);
        let s_a = gpu.showing(&mut memory);
        assert_ne!(s_a, s_b);
        assert_eq!(gpu.note_presented(s_a, Some(s_b)), [false, false]);
        // Flip back to buf_b (still same seq): must NOT count as unique.
        gpu.set_framebuffer(0, 1, buf_b, buf_b, 720, 0);
        assert_eq!(gpu.note_presented(s_b, Some(s_a)), [false, false]);
        // Now draw Frame 3 into buf_b: strictly higher seq -> counts as unique on top only.
        gpu.display_transfer(&mut memory, 0x1000, buf_b, dims, dims, flags);
        let s_b2 = gpu.showing(&mut memory);
        assert_eq!(gpu.note_presented(s_b2, Some(s_b)), [true, false]);
    }

    #[test]
    fn a_right_eye_miss_pauses_the_skipping_until_it_keeps_coming() {
        let mut gpu = Gpu::new();
        for _ in 0..2 {
            gpu.right_eye_seen = 200;
            gpu.right_eye_off("a long run broke");
        }
        assert!(!gpu.right_eye_wrong, "misses after long runs pause it");
        assert_eq!(gpu.right_eye_seen, 0, "and it learns the eye again");
        for _ in 0..2 {
            gpu.right_eye_seen = gpu.right_eye_wait + 1;
            gpu.right_eye_off("a short run broke");
        }
        assert!(!gpu.right_eye_wrong, "two short runs are still paused");
        gpu.right_eye_seen = gpu.right_eye_wait + 1;
        gpu.right_eye_off("a short run broke");
        assert!(gpu.right_eye_wrong, "the third short run turns it off for good");
    }

    #[test]
    fn a_right_eye_missed_now_and_then_is_missed_less_and_less() {
        let mut gpu = Gpu::new();
        // Cave Story 3D's, every 1,000 pictures or so
        let misses = (0..100_000)
            .filter(|at| {
                gpu.right_eye_seen += 1;
                let missed = at % 1000 == 999 && gpu.right_eye_seen >= gpu.right_eye_wait;
                if at % 1000 == 999 {
                    gpu.right_eye_off("the left's picture");
                }
                missed
            })
            .count();
        assert!(misses <= 9, "{misses}");
        assert!(!gpu.right_eye_wrong);
        // a run of a minute, and it is back at once after a miss
        gpu.right_eye_seen = gpu.right_eye_wait + 3600;
        gpu.right_eye_off("a scene change");
        assert_eq!(gpu.right_eye_wait, 4);
    }

    #[test]
    fn right_eye_misses_while_paused_do_not_count() {
        let mut gpu = Gpu::new();
        gpu.right_eye_seen = 195;
        gpu.right_eye_off("a long run broke");
        for _ in 0..5 {
            gpu.right_eye_off("missed again while paused");
        }
        assert!(!gpu.right_eye_wrong, "nothing was skipped while paused");
        assert_eq!(gpu.right_eye_short, 0);
    }

    #[test]
    fn a_right_eye_that_keeps_missing_gets_its_copies() {
        let mut gpu = Gpu::new();
        // Shantae's scene change, a long run and two misses after it
        gpu.right_eye_seen = 195;
        for _ in 0..3 {
            gpu.right_eye_off("a scene change");
        }
        assert!(gpu.right_eye_known(), "still left out");
        // Naruto's and Gunvolt's, never four in a row
        gpu.right_eye_seen = 2;
        gpu.right_eye_off("missed again");
        assert!(!gpu.right_eye_known(), "copied from the third miss on");
        assert!(!gpu.right_eye_wrong, "its draws may still be skipped once it holds up");
    }

    #[test]
    fn a_long_right_eye_run_clears_earlier_short_misses() {
        let mut gpu = Gpu::new();
        for _ in 0..2 {
            gpu.right_eye_seen = gpu.right_eye_wait + 1;
            gpu.right_eye_off("a short run broke");
        }
        assert!(!gpu.right_eye_wrong);
        // a normal scene runs cleanly, resetting the consecutive short-miss count
        gpu.right_eye_seen = 200;
        gpu.right_eye_off("scene transition after a long run");
        assert!(!gpu.right_eye_wrong);
        // another brief transition later must not trip the permanent cutoff
        for _ in 0..2 {
            gpu.right_eye_seen = gpu.right_eye_wait + 1;
            gpu.right_eye_off("save screen transition");
        }
        assert!(!gpu.right_eye_wrong, "short misses separated by a long run only pause skipping");
    }
}

/// the memory one side of a TextureCopy reaches over, its lines (bytes,
/// skip) and the gaps between them, not the one after the last.
pub(crate) fn copy_span(size: u32, (width, skip): (u32, u32)) -> u32 {
    size + size.saturating_sub(1).checked_div(width).unwrap_or(0) * skip
}

/// TextureCopy's bytes, each side's lines (bytes, skip) ending where its own
/// width says: MK7 copies lines of 4 KiB into one line of 128 KiB. a zero
/// width means one contiguous run.
pub(crate) fn copy_lines<M: GpuMemory>(memory: &mut M, mut src: u32, mut dst: u32, size: u32, (input_width, input_skip): (u32, u32), (output_width, output_skip): (u32, u32)) {
    if input_width == 0 || output_width == 0 {
        let mut buffer = vec![0u8; size as usize];
        memory.read(src, &mut buffer);
        memory.write(dst, &buffer);
        return;
    }
    let (mut remaining, mut input_left, mut output_left) = (size, input_width, output_width);
    let mut buffer = Vec::new();
    while remaining > 0 {
        let step = remaining.min(input_left).min(output_left);
        buffer.resize(step as usize, 0);
        memory.read(src, &mut buffer);
        memory.write(dst, &buffer);
        (src, dst, remaining) = (src + step, dst + step, remaining - step);
        (input_left, output_left) = (input_left - step, output_left - step);
        if input_left == 0 {
            (src, input_left) = (src + input_skip, input_width);
        }
        if output_left == 0 {
            (dst, output_left) = (dst + output_skip, output_width);
        }
    }
}
