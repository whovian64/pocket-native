//! software rasterization of PICA200 draw calls.

use serde::{Deserialize, Serialize};

use std::ops::Range;
use std::sync::Arc;

use rayon::prelude::*;

use crate::registers::*;
use crate::lighting::{Lighting, Tables};

#[cfg(feature = "gles")]
pub(crate) mod host;
#[cfg(feature = "gles")]
pub(crate) mod gles;
#[cfg(feature = "vulkan")]
pub(crate) mod vulkan;
#[cfg(feature = "gles")]
pub(crate) type HostRenderer = gles::Gles;
use crate::texture::TextureFormat;
use crate::shader::{self, ShaderUnit, Vec4};
use crate::{format::ColorFormat, GpuMemory};


mod vertices;
mod textures;
mod pixels;
pub(crate) use vertices::*;
pub use textures::*;
pub use pixels::*;

/// what draws keep from one to the next.
#[derive(Default, Serialize, Deserialize)]
pub struct Resources {
    #[serde(skip)]
    pub textures: TextureCache,
    #[serde(skip)]
    meshes: MeshCache,
    pub light_tables: Tables,
    pub proctex_tables: crate::proctex::Tables,
    pub fog_table: crate::fog::Table,
    /// counts changes to the registers the fragment stages read, a draw's
    /// colour words and program stay the last one's while it holds.
    #[serde(skip)]
    pub(crate) fragment_state: u64,
    /// the host GPU, when draws go to it rather than to the software path.
    #[cfg(feature = "gles")]
    #[serde(skip)]
    pub(crate) hardware: Option<HostRenderer>,
    /// the colour buffers the top screen's last pictures came from.
    #[cfg(feature = "gles")]
    pub(crate) shown_top: [u32; 4],
    /// what the bottom screen was last shown from, while the title draws it
    /// again for every picture.
    #[cfg(feature = "gles")]
    pub(crate) redrawn_bottom: Option<(u32, u32)>,
    #[serde(skip)]
    layout: Box<LayoutCache>,
}

impl Resources {
    /// a loaded state's in place of before: the host's GPU and the texture
    /// pack kept, what was read from memory let go of, and the counts the
    /// host's GPU keeps copies by moved past any before had.
    pub(crate) fn take_host(&mut self, before: &mut Resources) {
        self.textures = std::mem::take(&mut before.textures);
        self.textures.forget();
        self.fragment_state = before.fragment_state + 1;
        #[cfg(feature = "gles")]
        {
            self.hardware = before.hardware.take();
        }
        self.light_tables.renew(before.light_tables.generation());
        self.proctex_tables.renew(before.proctex_tables.generation());
        self.fog_table.renew(before.fog_table.generation());
    }
}

/// in fast mode, index buffers and vertex arrays as draws read them, kept
/// for a few command lists before they are read again, the scenery's meshes
/// stay the same from frame to frame.
#[derive(Default)]
struct MeshCache {
    /// the indices, their range, the indices counted from the lowest, and
    /// those as the bytes a GPU reads, 16 bits each where they fit.
    indices: rustc_hash::FxHashMap<(u32, u32, bool), (Checked, Arc<[u32]>, (u32, u32), Arc<[u32]>, Arc<[u8]>)>,
    arrays: rustc_hash::FxHashMap<(u32, usize), (Checked, Arc<[u8]>)>,
    bytes: usize,
    /// meshes found changed, by address, the list they were last found in
    /// and how many times running.
    changed: rustc_hash::FxHashMap<u32, (u64, u32)>,
    /// meshes found changed with nothing written over them since they were
    /// read, the list, stamp, address and length, judged a while later as a
    /// title flushing everything each frame may flush just after, none
    /// trusted meanwhile
    suspects: Vec<(u64, u64, u32, u32)>,
    /// the 64 KiB blocks those still unwritten then were in, a title writing
    /// meshes without a flush, none trusted past the third
    unflushed: Vec<u32>,
}

/// the list a mesh was read in, the journal's stamp when it was last
/// checked, and whether a flush of everything went over it since it was
/// read.
type Checked = (u64, u64, bool);

/// how many command lists a mesh nothing wrote over is trusted for, and
/// one only a flush of everything went over.
const MESH_TRUSTED_LISTS: u64 = 600;
const MESH_FLUSHED_LISTS: u64 = 64;
/// how many bytes of meshes are kept before the cache starts over.
const MESH_BYTES: usize = 32 << 20;
/// how many command lists a changed mesh stays untrusted.
const MESH_DOUBTED_LISTS: u64 = 1024;
/// meshes and textures of this many bytes or fewer are read whole all the
/// same, a title flushing everything rewrites those each frame.
const SMALL_BYTES: usize = 1024;

impl MeshCache {
    /// the journal's stamp of now when a mesh read in the list and at the
    /// stamp of checked is still what it was: nothing wrote over it since,
    /// it was read in the last few hundred lists and is not one found
    /// changed lately.
    fn trusted(&self, addr: u32, len: u32, (checked, stamp, flushed): Checked, list: u64) -> Option<Checked> {
        if self.unflushed.len() >= 3 || !self.suspects.is_empty() || list - checked >= MESH_TRUSTED_LISTS || self.changed.get(&addr).is_some_and(|&(at, _)| list - at < MESH_DOUBTED_LISTS) {
            return None;
        }
        let (written, now) = crate::journal::written_since(stamp, addr, len);
        let flushed = flushed || written == crate::journal::Written::Everything;
        let lists = match (written, flushed) {
            (crate::journal::Written::Something, _) => 0,
            (_, true) => MESH_FLUSHED_LISTS,
            (_, false) => MESH_TRUSTED_LISTS,
        };
        (list - checked < lists).then_some((checked, now, flushed))
    }

    fn settle(&mut self, list: u64) {
        while let Some(&(_, stamp, addr, len)) = self.suspects.first().filter(|&&(at, ..)| list - at >= MESH_FLUSHED_LISTS) {
            self.suspects.remove(0);
            if !self.unflushed.contains(&(addr >> 16)) && crate::journal::written_since(stamp, addr, len).0 == crate::journal::Written::Nothing {
                self.unflushed.push(addr >> 16);
                if self.unflushed.len() == 3 {
                    log::info!("switch: meshes checked every draw, the title writes them without a flush ({len} bytes at {addr:08X})");
                    self.suspects.clear();
                }
            }
        }
    }

    fn found_changed(&mut self, addr: u32, len: u32, (_, stamp, flushed): Checked, list: u64) {
        if self.unflushed.len() < 3 && !flushed && self.suspects.len() < 16 && crate::journal::written_since(stamp, addr, len).0 == crate::journal::Written::Nothing {
            self.suspects.push((list, stamp, addr, len));
        }
        if self.changed.len() >= 1 << 16 {
            self.changed.clear();
        }
        let times = self.changed.get(&addr).filter(|&&(at, _)| list - at < MESH_DOUBTED_LISTS).map_or(1, |&(_, times)| times + 1);
        self.changed.insert(addr, (list, times));
    }

    /// whether a mesh at this address was found changed again and again of
    /// late, most likely rewritten every frame.
    fn rewritten(&self, addr: u32, list: u64) -> bool {
        self.changed.get(&addr).is_some_and(|&(at, times)| times > 1 && list - at < MESH_DOUBTED_LISTS)
    }

    fn make_room(&mut self, more: usize) {
        if self.bytes + more > MESH_BYTES {
            self.indices.clear();
            self.arrays.clear();
            self.bytes = 0;
        }
        self.bytes += more;
    }
}

/// a draw as the same draw of the picture before has it: shader, layout, vertices and targets
pub(crate) fn draw_key(registers: &[u32], vertex_shader: &ShaderUnit, indexed: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    (
        vertex_shader.entry_point,
        vertex_shader.fingerprint(),
        &registers[LAYOUT_REGISTERS],
        loc_register(registers, REG_ATTRIBUTE_BASE),
        registers[REG_INDEX_ARRAY],
        registers[REG_VERTEX_COUNT],
        if indexed { 0 } else { registers[REG_VERTEX_OFFSET] },
        registers[REG_TEXTURE0_ADDRESS],
        registers[REG_DEPTH_BUFFER_ADDRESS],
        registers[REG_COLOR_BUFFER_ADDRESS],
    )
        .hash(&mut hasher);
    hasher.finish()
}

/// executes a draw call, fetches vertices, shades them, assembles triangles
/// and fills them. Returns the number of vertices processed.
pub fn draw<M: GpuMemory>(
    registers: &[u32],
    vertex_shader: &ShaderUnit,
    geometry_shader: &ShaderUnit,
    fixed_attributes: &[Vec4; 16],
    memory: &mut M,
    resources: &mut Resources,
    indexed: bool,
) -> u32 {
    let vertex_count = registers[REG_VERTEX_COUNT];
    let first_vertex = registers[REG_VERTEX_OFFSET];
    if vertex_count == 0 || vertex_count > 0x1_0000 {
        return 0;
    }

    let attribute_base = loc_register(registers, REG_ATTRIBUTE_BASE);
    if resources.layout.registers[..] != registers[LAYOUT_REGISTERS] {
        resources.layout.registers.copy_from_slice(&registers[LAYOUT_REGISTERS]);
        resources.layout.layout.fill(registers);
    }
    let layout = &resources.layout.layout;

    // resolve each of the vertex_count draw indices to an actual vertex
    // array index, sequential for DrawArrays, looked up in the index buffer
    // for DrawElements.
    let index_config = registers[REG_INDEX_ARRAY];
    let index_short = index_config & 0x8000_0000 != 0;
    let index_base = memory.translate(attribute_base + (index_config & 0x0FFF_FFFF));
    #[cfg(feature = "gles")]
    let fetches = resources.hardware.as_ref().is_some_and(|hardware| hardware.fetches());


    // shade every vertex once.
    log::trace!(
        "array draw: {vertex_count} vertices from 0x{attribute_base:08X}, indexed {indexed}, formats \
         0x{:08X}{:08X}, loaders {:?}",
        registers[REG_ATTRIBUTE_FORMAT_HIGH],
        registers[REG_ATTRIBUTE_FORMAT_LOW],
        layout.loaders.iter().map(|l| (l.offset, l.stride, l.size)).collect::<Vec<_>>(),
    );
    // an index buffer names most vertices several times, fetch and shade
    // each of them once.
    let list = resources.textures.list;
    let key = (index_base, vertex_count, index_short);
    let meshes = &mut resources.meshes;
    let stamp = crate::journal::now();
    let index_bytes = vertex_count * if index_short { 2 } else { 1 };
    let trusted = meshes.indices.get(&key).filter(|_| index_bytes as usize > SMALL_BYTES).and_then(|entry| meshes.trusted(index_base, index_bytes, entry.0, list));
    let cached = match meshes.indices.get_mut(&key) {
        Some((checked, indices, range, rebased, bytes)) if indexed && crate::fast_with(crate::speedup::MESHES) => {
            // trusted while nothing writes over it, then kept as long as the
            // bytes stay the same
            if let Some(now) = trusted {
                *checked = now;
            }
            let trusted = trusted.is_some();
            let same = trusted
                || memory.slice(index_base, index_bytes as usize).is_some_and(|data| {
                    if index_short {
                        data.as_chunks::<2>().0.iter().zip(indices.iter()).all(|(read, &index)| u16::from_le_bytes(*read) as u32 == index)
                    } else {
                        data.iter().zip(indices.iter()).all(|(&read, &index)| read as u32 == index)
                    }
                });
            if same && !trusted {
                *checked = (list, stamp, false);
            }
            let found = same.then(|| (indices.clone(), *range, Some((rebased.clone(), bytes.clone()))));
            if !same {
                let checked = *checked;
                meshes.found_changed(index_base, index_bytes, checked, list);
            }
            found
        }
        _ => None,
    };
    let (indices, range, rebased): (Arc<[u32]>, (u32, u32), Option<(Arc<[u32]>, Arc<[u8]>)>) = match cached {
        Some(found) => found,
        None => {
            let indices: Arc<[u32]> = if indexed {
                // the whole index buffer at once, a read per index costs far more
                let size = if index_short { 2 } else { 1 };
                let len = (vertex_count * size) as usize;
                let mut bytes = vec![0u8; len];
                match memory.slice(index_base, len) {
                    Some(slice) => bytes.copy_from_slice(slice),
                    None => memory.read(index_base, &mut bytes),
                }
                if index_short {
                    bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b) as u32).collect()
                } else {
                    bytes.iter().map(|&b| b as u32).collect()
                }
            } else {
                (0..vertex_count).map(|i| first_vertex + i).collect()
            };
            let range = indices.iter().fold((u32::MAX, 0), |(low, high), &index| (low.min(index), high.max(index)));
            let rebased: Option<(Arc<[u32]>, Arc<[u8]>)> = (indexed && crate::fast_with(crate::speedup::MESHES)).then(|| {
                let rebased: Arc<[u32]> = indices.iter().map(|&index| index - range.0).collect();
                let bytes: Arc<[u8]> = if range.1 - range.0 <= 0xFFFF {
                    le_bytes(&rebased, |index| (index as u16).to_le_bytes()).into()
                } else {
                    le_bytes(&rebased, u32::to_le_bytes).into()
                };
                (rebased, bytes)
            });
            if let Some((rebased, bytes)) = &rebased {
                resources.meshes.make_room(indices.len() * 8 + bytes.len());
                resources.meshes.indices.insert(key, ((list, stamp, false), indices.clone(), range, rebased.clone(), bytes.clone()));
            }
            (indices, range, rebased)
        }
    };
    // a game's first draw in perspective that would widen tells it is 3D
    if !crate::drew_in_perspective() && registers[REG_GEOSTAGE_CONFIG] & 0x3 != 2 && widens(registers) {
        if let Some(&first) = indices.first() {
            if in_perspective(registers, vertex_shader, fetch_vertex(registers, memory, attribute_base, &resources.layout.layout, fixed_attributes, first)) {
                crate::saw_perspective();
            }
        }
    }
    #[cfg(feature = "gles")]
    if fetches {
        if let Some(fetched) = fetch_arrays(registers, memory, attribute_base, &layout, fixed_attributes, range, &mut resources.meshes, list) {
            let counted: Vec<u32>;
            let (order, prepared): (&[u32], _) = match &rebased {
                Some((rebased, bytes)) if fetched.first == range.0 => (rebased, Some((bytes, range.1 - range.0))),
                _ => {
                    counted = indices.iter().map(|&index| index - fetched.first).collect();
                    (&counted, None)
                }
            };
            let vertices = Vertices::Fetched { vertex_shader, fetched: &fetched, order, prepared };
            if rasterize(registers, memory, resources, vertices) != NOT_FETCHED {
                return vertex_count;
            }
        }
    }
    let (unique, order) = if indexed {
        // each vertex's place among the unique ones, by a table as long as
        // the indices go, they are 16 bits at most
        let last = indices.iter().copied().max().unwrap_or(0) as usize;
        let mut places = vec![u32::MAX; last + 1];
        let mut unique = Vec::new();
        let order: Vec<usize> = indices
            .iter()
            .map(|&index| {
                let place = &mut places[index as usize];
                if *place == u32::MAX {
                    *place = unique.len() as u32;
                    unique.push(index);
                }
                *place as usize
            })
            .collect();
        (unique, Some(order))
    } else {
        (indices.to_vec(), None)
    };
    let inputs: Vec<_> = unique
        .iter()
        .map(|&vertex_index| fetch_vertex(registers, memory, attribute_base, &resources.layout.layout, fixed_attributes, vertex_index))
        .collect();
    let vertices = Vertices::Unshaded { vertex_shader, geometry_shader, inputs: &inputs, order: order.as_deref() };
    rasterize(registers, memory, resources, vertices);
    vertex_count
}

/// whether a draw widens: one the top screen's shape that tests depth, the
/// scenery, where fades and bars over it drawn in perspective don't and keep
/// to the screen's edges.
fn widens(registers: &[u32]) -> bool {
    let (width, height) = (read_float24(registers, REG_VIEWPORT_WIDTH) * 2.0, read_float24(registers, REG_VIEWPORT_HEIGHT) * 2.0);
    let depth = registers[REG_DEPTH_COLOR_MASK];
    depth & 1 != 0 && depth >> 4 & 7 != 1 && crate::top_shaped(width, height).is_some()
}

/// draws vertices a title sent one attribute at a time through the fixed
/// attribute registers ("immediate mode") instead of from arrays in memory.
pub fn draw_immediate<M: GpuMemory>(
    registers: &[u32],
    vertex_shader: &ShaderUnit,
    geometry_shader: &ShaderUnit,
    memory: &mut M,
    resources: &mut Resources,
    vertices: &[[Vec4; 16]],
) -> u32 {
    // immediate mode sizes its vertices by GPUREG_VSH_NUM_ATTR.
    let count = ((registers[REG_VS_ATTRIBUTE_COUNT] & 0xF) + 1) as usize;
    log::trace!("immediate draw: {} vertices of {count} attributes", vertices.len());
    let inputs: Vec<_> = vertices
        .iter()
        .map(|attributes| map_inputs(registers, REG_VS_BLOCK, &attributes[..count]))
        .collect();
    let vertices = Vertices::Unshaded { vertex_shader, geometry_shader, inputs: &inputs, order: None };
    rasterize(registers, memory, resources, vertices)
}

/// the vertices of each triangle out of count of them, for a list, a strip
/// (1) or a fan (2).
fn assemble(topology: u32, count: usize) -> Vec<(usize, usize, usize)> {
    match topology {
        1 => (2..count).map(|i| if i % 2 == 0 { (i - 2, i - 1, i) } else { (i - 1, i - 2, i) }).collect(),
        2 => (2..count).map(|i| (0, i - 1, i)).collect(),
        _ => (0..count / 3).map(|t| (t * 3, t * 3 + 1, t * 3 + 2)).collect(),
    }
}

/// the vertices up to which a draw waits for its own program, as Azahar's
/// Vulkan renderer has draws of six or fewer wait while larger ones go
/// without: two triangles, a quad, are the screens' panels, fades and HUD
/// pieces, missed at once when left out, and their programs build quickly.
#[cfg(feature = "gles")]
const SMALL_DRAW: usize = 6;

/// on Android, ZAKURO_NO_SMALL_WAIT turning it off, elsewhere only with
/// ZAKURO_SMALL_WAIT: the R36S's Mali builds a program for seconds on the GL
/// thread, MK7's first 2400 frames taking 130 s with the waits and 81 without.
#[cfg(feature = "gles")]
fn small_draws_wait() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match cfg!(target_os = "android") {
        true => !crate::switch("ZAKURO_NO_SMALL_WAIT", "small draws go without their programs as others do"),
        false => crate::switch("ZAKURO_SMALL_WAIT", "small draws wait for their own programs"),
    })
}

/// ZAKURO_STAND_INS: a draw into a picture a screen shows goes on with the
/// generic stand-in while its own program builds, rather than being left
/// out, so nothing pops in late, at the cost of slower frames meanwhile.
#[cfg(feature = "gles")]
pub(crate) fn stand_ins() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch("ZAKURO_STAND_INS", "draws stand in while their shaders build, none left out"))
}

/// assembles shaded vertices into triangles the way the primitive configuration
/// says, and fills them with the current back-end state.
fn rasterize<M: GpuMemory>(registers: &[u32], memory: &mut M, resources: &mut Resources, vertices: Vertices) -> u32 {
    let vertex_count = vertices.len();
    // the offset is two signed 10-bit fields.
    let signed10 = |value: u32| (((value & 0x3FF) << 22) as i32 >> 22) as f32;
    let viewport_x = signed10(registers[REG_VIEWPORT_XY]);
    let viewport_y = signed10(registers[REG_VIEWPORT_XY] >> 16);
    // the viewport registers hold *half* the extent, because what the hardware
    // actually wants is the scale factor that maps clip space (-1..1) onto the
    // target.
    let viewport_width = read_float24(registers, REG_VIEWPORT_WIDTH) * 2.0;
    let viewport_height = read_float24(registers, REG_VIEWPORT_HEIGHT) * 2.0;
    if viewport_width <= 0.0 || viewport_height <= 0.0 {
        return 0;
    }
    let viewport = (viewport_x, viewport_y, viewport_width, viewport_height);
    let wide = if widens(registers) { crate::widened(viewport_width, viewport_height) } else { (0.0, 0.0) };

    let color_buffer_raw = loc_register(registers, REG_COLOR_BUFFER_ADDRESS);
    let target_addr = memory.translate(color_buffer_raw);
    // a draw of a quad or two waits for its program, never left out
    #[cfg(feature = "gles")]
    let small = vertex_count <= SMALL_DRAW && small_draws_wait();
    // a taller buffer than the screen is shown from some rows in
    #[cfg(feature = "gles")]
    let target_bytes = {
        let (width, height) = buffer_size(registers);
        width * height * ColorFormat::from_color_buffer((registers[REG_COLOR_BUFFER_FORMAT] >> 16) & 7).bytes_per_pixel() as u32
    };
    #[cfg(feature = "gles")]
    let skippable = !stand_ins()
        && !small
        && (viewport_height == 400.0 && resources.shown_top.iter().any(|&shown| shown != 0 && (target_addr..target_addr.saturating_add(target_bytes)).contains(&shown))
            || viewport_height == 320.0 && resources.redrawn_bottom.is_some_and(|(start, end)| start < target_addr.saturating_add(240 * 320 * 4) && target_addr < end));
    // the format sits in bits 16-18 of the register, not the low bits, the low
    // half holds how many bytes a pixel takes.
    let target_format = ColorFormat::from_color_buffer((registers[REG_COLOR_BUFFER_FORMAT] >> 16) & 7);
    let viewport_right = (viewport_x + viewport_width).round() as i32;
    let viewport_top = (viewport_y + viewport_height).round() as i32;
    let (buffer_width, buffer_height) = buffer_size(registers);
    let (target_width, target_height) = (buffer_width, buffer_height);
    // drawing stays inside the viewport, its rows turned over on a buffer
    // upside down
    let flip = upside_down(registers).then_some(buffer_height as f32);
    if flip.is_some() && first_time("a buffer drawn upside down") {
        log::info!("a buffer drawn upside down, its dimensions' bit 24 clear, at {:08X}", registers[REG_COLOR_BUFFER_ADDRESS] << 3);
    }
    let (mut left, mut right) = ((viewport_x.round() as i32).max(0), viewport_right.min(buffer_width as i32));
    let (mut bottom, mut top) = ((viewport_y.round() as i32).max(0), viewport_top.min(buffer_height as i32));
    // and inside the scissor box, both its corners in it, which scrolls the
    // text of Fire Emblem Awakening's dialogue out of its window (#162)
    match registers[REG_SCISSOR_MODE] & 3 {
        3 => {
            let corner = |register: usize| ((registers[register] & 0x3FF) as i32, (registers[register] >> 16 & 0x3FF) as i32);
            let ((x1, y1), (x2, y2)) = (corner(REG_SCISSOR_START), corner(REG_SCISSOR_END));
            (left, right, bottom, top) = (left.max(x1), right.min(x2 + 1), bottom.max(y1), top.min(y2 + 1));
        }
        1 if first_time("a scissor box to draw outside of") => log::warn!("a scissor box to draw outside of, not done yet"),
        _ => {}
    }
    if registers[REG_CLIP_PLANE] & 1 != 0 && registers[REG_CLIP_PLANE + 1..=REG_CLIP_PLANE + 4].iter().any(|&c| c != 0) && first_time("a clip plane of the title's own") {
        log::warn!("a clip plane of the title's own, not done yet");
    }
    let (bottom, top) = match flip {
        Some(_) => (buffer_height as i32 - top, buffer_height as i32 - bottom),
        None => (bottom, top),
    };

    // draws are far more frequent than fills or transfers (thousands per
    // second versus dozens), so this stays at trace level to keep debug
    // usable for spotting the rarer GX commands.
    if log::log_enabled!(log::Level::Trace) {
        log::trace!(
            "draw: {vertex_count} vertices, topology reg 0x{:X}, viewport \
             {viewport_width}x{viewport_height} @({viewport_x},{viewport_y}), color buffer raw \
             0x{color_buffer_raw:08X} -> 0x{target_addr:08X} {target_format:?}, \
             texture0_addr=0x{:08X} texture0_config=0x{:08X} texture0_format=0x{:X}",
            registers[REG_PRIMITIVE_CONFIG],
            registers[REG_TEXTURE0_ADDRESS],
            registers[REG_TEXTURE_CONFIG],
            registers[REG_TEXTURE0_FORMAT],
        );
    }

    // color writes need the buffer to allow them at all, then each
    // channel's bit in GPUREG_DEPTH_COLOR_MASK.
    let color_writable = registers[REG_COLOR_BUFFER_WRITE] != 0;
    let color_mask = registers[REG_DEPTH_COLOR_MASK] >> 8;
    let tex_env = crate::tev::TexEnv::read(registers);
    let units = tex_env.units(registers);
    // a texture can be a buffer the GPU drew into, guest memory has to have
    // it before it is read
    // one the GPU still holds it copies there
    let mut drawn: [Option<DrawnTexture>; 3] = [None; 3];
    // the GPU samples textures packed, the software path decodes them
    #[cfg(feature = "gles")]
    let packs = resources.hardware.is_some();
    #[cfg(not(feature = "gles"))]
    let packs = false;
    #[cfg(feature = "gles")]
    if let Some(hardware) = resources.hardware.as_mut() {
        for (unit, drawn) in drawn.iter_mut().enumerate().filter(|&(unit, _)| units >> unit & 1 != 0) {
            // a cube map's faces are read from memory, the GPU's drawings there written back
            let cube = unit == 0 && registers[TEXTURE_UNIT_BASES[0] + 2] >> 28 & 7 == 1;
            *drawn = drawn_texture(registers, memory, unit).filter(|texture| !cube && hardware.holds(texture));
            if drawn.is_some() {
                continue;
            }
            if let Some((addr, len)) = texture_range(registers, memory, unit) {
                let texture = drawn_texture(registers, memory, unit);
                for face in 0..if cube { 6 } else { 1 } {
                    let addr = if face == 0 { addr } else { memory.translate(cube_face(registers, face)) };
                    if let Err(error) = hardware.prepare_read(memory, addr, len, texture.as_ref()) {
                        log::error!("the GPU could not write back a buffer, {error}");
                    }
                }
            }
        }
    }
    let textures: [Option<BoundTexture>; 3] =
        std::array::from_fn(|unit| if units >> unit & 1 != 0 { bind_texture(registers, memory, &mut resources.textures, unit, drawn[unit], packs) } else { None });
    let state = DrawState {
        target: ColorTarget {
            addr: target_addr,
            left,
            bottom,
            right,
            top,
            buffer_width,
            buffer_height,
            format: target_format,
            write: std::array::from_fn(|channel| color_writable && color_mask & (1 << channel) != 0),
        },
        depth_map: DepthMap::read(registers),
        depth_stencil: DepthStencil::read(registers, memory),
        tex_env,
        alpha_test: AlphaTest::read(registers),
        blend: crate::blend::Blend::read(registers),
        logic_op: crate::blend::LogicOp::read(registers),
        textures: &textures,
        texture2_uses_coord1: registers[REG_TEXTURE_CONFIG] & (1 << 13) != 0,
        texture0_projected: registers[TEXTURE_UNIT_BASES[0] + 2] >> 28 & 7 == 3,
        // the lighting only matters to a draw whose combiners read it.
        lighting: tex_env.reads_lighting().then(|| Lighting::read(registers)).flatten(),
        tables: &resources.light_tables,
        proctex: crate::proctex::ProcTex::read(registers, &resources.proctex_tables),
        proctex_tables: &resources.proctex_tables,
        fog: crate::fog::Fog::read(registers, &resources.fog_table),
        fog_table: &resources.fog_table,
        fragment_state: resources.fragment_state,
    };
    // what the draw writes, which the textures of later draws in the list
    // may be
    let pixels = buffer_width * buffer_height;
    resources.textures.wrote(target_addr, pixels * target_format.bytes_per_pixel() as u32);
    if let Some(depth) = &state.depth_stencil {
        resources.textures.wrote(depth.addr, pixels * depth.bytes);
    }

    // GPUREG_PRIMITIVE_CONFIG bits [9:8], 0 = triangle list, 1 = strip,
    // 2 = fan, 3 = whatever the geometry shader emitted, which is a list.
    let topology = (registers[REG_PRIMITIVE_CONFIG] >> 8) & 0x3;

    // GPUREG_FACECULLING_CONFIG, 0 keeps everything, 1 keeps triangles
    // wound clockwise and 2 counter-clockwise, as seen with y pointing up.
    let cull_mode = registers[REG_FACE_CULLING] & 0x3;

    // the GPU runs the vertex shader itself, unless a geometry shader
    // comes after it
    #[cfg(feature = "gles")]
    let unshaded = match vertices {
        Vertices::Unshaded { vertex_shader, inputs, order, .. } => Some((vertex_shader, inputs, order, None)),
        Vertices::Fetched { vertex_shader, fetched, order, prepared } => Some((vertex_shader, &[][..], None, Some((fetched, order, prepared)))),
        Vertices::Shaded(_) => None,
    };
    #[cfg(feature = "gles")]
    let mut compiling = false;
    #[cfg(feature = "gles")]
    if let (Some((vertex_shader, inputs, order, fetched)), Some(hardware)) = (unshaded, resources.hardware.as_mut()) {
        let target = &state.target;
        let whole = target.buffer_width.is_multiple_of(8) && target.buffer_height.is_multiple_of(8);
        if hardware.shades() && whole && registers[REG_GEOSTAGE_CONFIG] & 0x3 != 2 {
            let vertex = |i: usize| match fetched {
                Some((_, counted, _)) => counted[i],
                None => order.map_or(i, |order| order[i]) as u32,
            };
            let listed = vertex_count / 3 * 3;
            // a fetched list's indices go as they are
            let indices: std::borrow::Cow<[u32]> = match (topology, order, fetched) {
                (0 | 3, _, Some((_, counted, _))) => std::borrow::Cow::Borrowed(&counted[..listed]),
                (0 | 3, Some(order), None) => order[..listed].iter().map(|&i| i as u32).collect(),
                (0 | 3, None, None) => (0..listed as u32).collect(),
                _ => assemble(topology, vertex_count).into_iter().flat_map(|(a, b, c)| [vertex(a), vertex(b), vertex(c)]).collect(),
            };
            // the GPU's bytes do for a whole list
            let prepared = match fetched {
                Some((_, counted, prepared)) if topology == 0 || topology == 3 => prepared.filter(|_| listed == counted.len()),
                _ => None,
            };
            let fetched = fetched.map(|(fetched, ..)| fetched);
            let shading = host::Shading {
                unit: vertex_shader,
                inputs,
                indices: &indices,
                semantics: output_semantics(registers),
                viewport,
                cull: cull_mode,
                wide,
                fetched,
                prepared,
            };
            let mut draw = state.hardware(registers, host::Geometry::Shaded(&shading));
            draw.small = small;
            draw.skippable = skippable;
            match hardware.draw(memory, &draw) {
                Ok(()) => return (indices.len() / 3) as u32,
                Err(_) if fetched.is_some() => return NOT_FETCHED,
                Err(error) if error == gles::COMPILING && skippable => {
                    gles::WAITED[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return 0;
                }
                Err(error) if error == gles::COMPILING => {
                    gles::WAITED[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    compiling = true;
                }
                Err(error) if first_time(&error) => log::error!("the GPU could not shade, {error}, shading on the CPU"),
                Err(_) => {}
            }
        }
    }
    let processed;
    let shaded = match vertices {
        Vertices::Shaded(shaded) => shaded,
        Vertices::Unshaded { vertex_shader, geometry_shader, inputs, order } => {
            processed = process_vertices(registers, vertex_shader, geometry_shader, inputs, order);
            &processed[..]
        }
        #[cfg(feature = "gles")]
        Vertices::Fetched { .. } => return NOT_FETCHED,
    };
    let widened: Vec<Vertex>;
    let shaded = if wide == (0.0, 0.0) {
        shaded
    } else {
        widened = shaded.iter().map(|&v| if v.clip[3] == 1.0 { v } else { Vertex { clip: [v.clip[0] * wide.0, v.clip[1] * wide.1, v.clip[2], v.clip[3]], ..v } }).collect();
        &widened[..]
    };
    let triangle_indices = assemble(topology, shaded.len());
    // RUST_LOG=zakuro_gpu::inspect=trace, drawing in software: each draw's
    // place on its target and the state it draws with, and with
    // ZAKURO_DUMP_TEX naming a unit 0 address register's value, that
    // texture's bytes now and then
    if log::log_enabled!(target: "zakuro_gpu::inspect", log::Level::Trace) {
        inspect(registers, memory, shaded, viewport);
    }

    let triangle_count = triangle_indices.len();
    let mut clipped_away = 0u32;
    let mut culled = 0u32;
    let mut stats = FillStats::default();
    let mut triangles = Vec::new();
    for (ia, ib, ic) in triangle_indices {
        let polygon = clip_triangle([shaded[ia], shaded[ib], shaded[ic]]);
        // on a buffer upside down the window's rows run from its top, and the
        // triangles that turns over cull as they would the right way up
        let to_window = |vertex: &Vertex| {
            to_screen(*vertex, viewport).map(|screen| match flip {
                Some(height) => Screen { y: height - screen.y, ..screen },
                None => screen,
            })
        };
        let screen: Vec<Screen> = polygon.iter().filter_map(to_window).collect();
        if screen.len() < 3 || screen.len() != polygon.len() {
            clipped_away += 1;
            continue;
        }
        if cull_mode != 0 {
            let [p, q, r] = [screen[0], screen[1], screen[2]];
            let counter_clockwise = (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x) > 0.0;
            if (counter_clockwise != flip.is_some()) == (cull_mode == 1) {
                culled += 1;
                continue;
            }
        }
        for i in 1..screen.len() - 1 {
            triangles.push([screen[0], screen[i], screen[i + 1]]);
        }
    }

    #[cfg(feature = "gles")]
    if let Some(hardware) = resources.hardware.as_mut() {
        let target = &state.target;
        // tiles are whole in any buffer a title really draws into
        if target.buffer_width.is_multiple_of(8) && target.buffer_height.is_multiple_of(8) {
            let mut draw = state.hardware(registers, host::Geometry::Triangles(&triangles));
            draw.stand_in = compiling;
            draw.skippable = skippable;
            draw.small = small;
            match hardware.draw(memory, &draw) {
                Ok(()) => return triangle_count as u32,
                Err(error) if first_time(&error) => log::error!("the GPU could not draw, {error}, drawing in software"),
                Err(_) => {}
            }
        }
        // the software path works on guest memory, which has to hold what
        // the GPU drew
        if let Err(error) = hardware.flush(memory) {
            log::error!("the GPU could not write back its buffers, {error}");
        }
        // and on textures read from it, which the ones the GPU was to copy
        // were not, and decoded rather than packed for the GPU or let go of
        // once it held them
        if drawn.iter().any(Option::is_some) || state.textures.iter().flatten().any(|texture| texture.texels.is_empty()) {
            let hardware = resources.hardware.take();
            let drawn = rasterize(registers, memory, resources, Vertices::Shaded(shaded));
            resources.hardware = hardware;
            return drawn;
        }
    }

    // the rows the triangles can reach, as window rows and then as rows of
    // the buffer, which counts from the other end.
    let target = &state.target;
    let low = triangles.iter().map(|t| t.iter().map(|v| v.y).fold(f32::MAX, f32::min).floor() as i32).min();
    let high = triangles.iter().map(|t| t.iter().map(|v| v.y).fold(f32::MIN, f32::max).ceil() as i32).max();
    if let (Some(low), Some(high)) = (low, high) {
        let (low, high) = (low.max(target.bottom), high.min(target.top));
        if low < high {
            let rows = (target.buffer_height - high as u32)..(target.buffer_height - low as u32);
            let (width, height) = (target.buffer_width, target.buffer_height);
            let bpp = target.format.bytes_per_pixel() as u32;
            let mut color = target
                .write
                .iter()
                .any(|&w| w)
                .then(|| Surface::load(memory, target.addr, bpp, width, height, rows.clone()));
            let mut depth = state
                .depth_stencil
                .as_ref()
                .map(|buffer| Surface::load(memory, buffer.addr, buffer.bytes, width, height, rows.clone()));
            fill(&mut color, &mut depth, &triangles, low..high, &state, &mut stats);
            if let Some(color) = color.as_ref().filter(|_| stats.written > 0) {
                color.store(memory);
            }
            if let (Some(depth), Some(buffer)) = (&depth, &state.depth_stencil) {
                if buffer.write_depth || buffer.write_stencil {
                    depth.store(memory);
                }
            }
        }
    }

    if log::log_enabled!(log::Level::Trace) {
        let first_screen = shaded.first().and_then(|v| to_screen(*v, viewport));
        log::trace!(
            "draw result: {vertex_count} verts, {triangle_count} tris ({clipped_away} clipped \
             away, {culled} culled), {} pixels written ({} failed depth, {} failed stencil, {} failed alpha), \
             target 0x{target_addr:08X} {target_width}x{target_height} {target_format:?}, \
             texture={} first vertex clip={:?} screen(x,y,inv_w)={first_screen:?}, depth/color \
             mask 0x{:08X}, color op 0x{:08X}, blend 0x{:08X}, depth map {:?}, tev0 {:08X?}, \
             tev1 {:08X?}, tev buffer 0x{:08X}",
            stats.written,
            stats.depth_failed,
            stats.stencil_failed,
            stats.alpha_failed,
            textures[0].is_some(),
            shaded.first().map(|v| v.clip),
            registers[REG_DEPTH_COLOR_MASK],
            registers[REG_COLOR_OPERATION],
            registers[REG_BLEND_FUNC],
            state.depth_map,
            &registers[0x0C0..0x0C5],
            &registers[0x0C8..0x0CD],
            registers[0x0E0],
        );
    }

    stats.written
}

/// whether an error is new, to be logged the first time only: a draw that
/// could not go to the GPU fails the same way every frame.
pub(crate) fn first_time(error: &str) -> bool {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if seen.len() >= 256 || seen.iter().any(|known| known == error) {
        return false;
    }
    seen.push(error.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// guest memory seen the way the GPU sees it, physical VRAM and FCRAM
    /// translate to different virtual windows.
    #[derive(Default, Clone)]
    struct ConsoleMemory(HashMap<u32, u8>);

    impl GpuMemory for ConsoleMemory {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            for (i, byte) in out.iter_mut().enumerate() {
                *byte = self.0.get(&(addr + i as u32)).copied().unwrap_or(0);
            }
        }

        fn write(&mut self, addr: u32, data: &[u8]) {
            // as the guest's memory, which tells the journal
            crate::journal::note(addr, data.len() as u32);
            for (i, byte) in data.iter().enumerate() {
                self.0.insert(addr + i as u32, *byte);
            }
        }

        fn translate(&self, paddr: u32) -> u32 {
            match paddr {
                0x2000_0000.. => 0x1400_0000 + (paddr - 0x2000_0000),
                0x1800_0000..=0x185F_FFFF => 0x1F00_0000 + (paddr - 0x1800_0000),
                _ => paddr,
            }
        }
    }

    /// titles point the attribute base at the start of VRAM and reach their
    /// vertex data in FCRAM through each loader's offset.
    #[test]
    fn a_loader_offset_can_reach_another_memory_region() {
        let mut memory = ConsoleMemory::default();
        // vertex data at physical 0x20000100, virtual 0x14000100.
        for (i, value) in [1.5f32, -2.0, 0.25, 1.0].iter().enumerate() {
            memory.write(0x1400_0100 + i as u32 * 4, &value.to_le_bytes());
        }

        let mut registers = vec![0u32; 0x300];
        registers[REG_ATTRIBUTE_FORMAT_LOW] = 0xF; // attribute 0, four floats
        registers[REG_ATTRIBUTE_LOADER] = 0x0800_0100;
        registers[REG_ATTRIBUTE_LOADER + 2] = (1 << 28) | (16 << 16);
        let layout = VertexLayout::read(&registers);

        let input = fetch_vertex(&registers, &mut memory, 0x1800_0000, &layout, &[shader::ZERO; 16], 0);
        assert_eq!(input[0], [1.5, -2.0, 0.25, 1.0]);
    }

    const COLOR: u32 = 0x1000;
    const DEPTH: u32 = 0x3000;

    /// the inverse of decode_float24, for normal values.
    fn float24(value: f32) -> u32 {
        if value == 0.0 {
            return 0;
        }
        let bits = value.to_bits();
        let exponent = ((bits >> 23) & 0xFF) - 127 + 63;
        ((bits >> 31) << 23) | (exponent << 16) | ((bits >> 7) & 0xFFFF)
    }

    /// an 8x8 RGBA8 target with color writes on and a D24S8 buffer beside it.
    fn rasterize_shaded<M: GpuMemory>(registers: &[u32], memory: &mut M, resources: &mut Resources, shaded: &[Vertex]) -> u32 {
        rasterize(registers, memory, resources, Vertices::Shaded(shaded))
    }

    fn target_registers() -> Vec<u32> {
        let mut registers = vec![0u32; 0x300];
        registers[REG_VIEWPORT_WIDTH] = float24(4.0);
        registers[REG_VIEWPORT_HEIGHT] = float24(4.0);
        registers[REG_COLOR_BUFFER_ADDRESS] = COLOR >> 3;
        registers[REG_DEPTH_BUFFER_ADDRESS] = DEPTH >> 3;
        registers[REG_DEPTH_BUFFER_FORMAT] = 3;
        registers[REG_FRAMEBUFFER_DIMENSIONS] = 8 | (7 << 12) | 1 << 24;
        registers[REG_COLOR_BUFFER_WRITE] = 0xF;
        registers[REG_DEPTH_STENCIL_WRITE] = 0x3;
        registers[REG_DEPTH_COLOR_MASK] = 0xF << 8;
        registers[REG_LOGIC_OP] = 3;
        registers
    }

    /// a triangle covering the whole target at clip-space depth z.
    fn cover(z: f32, color: Vec4) -> Vec<Vertex> {
        [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]]
            .into_iter()
            .map(|[x, y]| Vertex { clip: [x, y, z, 1.0], color, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] })
            .collect()
    }

    fn pixels(memory: &mut ConsoleMemory) -> Vec<[u8; 4]> {
        (0..64)
            .map(|i| {
                let mut raw = [0u8; 4];
                memory.read(COLOR + i * 4, &mut raw);
                ColorFormat::Rgba8.decode(&raw)
            })
            .collect()
    }

    const RED: Vec4 = [1.0, 0.0, 0.0, 1.0];
    const GREEN: Vec4 = [0.0, 1.0, 0.0, 1.0];
    const BLUE: Vec4 = [0.0, 0.0, 1.0, 1.0];

    /// with bit 0 of GPUREG_STENCIL_TEST clear the test passes always, but
    /// its operations still change the stencil, as Star Fox 64 3D's shadow
    /// volumes need: a draw marks where a later one testing it fills.
    #[test]
    fn the_stencil_changes_with_its_test_off() {
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0; 4] };
        // the lower left, its long edge through no pixel's center
        let triangle = [vertex(-1.0, -1.0), vertex(1.1, -1.0), vertex(-1.0, 1.1)];
        let mut alone = ConsoleMemory::default();
        rasterize_shaded(&target_registers(), &mut alone, &mut Resources::default(), &triangle);
        let expected = pixels(&mut alone);
        assert!(expected.contains(&[0; 4]) && expected.contains(&[255, 0, 0, 255]));

        let mut memory = ConsoleMemory::default();
        // the triangle with no colors and the test off, replacing the
        // stencil with 1 where it draws
        let mut marking = target_registers();
        marking[REG_DEPTH_COLOR_MASK] = 0;
        marking[REG_STENCIL_TEST] = (1 << 4) | (0xFF << 8) | (1 << 16);
        marking[REG_STENCIL_OP] = 2 << 8;
        rasterize_shaded(&marking, &mut memory, &mut Resources::default(), &triangle);
        // then all of the target where the stencil is 1
        let mut testing = target_registers();
        testing[REG_STENCIL_TEST] = 1 | (2 << 4) | (1 << 16) | (0xFF << 24);
        rasterize_shaded(&testing, &mut memory, &mut Resources::default(), &cover(-0.5, RED));
        assert_eq!(pixels(&mut memory), expected);
    }

    /// a buffer upside down, bit 24 of its dimensions clear, gets in its
    /// first rows what the same draw puts in its last ones, and the same
    /// triangles cull.
    #[test]
    fn a_buffer_upside_down_has_the_drawing_turned_over() {
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0; 4] };
        // the lower left of the window, wound counter-clockwise
        let triangle = [vertex(-1.0, -1.0), vertex(0.5, -1.0), vertex(-1.0, 0.25)];
        // which pixels it covers, row after row of memory
        let drawn = |flag: u32, cull: u32| {
            let mut registers = target_registers();
            registers[REG_FRAMEBUFFER_DIMENSIONS] = 8 | (7 << 12) | flag;
            registers[REG_FACE_CULLING] = cull;
            let mut memory = ConsoleMemory::default();
            rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &triangle);
            let pixels = pixels(&mut memory);
            (0..8).map(|row| (0..8).map(|x| pixels[(crate::format::morton_offset(x, row, 8, 4) / 4) as usize] != [0; 4]).collect()).collect::<Vec<Vec<bool>>>()
        };
        let upright = drawn(1 << 24, 0);
        assert!(upright.iter().flatten().filter(|&&on| on).count() > 8, "too little drawn to tell");
        assert!(upright[7].iter().any(|&on| on) && !upright[0].iter().any(|&on| on), "drawn at the bottom of the window");
        let turned: Vec<Vec<bool>> = upright.iter().rev().cloned().collect();
        assert_eq!(drawn(0, 0), turned);
        // keeping the counter-clockwise ones keeps it either way up, keeping
        // the clockwise ones drops it
        assert_eq!(drawn(1 << 24, 2), upright);
        assert_eq!(drawn(0, 2), turned);
        assert!(drawn(1 << 24, 1).iter().flatten().all(|&on| !on));
        assert!(drawn(0, 1).iter().flatten().all(|&on| !on));
    }

    /// a viewport wider and taller than the buffer leaves the buffer its own
    /// rows, with what it draws past them cut off.
    #[test]
    fn a_viewport_past_the_buffer_is_cut_off_there() {
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0; 4] };
        // the lower left 8x8 of a 16x16 viewport, then the same of an 8x8 one
        let drawn = |viewport: f32, edge: f32| {
            let mut registers = target_registers();
            registers[REG_VIEWPORT_WIDTH] = float24(viewport);
            registers[REG_VIEWPORT_HEIGHT] = float24(viewport);
            let mut memory = ConsoleMemory::default();
            rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &[vertex(-1.0, -1.0), vertex(edge, -1.0), vertex(-1.0, edge)]);
            let mut after = [0; 4];
            memory.read(COLOR + 8 * 8 * 4, &mut after);
            assert_eq!(after, [0; 4], "drawn past the buffer");
            pixels(&mut memory)
        };
        let alone = drawn(4.0, 0.3);
        assert!(alone.contains(&[0; 4]) && alone.contains(&[255, 0, 0, 255]));
        assert_eq!(drawn(8.0, -0.35), alone);
    }

    /// titles map depth with a scale of -1, so near is 1, and keep the
    /// nearer surface with a GREATER test against a buffer cleared to 0.
    #[test]
    fn reversed_depth_keeps_the_nearer_surface() {
        let mut registers = target_registers();
        registers[REG_VIEWPORT_DEPTH_RANGE] = float24(-1.0);
        registers[REG_DEPTHMAP_ENABLE] = 1;
        // test enabled, GREATER, with writes.
        registers[REG_DEPTH_COLOR_MASK] |= 1 | (6 << 4) | (1 << 12);

        let mut memory = ConsoleMemory::default();
        rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.2, RED));
        rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.8, GREEN));
        rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.3, BLUE));
        assert!(pixels(&mut memory).iter().all(|&p| p == [0, 255, 0, 255]));
    }

    #[test]
    fn the_stencil_test_masks_pixels() {
        let mut registers = target_registers();
        // stencil, enabled, EQUAL, write mask 0xFF, reference 1, compare 0xFF.
        registers[REG_STENCIL_TEST] = 1 | (2 << 4) | (0xFF << 8) | (1 << 16) | (0xFF << 24);
        let mut memory = ConsoleMemory::default();
        // half the samples hold a stencil of 1.
        for sample in 0..32 {
            memory.write(DEPTH + sample * 4 + 3, &[1]);
        }
        let written = rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.5, RED));
        assert_eq!(written, 32);
    }

    /// a floor-like triangle with its far corner behind the camera, the part in
    /// front of the camera covers everything above its near edge.
    #[test]
    fn a_triangle_crossing_the_camera_is_clipped_not_dropped() {
        let registers = target_registers();
        let mut memory = ConsoleMemory::default();
        let vertex = |clip: Vec4| Vertex { clip, color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] };
        let triangle = [
            vertex([-1.0, -1.0, -0.5, 1.0]),
            vertex([1.0, -1.0, -0.5, 1.0]),
            vertex([0.0, 2.0, 0.5, -1.0]),
        ];
        let written = rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &triangle);
        assert_eq!(written, 64);
    }

    #[test]
    fn the_color_mask_keeps_channels_it_does_not_write() {
        let mut registers = target_registers();
        registers[REG_DEPTH_COLOR_MASK] = 1 << 8; // red only
        let mut memory = ConsoleMemory::default();
        for i in 0..64 {
            let mut raw = [0u8; 4];
            ColorFormat::Rgba8.encode([10, 20, 30, 40], &mut raw);
            memory.write(COLOR + i * 4, &raw);
        }
        rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.5, [1.0, 1.0, 1.0, 1.0]));
        assert!(pixels(&mut memory).iter().all(|&p| p == [255, 20, 30, 40]));
    }

    /// the two triangles of a quad cover each pixel exactly once, including
    /// along the diagonal they share.
    #[test]
    fn a_quad_covers_every_pixel_once() {
        let registers = target_registers();
        let mut memory = ConsoleMemory::default();
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] };
        let quad = [
            vertex(-1.0, -1.0),
            vertex(1.0, -1.0),
            vertex(1.0, 1.0),
            vertex(-1.0, -1.0),
            vertex(1.0, 1.0),
            vertex(-1.0, 1.0),
        ];
        assert_eq!(rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &quad), 64);
    }

    /// a draw big enough to be split over threads covers the same pixels,
    /// each once, that it would on one.
    #[test]
    fn a_big_draw_split_over_threads_covers_every_pixel_once() {
        const BIG_COLOR: u32 = 0x10_0000;
        const BIG_DEPTH: u32 = 0x20_0000;
        let mut registers = target_registers();
        registers[REG_VIEWPORT_WIDTH] = float24(128.0);
        registers[REG_VIEWPORT_HEIGHT] = float24(128.0);
        registers[REG_COLOR_BUFFER_ADDRESS] = BIG_COLOR >> 3;
        registers[REG_DEPTH_BUFFER_ADDRESS] = BIG_DEPTH >> 3;
        registers[REG_FRAMEBUFFER_DIMENSIONS] = 256 | (255 << 12) | 1 << 24;
        let mut memory = ConsoleMemory::default();
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] };
        let quad = [
            vertex(-1.0, -1.0),
            vertex(1.0, -1.0),
            vertex(1.0, 1.0),
            vertex(-1.0, -1.0),
            vertex(1.0, 1.0),
            vertex(-1.0, 1.0),
        ];
        assert_eq!(rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &quad), 256 * 256);
        for i in 0..256 * 256 {
            let mut raw = [0u8; 4];
            memory.read(BIG_COLOR + i * 4, &mut raw);
            assert_eq!(ColorFormat::Rgba8.decode(&raw), [255, 0, 0, 255], "pixel {i}");
        }
    }

    /// culling keeps the winding the register asks for and drops the other.
    #[test]
    fn face_culling_keeps_one_winding() {
        let vertex = |x: f32, y: f32| Vertex { clip: [x, y, -0.5, 1.0], color: RED, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] };
        // counter-clockwise with y up.
        let triangle = [vertex(-1.0, -1.0), vertex(3.0, -1.0), vertex(-1.0, 3.0)];
        for (mode, expected) in [(0, 64), (1, 0), (2, 64)] {
            let mut registers = target_registers();
            registers[REG_FACE_CULLING] = mode;
            let mut memory = ConsoleMemory::default();
            assert_eq!(rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &triangle), expected, "mode {mode}");
        }
    }

    /// window y counts up from the bottom of the buffer, whose rows are
    /// both of its corners are drawn, its rows counted from the bottom as the
    /// viewport's are.
    #[test]
    fn a_scissor_box_keeps_the_drawing_inside_it() {
        let mut registers = target_registers();
        registers[REG_SCISSOR_MODE] = 3;
        registers[REG_SCISSOR_START] = 2 | 1 << 16;
        registers[REG_SCISSOR_END] = 4 | 2 << 16;
        let mut memory = ConsoleMemory::default();
        rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.5, RED));
        let drawn = pixels(&mut memory);
        for (row, x) in (0..8).flat_map(|row| (0..8).map(move |x| (row, x))) {
            let red = drawn[crate::format::morton_offset(x, row, 8, 1) as usize] == [255, 0, 0, 255];
            assert_eq!(red, (2..=4).contains(&x) && (5..=6).contains(&row), "row {row}, column {x}");
        }
    }

    /// stored top first, a viewport over the upper half of an 8x8 buffer
    /// fills its first four rows in memory and leaves the rest alone.
    #[test]
    fn a_viewport_offset_places_the_image_from_the_bottom() {
        let mut registers = target_registers();
        registers[REG_VIEWPORT_HEIGHT] = float24(2.0);
        registers[REG_VIEWPORT_XY] = 4 << 16;
        let mut memory = ConsoleMemory::default();
        assert_eq!(rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &cover(-0.5, RED)), 32);
        for row in 0..8 {
            for x in 0..8 {
                let index = crate::format::morton_offset(x, row, 8, 1);
                let mut raw = [0u8; 4];
                memory.read(COLOR + index * 4, &mut raw);
                let red = ColorFormat::Rgba8.decode(&raw) == [255, 0, 0, 255];
                assert_eq!(red, row < 4, "row {row}, column {x}");
            }
        }
    }

    #[test]
    fn clamp_to_border_reads_the_border_color() {
        let texture = |wrap: Wrap| BoundTexture {
            drawn: None,
            cube: false,
            packed: None,
            replacement: None,
            token: Arc::new(()),
            texels: vec![[0xFF; 4]; 8 * 8].into(),
            linear: false,
            wrap_s: wrap,
            wrap_t: wrap,
            width: 8,
            height: 8,
            border: RED,
            levels: 1,
            lod: Lod::default(),
        };
        let white = [1.0; 4];
        assert_eq!(texture(Wrap::ClampToBorder).texel(-1, 3), RED);
        assert_eq!(texture(Wrap::ClampToBorder).texel(3, 8), RED);
        assert_eq!(texture(Wrap::ClampToBorder).texel(3, 3), white);
        assert_eq!(texture(Wrap::ClampToEdge).texel(-1, 3), white);
    }

    /// a texture is checked once, and again after a draw or a flush over it,
    /// or outside fast mode in the next list.
    #[test]
    fn textures_are_checked_once_a_list_unless_written_over() {
        let mut cache = TextureCache::default();
        let key = (0x7100_1000, TextureFormat::Rgba8, 8, 8, false, 1);
        cache.begin_list();
        assert!(cache.checked(key, 256).is_none(), "never seen");
        cache.decoded(key, &[0x11; 256], crate::journal::now());
        assert!(cache.checked(key, 256).is_some());
        cache.wrote(0x7100_5000, 0x100);
        assert!(cache.checked(key, 256).is_some(), "a draw somewhere else");
        cache.wrote(0x7100_1080, 0x10);
        assert!(cache.checked(key, 256).is_none(), "a draw over it");
        cache.decoded(key, &[0x11; 256], crate::journal::now());
        assert!(cache.checked(key, 256).is_some(), "checked again after the draw");
        crate::journal::note(0x7100_10F0, 0x20);
        assert!(cache.checked(key, 256).is_none(), "a flush over it");
        cache.decoded(key, &[0x11; 256], crate::journal::now());
        cache.begin_list();
        assert!(cache.checked(key, 256).is_none(), "a new list");
    }

    #[test]
    fn the_texture_cache_notices_changed_bytes() {
        let mut cache = TextureCache::default();
        let key = (0x1000, TextureFormat::Rgba8, 8, 8, false, 1);
        let first = cache.decoded(key, &[0x11; 256], 0).0;
        let again = cache.decoded(key, &[0x11; 256], 0).0;
        assert!(Arc::ptr_eq(&first, &again));
        let changed = cache.decoded(key, &[0x22; 256], 0).0;
        assert_ne!(first[0], changed[0]);
    }

    #[test]
    fn a_texture_the_gpu_holds_lets_go_of_its_bytes() {
        let mut cache = TextureCache::default();
        let key = (0x1000, TextureFormat::Rgba8, 8, 8, true, 1);
        let (texels, _, _, held) = cache.decoded(key, &[0x11; 256], 0);
        assert_eq!(texels.len(), 64);
        let (texels, _, _, token) = cache.decoded(key, &[0x11; 256], 0);
        assert!(texels.is_empty() && Arc::ptr_eq(&held, &token), "the gpu has them");
        drop((held, token));
        let (texels, _, _, _) = cache.decoded(key, &[0x11; 256], 0);
        assert_eq!(texels.len(), 64, "decoded again once the gpu let go");
    }

    /// a texture's smaller sizes follow it as the unit's largest level of
    /// detail allows, none under 8 texels a side, each half the last.
    #[test]
    fn a_texture_has_as_many_sizes_as_its_unit_allows() {
        let mut registers = vec![0u32; 0x300];
        let base = TEXTURE_UNIT_BASES[0];
        registers[base + 3] = 5 << 16;
        assert_eq!(level_count(&registers, base, 64, 32), 3);
        registers[base + 3] = 1 << 16;
        assert_eq!(level_count(&registers, base, 64, 32), 2);
        let levels: Vec<_> = texture_levels(TextureFormat::Etc1, 64, 32, 3).collect();
        assert_eq!(levels, [(64, 32, 0), (32, 16, 1024), (16, 8, 1280)]);
    }

    /// a projected texture divides its coordinates by set 0's w: a quad with
    /// u and v twice over and a w of 2 samples as the plain quad does, and
    /// the same quad unprojected does not.
    #[test]
    fn a_projected_texture_divides_by_set_0s_w() {
        const TEXTURE: u32 = 0x5000;
        let mut registers = target_registers();
        registers[REG_TEXTURE_CONFIG] = 1;
        registers[REG_TEXTURE0_ADDRESS] = TEXTURE >> 3;
        registers[REG_TEXTURE0_DIMENSIONS] = 8 << 16 | 8;
        // stage 0 takes unit 0's color, the rest pass it on
        registers[0xC0] = 0x0003_0003;
        for stage in [0xC8, 0xD0, 0xD8, 0xF0, 0xF8] {
            registers[stage] = 0x000F_000F;
        }
        let draw = |registers: &[u32], scale: f32, gpu: bool| {
            let mut resources = Resources::default();
            #[cfg(feature = "gles")]
            if gpu {
                resources.hardware = HostRenderer::new().ok();
            }
            let mut memory = ConsoleMemory::default();
            for (x, y) in (4..8).flat_map(|x| (0..8).map(move |y| (x, y))) {
                memory.write(TEXTURE + crate::format::morton_offset(x, y, 8, 4), &[0xFF; 4]);
            }
            let corner = |x: f32, y: f32| Vertex {
                clip: [x, y, -0.5, 1.0],
                color: RED,
                texcoords: [[(x + 1.0) / 2.0 * scale, (y + 1.0) / 2.0 * scale], [0.0; 2], [0.0; 2]],
                quaternion: [0.0, 0.0, 0.0, 1.0],
                view: [0.0, 0.0, 0.0, scale],
            };
            let quad = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| corner(x, y));
            rasterize_shaded(registers, &mut memory, &mut resources, &quad);
            #[cfg(feature = "gles")]
            if let Some(hardware) = resources.hardware.as_mut() {
                hardware.flush(&mut memory).unwrap();
            }
            pixels(&mut memory)
        };
        let plain = draw(&registers, 1.0, false);
        assert_ne!(plain[0], plain[16], "the texture's two halves");
        let unprojected = draw(&registers, 2.0, false);
        registers[TEXTURE_UNIT_BASES[0] + 2] = 3 << 28;
        assert_eq!(draw(&registers, 2.0, false), plain, "on the CPU");
        assert_eq!(draw(&registers, 2.0, true), plain, "on the GPU");
        assert_ne!(unprojected, plain);
    }

    /// a pixel centered on an edge goes to the triangle on its right, or
    /// above a flat edge, and a corner a hair off a center counts as on it.
    #[test]
    fn edges_through_pixel_centers_follow_the_pica() {
        let registers = target_registers();
        let corner = |x: f32, y: f32| Vertex {
            clip: [x / 4.0 - 1.0, y / 4.0 - 1.0, -0.5, 1.0],
            color: RED,
            texcoords: [[0.0; 2]; 3],
            quaternion: [0.0, 0.0, 0.0, 1.0],
            view: [0.0, 0.0, 0.0, 1.0],
        };
        for (left, right) in [(1.5, 3.5), (1.4999967, 3.499992)] {
            let quad = [(left, 1.5), (right, 1.5), (right, 3.5), (left, 1.5), (right, 3.5), (left, 3.5)];
            let mut memory = ConsoleMemory::default();
            rasterize_shaded(&registers, &mut memory, &mut Resources::default(), &quad.map(|(x, y)| corner(x, y)));
            // the rows as the window counts them, from the bottom
            let covered: Vec<(u32, u32)> = (0..8)
                .flat_map(|y| (0..8).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let mut raw = [0u8; 4];
                    memory.read(COLOR + crate::format::morton_offset(x, 7 - y, 8, 4), &mut raw);
                    raw != [0; 4]
                })
                .collect();
            assert_eq!(covered, [(1, 1), (2, 1), (1, 2), (2, 2)]);
        }
    }

    /// a pixel whose center sits on an edge, or just beside a steep one,
    /// goes to the same triangle on the GPU as in software.
    #[cfg(feature = "gles")]
    #[test]
    fn the_gpu_covers_the_same_pixels() {
        let Ok(hardware) = HostRenderer::new() else { return };
        const SIZE: u32 = 32;
        let mut registers = target_registers();
        registers[REG_VIEWPORT_WIDTH] = float24(SIZE as f32 / 2.0);
        registers[REG_VIEWPORT_HEIGHT] = float24(SIZE as f32 / 2.0);
        registers[REG_FRAMEBUFFER_DIMENSIONS] = SIZE | ((SIZE - 1) << 12) | 1 << 24;

        let mut seed = 1u32;
        let mut random = move |range: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % range
        };
        // corners on a sixteenth of a pixel, which every GPU places exactly,
        // half of them on pixel centers
        let mut coordinate = || {
            let sixteenths = random(SIZE * 16 + 1);
            let sixteenths = if random(2) == 0 { sixteenths / 8 * 8 + 8 } else { sixteenths };
            (sixteenths as f32 / 16.0) / (SIZE as f32 / 2.0) - 1.0
        };
        let mut software = ConsoleMemory::default();
        let mut gpu = ConsoleMemory::default();
        let mut resources = Resources { hardware: Some(hardware), ..Default::default() };
        let mut differing = 0;
        // one at a time over a cleared buffer, so that every edge shows
        for _ in 0..200 {
            let triangle: Vec<Vertex> = (0..3)
                .map(|_| Vertex {
                    clip: [coordinate(), coordinate(), -0.5, 1.0],
                    color: RED,
                    texcoords: [[0.0; 2]; 3],
                    quaternion: [0.0, 0.0, 0.0, 1.0],
                    view: [0.0, 0.0, 0.0, 1.0],
                })
                .collect();
            let cleared = vec![0u8; (SIZE * SIZE * 4) as usize];
            software.write(COLOR, &cleared);
            gpu.write(COLOR, &cleared);
            rasterize_shaded(&registers, &mut software, &mut Resources::default(), &triangle);
            rasterize_shaded(&registers, &mut gpu, &mut resources, &triangle);
            resources.hardware.as_mut().unwrap().flush(&mut gpu).unwrap();
            differing += (0..SIZE * SIZE)
                .filter(|i| {
                    let (mut a, mut b) = ([0u8; 4], [0u8; 4]);
                    software.read(COLOR + i * 4, &mut a);
                    gpu.read(COLOR + i * 4, &mut b);
                    a != b
                })
                .count();
        }
        assert_eq!(differing, 0);
    }

    /// a buffer the CPU wrote over after the GPU drew into it keeps what the
    /// CPU wrote, a title may have freed the buffer and kept something else
    /// there.
    #[cfg(feature = "gles")]
    #[test]
    fn a_write_back_leaves_memory_the_cpu_wrote_since() {
        let Ok(hardware) = HostRenderer::new() else { return };
        const SIZE: u32 = 32;
        let mut registers = target_registers();
        registers[REG_VIEWPORT_WIDTH] = float24(SIZE as f32 / 2.0);
        registers[REG_VIEWPORT_HEIGHT] = float24(SIZE as f32 / 2.0);
        registers[REG_FRAMEBUFFER_DIMENSIONS] = SIZE | ((SIZE - 1) << 12) | 1 << 24;
        let corner = |x: f32, y: f32| Vertex {
            clip: [x, y, -0.5, 1.0],
            color: RED,
            texcoords: [[0.0; 2]; 3],
            quaternion: [0.0, 0.0, 0.0, 1.0],
            view: [0.0, 0.0, 0.0, 1.0],
        };
        let whole = [corner(-1.0, -1.0), corner(3.0, -1.0), corner(-1.0, 3.0)];
        let mut software = ConsoleMemory::default();
        let mut gpu = ConsoleMemory::default();
        let mut resources = Resources { hardware: Some(hardware), ..Default::default() };
        let cleared = vec![0u8; (SIZE * SIZE * 4) as usize];
        software.write(COLOR, &cleared);
        gpu.write(COLOR, &cleared);
        rasterize_shaded(&registers, &mut software, &mut Resources::default(), &whole);
        rasterize_shaded(&registers, &mut gpu, &mut resources, &whole);
        gpu.write(COLOR + 64, &[0xAB; 16]);
        resources.hardware.as_mut().unwrap().flush(&mut gpu).unwrap();
        let (mut kept, mut beside, mut drawn) = ([0u8; 16], [0u8; 16], [0u8; 16]);
        gpu.read(COLOR + 64, &mut kept);
        gpu.read(COLOR + 512, &mut beside);
        software.read(COLOR + 512, &mut drawn);
        assert_eq!(kept, [0xAB; 16]);
        assert_eq!(beside, [0; 16]);
        assert_ne!(drawn, [0; 16]);
    }

    /// an opaque quad over all of its target, inside an older and bigger
    /// drawing, leaves that one's rows before and after it.
    #[cfg(feature = "gles")]
    #[test]
    fn a_quad_over_its_whole_target_leaves_the_rest_of_a_drawing_there() {
        let Ok(hardware) = HostRenderer::new() else { return };
        let mut resources = Resources { hardware: Some(hardware), ..Default::default() };
        let corner = |[x, y]: [f32; 2], color| Vertex { clip: [x, y, -0.5, 1.0], color, texcoords: [[0.0; 2]; 3], quaternion: [0.0, 0.0, 0.0, 1.0], view: [0.0, 0.0, 0.0, 1.0] };
        let quad = |color| [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [1.0, 1.0]].map(|at| corner(at, color));
        let target = |addr: u32, (width, height): (u32, u32)| {
            let mut registers = target_registers();
            registers[REG_VIEWPORT_WIDTH] = float24(width as f32 / 2.0);
            registers[REG_VIEWPORT_HEIGHT] = float24(height as f32 / 2.0);
            registers[REG_COLOR_BUFFER_ADDRESS] = addr >> 3;
            registers[REG_FRAMEBUFFER_DIMENSIONS] = width | ((height - 1) << 12) | 1 << 24;
            registers
        };
        // in the middle, at its start and at its end, in rows alike, of
        // another width and ending within a row of tiles
        for (at, size) in [(0x800, (32, 16)), (0, (32, 24)), (0x1800, (32, 16)), (0x800, (16, 24)), (0x400, (64, 8))] {
            let (mut software, mut gpu) = (ConsoleMemory::default(), ConsoleMemory::default());
            for (registers, color) in [(target(COLOR, (32, 64)), RED), (target(COLOR + at, size), BLUE), (target(COLOR + at, size), GREEN)] {
                rasterize_shaded(&registers, &mut software, &mut Resources::default(), &quad(color));
                rasterize_shaded(&registers, &mut gpu, &mut resources, &quad(color));
            }
            resources.hardware.as_mut().unwrap().flush(&mut gpu).unwrap();
            let read = |memory: &mut ConsoleMemory| {
                let mut bytes = vec![0; 0x2000];
                memory.read(COLOR, &mut bytes);
                bytes
            };
            let (drawn, expected) = (read(&mut gpu), read(&mut software));
            assert!(expected.chunks(4).any(|p| p != expected.chunks(4).next().unwrap()), "both are there");
            assert!(drawn == expected, "{size:?} at {at:x}");
        }
    }

    /// vertices the GPU shades come out as the CPU shades them, clipped and
    /// culled the same, through a program with a loop, a call, both kinds
    /// of if, indexed uniforms and an output past a gap in the mask.
    #[cfg(feature = "gles")]
    #[test]
    #[ignore = "OpenGL ES writes back zero depth when every triangle is culled"]
    fn the_gpu_shades_like_the_cpu() {
        let Ok(hardware) = HostRenderer::new() else { return };
        const SIZE: u32 = 32;
        const IDENTITY: u32 = 0x1B << 5 | 0x1B << 14 | 0x1B << 23;
        let mut unit = ShaderUnit::new();
        let descriptors = [
            0xF | IDENTITY,
            0x8 | IDENTITY,
            0x4 | IDENTITY,
            0x2 | IDENTITY,
            0x1 | IDENTITY,
            // w, a.w times b.x plus c.y
            0x1 | 0x1B << 5 | 0x55 << 23,
            // x, the first source's z
            0x8 | 0xAA << 5,
            0xE | IDENTITY,
            // the second source's x everywhere
            0xF | 0x1B << 5,
        ];
        unit.descriptors[..descriptors.len()].copy_from_slice(&descriptors);
        let op = |opcode: u32, destination: u32, src1: u32, src2: u32, index: u32, descriptor: u32| {
            opcode << 26 | destination << 21 | index << 19 | src1 << 12 | src2 << 7 | descriptor
        };
        let flow = |opcode: u32, condition: u32, destination: u32, count: u32| {
            opcode << 26 | condition << 22 | destination << 10 | count
        };
        let program = [
            op(0x12, 0, 0x02, 0, 0, 1),
            // the matrix at c1 through a0.x, which v2 sets to one
            op(0x02, 0, 0x20, 0x00, 1, 1),
            op(0x02, 0, 0x21, 0x00, 1, 2),
            op(0x02, 0, 0x22, 0x00, 1, 3),
            op(0x02, 0, 0x23, 0x00, 1, 4),
            op(0x13, 0x10, 0x2A, 0, 0, 0),
            // r0 is c5 + c6 + c7
            flow(0x29, 0, 7, 0),
            op(0x00, 0x10, 0x25, 0x10, 3, 0),
            flow(0x27, 0, 10, 1),
            op(0x08, 2, 0x01, 0x10, 0, 0),
            op(0x13, 2, 0x01, 0, 0, 0),
            // c8.x < v1.x and c8.y > v1.y
            0x2E << 26 | 2 << 24 | 4 << 21 | 0x28 << 12 | 0x01 << 7,
            flow(0x28, 0b1010, 14, 0),
            0x38 << 26 | 2 << 24 | 0x01 << 17 | 0x29 << 10 | 0x10 << 5 | 5,
            flow(0x24, 0, 20, 3),
            0x22 << 26,
        ];
        unit.program[..program.len()].copy_from_slice(&program);
        unit.program[20] = op(0x0E, 0x11, 0x29, 0, 0, 6);
        unit.program[21] = op(0x08, 0x12, 0x01, 0x11, 0, 8);
        unit.program[22] = op(0x0D, 2, 0x12, 0x10, 0, 7);
        let uniforms = [
            [0.0; 4],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.3, 1.0],
            [0.5, 0.1, 0.2, 0.3],
            [0.2, 0.3, 0.1, 0.3],
            [0.1, 0.2, 0.4, 0.4],
            [0.5, 0.5, 0.0, 0.0],
            [0.3, 0.0, 2.0, 0.0],
            [0.0; 4],
        ];
        unit.float_uniforms[..uniforms.len()].copy_from_slice(&uniforms);
        unit.int_uniforms[0] = [2, 0, 1, 0];
        unit.bool_uniforms = 1;
        unit.prepare();

        let mut registers = target_registers();
        registers[REG_VIEWPORT_XY] = 4 | 6 << 16;
        registers[REG_VIEWPORT_WIDTH] = float24(12.0);
        registers[REG_VIEWPORT_HEIGHT] = float24(12.0);
        registers[REG_FRAMEBUFFER_DIMENSIONS] = SIZE | ((SIZE - 1) << 12) | 1 << 24;
        registers[REG_DEPTH_COLOR_MASK] = 0xF << 8 | 1 | 4 << 4 | 1 << 12;
        registers[REG_VIEWPORT_DEPTH_RANGE] = float24(-1.0);
        registers[REG_DEPTHMAP_ENABLE] = 1;
        registers[REG_SHADER_OUTPUT_TOTAL] = 2;
        registers[REG_SHADER_OUTPUT_MAP] = 0x0302_0100;
        registers[REG_SHADER_OUTPUT_MAP + 1] = 0x0B0A_0908;
        registers[REG_VS_OUTPUT_MASK] = 0b101;

        let mut seed = 7u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let mut resources = Resources { hardware: Some(hardware), ..Default::default() };
        let (mut differing, mut drawn, mut deepest) = (0, 0, 0);
        for case in 0..36 {
            let (topology, cull) = (case % 3, case / 3 % 3);
            // half the cases reach past the near and far planes, where the
            // CPU places the vertices clipping makes on a sixteenth of a
            // pixel and the GPU the ones it clipped, which moves depth a bit
            let clipped = case >= 18;
            let (near, depth_range) = if clipped { (-1.3, 1.6) } else { (-0.7, 0.6) };
            registers[REG_PRIMITIVE_CONFIG] = topology << 8;
            registers[REG_FACE_CULLING] = cull;
            let mut inputs = vec![[shader::ZERO; shader::INPUT_REGISTERS]; 24];
            for input in &mut inputs {
                input[0] = [random() * 2.6 - 1.3, random() * 2.6 - 1.3, random() * depth_range + near, 1.0];
                input[1] = [random(), random(), random(), random()];
                input[2] = [1.0, 0.0, 0.0, 0.0];
            }
            let order: Vec<usize> = (0..12).map(|_| (random() * 24.0) as usize).collect();
            let vertices = Vertices::Unshaded { vertex_shader: &unit, geometry_shader: &unit, inputs: &inputs, order: Some(&order) };

            let mut software = ConsoleMemory::default();
            let mut gpu = ConsoleMemory::default();
            for memory in [&mut software, &mut gpu] {
                memory.write(COLOR, &vec![0u8; (SIZE * SIZE * 4) as usize]);
                memory.write(DEPTH, &vec![0xFFu8; (SIZE * SIZE * 4) as usize]);
            }
            rasterize(&registers, &mut software, &mut Resources::default(), vertices);
            rasterize(&registers, &mut gpu, &mut resources, vertices);
            resources.hardware.as_mut().unwrap().flush(&mut gpu).unwrap();
            for i in 0..SIZE * SIZE {
                let (mut a, mut b, mut da, mut db) = ([0u8; 4], [0u8; 4], [0u8; 4], [0u8; 4]);
                software.read(COLOR + i * 4, &mut a);
                gpu.read(COLOR + i * 4, &mut b);
                software.read(DEPTH + i * 4, &mut da);
                gpu.read(DEPTH + i * 4, &mut db);
                drawn += (a != [0; 4]) as u32;
                if a.iter().zip(&b).any(|(a, b)| a.abs_diff(*b) > 3) {
                    differing += 1;
                } else if !clipped {
                    let depth = |d: [u8; 4]| u32::from_le_bytes(d) & 0xFF_FFFF;
                    deepest = deepest.max(depth(da).abs_diff(depth(db)));
                }
            }
        }
        eprintln!("{differing} of {drawn} drawn pixels differ, depth by up to {deepest}");
        assert!(drawn > 2000);
        assert!(differing * 100 < drawn, "{differing} of {drawn} pixels differ");
        assert!(deepest < 1 << 8, "depth differs by {deepest}");
    }
}
