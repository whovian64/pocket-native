//! vertex input and geometry: attribute loading, vertex shading, clipping.

use super::*;

/// values' little-endian bytes in one go.
pub(crate) fn le_bytes<const N: usize, T: Copy>(values: &[T], bytes: impl Fn(T) -> [u8; N]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * N);
    for &value in values {
        out.extend_from_slice(&bytes(value));
    }
    out
}

/// reads a float24-encoded viewport register.
pub(crate) fn read_float24(registers: &[u32], index: usize) -> f32 {
    crate::shader::isa::decode_float24(registers[index])
}

/// decodes a GPUREG_*_LOC register into a physical address.
pub(super) fn loc_register(registers: &[u32], index: usize) -> u32 {
    (registers[index] & 0x0FFF_FFFF) << 3
}

struct AttributeLoader {
    offset: u32,
    /// for each of the loader's up to twelve components, the attribute
    /// (0-11) it holds, or 12-15 for four to sixteen bytes of padding.
    components: u64,
    stride: u32,
    component_count: u32,
}

fn read_loaders(registers: &[u32]) -> [AttributeLoader; REG_ATTRIBUTE_LOADER_COUNT] {
    std::array::from_fn(|i| {
        let base = REG_ATTRIBUTE_LOADER + i * REG_ATTRIBUTE_LOADER_STRIDE;
        let word1 = registers[base + 1];
        let word2 = registers[base + 2];
        // the third word holds components 8-11 in its low half, the bytes
        // per vertex in bits [23:16] and the component count in [31:28].
        AttributeLoader {
            offset: registers[base] & 0x0FFF_FFFF,
            components: word1 as u64 | (((word2 & 0xFFFF) as u64) << 32),
            // bits 16-23, not 24-31. wasted hours on this shit
            stride: (word2 >> 16) & 0xFF,
            component_count: (word2 >> 28) & 0xF,
        }
    })
}

/// (type, component_count) for attribute slot, from the combined 64-bit
/// format register.
fn attribute_format(registers: &[u32], slot: u32) -> (u32, u32) {
    let combined =
        registers[REG_ATTRIBUTE_FORMAT_LOW] as u64 | ((registers[REG_ATTRIBUTE_FORMAT_HIGH] as u64) << 32);
    let nibble = ((combined >> (slot * 4)) & 0xF) as u32;
    (nibble & 0x3, (nibble >> 2) + 1)
}

/// byte size of one component of the given attribute type (0=byte, 1=ubyte,
/// 2=short, 3=float).
fn component_size(ty: u32) -> u32 {
    match ty {
        0 | 1 => 1,
        2 => 2,
        _ => 4,
    }
}

/// one component of an attribute, from its bytes.
fn component(bytes: &[u8], ty: u32) -> f32 {
    match ty {
        0 => bytes[0] as i8 as f32,
        1 => bytes[0] as f32,
        2 => i16::from_le_bytes([bytes[0], bytes[1]]) as f32,
        _ => f32::from_bits(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
    }
}

/// where an attribute sits in a loader's vertex.
#[derive(Clone, Copy, Default)]
struct Field {
    id: usize,
    offset: u32,
    ty: u32,
    count: u32,
}

/// up to twelve, in place rather than on the heap: a draw has at most twelve
/// arrays of at most twelve attributes, and lays them out anew every time
#[derive(Clone, Copy, Default)]
pub(super) struct Twelve<T> {
    items: [T; 12],
    len: usize,
}

impl<T> std::ops::Deref for Twelve<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items[..self.len]
    }
}

impl<'a, T> IntoIterator for &'a Twelve<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> Twelve<T> {
    fn push(&mut self, item: T) {
        self.items[self.len] = item;
        self.len += 1;
    }
}

/// one attribute array, as a vertex of it is laid out.
#[derive(Clone, Copy, Default)]
pub(super) struct LoaderLayout {
    pub(super) offset: u32,
    pub(super) stride: u32,
    /// the bytes of a vertex the fields take.
    pub(super) size: u32,
    fields: Twelve<Field>,
}

/// how the attribute arrays lay out a vertex, worked out once for a draw
/// rather than for every vertex.
#[derive(Default)]
pub(super) struct VertexLayout {
    pub(super) loaders: Twelve<LoaderLayout>,
}

/// the registers a vertex layout is read from, the attribute formats and
/// the twelve arrays.
pub(super) const LAYOUT_REGISTERS: std::ops::Range<usize> = REG_ATTRIBUTE_FORMAT_LOW..REG_ATTRIBUTE_LOADER + REG_ATTRIBUTE_LOADER_COUNT * REG_ATTRIBUTE_LOADER_STRIDE;

/// the last draw's vertex layout and the registers it was read from, which
/// the next draws mostly keep.
pub(super) struct LayoutCache {
    pub(super) registers: [u32; LAYOUT_REGISTERS.end - LAYOUT_REGISTERS.start],
    pub(super) layout: VertexLayout,
}

impl Default for LayoutCache {
    fn default() -> Self {
        LayoutCache { registers: [0; LAYOUT_REGISTERS.end - LAYOUT_REGISTERS.start], layout: VertexLayout::default() }
    }
}

impl VertexLayout {
    #[cfg(test)]
    pub(super) fn read(registers: &[u32]) -> VertexLayout {
        let mut layout = VertexLayout::default();
        layout.fill(registers);
        layout
    }

    /// the layout the registers give, in place of the one held.
    pub(super) fn fill(&mut self, registers: &[u32]) {
        let loaders = &mut self.loaders;
        loaders.len = 0;
        for loader in read_loaders(registers).iter().filter(|loader| loader.component_count > 0) {
            let mut offset = 0u32;
            let fields = &mut loaders.items[loaders.len].fields;
            fields.len = 0;
            for slot in 0..loader.component_count.min(12) {
                let id = ((loader.components >> (slot * 4)) & 0xF) as usize;
                if id >= 12 {
                    // padding, aligned to a word, then 4, 8, 12 or 16 bytes.
                    offset = offset.next_multiple_of(4) + (id as u32 - 11) * 4;
                    continue;
                }
                let (ty, count) = attribute_format(registers, id as u32);
                let size = component_size(ty);
                // each attribute starts aligned to its component size.
                offset = offset.next_multiple_of(size);
                fields.push(Field { id, offset, ty, count });
                offset += size * count;
            }
            let slot = &mut loaders.items[loaders.len];
            (slot.offset, slot.stride, slot.size) = (loader.offset, loader.stride, offset);
            loaders.len += 1;
        }
    }
}

/// fetches one vertex's attributes and lays them out as shader input
pub(super) fn fetch_vertex<M: GpuMemory>(
    registers: &[u32],
    memory: &mut M,
    // physical address of the attribute arrays.
    base: u32,
    layout: &VertexLayout,
    fixed: &[Vec4; 16],
    vertex_index: u32,
) -> [Vec4; shader::INPUT_REGISTERS] {
    // components an array does not provide read as (0, 0, 0, 1), a
    // two-component texture coordinate arrives as (u, v, 0, 1).
    let mut attributes = [[0.0, 0.0, 0.0, 1.0]; 12];
    let mut loaded = [false; 12];

    // twelve fields of sixteen bytes, and their alignment, fit
    let mut bytes = [0u8; 256];
    for loader in &layout.loaders {
        // base is physical, and a loader's offset can carry it from one
        // region into another, titles point the base at the start of VRAM and
        // reach vertex data in FCRAM through the offset.
        let vertex = memory.translate(base + loader.offset + vertex_index * loader.stride);
        let size = loader.size as usize;
        match memory.slice(vertex, size) {
            Some(slice) => bytes[..size].copy_from_slice(slice),
            None => memory.read(vertex, &mut bytes[..size]),
        }
        for field in &loader.fields {
            let size = component_size(field.ty) as usize;
            let mut value = [0.0f32, 0.0, 0.0, 1.0];
            for (i, slot) in value.iter_mut().enumerate().take(field.count as usize) {
                let at = field.offset as usize + i * size;
                *slot = component(&bytes[at..at + size], field.ty);
            }
            attributes[field.id] = value;
            loaded[field.id] = true;
        }
    }

    // attributes flagged as fixed take the value the command list set,
    // unless an array feeds them after all.
    let fixed_mask = (registers[REG_ATTRIBUTE_FORMAT_HIGH] >> 16) & 0xFFF;
    for (id, attribute) in attributes.iter_mut().enumerate() {
        if !loaded[id] && fixed_mask & (1 << id) != 0 {
            *attribute = fixed[id];
        }
    }

    let count = ((registers[REG_VS_NUM_INPUT_ATTRIBUTES] & 0xF) + 1) as usize;
    map_inputs(registers, REG_VS_BLOCK, &attributes[..count.min(12)])
}

/// places attributes in a shader unit's input registers (v0-v15), as the
/// unit's attribute permutation (in the block at block) assigns them.
pub(super) fn map_inputs(registers: &[u32], block: usize, attributes: &[Vec4]) -> [Vec4; shader::INPUT_REGISTERS] {
    let map = registers[block + SHADER_INPUT_MAP_LOW] as u64
        | ((registers[block + SHADER_INPUT_MAP_HIGH] as u64) << 32);
    let mut input = [shader::ZERO; shader::INPUT_REGISTERS];
    for (id, value) in attributes.iter().enumerate() {
        let register = ((map >> (id * 4)) & 0xF) as usize;
        input[register] = *value;
    }
    input
}

/// one vertex after shading, clip-space position plus varyings.
#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub(super) clip: Vec4,
    pub(super) color: Vec4,
    /// texture coordinate sets 0-2, each (u, v).
    pub(super) texcoords: [[f32; 2]; 3],
    /// the surface's orientation and the vector to the viewer, which
    /// fragment lighting works from, and coordinate set 0's w last, which a
    /// projected texture divides u and v by.
    pub(super) quaternion: Vec4,
    pub(super) view: Vec4,
}

impl Vertex {
    /// the vertex a fraction t of the way from self to other, which is
    /// how clipping makes new vertices where an edge crosses a plane.
    fn lerp(&self, other: &Vertex, t: f32) -> Vertex {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Vertex {
            clip: std::array::from_fn(|i| mix(self.clip[i], other.clip[i])),
            color: std::array::from_fn(|i| mix(self.color[i], other.color[i])),
            texcoords: std::array::from_fn(|set| {
                std::array::from_fn(|i| mix(self.texcoords[set][i], other.texcoords[set][i]))
            }),
            quaternion: std::array::from_fn(|i| mix(self.quaternion[i], other.quaternion[i])),
            view: std::array::from_fn(|i| mix(self.view[i], other.view[i])),
        }
    }
}

/// where each varying the rasterizer needs lives in the shader's output
/// registers, as GPUREG_SH_OUTMAP_O* describes it.
#[derive(Debug, Clone, Copy)]
struct OutputMap {
    /// (register, component) for each of x, y, z, w.
    position: [(usize, usize); 4],
    color: [Option<(usize, usize)>; 4],
    /// (u, v) of texture coordinate sets 0, 1 and 2.
    texcoords: [[Option<(usize, usize)>; 2]; 3],
    quaternion: [Option<(usize, usize)>; 4],
    view: [Option<(usize, usize)>; 3],
    texcoord0_w: Option<(usize, usize)>,
}

impl Default for OutputMap {
    fn default() -> Self {
        // the layout picasso/nihstro assign when a shader does not say
        // otherwise, used only when the registers describe nothing at all.
        OutputMap {
            position: [(0, 0), (0, 1), (0, 2), (0, 3)],
            color: [
                Some((2, 0)),
                Some((2, 1)),
                Some((2, 2)),
                Some((2, 3)),
            ],
            texcoords: [[Some((3, 0)), Some((3, 1))], [None; 2], [None; 2]],
            quaternion: [None; 4],
            view: [None; 3],
            texcoord0_w: None,
        }
    }
}

fn read_output_map(registers: &[u32]) -> OutputMap {
    let total = (registers[REG_SHADER_OUTPUT_TOTAL] & 0x7).min(7) as usize;
    if total == 0 {
        return OutputMap::default();
    }

    let mut map = OutputMap {
        position: [(0, 0), (0, 1), (0, 2), (0, 3)],
        color: [None; 4],
        texcoords: [[None; 2]; 3],
        quaternion: [None; 4],
        view: [None; 3],
        texcoord0_w: None,
    };
    let mut saw_position = false;

    for register in 0..total {
        let word = registers[REG_SHADER_OUTPUT_MAP + register];
        for component in 0..4 {
            // each byte names the semantic that output component carries.
            let semantic = ((word >> (component * 8)) & 0x1F) as usize;
            let slot = (register, component);
            match semantic {
                0..=3 => {
                    map.position[semantic] = slot;
                    saw_position = true;
                }
                4..=7 => map.quaternion[semantic - 4] = Some(slot),
                8..=11 => map.color[semantic - 8] = Some(slot),
                12..=13 => map.texcoords[0][semantic - 12] = Some(slot),
                14..=15 => map.texcoords[1][semantic - 14] = Some(slot),
                16 => map.texcoord0_w = Some(slot),
                18..=20 => map.view[semantic - 18] = Some(slot),
                22..=23 => map.texcoords[2][semantic - 22] = Some(slot),
                _ => {}
            }
        }
    }

    if !saw_position {
        return OutputMap::default();
    }
    map
}

/// runs the vertex shader over one vertex's inputs and returns the attributes
/// it outputs: the output registers its mask enables, in order, so attribute 2
/// is the third enabled one, not always o2.
fn pack_outputs(outputs: &[Vec4; shader::OUTPUT_REGISTERS], mask: u32) -> [Vec4; 16] {
    // a mask of zero is a stage nobody configured, take the registers as
    // they are rather than dropping everything.
    if mask & 0xFFFF == 0 {
        return *outputs;
    }
    let mut packed = [shader::ZERO; 16];
    let mut left = mask & 0xFFFF;
    for slot in packed.iter_mut().take(left.count_ones() as usize) {
        *slot = outputs[left.trailing_zeros() as usize];
        left &= left - 1;
    }
    packed
}

/// picks the rasterizer's varyings out of a vertex's output attributes.
fn to_vertex(map: &OutputMap, attributes: &[Vec4; 16]) -> Vertex {
    let get = |slot: (usize, usize)| attributes[slot.0][slot.1];
    // a shader that writes no color means "use white", not "use whatever
    // happened to be in that register", an untextured draw should come out
    // lit rather than black, and a textured one unmodulated.
    let color_or = |slot: Option<(usize, usize)>| slot.map_or(1.0, get);

    Vertex {
        clip: [
            get(map.position[0]),
            get(map.position[1]),
            get(map.position[2]),
            get(map.position[3]),
        ],
        color: [
            color_or(map.color[0]),
            color_or(map.color[1]),
            color_or(map.color[2]),
            color_or(map.color[3]),
        ],
        texcoords: map.texcoords.map(|set| [set[0].map_or(0.0, get), set[1].map_or(0.0, get)]),
        quaternion: map.quaternion.map(|slot| slot.map_or(0.0, get)),
        view: {
            let [x, y, z] = map.view.map(|slot| slot.map_or(0.0, get));
            [x, y, z, map.texcoord0_w.map_or(1.0, get)]
        },
    }
}

/// where one field of the rasterizer's vertex comes from in the compact
/// geometry stream: a constant default or one component of a mapped
/// output register.
#[derive(Clone, Copy)]
enum FieldSource {
    Const(f32),
    Reg { index: u8, component: u8 },
}

/// the output registers a geometry shader's emitted vertices need, and
/// how each vertex field reads them, resolved once per draw from the
/// output map, the geometry output mask and the program's written outputs.
#[derive(Clone, Copy)]
struct VertexSpec {
    regs: [u8; 16],
    nregs: usize,
    clip: [FieldSource; 4],
    color: [FieldSource; 4],
    texcoords: [[FieldSource; 2]; 3],
    quaternion: [FieldSource; 4],
    view: [FieldSource; 4],
}

impl VertexSpec {
    fn build(map: &OutputMap, output_mask: u32, program_outputs: u16) -> VertexSpec {
        let packed = output_mask & 0xFFFF != 0;
        let mut enabled = [0u8; 16];
        let mut enabled_len = 0usize;
        if packed {
            for register in 0..shader::OUTPUT_REGISTERS {
                if output_mask & (1 << register) != 0 {
                    enabled[enabled_len] = register as u8;
                    enabled_len += 1;
                }
            }
        }
        let attr_register = |slot: usize| -> Option<u8> {
            if packed {
                (slot < enabled_len).then(|| enabled[slot])
            } else {
                (slot < shader::OUTPUT_REGISTERS).then_some(slot as u8)
            }
        };
        let source_register = |slot: (usize, usize)| -> Option<u8> {
            let register = attr_register(slot.0)?;
            ((program_outputs & (1 << register)) != 0).then_some(register)
        };
        let mut used = 0u16;
        let mut note = |slot: (usize, usize)| {
            if let Some(register) = source_register(slot) {
                used |= 1 << register;
            }
        };
        for slot in map.position {
            note(slot);
        }
        for slot in map.color.into_iter().flatten() {
            note(slot);
        }
        for set in map.texcoords {
            for slot in set.into_iter().flatten() {
                note(slot);
            }
        }
        for slot in map.quaternion.into_iter().flatten() {
            note(slot);
        }
        for slot in map.view.into_iter().flatten() {
            note(slot);
        }
        if let Some(slot) = map.texcoord0_w {
            note(slot);
        }
        let mut regs = [0u8; 16];
        let mut nregs = 0usize;
        for register in 0..shader::OUTPUT_REGISTERS as u8 {
            if used & (1 << register) != 0 {
                regs[nregs] = register;
                nregs += 1;
            }
        }
        let source = |slot: (usize, usize)| -> FieldSource {
            match source_register(slot) {
                Some(register) => {
                    let index = regs[..nregs].iter().position(|&candidate| candidate == register).unwrap() as u8;
                    FieldSource::Reg { index, component: slot.1 as u8 }
                }
                None => FieldSource::Const(0.0),
            }
        };
        let source_or = |slot: Option<(usize, usize)>, default: f32| -> FieldSource {
            slot.map_or(FieldSource::Const(default), source)
        };
        VertexSpec {
            regs,
            nregs,
            clip: std::array::from_fn(|component| source(map.position[component])),
            color: std::array::from_fn(|component| source_or(map.color[component], 1.0)),
            texcoords: std::array::from_fn(|set| {
                [source_or(map.texcoords[set][0], 0.0), source_or(map.texcoords[set][1], 0.0)]
            }),
            quaternion: std::array::from_fn(|component| source_or(map.quaternion[component], 0.0)),
            view: [
                source_or(map.view[0], 0.0),
                source_or(map.view[1], 0.0),
                source_or(map.view[2], 0.0),
                source_or(map.texcoord0_w, 1.0),
            ],
        }
    }

    #[inline]
    fn vertex(&self, record: &[Vec4]) -> Vertex {
        let get = |field: FieldSource| match field {
            FieldSource::Const(value) => value,
            FieldSource::Reg { index, component } => record[index as usize][component as usize],
        };
        Vertex {
            clip: self.clip.map(get),
            color: self.color.map(get),
            texcoords: self.texcoords.map(|set| set.map(get)),
            quaternion: self.quaternion.map(get),
            view: self.view.map(get),
        }
    }
}

/// takes shader inputs through the vertex shader, over threads when there
/// are enough of them, and the geometry shader when one is enabled,
/// producing the vertices the rasterizer assembles. order says which input
/// each vertex comes from when an index buffer repeats them.
pub(super) fn process_vertices(
    registers: &[u32],
    vertex_shader: &ShaderUnit,
    geometry_shader: &ShaderUnit,
    inputs: &[[Vec4; shader::INPUT_REGISTERS]],
    order: Option<&[usize]>,
) -> Vec<Vertex> {
    if log::log_enabled!(log::Level::Trace) {
        if let Some(input) = inputs.first() {
            let used_uniforms = vertex_shader.float_uniforms.iter().filter(|u| **u != shader::ZERO).count();
            log::trace!(
                "vertex shader: entry {}, {used_uniforms} non-zero uniforms, output mask 0x{:X}, \
                 first vertex inputs {:?}",
                vertex_shader.entry_point,
                registers[REG_VS_OUTPUT_MASK],
                &input[..8],
            );
        }
    }
    let shaded = shade(registers, vertex_shader, inputs);
    // the results in draw order, which repeats vertices an index buffer
    // names more than once
    let map = read_output_map(registers);
    if registers[REG_GEOSTAGE_CONFIG] & 0x3 == 2 {
        return match order {
            Some(order) => geometry_stage(registers, geometry_shader, &map, order.iter().map(|&i| &shaded[i])),
            None => geometry_stage(registers, geometry_shader, &map, shaded.iter()),
        };
    }
    // each vertex made once, then repeated
    let vertices: Vec<Vertex> = shaded.iter().map(|attributes| to_vertex(&map, attributes)).collect();
    match order {
        Some(order) => order.iter().map(|&i| vertices[i]).collect(),
        None => vertices,
    }
}

/// whether a vertex comes out of the vertex shader in perspective, w not 1.
pub(super) fn in_perspective(registers: &[u32], unit: &ShaderUnit, input: [Vec4; shader::INPUT_REGISTERS]) -> bool {
    to_vertex(&read_output_map(registers), &shade(registers, unit, &[input])[0]).clip[3] != 1.0
}

/// a draw's vertices, as shader inputs or already through the shaders.
#[derive(Clone, Copy)]
pub(super) enum Vertices<'a> {
    Unshaded {
        vertex_shader: &'a ShaderUnit,
        geometry_shader: &'a ShaderUnit,
        inputs: &'a [[Vec4; shader::INPUT_REGISTERS]],
        /// which input each vertex is, when an index buffer repeats them.
        order: Option<&'a [usize]>,
    },
    Shaded(&'a [Vertex]),
    #[cfg(feature = "gles")]
    Fetched {
        vertex_shader: &'a ShaderUnit,
        fetched: &'a host::Fetched,
        /// the indices, counted from the first vertex fetched.
        order: &'a [u32],
        /// those as the bytes a GPU reads, and the highest.
        prepared: Option<(&'a Arc<[u8]>, u32)>,
    },
}

impl Vertices<'_> {
    pub(super) fn len(&self) -> usize {
        match self {
            Vertices::Unshaded { inputs, order, .. } => order.map_or(inputs.len(), <[usize]>::len),
            Vertices::Shaded(shaded) => shaded.len(),
            #[cfg(feature = "gles")]
            Vertices::Fetched { order, .. } => order.len(),
        }
    }
}

#[cfg(feature = "gles")]
pub(super) const NOT_FETCHED: u32 = u32::MAX;

#[cfg(feature = "gles")]
pub(super) fn fetch_arrays<M: GpuMemory>(
    registers: &[u32],
    memory: &mut M,
    base: u32,
    layout: &VertexLayout,
    fixed: &[Vec4; 16],
    (first, last): (u32, u32),
    meshes: &mut MeshCache,
    list: u64,
) -> Option<host::Fetched> {
    if first > last {
        return None;
    }
    let count = (((registers[REG_VS_NUM_INPUT_ATTRIBUTES] & 0xF) + 1) as usize).min(12);
    let fixed_mask = (registers[REG_ATTRIBUTE_FORMAT_HIGH] >> 16) & 0xFFF;
    let map = registers[REG_VS_BLOCK + SHADER_INPUT_MAP_LOW] as u64
        | ((registers[REG_VS_BLOCK + SHADER_INPUT_MAP_HIGH] as u64) << 32);
    let mut sources: [Option<(usize, usize)>; 12] = [None; 12];
    for (l, loader) in layout.loaders.iter().enumerate() {
        for (f, field) in loader.fields.iter().enumerate() {
            sources[field.id] = Some((l, f));
        }
    }
    let mut arrays: Vec<host::FetchedArray> = Vec::with_capacity(layout.loaders.len());
    let mut uploaded: [Option<usize>; 12] = [None; 12];
    let mut inputs = [host::Input::Constant(shader::ZERO); shader::INPUT_REGISTERS];
    for id in 0..count {
        let register = ((map >> (id * 4)) & 0xF) as usize;
        inputs[register] = match sources[id] {
            Some((l, f)) => {
                let loader = &layout.loaders[l];
                if loader.stride == 0 {
                    return None;
                }
                let array = match uploaded[l] {
                    Some(array) => array,
                    None => {
                        let start = memory.translate(base + loader.offset + first * loader.stride);
                        let len = ((last - first) * loader.stride + loader.size) as usize;
                        let fast = crate::fast_with(crate::speedup::MESHES);
                        let stamp = crate::journal::now();
                        meshes.settle(list);
                        let cached = meshes.arrays.get(&(start, len)).map(|(checked, bytes)| (*checked, bytes.clone()));
                        // a few spots read again anyway, for a title writing
                        // meshes without a flush, and a small one whole
                        let trusted = match &cached {
                            Some((checked, bytes)) if fast => meshes.trusted(start, len as u32, *checked, list).filter(|_| {
                                memory.slice(start, len).is_some_and(|now| match len <= SMALL_BYTES {
                                    true => now == &bytes[..],
                                    false => [0, len / 2, len.saturating_sub(16)].iter().all(|&at| now[at..(at + 16).min(len)] == bytes[at..(at + 16).min(len)]),
                                })
                            }),
                            _ => None,
                        };
                        let bytes = match cached {
                            Some((_, bytes)) if trusted.is_some() => {
                                if let Some((checked, _)) = meshes.arrays.get_mut(&(start, len)) {
                                    *checked = trusted.unwrap();
                                }
                                bytes
                            }
                            // the same bytes keep the same array, which the GPU
                            // keeps a copy of
                            Some((_, bytes)) if fast && memory.slice(start, len)? == &bytes[..] => {
                                meshes.arrays.insert((start, len), ((list, stamp, false), bytes.clone()));
                                bytes
                            }
                            found => {
                                let bytes: Arc<[u8]> = Arc::from(memory.slice(start, len)?);
                                if fast {
                                    if let Some((checked, _)) = found {
                                        meshes.found_changed(start, len as u32, checked, list);
                                    }
                                    meshes.make_room(len);
                                    meshes.arrays.insert((start, len), ((list, stamp, false), bytes.clone()));
                                }
                                bytes
                            }
                        };
                        arrays.push(host::FetchedArray { bytes, stride: loader.stride, changed: fast && meshes.rewritten(start, list) });
                        uploaded[l] = Some(arrays.len() - 1);
                        arrays.len() - 1
                    }
                };
                let field = &loader.fields[f];
                host::Input::Array { array, offset: field.offset, ty: field.ty, count: field.count }
            }
            None if fixed_mask & (1 << id) != 0 => host::Input::Constant(fixed[id]),
            None => host::Input::Constant([0.0, 0.0, 0.0, 1.0]),
        };
    }
    Some(host::Fetched { arrays, inputs, first })
}

/// where the GPU's vertex shader finds each varying, per semantic
/// component of position, color, texture coordinates 0, 1 and 2, the
/// quaternion and the view vector, the output register times four plus
/// the component, the way to_vertex reads them.
#[cfg(feature = "gles")]
pub(super) fn output_semantics(registers: &[u32]) -> [u32; 24] {
    // the same as the draw before's, most of the time
    thread_local! {
        static LAST: std::cell::Cell<([u32; 9], [u32; 24])> = const { std::cell::Cell::new(([u32::MAX; 9], [0; 24])) };
    }
    let mut key = [registers[REG_VS_OUTPUT_MASK]; 9];
    key[..8].copy_from_slice(&registers[REG_SHADER_OUTPUT_TOTAL..REG_SHADER_OUTPUT_MAP + 7]);
    LAST.with(|last| {
        let (was, semantics) = last.get();
        if was == key {
            return semantics;
        }
        let semantics = output_semantics_of(registers);
        last.set((key, semantics));
        semantics
    })
}

#[cfg(feature = "gles")]
fn output_semantics_of(registers: &[u32]) -> [u32; 24] {
    let map = read_output_map(registers);
    let mask = registers[REG_VS_OUTPUT_MASK] & 0xFFFF;
    // the output register behind each attribute, as pack_outputs packs them
    let mut enabled = [usize::MAX; shader::OUTPUT_REGISTERS];
    for (at, register) in (0..shader::OUTPUT_REGISTERS).filter(|r| mask == 0 || mask & (1 << r) != 0).enumerate() {
        enabled[at] = register;
    }
    let slot = |slot: Option<(usize, usize)>| match slot {
        None => host::MISSING,
        Some((attribute, component)) => match enabled.get(attribute) {
            Some(&register) if register != usize::MAX => (register * 4 + component) as u32,
            _ => host::ZERO,
        },
    };
    let [t0, t1, t2] = map.texcoords;
    let slots = map
        .position
        .map(Some)
        .into_iter()
        .chain(map.color)
        .chain(t0)
        .chain(t1)
        .chain(t2)
        .chain(map.quaternion)
        .chain(map.view)
        .chain([map.texcoord0_w]);
    let mut semantics = [host::MISSING; 24];
    for (semantic, found) in semantics.iter_mut().zip(slots) {
        *semantic = slot(found);
    }
    semantics
}

/// vertices a draw needs before shading them is worth splitting over threads.
const PARALLEL_VERTICES: usize = 128;
/// vertices each thread takes at a time, whole batches of the shader's.
const PARALLEL_CHUNK: usize = 64;

fn shade(registers: &[u32], unit: &ShaderUnit, inputs: &[[Vec4; shader::INPUT_REGISTERS]]) -> Vec<[Vec4; 16]> {
    let mask = registers[REG_VS_OUTPUT_MASK];
    let mut shaded = vec![[shader::ZERO; 16]; inputs.len()];
    let shade = |inputs: &[[Vec4; shader::INPUT_REGISTERS]], shaded: &mut [[Vec4; 16]]| {
        shader::run_vertices_into(unit, inputs, shaded);
        shaded.iter_mut().for_each(|outputs| *outputs = pack_outputs(outputs, mask));
    };
    if inputs.len() < PARALLEL_VERTICES {
        shade(inputs, &mut shaded);
    } else {
        inputs.par_chunks(PARALLEL_CHUNK).zip(shaded.par_chunks_mut(PARALLEL_CHUNK)).for_each(|(inputs, shaded)| shade(inputs, shaded));
    }
    shaded
}

fn geometry_stage<'a>(
    registers: &[u32],
    unit: &ShaderUnit,
    map: &OutputMap,
    vertex_outputs: impl Iterator<Item = &'a [Vec4; 16]>,
) -> Vec<Vertex> {
    let mode = registers[REG_GS_CONFIG] & 0xFF;
    if mode == 2 {
        return fixed_geometry(registers, unit, map, vertex_outputs);
    }
    if mode != 0 {
        log::warn!("geometry shader mode {mode} is not implemented");
        return Vec::new();
    }
    let per_vertex = ((registers[REG_VS_OUTPUT_TOTAL] & 0xF) + 1) as usize;
    let per_invocation = ((registers[REG_GS_BLOCK + SHADER_INPUT_CONFIG] & 0xF) + 1) as usize;
    let output_mask = registers[REG_GS_BLOCK + SHADER_OUTPUT_MASK];
    let input_map = registers[REG_GS_BLOCK + SHADER_INPUT_MAP_LOW] as u64 | ((registers[REG_GS_BLOCK + SHADER_INPUT_MAP_HIGH] as u64) << 32);
    let input_register: [usize; 16] = std::array::from_fn(|id| (input_map >> (id * 4)) as usize & 0xF);

    // every invocation's inputs, then all of them through the shader in
    // batches
    let mut invocations: Vec<[Vec4; shader::INPUT_REGISTERS]> = Vec::with_capacity(vertex_outputs.size_hint().0 / per_invocation.div_ceil(per_vertex));
    let mut filled = 0;
    for outputs in vertex_outputs {
        if filled == 0 {
            invocations.push([shader::ZERO; shader::INPUT_REGISTERS]);
        }
        if let Some(input) = invocations.last_mut() {
            for (value, &register) in outputs[..per_vertex].iter().zip(&input_register[filled..per_invocation]) {
                input[register] = *value;
            }
        }
        filled += per_vertex;
        if filled >= per_invocation {
            filled = 0;
        }
    }
    if filled != 0 {
        invocations.pop();
    }
    if log::log_enabled!(log::Level::Trace) {
        if let Some(input) = invocations.first() {
            let used_uniforms = unit.float_uniforms.iter().filter(|u| **u != shader::ZERO).count();
            let mut first = Vec::new();
            shader::run_geometry_many(unit, &invocations[..1], |triangle| first.push(*triangle));
            log::trace!(
                "geometry shader: entry {} com mode 0x{:X}, {per_vertex} per vertex, \
                 {per_invocation} per invocation, input map 0x{:08X}, output mask 0x{:X}, \
                 {used_uniforms} non-zero uniforms, bools 0x{:X}, ints {:?}, inputs {:?}, \
                 first output {:?}, {} triangles",
                unit.entry_point,
                registers[REG_VS_COM_MODE],
                registers[REG_GS_BLOCK + SHADER_INPUT_MAP_LOW],
                output_mask,
                unit.bool_uniforms,
                unit.int_uniforms,
                &input[..per_invocation.min(4)],
                first.first().map(|t| &t[0][..4]),
                first.len(),
            );
        }
    }
    let spec = VertexSpec::build(map, output_mask, shader::program_outputs(unit));
    let run = |invocations: &[[Vec4; shader::INPUT_REGISTERS]]| {
        let mut vertices = Vec::new();
        shader::stream_geometry(unit, invocations, &spec.regs[..spec.nregs], None, |record| {
            vertices.push(spec.vertex(record));
        });
        vertices
    };
    // many primitives go over threads, like many vertices do
    if invocations.len() < PARALLEL_VERTICES / 4 {
        run(&invocations)
    } else {
        invocations.par_chunks(PARALLEL_CHUNK / 4).map(run).collect::<Vec<_>>().concat()
    }
}

/// the fixed primitive mode: each vertex's outputs go into the geometry
/// shader's float uniforms from the one bits 16-23 name on, and the shader
/// runs, with no inputs, once every vertex count in bits 8-11 has.
/// Kid Icarus: Uprising draws with it.
fn fixed_geometry<'a>(registers: &[u32], unit: &ShaderUnit, map: &OutputMap, vertex_outputs: impl Iterator<Item = &'a [Vec4; 16]>) -> Vec<Vertex> {
    let config = registers[REG_GS_CONFIG];
    let per_vertex = ((registers[REG_VS_OUTPUT_TOTAL] & 0xF) + 1) as usize;
    let start = (config >> 16 & 0xFF) as usize;
    let end = start + per_vertex * ((config >> 8 & 0xF) + 1) as usize;
    let output_mask = registers[REG_GS_BLOCK + SHADER_OUTPUT_MASK];
    let spec = VertexSpec::build(map, output_mask, shader::program_outputs(unit));
    let zero = [[shader::ZERO; shader::INPUT_REGISTERS]; shader::GEOMETRY_LANES];
    let mut vertices = Vec::new();
    shader::with_fixed_uniforms(unit, |uniforms| {
        let mut lane = 0;
        let mut at = start;
        let mut emit = |uniforms: &_, count| {
            shader::stream_geometry(unit, &zero[..count], &spec.regs[..spec.nregs], Some(uniforms), |record| {
                vertices.push(spec.vertex(record));
            });
        };
        for outputs in vertex_outputs {
            for value in &outputs[..per_vertex] {
                for (component, &v) in value.iter().enumerate() {
                    uniforms.set_lane(at, component, lane, v);
                }
                at += 1;
            }
            if at == end {
                at = start;
                lane += 1;
                if lane == shader::GEOMETRY_LANES {
                    emit(uniforms, lane);
                    lane = 0;
                }
            }
        }
        // A partial primitive stays out of the last batch.
        if lane != 0 {
            emit(uniforms, lane);
        }
    });
    vertices
}

pub(super) fn inspect<M: GpuMemory>(registers: &[u32], memory: &mut M, shaded: &[Vertex], viewport: (f32, f32, f32, f32)) {
    let points: Vec<Screen> = shaded.iter().filter_map(|v| to_screen(*v, viewport)).collect();
    let (x0, x1, y0, y1) = points.iter().fold((f32::MAX, f32::MIN, f32::MAX, f32::MIN), |(a, b, c, d), p| (a.min(p.x), b.max(p.x), c.min(p.y), d.max(p.y)));
    let r = |i: usize| registers[i];
    let stages: Vec<[u32; 5]> = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8].iter().map(|&b| [r(b), r(b + 1), r(b + 2), r(b + 3), r(b + 4)]).collect();
    log::trace!(
        target: "zakuro_gpu::inspect",
        "fb {:08X} bbox {x0:.0},{y0:.0}-{x1:.0},{y1:.0} n {} texcfg {:08X} u0 {:08X}/{:X}/{:08X}/{:08X} u1 {:08X}/{:X} u2 {:08X}/{:X} stages {:08X?} upd {:08X} bufc {:08X} op {:08X} blend {:08X} alpha {:08X} v0 {:?} {:?}",
        r(0x11D), shaded.len(), r(0x80), r(0x85), r(0x8E), r(0x82), r(0x83), r(0x95), r(0x96), r(0x9D), r(0x9E), stages, r(0xE0), r(0xFD), r(0x100), r(0x101), r(0x104),
        shaded.first().map(|v| v.color), shaded.first().map(|v| v.texcoords),
    );
    if std::env::var("ZAKURO_DUMP_TEX").ok().and_then(|a| u32::from_str_radix(&a, 16).ok()) != Some(r(REG_TEXTURE0_ADDRESS)) {
        return;
    }
    static DUMPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = DUMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n.is_multiple_of(50) {
        let (width, height) = (r(REG_TEXTURE0_DIMENSIONS) >> 16 & 0x7FF, r(REG_TEXTURE0_DIMENSIONS) & 0x7FF);
        let mut bytes = vec![0u8; (width * height * TextureFormat::from_raw(r(REG_TEXTURE0_FORMAT)).bits_per_pixel() / 8) as usize];
        memory.read(memory.translate(r(REG_TEXTURE0_ADDRESS) << 3), &mut bytes);
        let _ = std::fs::write(format!("texture-{:08X}-{n}.bin", r(REG_TEXTURE0_ADDRESS)), &bytes);
    }
}

/// screen-space vertex, with every varying pre-divided by w so the
/// rasterizer only has to interpolate linearly and divide once per pixel.
#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub(super) x: f32,
    pub(super) y: f32,
    /// z/w, which is linear in screen space, the depth map turns it into
    /// the value the depth buffer holds.
    pub(super) z: f32,
    pub(super) inv_w: f32,
    pub(super) color_over_w: Vec4,
    pub(super) texcoords_over_w: [[f32; 2]; 3],
    pub(super) quaternion_over_w: Vec4,
    pub(super) view_over_w: Vec4,
}

/// whether the framebuffer is upside down, the window's rows running from
/// the top of the buffer down: bit 24 of GPUREG_FRAMEBUFFER_DIMENSIONS
/// clear. titles set it, Star Fox 64 3D clears it for some passes.
pub(crate) fn upside_down(registers: &[u32]) -> bool {
    registers[REG_FRAMEBUFFER_DIMENSIONS] & (1 << 24) == 0
}

/// the buffer's real width and height, which the tile addressing uses, often
/// padded past the viewport. a viewport reaching past it is cut off there, as
/// in Art of Balance.
pub(super) fn buffer_size(registers: &[u32]) -> (u32, u32) {
    let dimensions = registers[REG_FRAMEBUFFER_DIMENSIONS];
    ((dimensions & 0x7FF).max(1), ((dimensions >> 12) & 0x3FF) + 1)
}

pub(super) fn to_screen(vertex: Vertex, viewport: (f32, f32, f32, f32)) -> Option<Screen> {
    let (vx, vy, vw, vh) = viewport;
    let w = vertex.clip[3];
    if w.abs() < 1e-8 {
        return None;
    }
    let inv_w = 1.0 / w;
    let ndc_x = vertex.clip[0] * inv_w;
    let ndc_y = vertex.clip[1] * inv_w;

    // window coordinates, y points up, from the bottom of the buffer, the
    // way the PICA's viewport is defined. it places vertices on a sixteenth
    // of a pixel.
    let snap = |c: f32| (c * 16.0).round() / 16.0;
    Some(Screen {
        x: snap(vx + (ndc_x * 0.5 + 0.5) * vw),
        y: snap(vy + (ndc_y * 0.5 + 0.5) * vh),
        z: vertex.clip[2] * inv_w,
        inv_w,
        color_over_w: vertex.color.map(|c| c * inv_w),
        texcoords_over_w: vertex.texcoords.map(|[u, v]| [u * inv_w, v * inv_w]),
        quaternion_over_w: vertex.quaternion.map(|c| c * inv_w),
        view_over_w: vertex.view.map(|c| c * inv_w),
    })
}

/// signed distances to the planes of the volume the PICA draws, w
/// positive, and -w <= z <= 0, a vertex is inside when all are >= 0.
const CLIP_PLANES: [fn(&Vertex) -> f32; 3] = [|v| v.clip[3] - 1e-5, |v| -v.clip[2], |v| v.clip[2] + v.clip[3]];

/// whether a vertex is inside the volume the PICA draws.
fn inside(vertex: &Vertex) -> bool {
    CLIP_PLANES.iter().all(|plane| plane(vertex) >= 0.0)
}

/// a vertex with z on an end of the range the PICA draws when it misses one
/// only by rounding, as its 24-bit floats land on 0 and -w and singles don't.
fn held_in_range(mut vertex: Vertex) -> Vertex {
    let [_, _, z, w] = vertex.clip;
    let z_over_w = z / w;
    if z_over_w > 0.0 && z_over_w < 1e-8 {
        vertex.clip[2] = 0.0;
    } else if z_over_w < -1.0 && z_over_w > -1.00001 {
        vertex.clip[2] = -w;
    }
    vertex
}

/// clips a triangle to the volume the PICA draws.
pub(super) fn clip_triangle(triangle: [Vertex; 3]) -> Vec<Vertex> {
    let triangle = triangle.map(held_in_range);
    let planes = CLIP_PLANES;
    if triangle.iter().all(inside) {
        return triangle.to_vec();
    }

    let mut polygon = triangle.to_vec();
    for plane in planes {
        let mut clipped = Vec::with_capacity(polygon.len() + 1);
        for (i, current) in polygon.iter().enumerate() {
            let next = &polygon[(i + 1) % polygon.len()];
            let (d0, d1) = (plane(current), plane(next));
            if d0 >= 0.0 {
                clipped.push(*current);
            }
            if (d0 >= 0.0) != (d1 >= 0.0) {
                clipped.push(current.lerp(next, d0 / (d0 - d1)));
            }
        }
        polygon = clipped;
        if polygon.len() < 3 {
            return Vec::new();
        }
    }
    polygon
}

#[cfg(test)]
mod gs_stream_tests {
    use super::*;

    const IDENTITY: u32 = 0xF | (0b00_01_10_11 << 5) | (0b00_01_10_11 << 14);

    fn vertex_bits(vertex: &Vertex) -> Vec<u32> {
        let mut bits = Vec::new();
        bits.extend(vertex.clip.iter().map(|v| v.to_bits()));
        bits.extend(vertex.color.iter().map(|v| v.to_bits()));
        for set in vertex.texcoords {
            bits.extend(set.iter().map(|v| v.to_bits()));
        }
        bits.extend(vertex.quaternion.iter().map(|v| v.to_bits()));
        bits.extend(vertex.view.iter().map(|v| v.to_bits()));
        bits
    }

    /// a PICA200 geometry shader with a divergent JmpC to End before the
    /// loop, multiple SetEmit/Emit including out-of-order slots, and a Loop
    /// emitting one triangle per iteration. Compare all fields in emission order.
    #[test]
    fn streaming_geometry_matches_scalar_bit_for_bit() {
        let setemit = |slot: u32, primitive: bool| (0x2B << 26) | (slot << 24) | ((primitive as u32) << 23);
        let emit = 0x2A << 26;
        let end = 0x22 << 26;
        let mov = |dest: u32, src: u32| (0x13 << 26) | (dest << 21) | (src << 12);
        let add = |dest: u32, src1: u32, src2: u32| (dest << 21) | (src1 << 12) | (src2 << 7);
        let add_indexed = |dest: u32, src1: u32, src2: u32| (dest << 21) | (3 << 19) | (src1 << 12) | (src2 << 7);
        let mov_indexed = |dest: u32, src1: u32| (0x13 << 26) | (dest << 21) | (3 << 19) | (src1 << 12);
        let cmp = (0x2E << 26) | (2 << 24) | (1 << 7); // mode0 <, v0.x vs v1.x
        let jmpc = (0x2C << 26) | (23 << 10) | (2 << 22) | (1 << 25); // if condition[0] true -> End
        let looped = (0x29 << 26) | (22 << 10); // int index 0, body 14..=22
        let program = [
            mov(2, 1),                 // 0  o2 = v1 (mapped to color)
            mov(1, 1),                 // 1  o1 = v1 (written but disabled by the mask)
            mov(0, 0),                 // 2  o0 = v0
            cmp,                       // 3  c0 = v0.x < v1.x
            jmpc,                      // 4  early lanes jump to End
            setemit(2, false),         // 5
            emit,                      // 6  slot2 = v0
            mov(0, 1),                 // 7  o0 = v1
            setemit(0, false),         // 8
            emit,                      // 9  slot0 = v1
            add(0, 0x2A, 0),           // 10 o0 = c10 + v0
            setemit(1, true),          // 11
            emit,                      // 12 triangle slots 0,1,2
            looped,                    // 13 Loop i0, last=22
            add_indexed(0, 0x2A, 0),   // 14 o0 = c10[loop] + v0
            setemit(0, false),         // 15
            emit,                      // 16 slot0 = o0
            add_indexed(0, 0x2A, 0),   // 17 o0 = c10[loop] + o0
            setemit(1, false),         // 18
            emit,                      // 19 slot1 = o0
            mov_indexed(0, 0x2A),      // 20 o0 = c10[loop]
            setemit(2, true),          // 21
            emit,                      // 22 triangle slots 0,1,2
            end,                       // 23 End
        ];
        let mut unit = ShaderUnit::new();
        for (i, &word) in program.iter().enumerate() {
            unit.program[i] = word;
        }
        unit.descriptors[0] = IDENTITY;
        unit.float_uniforms[10] = [1.5, -2.0, 0.25, 3.0];
        unit.float_uniforms[11] = [-0.5, 4.0, -3.25, 0.125];
        unit.float_uniforms[12] = [7.0, 7.0, 7.0, 7.0];
        unit.int_uniforms[0] = [1, 0, 1, 0]; // two loop iterations
        unit.prepare();

        let mut registers = vec![0u32; 0x300];
        registers[REG_GS_CONFIG] = 0;
        registers[REG_VS_OUTPUT_TOTAL] = 0; // one attribute per vertex
        registers[REG_GS_BLOCK + SHADER_INPUT_CONFIG] = 1; // two per invocation
        registers[REG_GS_BLOCK + SHADER_INPUT_MAP_LOW] = 0x10; // attr0->v0, attr1->v1
        registers[REG_GS_BLOCK + SHADER_OUTPUT_MASK] = 0x0005; // packed slots <- o0 and o2
        registers[REG_SHADER_OUTPUT_TOTAL] = 2;
        registers[REG_SHADER_OUTPUT_MAP] = 0x03020100; // packed slot0 = position xyzw
        registers[REG_SHADER_OUTPUT_MAP + 1] = 0x0B0A0908; // packed slot1 = color rgba

        let map = read_output_map(&registers);
        for invocations in (1usize..=16).chain([40]) {
            let mut outputs = Vec::with_capacity(invocations * 2);
            let mut expected_early = 0usize;
            for i in 0..invocations {
                let early = i % 2 == 0;
                let v0 = [
                    if early { 0.0 } else { 2.0 + i as f32 * 0.1 },
                    if i % 4 == 0 { -0.0 } else { i as f32 * 0.37 - 1.5 },
                    i as f32 * 0.1 - 0.7,
                    if i % 4 == 1 { -0.0 } else { 1.0 },
                ];
                let v1 = [
                    if early { 1.0 } else { 1.0 - i as f32 * 0.01 },
                    if i % 4 == 0 { -0.0 } else { i as f32 * 0.37 - 1.5 },
                    i as f32 * 0.1 - 0.7,
                    if i % 4 == 1 { -0.0 } else { 1.0 },
                ];
                if v0[0] < v1[0] {
                    expected_early += 1;
                }
                let mut a = [shader::ZERO; 16];
                a[0] = v0;
                outputs.push(a);
                let mut b = [shader::ZERO; 16];
                b[0] = v1;
                outputs.push(b);
            }
            let mut scalar_output = Vec::new();
            for pair in outputs.chunks_exact(2) {
                let mut state = shader::ShaderState::new();
                state.input[0] = pair[0][0];
                state.input[1] = pair[1][0];
                scalar_vertices(&unit, &map, &mut state, &mut scalar_output);
            }
            let streamed = geometry_stage(&registers, &unit, &map, outputs.iter());
            assert_eq!(scalar_output.len(), streamed.len(), "count {invocations}");
            assert_eq!(scalar_output.len(), (invocations - expected_early) * 3 * 3, "count {invocations}");
            for (index, (a, b)) in scalar_output.iter().zip(&streamed).enumerate() {
                assert_eq!(vertex_bits(a), vertex_bits(b), "count {invocations} vertex {index}");
            }
        }
    }

    fn scalar_vertices(unit: &ShaderUnit, map: &OutputMap, state: &mut shader::ShaderState, vertices: &mut Vec<Vertex>) {
        let mut emitter = shader::Emitter::default();
        shader::run_geometry(unit, state, &mut emitter);
        for triangle in emitter.triangles {
            vertices.extend(triangle.iter().map(|output| to_vertex(map, &pack_outputs(output, 5))));
        }
    }

    /// fixed geometry mode 2: full batches and every tail length, a
    /// divergent JmpC to End on some lanes, an indexed uniform read through
    /// Mova and a loop-counter read that both cross the [start, end) range.
    /// The 8-wide SIMD path must produce the same vertices bit for bit and
    /// in the same order as the single-lane path.
    #[test]
    fn fixed_mode_simd_matches_single_lane_bit_for_bit() {
        let setemit = |slot: u32, primitive: bool| (0x2B << 26) | (slot << 24) | ((primitive as u32) << 23);
        let emit = 0x2A << 26;
        let end = 0x22 << 26;
        let mov = |dest: u32, src: u32| (0x13 << 26) | (dest << 21) | (src << 12);
        let mov_uniform = |dest: u32, src: u32, index: u32| {
            (0x13 << 26) | (dest << 21) | (index << 19) | (src << 12)
        };
        let cmp_eq_zero = (0x2E << 26) | (0x2A << 12); // c10.x == v0.x (0)
        let jmp_end = (0x2C << 26) | (21 << 10) | (2 << 22) | (1 << 25); // if equal -> End
        let mova = (0x12 << 26) | (0x2A << 12); // a0 = c10.x
        let looped = (0x29 << 26) | (20 << 10); // int0, body 13..=20
        let program = [
            mov(2, 0x2A),                 // 0  o2 = c10 (color)
            cmp_eq_zero,                  // 1  condition = c10.x == 0
            jmp_end,                      // 2  early lanes jump to End
            setemit(2, false),            // 3
            emit,                         // 4  slot2 = o2
            mova,                         // 5  a0 = c10.x (0..3)
            mov_uniform(0, 0x2A, 1),      // 6  o0 = c10[a0], crosses out at 3
            setemit(0, false),            // 7
            emit,                         // 8  slot0 = c10[a0]
            mov(0, 0x2B),                 // 9  o0 = c11
            setemit(1, true),             // 10
            emit,                         // 11 triangle slots 0,1,2
            looped,                       // 12 Loop i0, last=20
            mov_uniform(0, 0x2A, 3),      // 13 o0 = c10[loop], c10..c13
            setemit(0, false),            // 14
            emit,                         // 15 slot0
            mov_uniform(0, 0x2B, 3),      // 16 o0 = c11[loop], c11..c14
            setemit(1, false),            // 17
            emit,                         // 18 slot1
            setemit(2, true),             // 19
            emit,                         // 20 triangle slots 0,1,2
            end,                          // 21 End
        ];
        let mut unit = ShaderUnit::new();
        for (i, &word) in program.iter().enumerate() {
            unit.program[i] = word;
        }
        unit.descriptors[0] = IDENTITY;
        for (i, uniform) in unit.float_uniforms.iter_mut().enumerate() {
            *uniform = [i as f32 * 0.25 - 2.0, i as f32 * 0.125 - 1.0, -(i as f32 * 0.1), 1.0];
        }
        // distinct scalar base values in range and outside it
        unit.float_uniforms[10] = [123.0, 456.0, 789.0, 321.0];
        unit.float_uniforms[11] = [234.0, 567.0, 678.0, 432.0];
        unit.float_uniforms[12] = [345.0, 678.0, 567.0, 543.0];
        unit.float_uniforms[13] = [-1.25, 2.5, -0.0, 4.0];
        unit.float_uniforms[14] = [7.5, -3.0, 0.125, -0.0];
        unit.int_uniforms[0] = [3, 0, 1, 0]; // four loop iterations, counters 0..3
        unit.prepare();

        let mut registers = vec![0u32; 0x300];
        registers[REG_GS_CONFIG] = 2 | (2 << 8) | (10 << 16); // mode 2, 3 vertices/run, start c10
        registers[REG_VS_OUTPUT_TOTAL] = 0; // one VS output attribute per vertex
        registers[REG_GS_BLOCK + SHADER_INPUT_CONFIG] = 5;
        registers[REG_GS_BLOCK + SHADER_OUTPUT_MASK] = 0x0005;
        registers[REG_SHADER_OUTPUT_TOTAL] = 2;
        registers[REG_SHADER_OUTPUT_MAP] = 0x03020100;
        registers[REG_SHADER_OUTPUT_MAP + 1] = 0x0B0A0908;

        let map = read_output_map(&registers);
        for count in 1usize..=17 {
            let mut outputs = Vec::with_capacity(count * 3);
            let mut expected_vertices = 0usize;
            for group in 0..count as u32 {
                let offset = group % 4; // 0 -> early End, 1..3 -> indexed inside/outside
                if offset != 0 {
                    expected_vertices += (1 + 4) * 3; // pre-loop triangle + 4 loop triangles
                }
                let v0 = [
                    offset as f32,
                    if group % 2 == 0 { -0.0 } else { group as f32 * 0.25 - 1.0 },
                    group as f32 * 0.5 - 2.0,
                    1.0 + group as f32 * 0.125,
                ];
                let v1 = [
                    if group % 3 == 0 { -0.25 } else { group as f32 * 0.1 + 0.5 },
                    group as f32 * 0.3,
                    2.0 - group as f32 * 0.2,
                    1.0,
                ];
                let v2 = [
                    group as f32 * 0.7 - 3.0,
                    -1.5 + group as f32 * 0.1,
                    group as f32 * 0.2,
                    0.5,
                ];
                for value in [v0, v1, v2] {
                    let mut vertex_output = [shader::ZERO; 16];
                    vertex_output[0] = value;
                    outputs.push(vertex_output);
                }
            }

            let mut scalar = unit.clone();
            let mut scalar_output = Vec::new();
            for triple in outputs.chunks_exact(3) {
                for i in 0..3 {
                    scalar.float_uniforms[10 + i] = triple[i][0];
                }
                scalar_vertices(&scalar, &map, &mut shader::ShaderState::new(), &mut scalar_output);
            }
            // The incomplete group must not leak into the next draw.
            outputs.push([shader::ZERO; 16]);
            let streamed = fixed_geometry(&registers, &unit, &map, outputs.iter());
            assert_eq!(scalar_output.len(), expected_vertices);
            assert_eq!(streamed.len(), scalar_output.len());
            for (index, (a, b)) in scalar_output.iter().zip(&streamed).enumerate() {
                assert_eq!(vertex_bits(a), vertex_bits(b), "{count} invocations, vertex {index}");
            }
        }
    }
}
