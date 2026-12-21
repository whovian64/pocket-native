//! texture binding, decoding and caching.

use super::*;

/// a texture that is rows of a buffer the GPU drew and still holds, which
/// the GPU copies instead of guest memory getting the buffer back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DrawnTexture {
    pub(crate) addr: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: ColorFormat,
}

/// texture unit 0's configuration and backing data for one draw call.
pub(super) struct BoundTexture {
    /// the texture decoded, row by row from the top, none when it is drawn
    /// or packed.
    pub(super) texels: Arc<[[u8; 4]]>,
    /// the texture in a format of its own size, for a GPU that samples it.
    pub(super) packed: Option<Packed>,
    /// the texture pack's picture drawn in its place, by a GPU.
    pub(super) replacement: Option<Arc<crate::pack::Material>>,
    /// what a GPU knows it by.
    pub(super) token: Arc<()>,
    pub(super) drawn: Option<DrawnTexture>,
    /// the six faces of a cube map in the texels, unit 0's type 1.
    pub(super) cube: bool,
    /// bilinear rather than point sampling when magnifying.
    pub(super) linear: bool,
    pub(super) wrap_s: Wrap,
    pub(super) wrap_t: Wrap,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) border: [f32; 4],
    /// how many sizes the texels hold, each half the last, and how the GPU
    /// goes between them, see Lod.
    pub(super) levels: u32,
    pub(super) lod: Lod,
}

/// how a unit goes between a texture's sizes, from GPUREG_TEXUNITi_LOD and
/// the filters in GPUREG_TEXUNITi_PARAM: the bias in 256ths, the smallest
/// and largest level the unit allows, 0 being the largest size, bilinear
/// sampling when minifying, and blending the two sizes about the level
/// rather than taking the nearer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Lod {
    pub(crate) bias: i16,
    pub(crate) min: u8,
    pub(crate) max: u8,
    pub(crate) linear: bool,
    pub(crate) between: bool,
}

/// how many sizes a unit's texture has: as many as the largest level of
/// detail GPUREG_TEXUNITi_LOD allows, each half the last, down to 8 texels
/// a side, the tiles' size.
pub(super) fn level_count(registers: &[u32], base: usize, width: u32, height: u32) -> u32 {
    let largest = (registers[base + 3] >> 16) & 0xF;
    1 + largest.min(width.trailing_zeros().min(height.trailing_zeros()).saturating_sub(3))
}

/// the width, height and byte offset of each of a texture's sizes, which
/// follow each other in memory.
pub(super) fn texture_levels(format: TextureFormat, width: u32, height: u32, levels: u32) -> impl Iterator<Item = (u32, u32, usize)> {
    let bits = format.bits_per_pixel() as u64;
    (0..levels).scan(0usize, move |offset, level| {
        let (width, height) = (width >> level, height >> level);
        let found = (width, height, *offset);
        *offset += (width as u64 * height as u64 * bits).div_ceil(8) as usize;
        Some(found)
    })
}

/// textures decoded to RGBA, kept across draws for as long as the bytes
/// they came from stay the same. decoding a texel for every sample, four
/// of them when filtering, costs far more than looking one up.
#[derive(Default)]
pub struct TextureCache {
    /// by address, format and size.
    entries: rustc_hash::FxHashMap<TextureKey, Decoded>,
    texels: usize,
    /// counts command lists.
    pub(super) list: u64,
    /// where the draws of this list wrote, as address and length. draws
    /// leave memory as it was, but the software path writes what it drew
    /// there when the list ends.
    written: Vec<(u32, u32)>,
    /// the texture pack whose pictures replace textures, and where a
    /// texture is laid out to hash it as Citra did.
    pack: Option<Arc<crate::pack::Pack>>,
    rows: Vec<u8>,
    /// textures found changed though the journal had no write over them,
    /// checked every list from then on; those still unwritten a while later,
    /// the list, stamp, address and length, as a title flushing everything
    /// may flush just after, and the 64 KiB blocks they were in, the title
    /// writing them without a flush, all checked every list past the third.
    unflushed: rustc_hash::FxHashSet<u32>,
    suspects: Vec<(u64, u64, u32, u32)>,
    regions: Vec<u32>,
    /// cube maps' faces and the six together, the last few.
    cubes: Vec<([Arc<[[u8; 4]]>; 6], Arc<[[u8; 4]]>, Arc<()>)>,
}

/// address, format, size, and whether it is packed for a GPU.
/// address, format, width, height, whether it packs, and how many sizes.
type TextureKey = (u32, TextureFormat, u32, u32, bool, u32);

/// a texture as a GPU stores it, and how.
pub(crate) type Packed = (crate::texture::Packing, Arc<[u8]>);

/// a texture's texels, packed or not, the texture pack's picture
/// replacing it, and what a GPU knows it by.
type Found = (Arc<[[u8; 4]]>, Option<Packed>, Option<Arc<crate::pack::Material>>, Arc<()>);

struct Decoded {
    /// the hash of the bytes it was decoded from.
    hash: u64,
    texels: Arc<[[u8; 4]]>,
    packed: Option<Packed>,
    replacement: Option<Arc<crate::pack::Material>>,
    /// what a GPU knows it by, held by its texture there.
    token: Arc<()>,
    /// how many texels it counts for in the cache.
    size: usize,
    /// the list it was last read in, how many writes that list had made by
    /// then, the journal's stamp when it was last checked, and whether a
    /// flush of everything went over it since it was read.
    checked: (u64, usize, u64, bool),
}

impl Decoded {
    /// the texture, its bytes let go of once a GPU holds it, none when they
    /// are gone and the GPU let go of it too.
    fn found(&mut self, packs: bool) -> Option<Found> {
        let held = Arc::strong_count(&self.token) > 1;
        let hollow = self.texels.is_empty() && self.packed.is_none();
        if hollow && !held {
            return None;
        }
        if packs && held && !hollow {
            (self.texels, self.packed) = (Arc::from([]), None);
        }
        Some((self.texels.clone(), self.packed.clone(), self.replacement.clone(), self.token.clone()))
    }
}

/// set by a renderer whose GPU samples ETC1 itself.
pub(crate) static SAMPLES_ETC1: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// whether ETC1A4 goes to it so too, its alpha a texture apart.
pub(crate) static SAMPLES_ETC1A4: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// how many texels the cache holds before it starts over, 256 MiB of them.
const CACHED_TEXELS: usize = 64 * 1024 * 1024;

/// how many command lists fast mode goes without hashing a texture nothing
/// wrote over, and one only a flush of everything went over.
const TEXTURE_TRUSTED_LISTS: u64 = 600;
const TEXTURE_FLUSHED_LISTS: u64 = 64;

impl TextureCache {
    /// lets go of every texture, memory having changed whole, the pack kept.
    pub(super) fn forget(&mut self) {
        *self = TextureCache { pack: self.pack.take(), list: self.list, ..TextureCache::default() };
    }

    /// replaces textures with the pack's pictures from now on, or with none.
    pub fn set_pack(&mut self, pack: Option<Arc<crate::pack::Pack>>) {
        self.pack = pack;
        self.entries.clear();
        self.texels = 0;
    }

    /// a new command list starts.
    pub fn begin_list(&mut self) {
        self.list += 1;
        self.written.clear();
        while let Some(&(_, stamp, addr, len)) = self.suspects.first().filter(|&&(at, ..)| self.list - at >= TEXTURE_FLUSHED_LISTS) {
            self.suspects.remove(0);
            if self.regions.len() < 3 && !self.regions.contains(&(addr >> 16)) && crate::journal::written_since(stamp, addr, len).0 == crate::journal::Written::Nothing {
                self.regions.push(addr >> 16);
                if self.regions.len() == 3 {
                    log::info!("switch: textures checked every list, the title writes them without a flush ({len} bytes at {addr:08X})");
                }
            }
        }
    }

    /// a draw writes to size bytes at addr.
    pub(crate) fn wrote(&mut self, addr: u32, size: u32) {
        if self.written.last() != Some(&(addr, size)) {
            self.written.push((addr, size));
        }
    }

    /// the texture, when nothing wrote over it since it was checked, in this
    /// list, or in fast mode in one of the last few hundred: the journal has
    /// the memory a title's CPU, its services and the GPU write, and the
    /// texture is read again now and then all the same in case a write went
    /// past it.
    pub(super) fn checked(&mut self, key: TextureKey, size: u32) -> Option<Found> {
        let (list, written) = (self.list, &self.written);
        let decoded = self.entries.get_mut(&key)?;
        let (checked, writes, stamp, flushed) = decoded.checked;
        let addr = key.0;
        let (journaled, now) = crate::journal::written_since(stamp, addr, size);
        let drawn_over = checked == list
            && written[writes.min(written.len())..].iter().any(|&(start, length)| start < addr.saturating_add(size) && addr < start.saturating_add(length));
        if journaled == crate::journal::Written::Something || drawn_over {
            return None;
        }
        let flushed = flushed || journaled == crate::journal::Written::Everything;
        (decoded.checked.2, decoded.checked.3) = (now, flushed);
        // a flush of everything since leaves it trusted for a few lists, as
        // nothing at all does for a few hundred
        let lists = if flushed { TEXTURE_FLUSHED_LISTS } else { TEXTURE_TRUSTED_LISTS };
        let trusted = match crate::fast_with(crate::speedup::TEXTURES) && size as usize > SMALL_BYTES && self.regions.len() < 3 && !self.unflushed.contains(&addr) {
            true => list - checked < lists,
            false => checked == list,
        };
        trusted.then(|| decoded.found(key.4)).flatten()
    }

    /// a cube map's faces one after the other, each size's rows from the
    /// bottom up, as the PICA's coordinates meet a GPU's cube maps.
    fn cube(&mut self, faces: [Arc<[[u8; 4]]>; 6], width: u32, height: u32, levels: u32) -> (Arc<[[u8; 4]]>, Arc<()>) {
        if let Some((_, texels, token)) = self.cubes.iter().find(|(kept, ..)| kept.iter().zip(&faces).all(|(a, b)| Arc::ptr_eq(a, b))) {
            return (texels.clone(), token.clone());
        }
        let mut texels = Vec::new();
        for face in &faces {
            let mut at = 0;
            for level in 0..levels {
                let (width, height) = ((width >> level) as usize, (height >> level) as usize);
                let end = texels.len() + width * height;
                texels.extend(face.get(at..at + width * height).unwrap_or_default().rchunks(width).flatten());
                texels.resize(end, [0; 4]);
                at += width * height;
            }
        }
        let texels: Arc<[[u8; 4]]> = Arc::from(texels);
        if self.cubes.len() >= 8 {
            self.cubes.remove(0);
        }
        let token = Arc::new(());
        self.cubes.push((faces, texels.clone(), token.clone()));
        (texels, token)
    }

    /// the texture decoded from data, which was read after stamp.
    pub(super) fn decoded(&mut self, key: TextureKey, data: &[u8], stamp: u64) -> Found {
        let (_, format, width, height, packs, levels) = key;
        let hash = fingerprint(data);
        let checked = (self.list, self.written.len(), stamp, false);
        let entry = self.entries.get_mut(&key);
        let hit = entry.as_ref().is_some_and(|decoded| decoded.hash == hash);
        texture_stats(key, data.len(), hit);
        match entry {
            Some(decoded) if hit => {
                decoded.checked = checked;
                if let Some(found) = decoded.found(packs) {
                    return found;
                }
            }
            Some(old) => {
                let written = crate::journal::written_since(old.checked.2, key.0, data.len() as u32).0;
                if written != crate::journal::Written::Something {
                    if self.unflushed.len() >= 4096 {
                        self.unflushed.clear();
                    }
                    self.unflushed.insert(key.0);
                }
                if written == crate::journal::Written::Nothing && !old.checked.3 && self.regions.len() < 3 && self.suspects.len() < 16 {
                    self.suspects.push((self.list, stamp, key.0, data.len() as u32));
                }
            }
            None => {}
        }
        let count = texture_levels(format, width, height, levels).map(|(w, h, _)| (w * h) as usize).sum::<usize>();
        // a handheld in fast mode has little memory to spare, a quarter
        let limit = if crate::fast_with(crate::speedup::SMALL_CACHE) { CACHED_TEXELS / 4 } else { CACHED_TEXELS };
        if self.texels + count > limit {
            self.entries.clear();
            self.texels = 0;
        }
        // a GPU that samples the PICA's smaller formats gets them as they
        // are, ETC1 compressed, ETC1A4 so with its alpha a byte a texel
        // apart, and the rest at 1 or 2 bytes a texel, where RGBA8 is 2 to 8
        // times the memory, here and on the GPU
        // each size packed or decoded, one after the other
        let packed = packs
            .then(|| {
                let mut sizes = texture_levels(format, width, height, levels).map(|(w, h, offset)| crate::texture::pack_texels(&data[offset..], format, w, h));
                let (packing, mut bytes) = sizes.next()??;
                for size in sizes {
                    bytes.extend(size?.1);
                }
                Some((packing, bytes))
            })
            .flatten()
            .filter(|&(packing, _)| match packing {
                crate::texture::Packing::Etc1 => SAMPLES_ETC1.load(std::sync::atomic::Ordering::Relaxed),
                crate::texture::Packing::Etc1A4 => SAMPLES_ETC1A4.load(std::sync::atomic::Ordering::Relaxed),
                _ => true,
            })
            .map(|(packing, bytes)| (packing, Arc::from(bytes)));
        let texels: Arc<[[u8; 4]]> = match packed {
            Some(_) => Arc::from([]),
            None => {
                let mut texels: Arc<[[u8; 4]]> = std::iter::repeat_n([0; 4], count).collect();
                let out = Arc::get_mut(&mut texels).expect("not shared yet");
                let mut at = 0;
                for (w, h, offset) in texture_levels(format, width, height, levels) {
                    let size = (w * h) as usize;
                    crate::texture::decode_texels_into(&data[offset..], format, w, h, &mut out[at..at + size]);
                    at += size;
                }
                texels
            }
        };
        // packs hash and replace the largest size alone, the smaller ones follow it
        let base = &data[..(width as usize * height as usize * format.bits_per_pixel() as usize).div_ceil(8).min(data.len())];
        if crate::pack::recording() {
            // a packed texture has no texels here, decoded for the record alone
            let decoded = crate::texture::decode_texels(base, format, width, height);
            crate::pack::record(base, &decoded, format, width, height);
        }
        // the pack's picture for these bytes, hashed only when there is a pack
        let replacement = self.pack.as_deref().and_then(|pack| pack.find(base, format, width, height, &mut self.rows));
        let size = texels.len() + packed.as_ref().map_or(0, |(_, bytes): &Packed| bytes.len() / 4);
        let token = Arc::new(());
        let decoded = Decoded { hash, texels: texels.clone(), packed: packed.clone(), replacement: replacement.clone(), token: token.clone(), size, checked };
        if let Some(old) = self.entries.insert(key, decoded) {
            self.texels -= old.size;
        }
        self.texels += size;
        (texels, packed, replacement, token)
    }
}

/// with ZAKURO_DRAW_STATS, how many textures are hashed and decoded, and
/// which change most, every 5000 looked at.
fn texture_stats(key: TextureKey, bytes: usize, hit: bool) {
    static STATS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static COUNTS: std::sync::Mutex<Option<(u64, u64, u64, std::collections::HashMap<TextureKey, u64>)>> = std::sync::Mutex::new(None);
    if !*STATS.get_or_init(|| std::env::var_os("ZAKURO_DRAW_STATS").is_some()) {
        return;
    }
    let mut counts = COUNTS.lock().unwrap();
    let (looked, decoded, hashed, changed) = counts.get_or_insert_with(Default::default);
    *looked += 1;
    *hashed += bytes as u64;
    if !hit {
        *decoded += 1;
        *changed.entry(key).or_default() += 1;
    }
    if *looked == 5000 {
        let mut most: Vec<_> = changed.iter().collect();
        most.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        let most: Vec<String> = most.iter().take(8).map(|((addr, format, w, h, _, _), n)| format!("{addr:08x} {format:?} {w}x{h} x{n}")).collect();
        log::info!("textures: {looked} looked at, {decoded} decoded, {} KiB hashed; most decoded {most:?}", *hashed / 1024);
        *counts = None;
    }
}

/// a quick hash of a texture's bytes, to notice when they change. eight
/// running hashes side by side, which the CPU works on at once.
fn fingerprint(bytes: &[u8]) -> u64 {
    const K: u64 = 0x517C_C1B7_2722_0A95;
    let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(K);
    let mut lanes = [bytes.len() as u64, 1, 2, 3, 4, 5, 6, 7];
    let (blocks, rest) = bytes.as_chunks::<64>();
    for block in blocks {
        for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = step(*lane, u64::from_le_bytes(*word));
        }
    }
    let hash = lanes.into_iter().fold(0, step);
    let (words, rest) = rest.as_chunks::<8>();
    let hash = words.iter().fold(hash, |hash, word| step(hash, u64::from_le_bytes(*word)));
    rest.iter().fold(hash, |hash, &byte| step(hash, byte as u64))
}

/// how a texture coordinate outside 0..1 is brought back inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Wrap {
    ClampToEdge,
    /// outside the texture, the unit's border color.
    ClampToBorder,
    Repeat,
    MirroredRepeat,
}

impl Wrap {
    fn from_raw(value: u32) -> Wrap {
        // three bits, of which only the low two are documented, the upper
        // four encodings behave like these, as Citra established.
        match value & 0x7 {
            0 | 4 => Wrap::ClampToEdge,
            1 | 5 => Wrap::ClampToBorder,
            3 => Wrap::MirroredRepeat,
            _ => Wrap::Repeat,
        }
    }

    /// maps an integer texel coordinate into 0..size.
    fn apply(self, coordinate: i32, size: u32) -> u32 {
        let size = size as i32;
        let wrapped = match self {
            Wrap::ClampToEdge | Wrap::ClampToBorder => coordinate.clamp(0, size - 1),
            Wrap::Repeat => coordinate.rem_euclid(size),
            Wrap::MirroredRepeat => {
                let period = coordinate.rem_euclid(size * 2);
                if period < size {
                    period
                } else {
                    size * 2 - 1 - period
                }
            }
        };
        wrapped as u32
    }
}

impl BoundTexture {
    pub(super) fn texel(&self, x: i32, y: i32) -> [f32; 4] {
        let outside = |wrap: Wrap, coordinate: i32, size: u32| {
            wrap == Wrap::ClampToBorder && !(0..size as i32).contains(&coordinate)
        };
        if outside(self.wrap_s, x, self.width) || outside(self.wrap_t, y, self.height) {
            return self.border;
        }
        let x = self.wrap_s.apply(x, self.width);
        let y = self.wrap_t.apply(y, self.height);
        self.texels.get((y * self.width + x) as usize).map_or([0.0; 4], |texel| texel.map(|c| c as f32 / 255.0))
    }

    /// samples at (u, v), filtering the way the unit is configured.
    pub(super) fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        // PICA texture coordinates have v=0 at the bottom row.
        let fx = u * self.width as f32;
        let fy = (1.0 - v) * self.height as f32;

        if !self.linear {
            return self.texel(fx.floor() as i32, fy.floor() as i32);
        }

        // texel centers sit at half-integer positions.
        let fx = fx - 0.5;
        let fy = fy - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = fx - x0;
        let ty = fy - y0;
        let (x0, y0) = (x0 as i32, y0 as i32);

        let a = self.texel(x0, y0);
        let b = self.texel(x0 + 1, y0);
        let c = self.texel(x0, y0 + 1);
        let d = self.texel(x0 + 1, y0 + 1);
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bottom = c[i] + (d[i] - c[i]) * tx;
            top + (bottom - top) * ty
        })
    }
}

/// first register of each texture unit's block.
pub(super) const TEXTURE_UNIT_BASES: [usize; 3] = [0x081, 0x091, 0x099];

/// the words after the uniforms' procedural texture registers: the six
/// combiner stages' constant colors and the buffer color as floats, then
/// the alpha test's reference, so the fragment shader unpacks none of them.
#[cfg(feature = "gles")]
pub(super) const COLOR_WORDS: usize = 32;

#[cfg(feature = "gles")]
pub(super) fn color_words(r: &[u32]) -> impl Iterator<Item = u32> + '_ {
    const COLORS: [usize; 7] = [0x0C3, 0x0CB, 0x0D3, 0x0DB, 0x0F3, 0x0FB, 0x0FD];
    let reference = ((r[crate::registers::REG_ALPHA_TEST] >> 8) & 0xFF) as f32;
    COLORS
        .into_iter()
        .flat_map(move |register| (0..4).map(move |byte| ((r[register] >> (byte * 8) & 0xFF) as f32 / 255.0).to_bits()))
        .chain([reference.to_bits(), 0, 0, 0])
}

/// reads the configuration of one texture unit and copies its image out of
/// guest memory, or None when the unit is disabled or unusable.
/// what a unit that is on but points at no texture samples: transparent
/// black. the PICA gives the last color it fetched there, which drawing
/// can't follow, and transparent comes closest. Pokémon X and Y draw the
/// male player's cheeks with no texture, squares that an alpha test drops
/// instead of showing them black.
fn empty_texture() -> BoundTexture {
    static EMPTY: std::sync::OnceLock<(Arc<[[u8; 4]]>, Arc<()>)> = std::sync::OnceLock::new();
    let (texels, token) = EMPTY.get_or_init(|| (Arc::from([[0u8; 4]].as_slice()), Arc::new(()))).clone();
    BoundTexture {
        texels,
        packed: None,
        replacement: None,
        token,
        drawn: None,
        cube: false,
        linear: false,
        wrap_s: Wrap::Repeat,
        wrap_t: Wrap::Repeat,
        width: 1,
        height: 1,
        border: [0.0; 4],
        levels: 1,
        lod: Lod::default(),
    }
}

pub(super) fn bind_texture<M: GpuMemory>(
    registers: &[u32],
    memory: &mut M,
    cache: &mut TextureCache,
    unit: usize,
    drawn: Option<DrawnTexture>,
    packs: bool,
) -> Option<BoundTexture> {
    // one bit per unit in GPUREG_TEXUNIT_CONFIG.
    if registers[REG_TEXTURE_CONFIG] & (1 << unit) == 0 {
        return None;
    }

    let base = TEXTURE_UNIT_BASES[unit];
    let dimensions = registers[base + 1];
    let height = dimensions & 0x7FF;
    let width = (dimensions >> 16) & 0x7FF;
    // a cube map, the GPU's alone: six faces of the unit's size and format
    let cube = packs && unit == 0 && registers[base + 2] >> 28 & 7 == 1;
    let empty = || match cube {
        true => {
            static FACES: std::sync::OnceLock<(Arc<[[u8; 4]]>, Arc<()>)> = std::sync::OnceLock::new();
            let (texels, token) = FACES.get_or_init(|| (Arc::from([[0u8; 4]; 6].as_slice()), Arc::new(()))).clone();
            BoundTexture { texels, token, cube: true, ..empty_texture() }
        }
        false => empty_texture(),
    };
    if width == 0 || height == 0 {
        return Some(empty());
    }

    let format_register = if unit == 0 { base + 13 } else { base + 5 };
    let format = crate::texture::TextureFormat::from_raw(registers[format_register]);
    let address = loc_register(registers, base + 4);
    if address == 0 {
        // a unit pointed at nothing.
        return Some(empty());
    }

    let addr = memory.translate(address);
    log::trace!("texture unit {unit}: 0x{address:08X} -> 0x{addr:08X}, {width}x{height} {format:?}");
    // the smaller sizes go to a GPU, which picks between them, and one read
    // from a drawing has the one
    let levels = if packs && drawn.is_none() { level_count(registers, base, width, height) } else { 1 };
    let size = texture_levels(format, width, height, levels + 1).last().map_or(0, |(_, _, end)| end);

    let faces: Option<[u32; 6]> = cube.then(|| std::array::from_fn(|face| memory.translate(cube_face(registers, face))));
    let mut fetch = |addr: u32, packs: bool| {
        let key = (addr, format, width, height, packs, levels);
        match cache.checked(key, size as u32) {
            Some(decoded) => decoded,
            None => {
                let stamp = crate::journal::now();
                match memory.slice(addr, size) {
                    Some(data) => cache.decoded(key, data, stamp),
                    None => {
                        let mut data = vec![0u8; size];
                        memory.read(addr, &mut data);
                        cache.decoded(key, &data, stamp)
                    }
                }
            }
        }
    };
    let (texels, packed, replacement, token) = match (drawn, faces) {
        (Some(_), _) => (Arc::from([]), None, None, Arc::new(())),
        (None, Some(faces)) => {
            let faces = faces.map(|addr| fetch(addr, false).0);
            let (texels, token) = cache.cube(faces, width, height, levels);
            (texels, None, None, token)
        }
        (None, None) => fetch(addr, packs),
    };

    // filter mode in bit 1 (magnification) and 2 (minification), the wrap
    // modes for T and S in bits 8-10 and 12-14.
    let config = registers[base + 2];
    let lod = registers[base + 3];
    let max = ((lod >> 16) & 0xF).min(levels - 1);
    Some(BoundTexture {
        texels,
        packed,
        replacement,
        token,
        drawn,
        cube: cube && drawn.is_none(),
        levels,
        lod: Lod {
            // 13 bits with the sign, 8 of them a fraction
            bias: ((lod << 19) as i32 >> 19) as i16,
            min: ((lod >> 24) & 0xF).min(max) as u8,
            max: max as u8,
            linear: config & 0x4 != 0,
            between: config & (1 << 24) != 0,
        },
        linear: config & 0x2 != 0,
        wrap_t: Wrap::from_raw(config >> 8),
        wrap_s: Wrap::from_raw(config >> 12),
        width,
        height,
        // the border color register comes first in each unit's block, RGBA8
        border: registers[base].to_le_bytes().map(|c| c as f32 / 255.0),
    })
}

/// the address of a face of unit 0's cube map, +X, -X, +Y, -Y, +Z then -Z,
/// the last five sharing the first's top bits.
pub(super) fn cube_face(registers: &[u32], face: usize) -> u32 {
    let first = registers[TEXTURE_UNIT_BASES[0] + 4] & 0x0FFF_FFFF;
    let word = match face {
        0 => first,
        _ => first & !0x3F_FFFF | registers[TEXTURE_UNIT_BASES[0] + 4 + face] & 0x3F_FFFF,
    };
    word << 3
}

/// a texture unit's texture as rows of a color buffer, when it is on and in
/// a format a color buffer has.
#[cfg(feature = "gles")]
pub(super) fn drawn_texture<M: GpuMemory>(registers: &[u32], memory: &M, unit: usize) -> Option<DrawnTexture> {
    use crate::texture::TextureFormat;
    if registers[REG_TEXTURE_CONFIG] & (1 << unit) == 0 {
        return None;
    }
    let base = TEXTURE_UNIT_BASES[unit];
    let dimensions = registers[base + 1];
    let (height, width) = (dimensions & 0x7FF, (dimensions >> 16) & 0x7FF);
    let format_register = if unit == 0 { base + 13 } else { base + 5 };
    let format = match TextureFormat::from_raw(registers[format_register]) {
        TextureFormat::Rgba8 => ColorFormat::Rgba8,
        TextureFormat::Rgb8 => ColorFormat::Rgb8,
        TextureFormat::Rgba5551 => ColorFormat::Rgb5A1,
        TextureFormat::Rgb565 => ColorFormat::Rgb565,
        TextureFormat::Rgba4 => ColorFormat::Rgba4,
        _ => return None,
    };
    let address = loc_register(registers, base + 4);
    (width != 0 && height != 0 && address != 0).then(|| DrawnTexture { addr: memory.translate(address), width, height, format })
}

/// the guest memory a texture unit reads, when it is on, the smaller sizes
/// of its texture with it: Fire Emblem Awakening draws those too.
#[cfg(feature = "gles")]
pub(super) fn texture_range<M: GpuMemory>(registers: &[u32], memory: &M, unit: usize) -> Option<(u32, u32)> {
    if registers[REG_TEXTURE_CONFIG] & (1 << unit) == 0 {
        return None;
    }
    let base = TEXTURE_UNIT_BASES[unit];
    let dimensions = registers[base + 1];
    let (height, width) = (dimensions & 0x7FF, (dimensions >> 16) & 0x7FF);
    let format_register = if unit == 0 { base + 13 } else { base + 5 };
    let format = crate::texture::TextureFormat::from_raw(registers[format_register]);
    let address = loc_register(registers, base + 4);
    if width == 0 || height == 0 || address == 0 {
        return None;
    }
    let levels = level_count(registers, base, width, height);
    let (.., len) = texture_levels(format, width, height, levels + 1).last()?;
    Some((memory.translate(address), len as u32))
}
