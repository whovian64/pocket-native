//! the GLSL the renderer builds its programs from: the fixed sources
//! for transfers, copies and presenting, and the vertex and fragment
//! sources generated from a draw's state.

use super::*;

pub(super) const FRAGMENT_SOURCE: &str = include_str!("../../../shaders/raster.frag");

/// the alpha test's compare as raster.frag has it, and as Adreno's compiler
/// takes it, which fails to link the switch where it folds to a constant.
pub(super) const SWITCH_COMPARE: &str = "    switch (function) {
        case 0u: return false;
        case 1u: return true;
        case 2u: return value == reference;
        case 3u: return value != reference;
        case 4u: return value < reference;
        case 5u: return value <= reference;
        case 6u: return value > reference;
        default: return value >= reference;
    }";
pub(super) const ADRENO_COMPARE: &str = "    if (function < 2u) {
        return function == 1u;
    }
    if (function < 4u) {
        return (value == reference) == (function == 2u);
    }
    if (function < 6u) {
        return value < reference || (function == 5u && value == reference);
    }
    return value > reference || (function == 7u && value == reference);";
pub(super) static ADRENO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) const VERTEX_SOURCE: &str = r#"#version 310 es
layout(location = 0) in vec4 position;
layout(location = 1) in vec4 color;
layout(location = 2) in vec4 texcoords01;
layout(location = 3) in vec4 texcoord2_depth;
layout(location = 4) in vec4 quaternion;
layout(location = 5) in vec4 view;

layout(location = 0) out vec4 out_color;
layout(location = 1) out vec4 out_texcoords01;
layout(location = 2) out vec2 out_texcoord2;
layout(location = 3) out float out_depth_w;
layout(location = 4) out vec4 out_quaternion;
layout(location = 5) out vec4 out_view;
layout(location = 6) out float out_w;

void main() {
    float depth = clamp(texcoord2_depth.z, 0.0, 1.0);
    gl_Position = vec4(position.xy, (depth * 2.0 - 1.0) * position.w, position.w);
    out_color = color;
    out_texcoords01 = texcoords01;
    out_texcoord2 = texcoord2_depth.xy;
    out_depth_w = texcoord2_depth.z * position.w;
    out_quaternion = quaternion;
    out_view = view;
    out_w = position.w;
}
"#;

pub(super) const TRANSFER_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
precision highp image2D;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0, rgba8) uniform readonly image2D source;
layout(binding = 1, rgba8) uniform writeonly image2D target;
uniform ivec2 size;
uniform int input_height;
uniform int output_height;
uniform ivec2 scale;
uniform int flip;
uniform int input_format;
uniform int output_format;
uniform int source_row;
uniform int source_column;
uniform int target_column;
uniform int target_row;
uniform int source_height;

uint expand(uint value, uint bits) {
    return (value << (8u - bits)) | (value >> (2u * bits - 8u));
}

uvec4 quantize(uvec4 c, int format) {
    switch (format) {
    case 0:
        return c;
    case 1:
        return uvec4(c.rgb, 255u);
    case 2:
        return uvec4(expand(c.r >> 3, 5u), expand(c.g >> 2, 6u), expand(c.b >> 3, 5u), 255u);
    case 3:
        return uvec4(expand(c.r >> 3, 5u), expand(c.g >> 3, 5u), expand(c.b >> 3, 5u), c.a >= 128u ? 255u : 0u);
    default:
        return (c >> 4) * 17u;
    }
}

void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    uvec4 sum = uvec4(0u);
    for (int dy = 0; dy < scale.y; dy++) {
        for (int dx = 0; dx < scale.x; dx++) {
            int x = at.x * scale.x + dx;
            int y = at.y * scale.y + dy;
            if (flip != 0) {
                y = input_height - 1 - y;
            }
            int row = source_height - 1 - (source_row + y);
            vec4 texel = imageLoad(source, ivec2(source_column + x, row));
            sum += quantize(uvec4(round(texel * 255.0)), input_format);
        }
    }
    uint count = uint(scale.x * scale.y);
    uvec4 pixel = quantize((sum + count / 2u) / count, output_format);
    imageStore(target, ivec2(target_column + at.x, output_height - 1 - (target_row + at.y)), vec4(pixel) / 255.0);
}
"#;

/// TRANSFER_SOURCE for a picture whose pixels go over as they are.
pub(super) const FLAT_TRANSFER_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
precision highp image2D;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0, rgba8) uniform readonly image2D source;
layout(binding = 1, rgba8) uniform writeonly image2D target;
uniform ivec2 size;
uniform int input_height;
uniform int output_height;
uniform int flip;
uniform int input_format;
uniform int output_format;
uniform int source_row;
uniform int source_column;
uniform int target_column;
uniform int target_row;
uniform int source_height;
void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    int y = flip != 0 ? input_height - 1 - at.y : at.y;
    vec4 texel = imageLoad(source, ivec2(source_column + at.x, source_height - 1 - (source_row + y)));
    texel.a = input_format + output_format != 0 ? 1.0 : texel.a;
    imageStore(target, ivec2(target_column + at.x, output_height - 1 - (target_row + at.y)), texel);
}
"#;

/// one of the compute programs here as a fragment one, at being the pixel's
/// place in its dispatch. a texture bound as an image once is never compressed
/// again on Mali, and a dispatch ends every pass.
pub(super) fn drawn(source: &str, at: &str) -> String {
    source
        .replace("precision highp image2D;\nlayout(local_size_x = 8, local_size_y = 8) in;\n", "#define imageLoad(image, at) texelFetch(image, at, 0)\n#define imageStore(image, at, value) color = value\n")
        .replace("layout(binding = 0, rgba8) uniform readonly image2D source;", "uniform highp sampler2D source;")
        .replace("layout(binding = 1, rgba8) uniform writeonly image2D target;", "layout(location = 0) out vec4 color;")
        .replace("ivec2(gl_GlobalInvocationID.xy)", at)
}

/// whether a transfer's vertex program places what it reads, and then whether
/// it reads between pixels.
pub(super) fn placed(((across, down), input, output): ((u32, u32), i32, i32)) -> Option<bool> {
    let shrinks = (across, down) != (1, 1);
    (input.max(output) <= 2 && across.max(down) <= 2 && !(shrinks && input == 2)).then_some(shrinks)
}

/// a transfer's vertex and fragment program.
pub(super) fn transfer_sources(key: ((u32, u32), i32, i32)) -> (&'static str, String) {
    let Some(shrinks) = placed(key) else { return (PACK_VERTEX_SOURCE, transfer_source(key)) };
    let pixel = match (key.1, key.2) {
        (2, _) | (_, 2) => "vec3 v = floor(c.rgb * vec3(31.875, 63.75, 31.875) + vec3(0.07, 0.14, 0.07));
    color = vec4((v * vec3(8.0, 4.0, 8.0) + floor(v * vec3(0.25, 0.0625, 0.25))) / 255.0, 1.0);",
        // half a step goes up
        (0, 0) if shrinks => "color = c + 0.0003;",
        (0, 0) => "color = c;",
        _ if shrinks => "color = vec4(c.rgb + 0.0003, 1.0);",
        _ => "color = vec4(c.rgb, 1.0);",
    };
    let fragment = format!("#version 310 es
precision mediump float;
uniform highp sampler2D source;
in highp vec2 at;
layout(location = 0) out vec4 color;
void main() {{
    vec4 c = texture(source, at);
    {pixel}
}}
");
    (PLACED_VERTEX_SOURCE, fragment)
}

const PLACED_VERTEX_SOURCE: &str = r#"#version 310 es
uniform highp sampler2D source;
uniform highp ivec4 from;
out highp vec2 at;
void main() {
    vec2 corner = vec2(float((gl_VertexID & 1) * 4 - 1), float((gl_VertexID & 2) * 2 - 1));
    at = (vec2(from.xy) + (corner * 0.5 + 0.5) * vec2(from.zw)) / vec2(textureSize(source, 0));
    gl_Position = vec4(corner, 0.0, 1.0);
}
"#;

/// the transfer from one format to another, so many pixels to one.
pub(super) fn transfer_source((scale, input, output): ((u32, u32), i32, i32)) -> String {
    let flat = scale == (1, 1) && input <= 1 && output <= 1;
    drawn(if flat { FLAT_TRANSFER_SOURCE } else { TRANSFER_SOURCE }, "ivec2(int(gl_FragCoord.x) - target_column, output_height - 1 - target_row - int(gl_FragCoord.y))")
        .replace("    if (at.x >= size.x || at.y >= size.y) {\n        return;\n    }\n", "")
        .replace("uniform ivec2 scale;", &format!("const ivec2 scale = ivec2({}, {});", scale.0, scale.1))
        .replace("uniform int input_format;", &format!("const int input_format = {input};"))
        .replace("uniform int output_format;", &format!("const int output_format = {output};"))
}

pub(super) const REINTERPRET_AT: &str = "ivec2(int(gl_FragCoord.x), target_shape.y - 1 - rows.x - int(gl_FragCoord.y))";

/// a surface's pixels from another's drawn over the same memory in another
/// format or layout, through the bytes memory would hold, as a write back
/// and an upload would make them.
pub(super) const REINTERPRET_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
precision highp image2D;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0, rgba8) uniform readonly image2D source;
layout(binding = 1, rgba8) uniform writeonly image2D target;
// width, height, bytes a pixel and format of each, whether each is tiled
uniform ivec4 target_shape;
uniform ivec4 source_shape;
uniform ivec2 tiled;
// the target's first row and how many
uniform ivec2 rows;
// how far into the source's memory the target starts
uniform int delta;

int place(int x, int y, int width, int bpp, int is_tiled) {
    if (is_tiled == 0) {
        return (y * width + x) * bpp;
    }
    int m = (x & 1) | ((y & 1) << 1) | ((x & 2) << 1) | ((y & 2) << 2) | ((x & 4) << 2) | ((y & 4) << 3);
    return (((y >> 3) * (width >> 3) + (x >> 3)) * 64 + m) * bpp;
}

ivec2 pixel(int index, int width, int is_tiled) {
    if (is_tiled == 0) {
        return ivec2(index % width, index / width);
    }
    int m = index & 63;
    int x = (m & 1) | ((m >> 1) & 2) | ((m >> 2) & 4);
    int y = ((m >> 1) & 1) | ((m >> 2) & 2) | ((m >> 3) & 4);
    int tile = index >> 6;
    int across = width >> 3;
    return ivec2(tile % across * 8 + x, tile / across * 8 + y);
}

uint encode(uvec4 c, int format) {
    switch (format) {
    case 0:
        return c.a | (c.b << 8) | (c.g << 16) | (c.r << 24);
    case 1:
        return c.b | (c.g << 8) | (c.r << 16);
    case 2:
        return ((c.r >> 3) << 11) | ((c.g >> 2) << 5) | (c.b >> 3);
    case 3:
        return ((c.r >> 3) << 11) | ((c.g >> 3) << 6) | ((c.b >> 3) << 1) | (c.a >= 128u ? 1u : 0u);
    default:
        return ((c.r >> 4) << 12) | ((c.g >> 4) << 8) | ((c.b >> 4) << 4) | (c.a >> 4);
    }
}

uint expand(uint value, uint bits) {
    return (value << (8u - bits)) | (value >> (2u * bits - 8u));
}

uvec4 decode(uint v, int format) {
    switch (format) {
    case 0:
        return uvec4(v >> 24, (v >> 16) & 255u, (v >> 8) & 255u, v & 255u);
    case 1:
        return uvec4((v >> 16) & 255u, (v >> 8) & 255u, v & 255u, 255u);
    case 2:
        return uvec4(expand(v >> 11, 5u), expand((v >> 5) & 63u, 6u), expand(v & 31u, 5u), 255u);
    case 3:
        return uvec4(expand(v >> 11, 5u), expand((v >> 6) & 31u, 5u), expand((v >> 1) & 31u, 5u), (v & 1u) != 0u ? 255u : 0u);
    default:
        return uvec4((v >> 12) * 17u, ((v >> 8) & 15u) * 17u, ((v >> 4) & 15u) * 17u, (v & 15u) * 17u);
    }
}

void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= target_shape.x || at.y >= rows.y) {
        return;
    }
    int y = rows.x + at.y;
    int start = delta + place(at.x, y, target_shape.x, target_shape.z, tiled.x);
    uint value = 0u;
    for (int k = 0; k < target_shape.z; k++) {
        int offset = start + k;
        ivec2 p = pixel(offset / source_shape.z, source_shape.x, tiled.y);
        uvec4 c = uvec4(round(imageLoad(source, ivec2(p.x, source_shape.y - 1 - p.y)) * 255.0));
        value |= ((encode(c, source_shape.w) >> uint(8 * (offset % source_shape.z))) & 255u) << uint(8 * k);
    }
    imageStore(target, ivec2(at.x, target_shape.y - 1 - y), vec4(decode(value, target_shape.w)) / 255.0);
}
"#;

pub(super) const UPRIGHT_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp image2D;
layout(local_size_x = 8, local_size_y = 8) in;
layout(binding = 0, rgba8) uniform readonly image2D source;
layout(binding = 1, rgba8) uniform writeonly image2D upright;
uniform ivec2 size;
// the source drawn at this over 4 times the console's size
uniform int quarters;

void main() {
    ivec2 at = ivec2(gl_GlobalInvocationID.xy);
    if (at.x >= size.x || at.y >= size.y) {
        return;
    }
    ivec2 from = ivec2(size.y - 1 - at.y, size.x - 1 - at.x);
    imageStore(upright, at, imageLoad(source, (from * quarters + quarters / 2) / 4));
}
"#;

pub(super) const PACK_VERTEX_SOURCE: &str = r#"#version 310 es
void main() {
    vec2 corner = vec2(float((gl_VertexID & 1) * 4 - 1), float((gl_VertexID & 2) * 2 - 1));
    gl_Position = vec4(corner, 0.0, 1.0);
}
"#;

/// rectangles of a texture as instances: from x and y, to x and y, then width,
/// height and whether it comes over upside down.
pub(super) const RECTS_VERTEX_SOURCE: &str = r#"#version 310 es
uniform highp ivec4 rects[64];
uniform highp ivec2 size;
flat out highp ivec3 from;
void main() {
    ivec4 place = rects[gl_InstanceID * 2];
    ivec4 extent = rects[gl_InstanceID * 2 + 1];
    ivec2 corner = place.zw + ivec2(gl_VertexID & 1, gl_VertexID >> 1) * extent.xy;
    gl_Position = vec4(vec2(corner * 2) / vec2(size) - 1.0, 0.0, 1.0);
    from = extent.z != 0 ? ivec3(place.x - place.z, place.y + place.w + extent.y - 1, -1) : ivec3(place.xy - place.zw, 1);
}
"#;

pub(super) const RECTS_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp sampler2D source;
flat in highp ivec3 from;
layout(location = 0) out vec4 color;
void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    color = texelFetch(source, ivec2(at.x + from.x, at.y * from.z + from.y), 0);
}
"#;

pub(super) const PACK_DEPTH_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp sampler2D depth;
layout(location = 0) out vec4 color;
void main() {
    uint value = uint(round(texelFetch(depth, ivec2(gl_FragCoord.xy), 0).r * 16777215.0));
    color = vec4(float(value & 255u), float((value >> 8) & 255u), float(value >> 16), 0.0) / 255.0;
}
"#;

pub(super) const PACK_STENCIL_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp usampler2D stencil;
layout(location = 0) out vec4 color;
void main() {
    color = vec4(0.0, 0.0, 0.0, float(texelFetch(stencil, ivec2(gl_FragCoord.xy), 0).r) / 255.0);
}
"#;

pub(super) const COPY_COLOR_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp sampler2D source;
uniform int base;
uniform bool opaque;
uniform vec4 levels;
layout(location = 0) out vec4 color;
void main() {
    vec4 texel = texelFetch(source, ivec2(int(gl_FragCoord.x), max(base - int(gl_FragCoord.y), 0)), 0);
    texel = floor(round(texel * 255.0) * (levels + 1.0) / 256.0) / levels;
    color = opaque ? vec4(texel.rgb, 1.0) : texel;
}
"#;

pub(super) const COPY_DEPTH_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp sampler2D depth;
uniform int base;
uniform bool stencil;
layout(location = 0) out vec4 color;
void main() {
    uint value = uint(round(texelFetch(depth, ivec2(int(gl_FragCoord.x), base - int(gl_FragCoord.y)), 0).r * 16777215.0));
    vec3 bytes = vec3(float(value >> 16), float((value >> 8) & 255u), float(value & 255u)) / 255.0;
    color = stencil ? vec4(0.0, bytes) : vec4(bytes, 1.0);
}
"#;

pub(super) const COPY_STENCIL_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp usampler2D stencil;
uniform int base;
layout(location = 0) out vec4 color;
void main() {
    color = vec4(float(texelFetch(stencil, ivec2(int(gl_FragCoord.x), base - int(gl_FragCoord.y)), 0).r) / 255.0, 0.0, 0.0, 0.0);
}
"#;

/// has a translated vertex program read every input it declares, for a
/// condition never true that the compiler can't tell is, a word always zero.
pub(super) fn keep_inputs(source: &mut String) {
    let inputs: Vec<&str> = source.lines().filter_map(|line| line.split_once(" in vec4 ")?.1.strip_suffix(';')).collect();
    let (sum, Some(end)) = (inputs.join(" + "), source.rfind('}')) else { return };
    if !sum.is_empty() {
        source.insert_str(end, &format!("    if (shading_misc.w != 0u) {{\n        gl_Position += {sum};\n    }}\n"));
    }
}

/// has translated vertex programs that work a position out the same way
/// come to the same one, whatever else each does.
pub(super) fn hold_position(source: &mut String) {
    const LAST: &str = "layout(location = 6) out float out_w;\n";
    *source = source.replacen(LAST, &format!("{LAST}invariant gl_Position;\ninvariant out_depth_w;\ninvariant out_w;\n"), 1);
}

pub(super) const SHADING_BLOCK: &str = "layout(std140, binding = 6) uniform Shading {
    vec4 floats[96];
    ivec4 integers[4];
    uvec4 shading_misc;
    vec4 depth_map;
    vec4 viewport;
};
#define bools shading_misc.x
";

pub(super) fn vertex_es(source: &str) -> Result<String, String> {
    let rules = [
        ("#version 450\n", "#version 310 es\nprecision highp float;\nprecision highp int;\n"),
        ("layout(location = 3) noperspective out float out_depth;", "layout(location = 3) out float out_depth_w;\nlayout(location = 6) out float out_w;"),
        ("gl_Position = vec4(position.xy, -position.z, position.w);", "gl_Position = vec4(position.xy, -2.0 * position.z - position.w, position.w);"),
        (
            "    out_depth = position.z / position.w * depth_map.x + depth_map.y;",
            "    out_depth_w = (position.z / position.w * depth_map.x + depth_map.y) * position.w;\n    out_w = position.w;",
        ),
        ("layout(std430, binding = 7) readonly buffer Inputs {\n    vec4 inputs[];\n};\n", ""),
    ];
    let mut out = source.replace("set = 0, ", "");
    for (from, to) in rules {
        if !out.contains(from) {
            return Err(format!("the translation has no {from:?}"));
        }
        out = out.replace(from, to);
    }
    let start = out.find("layout(std430, binding = 6) readonly buffer Shading {").ok_or("the translation has no Shading block")?;
    let end = start + out[start..].find("};\n").ok_or("the Shading block does not end")? + 3;
    out.replace_range(start..end, SHADING_BLOCK);
    let lines: Vec<String> = out.lines().filter(|line| !line.trim_start().starts_with("uint base = uint(gl_VertexIndex)")).map(str::to_owned).collect();
    out = lines.join("\n") + "\n";
    let mut inputs = std::collections::BTreeSet::new();
    let mut rewritten = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find("inputs[base + ") {
        rewritten.push_str(&rest[..at]);
        let after = &rest[at + "inputs[base + ".len()..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        let slot: usize = digits.parse().map_err(|_| "an input read the translation did not number")?;
        if !after[digits.len()..].starts_with("u]") {
            return Err("an input read the translation did not number".into());
        }
        inputs.insert(slot);
        rewritten.push_str(&format!("in_{slot}"));
        rest = &after[digits.len() + 2..];
    }
    rewritten.push_str(rest);
    if rewritten.contains("gl_VertexIndex") || rewritten.contains("inputs[") {
        return Err("the translation reads its inputs some other way".into());
    }
    let declarations: String = inputs.iter().map(|slot| format!("layout(location = {slot}) in vec4 in_{slot};\n")).collect();
    let header_end = rewritten.find("precision highp int;\n").map(|at| at + "precision highp int;\n".len()).unwrap_or(0);
    rewritten.insert_str(header_end, &declarations);
    Ok(rewritten)
}

/// the generic fragment program's constants, which draws whatever the
/// combination through uniforms.
/// the registers fragment_constants reads, which the manifest keeps whole,
/// so a later build works its own constants out from them.
pub(super) fn key_registers() -> impl Iterator<Item = usize> {
    STAGE_REGISTERS
        .into_iter()
        .flat_map(|base| [base, base + 1, base + 2, base + 4])
        .chain(TEXTURE_UNIT_BASES.map(|base| base + 2))
        .chain([REG_UPDATE_BUFFER, REG_TEXTURE_CONFIG, REG_ALPHA_TEST, REG_COLOR_OPERATION, REG_BLEND_FUNC, REG_LOGIC_OP, REG_DEPTH_COLOR_MASK, REG_COLOR_BUFFER_WRITE])
        .chain(crate::lighting::SHAPE_REGISTERS)
}

/// a draw's fragment program as its constants and its lighting's shape,
/// from its registers, the units enabled, those with their alpha apart and
/// those reading a drawing in place, how its depth goes, and its lighting
/// as the uniform block packs it.
pub(super) fn fragment_constants(r: &[u32], enabled: u32, split: u32, sources: [bool; 3], depth_flags: u32, writes_depth: bool, lighting: Option<&[u32]>) -> ([u32; FRAGMENT_CONSTANTS], Vec<u32>) {
    // lists from before the units nothing reads were left out have them on
    let units = crate::tev::TexEnv::read(r).units(r);
    let (enabled, split, sources) = (enabled & units, split & units, std::array::from_fn::<_, 3, _>(|unit| sources[unit] && units >> unit & 1 != 0));
    let mut constants = [0u32; FRAGMENT_CONSTANTS];
    for (i, base) in STAGE_REGISTERS.into_iter().enumerate() {
        constants[i] = r[base] & 0x0FFF_0FFF;
        constants[6 + i] = r[base + 1] & 0x0077_7FFF;
        constants[12 + i] = r[base + 2] & 0x000F_000F;
        constants[18 + i] = r[base + 4] & 0x0003_0003;
    }
    // the buffer updates, and the fog's mode and which way its depth runs
    constants[24] = r[REG_UPDATE_BUFFER] & 0x1_FF07;
    constants[25] = ((r[REG_TEXTURE_CONFIG] & !7) | enabled) & 0x2707 | split << 24;
    for (unit, base) in TEXTURE_UNIT_BASES.into_iter().enumerate() {
        let config = r[base + 2];
        let unbordered = enabled & 1 << unit != 0 && (config >> 8) & 3 != 1 && (config >> 12) & 3 != 1;
        constants[25] |= (sources[unit] as u32) << (16 + unit) | (unbordered as u32) << (20 + unit);
    }
    // unit 0 projected, which divides its coordinates by set 0's w
    constants[25] |= (enabled & 1 != 0 && r[TEXTURE_UNIT_BASES[0] + 2] >> 28 & 7 == 3) as u32 * PROJECTED;
    // or a cube map, its faces picked by set 0's s, t and w
    constants[25] |= (enabled & 1 != 0 && r[TEXTURE_UNIT_BASES[0] + 2] >> 28 & 7 == 1) as u32 * CUBE;
    // or a shadow map
    constants[25] |= (enabled & 1 != 0 && r[TEXTURE_UNIT_BASES[0] + 2] >> 28 & 7 == 2) as u32 * SHADOW;
    constants[26] = lighting.is_some() as u32;
    constants[27] = r[REG_ALPHA_TEST] & 0x71 | unused_outputs(r) | (r[REG_COLOR_OPERATION] & 3 == 3) as u32 * SHADOW_WRITE;
    constants[28] = depth_flags | if writes_depth { WRITES_DEPTH } else { 0 };
    (constants, lighting.map_or_else(Vec::new, lighting_shape))
}

pub(super) fn generic_constants(constants: &[u32; FRAGMENT_CONSTANTS]) -> [u32; FRAGMENT_CONSTANTS] {
    let mut generic = [0u32; FRAGMENT_CONSTANTS];
    generic[25] = constants[25] & 0x400;
    generic[26] = constants[26];
    generic[28] = constants[28] & WRITES_DEPTH;
    generic[29] = 1;
    generic
}

pub(super) fn lighting_shape(w: &[u32]) -> Vec<u32> {
    let count = w[1] as usize;
    let mut shape = Vec::with_capacity(29 + count * 2);
    shape.extend_from_slice(&w[..8]);
    for i in 0..7 {
        shape.extend([w[8 + i * 4], w[9 + i * 4], w[10 + i * 4]]);
    }
    for slot in 0..count {
        shape.extend([w[40 + slot * 36 + 32], w[40 + slot * 36 + 33]]);
    }
    shape
}

pub(super) fn lighting_source(shape: &[u32]) -> String {
    let (config, count, bump, shadow) = (shape[0], shape[1] as usize, shape[2], shape[3]);
    let (fresnel_primary, fresnel_secondary, clamp_highlights, needs) = (shape[4] != 0, shape[5] != 0, shape[6] != 0, shape[7]);
    let lookup = |i: usize| (shape[8 + i * 3] != 0, shape[9 + i * 3], shape[10 + i * 3] != 0);
    let mut out = String::from("    {\n");
    out += "    float length_q = length(in_quaternion);\n";
    out += "    vec4 q = length_q > 0.0 ? in_quaternion / length_q : vec4(0.0, 0.0, 0.0, 1.0);\n";
    out += "    vec4 shadow = vec4(1.0);\n";
    if shadow & 1 != 0 {
        out += &format!("    shadow = textures{};\n", (shadow >> 4) & 3);
        if shadow & 0x100 != 0 {
            out += "    shadow = vec4(1.0) - shadow;\n";
        }
    }
    out += "    vec3 surface_normal = vec3(0.0, 0.0, 1.0);\n    vec3 surface_tangent = vec3(1.0, 0.0, 0.0);\n";
    match bump & 3 {
        1 => {
            out += &format!("    surface_normal = textures{}.xyz * 2.0 - 1.0;\n", (bump >> 4) & 3);
            if bump & 0x100 != 0 {
                out += "    surface_normal.z = sqrt(max(1.0 - dot(surface_normal.xy, surface_normal.xy), 0.0));\n";
            }
        }
        2 => out += &format!("    surface_tangent = textures{}.xyz * 2.0 - 1.0;\n", (bump >> 4) & 3),
        _ => {}
    }
    out += "    vec3 normal = rotate(q, surface_normal);\n";
    out += if config == 8 { "    vec3 tangent = rotate(q, surface_tangent);\n" } else { "    vec3 tangent = surface_tangent;\n" };
    out += "    vec3 view = in_view.xyz;\n";
    out += if needs & 2 != 0 { "    vec3 norm_view = normalize(view);\n" } else { "    vec3 norm_view = vec3(0.0);\n" };
    out += "    vec4 diffuse_sum = vec4(0.0, 0.0, 0.0, 1.0);\n    vec4 specular_sum = vec4(0.0, 0.0, 0.0, 1.0);\n";
    const TABLES: [&str; 6] = ["DISTRIBUTION0", "DISTRIBUTION1", "FRESNEL", "REFLECT_RED", "REFLECT_GREEN", "REFLECT_BLUE"];
    for slot in 0..count {
        let (flags, number) = (shape[29 + slot * 2], shape[30 + slot * 2]);
        let two_sided = flags & 2 != 0;
        let l = format!("lights[{slot}]");
        out += "    {\n";
        if flags & 1 != 0 {
            out += &format!("        vec3 light_vector = {l}.direction.xyz;\n");
        } else {
            out += &format!("        vec3 light_vector = normalize({l}.position.xyz + view);\n");
        }
        out += "        vec3 half_vector = vec3(0.0);\n        vec3 half_unit = vec3(0.0);\n";
        if needs & 1 != 0 {
            out += "        half_vector = norm_view + light_vector;\n        half_unit = normalize(half_vector);\n";
        }
        out += "        float distance = 1.0;\n";
        if flags & 16 != 0 {
            out += &format!("        {{\n            vec3 offset = -view - {l}.position.xyz;\n");
            out += &format!("            float place = clamp({l}.distance.y * length(offset) + {l}.distance.x, 0.0, 1.0);\n");
            out += "            float entry = clamp(floor(place * 256.0), 0.0, 255.0);\n";
            out += &format!("            distance = lookup(DISTANCE + {number}u, uint(entry), place * 256.0 - entry);\n        }}\n");
        }
        for i in 0..7 {
            let (enabled, input, absolute) = lookup(i);
            if !enabled || (i == 6 && flags & 32 == 0) {
                out += &format!("        float v{i} = 1.0;\n");
                continue;
            }
            let expression = match input {
                0 => "dot(normal, half_unit)".to_owned(),
                1 => "dot(norm_view, half_unit)".to_owned(),
                2 => "dot(normal, norm_view)".to_owned(),
                3 => "dot(light_vector, normal)".to_owned(),
                4 => format!("dot(light_vector, {l}.spot.xyz)"),
                5 if config == 8 => "dot(half_unit - normal * dot(normal, half_unit), tangent)".to_owned(),
                _ => "0.0".to_owned(),
            };
            let table = if i == 6 { format!("SPOTLIGHT + {number}u") } else { TABLES[i].to_owned() };
            out += &format!("        float v{i};\n        {{\n            float result = {expression};\n");
            if absolute {
                out += if two_sided { "            result = abs(result);\n" } else { "            result = max(result, 0.0);\n" };
                out += "            float e = clamp(floor(result * 256.0), 0.0, 255.0);\n";
                out += &format!("            v{i} = uintBitsToFloat(lookups[{i}].w) * lookup({table}, uint(e), result * 256.0 - e);\n");
            } else {
                out += "            float e = clamp(floor(result * 128.0), -128.0, 127.0);\n";
                out += &format!("            v{i} = uintBitsToFloat(lookups[{i}].w) * lookup({table}, uint(int(e)) & 0xFFu, result * 128.0 - e);\n");
            }
            out += "        }\n";
        }
        let green = if lookup(4).0 { "v4" } else { "v3" };
        let blue = if lookup(5).0 { "v5" } else { "v3" };
        out += &format!("        vec3 reflect_color = vec3(v3, {green}, {blue});\n");
        out += &format!("        vec3 specular0 = {l}.specular0.rgb * v0;\n");
        out += &format!("        vec3 specular1 = v1 * reflect_color * {l}.specular1.rgb;\n");
        if slot == count - 1 && lookup(2).0 {
            if fresnel_primary {
                out += "        diffuse_sum.a = v2;\n";
            }
            if fresnel_secondary {
                out += "        specular_sum.a = v2;\n";
            }
        }
        out += "        float facing = dot(light_vector, normal);\n";
        out += if two_sided { "        facing = abs(facing);\n" } else { "        facing = max(facing, 0.0);\n" };
        out += if clamp_highlights { "        float highlights = facing == 0.0 ? 0.0 : 1.0;\n" } else { "        float highlights = 1.0;\n" };
        if flags & 12 != 0 {
            out += "        float length2 = dot(half_vector, half_vector);\n";
            out += "        float factor = length2 == 0.0 ? 0.0 : min(facing / length2, 1.0);\n";
            if flags & 4 != 0 {
                out += "        specular0 *= factor;\n";
            }
            if flags & 8 != 0 {
                out += "        specular1 *= factor;\n";
            }
        }
        let shadowed = flags & 64 != 0 && shadow & 1 != 0;
        let primary = if shadowed && shadow & 0x200 != 0 { "shadow.rgb" } else { "vec3(1.0)" };
        let secondary = if shadowed && shadow & 0x400 != 0 { "shadow.rgb" } else { "vec3(1.0)" };
        out += &format!("        vec3 diffuse = ({l}.diffuse.rgb * facing + {l}.ambient.rgb) * distance * v6;\n");
        out += "        vec3 specular = (specular0 + specular1) * highlights * distance * v6;\n";
        out += &format!("        diffuse_sum.rgb += diffuse * {primary};\n        specular_sum.rgb += specular * {secondary};\n    }}\n");
    }
    if shadow & 0x800 != 0 {
        if fresnel_primary {
            out += "    diffuse_sum.a *= shadow.a;\n";
        }
        if fresnel_secondary {
            out += "    specular_sum.a *= shadow.a;\n";
        }
    }
    out += "    diffuse_sum.rgb += global_ambient.rgb;\n";
    out += "    fragment_primary = vec4(quantize(diffuse_sum.r), quantize(diffuse_sum.g), quantize(diffuse_sum.b), quantize(diffuse_sum.a));\n";
    out += "    fragment_secondary = vec4(quantize(specular_sum.r), quantize(specular_sum.g), quantize(specular_sum.b), quantize(specular_sum.a));\n";
    out += "    }\n";
    out
}

/// the texture units a combination reads, `read` a bit each, as they are set up.
fn texture_source(config: u32, read: u32) -> String {
    let mut out = String::new();
    for n in (0..3).filter(|n| read & 1 << n != 0) {
        let bias = format!("float(int(units[{n}].z) >> 16) / 256.0");
        if config & 1 << n == 0 {
            out += &format!("    vec4 textures{n} = vec4(0.0, 0.0, 0.0, 1.0);\n");
            continue;
        }
        if n == 0 && config & SHADOW != 0 {
            // set 0's w the depth its texels are compared with
            out += "    vec4 textures0 = vec4(shadow(in_texcoords01.xy, in_view.w));\n";
            continue;
        }
        if n == 0 && config & CUBE != 0 {
            // its face picked by set 0's s, t and w
            out += &format!("    vec4 textures0 = texture(cube0, vec3(in_texcoords01.xy, in_view.w), {bias});\n");
            continue;
        }
        // set 0 divided by its w for a projected unit 0
        let projected = n == 0 && config & 0x1000_0000 != 0;
        let (x, y) = match n {
            0 if projected => ("uv.x", "uv.y"),
            0 => ("in_texcoords01.x", "in_texcoords01.y"),
            2 if config & 1 << 13 == 0 => ("in_texcoord2.x", "in_texcoord2.y"),
            _ => ("in_texcoords01.z", "in_texcoords01.w"),
        };
        // a drawn buffer read in place has its rows the other way up
        let down = if config & 0x1_0000 << n == 0 { "1.0 - " } else { "" };
        let divided = if projected { "        vec2 uv = in_texcoords01.xy / in_view.w;\n" } else { "" };
        out += &format!("    vec4 textures{n};\n    {{\n{divided}        float bias = {bias};\n        vec2 st = vec2({x}, {down}{y});\n");
        let sample = match config & 0x100_0000 << n {
            0 => format!("textures{n} = texture(texture{n}, st, bias);\n"),
            _ => format!("textures{n} = vec4(texture(texture{n}, st, bias).rgb, texture(alpha{n}, st, bias).r);\n"),
        };
        out += &match config & 0x10_0000 << n {
            0 => format!("        if (outside({n}u, st)) {{\n            textures{n} = unpack_color(units[{n}].y);\n        }} else {{\n            {sample}        }}\n    }}\n"),
            _ => format!("        {sample}    }}\n"),
        };
    }
    match (config & 0x400 != 0, config >> 8 & 3) {
        _ if read & 8 == 0 => {}
        (false, _) => out += "    vec4 textures3 = vec4(0.0, 0.0, 0.0, 1.0);\n",
        (true, 0) => out += "    vec4 textures3 = procedural(in_texcoords01.xy);\n",
        (true, 1) => out += "    vec4 textures3 = procedural(in_texcoords01.zw);\n",
        (true, _) => out += "    vec4 textures3 = procedural(in_texcoord2);\n",
    }
    out
}

/// a vertex program multiplying as the host does, not working out the PICA's 0
/// times infinity = 0 each time, a third of the Mali's work in a battle. capped
/// holds what could be infinite short of it.
pub(super) fn plain_multiplies(source: &str) -> String {
    let mut source = source
        .replace("    return mix(product, mix(mix(0.0, product, isnan(b)), product, isnan(a)), isnan(product));", "    return product;")
        .replace("    return mix(product, mix(mix(vec4(0.0), product, isnan(b)), product, isnan(a)), isnan(product));", "    return product;")
        .replace("    return value;\n", "    return clamp(value, vec4(-4.2535296e37), vec4(4.2535296e37));\n")
        .replace("    return false;\n", "    return abs(value) > 1.8446744e19;\n")
        .replace("float dot3(vec4 a, vec4 b) {\n    return sum3(multiply4(a, b));\n}\n", "#define dot3(a, b) dot((a).xyz, (b).xyz)\n")
        .replace("float dot4(vec4 a, vec4 b) {\n    return sum4(multiply4(a, b));\n}\n", "#define dot4(a, b) dot(a, b)\n");
    // the products written out, a call each cost the driver as much again
    let mut from = source.find("float sum3(").unwrap_or(source.len());
    while let Some(at) = source[from..].find("multiply4(").map(|at| from + at) {
        let mut open = 0;
        let comma = source[at..].find(|c| {
            open += (c == '(') as i32 - (c == ')') as i32;
            c == ',' && open == 1
        });
        let Some(comma) = comma.map(|comma| at + comma) else { break };
        source.replace_range(comma..comma + 1, " *");
        source.replace_range(at..at + "multiply4".len(), "");
        from = at;
    }
    source
}

/// the six combiner stages of one combination as straight code, each
/// reading only what it uses: Mali's compiler on the R36S builds a program
/// in three quarters of the time it takes over the generic stages' switches.
pub(super) fn combiner_source(constants: &[u32; FRAGMENT_CONSTANTS]) -> String {
    let input = |source: u32, stage: usize| match source {
        0 => "primary".to_owned(),
        1 => "fragment_primary".to_owned(),
        2 => "fragment_secondary".to_owned(),
        3..=6 => format!("textures{}", source - 3),
        0xD => "held".to_owned(),
        0xE => format!("colors[{stage}]"),
        _ => "previous".to_owned(),
    };
    let color = |v: &str, operand: u32| match operand {
        0x1 => format!("vec3(1.0) - {v}.rgb"),
        0x2 => format!("vec3({v}.a)"),
        0x3 => format!("vec3(1.0 - {v}.a)"),
        0x4 => format!("vec3({v}.r)"),
        0x5 => format!("vec3(1.0 - {v}.r)"),
        0x8 => format!("vec3({v}.g)"),
        0x9 => format!("vec3(1.0 - {v}.g)"),
        0xC => format!("vec3({v}.b)"),
        0xD => format!("vec3(1.0 - {v}.b)"),
        _ => format!("{v}.rgb"),
    };
    let alpha = |v: &str, operand: u32| match operand {
        0 => format!("{v}.a"),
        1 => format!("1.0 - {v}.a"),
        2 => format!("{v}.r"),
        3 => format!("1.0 - {v}.r"),
        4 => format!("{v}.g"),
        5 => format!("1.0 - {v}.g"),
        6 => format!("{v}.b"),
        _ => format!("1.0 - {v}.b"),
    };
    // how many inputs an operation reads, and it on them
    let inputs = |op: u32| match op {
        0 => 1,
        4 | 8 | 9 => 3,
        _ => 2,
    };
    let combine = |op: u32, one: &str, zero: &str, p: &str| match op {
        0 => format!("{p}0"),
        1 => format!("{p}0 * {p}1"),
        2 => format!("min({p}0 + {p}1, {one})"),
        3 => format!("clamp({p}0 + {p}1 - 0.5, 0.0, 1.0)"),
        4 => format!("{p}0 * {p}2 + {p}1 * ({one} - {p}2)"),
        5 => format!("max({p}0 - {p}1, {zero})"),
        6 | 7 if one == "1.0" => format!("{p}0"),
        6 | 7 => format!("vec3(clamp(dot({p}0 * 2.0 - 1.0, {p}1 * 2.0 - 1.0), 0.0, 1.0))"),
        8 => format!("min({p}0 * {p}1 + {p}2, {one})"),
        _ => format!("min({p}0 + {p}1, {one}) * {p}2"),
    };
    let factor = |raw: u32| match raw & 3 {
        1 => " * 2.0",
        2 => " * 4.0",
        _ => "",
    };
    let update = constants[24] & 0xFF00;
    let passes = |stage: usize| constants[stage] & 0x000F_000F == 0x000F_000F && constants[6 + stage] & 0x700F == 0 && constants[12 + stage] & 0x000F_000F == 0 && constants[18 + stage] == 0;
    let ops = |stage: usize| ((constants[12 + stage] & 0xF).min(9), ((constants[12 + stage] >> 16) & 0xF).min(9));
    // from the last stage back, what of each stage's result is still read, bit
    // 0 the color and bit 1 the alpha: passes that write one of them have
    // whole stages nothing reads, and come out as one program this way
    let ending = if constants[27] & SHADOW_WRITE != 0 { 3 } else { !constants[27] >> 8 & 3 };
    let (mut previous, mut held, mut next) = (ending, 0, 0);
    let mut wanted = [(0, 0, 0); 6];
    for stage in (0..6).rev() {
        let copied = if stage < 4 { next & (update >> (8 + stage) & 1 | (update >> (12 + stage) & 1) << 1) } else { 0 };
        previous |= copied;
        next = next & !copied | held;
        wanted[stage] = (previous, std::mem::take(&mut held), copied);
        if passes(stage) {
            continue;
        }
        let ((color_op, alpha_op), written) = (ops(stage), std::mem::take(&mut previous));
        let mut read = |source: u32, part: u32| match source {
            0..=6 | 0xE => {}
            0xD => held |= part,
            _ => previous |= part,
        };
        let (source, operand) = (constants[stage], constants[6 + stage]);
        if written & 1 != 0 || written != 0 && color_op == 7 {
            (0..inputs(color_op)).for_each(|i| read((source >> (i * 4)) & 0xF, if matches!((operand >> (i * 4)) & 0xF, 2 | 3) { 2 } else { 1 }));
        }
        if written & 2 != 0 && color_op != 7 {
            (0..inputs(alpha_op)).for_each(|i| read((source >> (16 + i * 4)) & 0xF, if (operand >> (12 + i * 4)) & 0x7 < 2 { 2 } else { 1 }));
        }
    }
    let mut out = String::from(if ending == 0 { "    vec4 previous = vec4(0.0);\n" } else { "    vec4 previous = primary;\n" });
    // the buffer lags a stage behind, the first stage reads zero, the second
    // the configured buffer color
    if held != 0 || wanted.iter().any(|&(_, held, _)| held != 0) {
        out += "    vec4 held = vec4(0.0);\n    vec4 next_buffer = colors[6];\n";
    }
    for (stage, (written, held, copied)) in wanted.into_iter().enumerate() {
        let (source, operand, scale) = (constants[stage], constants[6 + stage], constants[18 + stage]);
        if !passes(stage) && written != 0 {
            let (color_op, alpha_op) = ops(stage);
            out += "    {\n";
            if written & 1 != 0 || color_op == 7 {
                for i in 0..inputs(color_op) {
                    out += &format!("        vec3 c{i} = {};\n", color(&input((source >> (i * 4)) & 0xF, stage), (operand >> (i * 4)) & 0xF));
                }
                out += &format!("        vec3 rgb = {};\n", combine(color_op, "vec3(1.0)", "vec3(0.0)", "c"));
            }
            if written & 2 != 0 && color_op == 7 {
                out += "        float alpha = rgb.r;\n";
            } else if written & 2 != 0 {
                for i in 0..inputs(alpha_op) {
                    out += &format!("        float a{i} = {};\n", alpha(&input((source >> (16 + i * 4)) & 0xF, stage), (operand >> (12 + i * 4)) & 0x7));
                }
                out += &format!("        float alpha = {};\n", combine(alpha_op, "1.0", "0.0", "a"));
            }
            let (rgb, alpha) = (factor(scale), factor(scale >> 16));
            out += &match written {
                1 => format!("        previous.rgb = clamp(rgb{rgb}, 0.0, 1.0);\n    }}\n"),
                2 => format!("        previous.a = clamp(alpha{alpha}, 0.0, 1.0);\n    }}\n"),
                _ => format!("        previous = clamp(vec4(rgb{rgb}, alpha{alpha}), 0.0, 1.0);\n    }}\n"),
            };
        }
        if held != 0 {
            out += "    held = next_buffer;\n";
        }
        if copied & 1 != 0 {
            out += "    next_buffer.rgb = previous.rgb;\n";
        }
        if copied & 2 != 0 {
            out += "    next_buffer.a = previous.a;\n";
        }
    }
    out
}

/// compile-time marker in `constants[27]` for the hardware D32_SFLOAT shadow depth pass
pub(super) const SHADOW_D32_MARKER: u32 = 1 << 26;

pub(super) fn fragment_source(constants: &[u32; FRAGMENT_CONSTANTS], writes_depth: bool, lighting: &[u32]) -> String {
    let (dynamic, config) = (constants[29] != 0, constants[25]);
    if !dynamic && (constants[27] & SHADOW_D32_MARKER) != 0 {
        let mut out = String::from("#version 310 es\nprecision highp float;\nprecision highp int;\n");
        if writes_depth {
            let depth_mode = constants[28] & 3;
            if (depth_mode & 2) == 0 {
                out += "layout(location = 3) in float in_depth_w;\nlayout(location = 6) in float in_w;\n#define in_depth (in_depth_w / in_w)\n";
                out += "void main() {\n    float depth = in_depth;\n";
            } else {
                out += "layout(std140, binding = 3) uniform Draw {\n    uvec4 tev[12];\n    uvec4 misc;\n    uvec4 units[3];\n    uvec4 flags;\n};\n";
                out += "void main() {\n    float depth = -gl_FragCoord.z * uintBitsToFloat(flags.z) + uintBitsToFloat(flags.w);\n";
            }
            if (depth_mode & 1) != 0 {
                out += "    depth /= gl_FragCoord.w;\n";
            }
            out += "    gl_FragDepth = clamp(depth, 0.0, 1.0);\n}\n";
        } else {
            out += "void main() {}\n";
        }
        return out;
    }
    let shadow_write = !dynamic && constants[27] & SHADOW_WRITE != 0;
    let mut out = String::from("#version 310 es\n");
    if shadow_write {
        out.push_str("#extension GL_OES_shader_image_atomic : require\nprecision highp uimage2D;\n");
    }
    out.push_str("precision highp float;\nprecision highp int;\nprecision highp sampler2D;\nprecision mediump samplerCube;\n");
    let mut out = touched_up(out);
    // what the program can't reach, left out before the driver reads it:
    // folding a constant away still costs the driver as much as the code
    let stages = if dynamic { String::new() } else { combiner_source(constants) };
    let lights = if constants[26] != 0 && stages.contains("fragment_") { lighting_source(lighting) } else { String::new() };
    let read = (0..4).filter(|n| [&stages, &lights].iter().any(|text| text.contains(&format!("textures{n}")))).fold(0, |set, n| set | 1 << n);
    let unit = |n: u32| dynamic || config & read & 1 << n != 0;
    let (lit, proctex, fog) = (if dynamic { constants[26] != 0 } else { !lights.is_empty() }, config & 0x400 != 0 && (dynamic || read & 8 != 0), dynamic || constants[24] & 7 == 5);
    let pairs = dynamic && crate::fast_with(crate::speedup::HALF) && !vulkan() && programs::RENDERER.get().is_some_and(|renderer| renderer.contains("Mali"));
    let on = [
        ("DYNAMIC", dynamic),
        ("PAIRS", pairs),
        ("LIGHTING", lit),
        ("PROCTEX", proctex),
        ("TABLES", lit || proctex || fog),
        ("UNIT0", unit(0)),
        ("UNIT1", unit(1)),
        ("UNIT2", unit(2)),
        ("BORDER", dynamic || (0..3).any(|n| unit(n) && config & 0x10_0000 << n == 0)),
        ("APART", dynamic || (0..3).any(|n| unit(n) && config & 0x100_0000 << n != 0)),
        ("FOG", fog),
        ("ALPHA_TEST", dynamic || constants[27] & 1 != 0),
        ("CUBE", !dynamic && unit(0) && config & CUBE != 0),
        ("SHADOW", !dynamic && unit(0) && config & SHADOW != 0),
        ("SHADOW_WRITE", shadow_write),
        ("DEPTH", writes_depth),
        ("DEPTH_READ", writes_depth || fog || shadow_write),
        ("NO_COLOR", !dynamic && constants[27] & 0x100 != 0),
        ("NO_ALPHA", !dynamic && constants[27] & 0x200 != 0),
    ];
    let on = on.iter().filter(|(_, on)| *on).fold(0, |set, (name, _)| set | with(name));
    for (needs, lacks, piece) in fragment_pieces() {
        if on & needs != *needs || on & lacks != 0 {
            continue;
        }
        match piece {
            Piece::Text(text) => out += text,
            // only the bits it reads there, so equal programs have equal texts
            Piece::Constant(id, name) => {
                let bits = match id {
                    _ if dynamic => !0,
                    24 => 0x1_0007,
                    25 => 0x1_0000,
                    26 if !lit => 0,
                    _ => !0,
                };
                out += &format!("const uint {name} = {}u;\n", constants[*id] & bits);
            }
            Piece::AlphaTest => {
                let test = ["", "", "==", "!=", "<", "<=", ">", ">="][(constants[27] >> 4 & 7) as usize];
                out += &match constants[27] >> 4 & 7 {
                    0 => "    discard;\n".to_owned(),
                    1 => String::new(),
                    _ => format!("    if (!(color.a {test} reference.x)) {{\n        discard;\n    }}\n"),
                };
            }
            Piece::Combination => {
                let mut text = String::from("    vec4 primary = clamp(in_color, 0.0, 1.0);\n");
                text += &texture_source(config, read);
                // without fragment lighting both are zero: Xenoblade's glow
                // blends towards red by the primary one
                for name in ["fragment_primary", "fragment_secondary"] {
                    if [&lights, &stages].iter().any(|text| text.contains(name)) {
                        text += &format!("    vec4 {name} = vec4(0.0);\n");
                    }
                }
                text += &lights;
                text += &stages;
                out += &touched_up(text);
            }
        }
    }
    out
}

/// a WITH_ switch's bit.
fn with(name: &str) -> u32 {
    const NAMES: [&str; 19] = ["DYNAMIC", "PAIRS", "LIGHTING", "PROCTEX", "TABLES", "UNIT0", "UNIT1", "UNIT2", "BORDER", "APART", "FOG", "ALPHA_TEST", "CUBE", "SHADOW", "SHADOW_WRITE", "DEPTH", "DEPTH_READ", "NO_COLOR", "NO_ALPHA"];
    1 << NAMES.iter().position(|known| *known == name).expect("a WITH_ switch")
}

/// raster.frag cut where the fragment stages differ, going over it line by line
/// held up new scenes
enum Piece {
    Text(String),
    Constant(usize, &'static str),
    /// the texture reads, lights and combiner stages of one combination
    Combination,
    AlphaTest,
}

/// each piece with the switches it needs on and those it needs off.
fn fragment_pieces() -> &'static [(u32, u32, Piece)] {
    // Adreno's own compare apart, the rest is settled for the run
    static PIECES: [std::sync::OnceLock<Vec<(u32, u32, Piece)>>; 2] = [const { std::sync::OnceLock::new() }; 2];
    PIECES[ADRENO.load(std::sync::atomic::Ordering::Relaxed) as usize].get_or_init(|| {
        let mut pieces: Vec<(u32, u32, Piece)> = Vec::new();
        let mut inside: Vec<(u32, u32)> = Vec::new();
        let mut text = String::new();
        for line in FRAGMENT_SOURCE.lines().skip(1) {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            let constant = line.strip_prefix("layout(constant_id = ");
            let condition = ["#if", "#else", "#endif"].iter().any(|word| line.starts_with(word));
            if condition || constant.is_some() || matches!(trimmed, "combination();" | "alpha_test();") {
                let (needs, lacks) = inside.iter().fold((0, 0), |(needs, lacks), (on, off)| (needs | on, lacks | off));
                pieces.push((needs, lacks, Piece::Text(touched_up(std::mem::take(&mut text)))));
                if let Some(name) = line.strip_prefix("#if WITH_") {
                    inside.push((with(name), 0));
                } else if line == "#else" {
                    inside.last_mut().into_iter().for_each(|(on, off)| std::mem::swap(on, off));
                } else if line == "#endif" {
                    inside.pop();
                } else if let Some((id, rest)) = constant.and_then(|rest| rest.split_once(')')) {
                    let name = rest.trim().trim_start_matches("const uint ").split(' ').next().unwrap_or_default();
                    pieces.push((needs, lacks, Piece::Constant(id.parse().unwrap_or(0), name)));
                } else if trimmed == "alpha_test();" {
                    pieces.push((needs, lacks, Piece::AlphaTest));
                } else {
                    pieces.push((needs, lacks, Piece::Combination));
                }
            } else if line.contains("noperspective in float in_depth") {
                text += "layout(location = 3) in float in_depth_w;\nlayout(location = 6) in float in_w;\n#define in_depth (in_depth_w / in_w)\n";
            } else {
                text += &(line.replace("set = 0, ", "").replace("precise ", "") + "\n");
            }
        }
        pieces.push((0, 0, Piece::Text(touched_up(text))));
        pieces
    })
}

/// what fast mode and the driver have different in a fragment stage's text
fn touched_up(mut out: String) -> String {
    if crate::fast_with(crate::speedup::HALF) {
        // in fast mode the colors at half precision, which the GPU works
        // twice as fast as full, what places texels, depth and lights kept
        // full
        for (from, to) in [
            ("precision highp float;\nprecision highp int;\nprecision highp sampler2D;", "precision mediump float;\nprecision highp int;\nprecision mediump sampler2D;"),
            ("in vec4 in_texcoords01", "in highp vec4 in_texcoords01"),
            ("in vec2 in_texcoord2", "in highp vec2 in_texcoord2"),
            ("in vec4 in_view", "in highp vec4 in_view"),
            ("in float in_depth_w", "in highp float in_depth_w"),
            ("in float in_w", "in highp float in_w"),
            ("sample_unit(uint unit, vec2 uv)", "sample_unit(uint unit, highp vec2 uv)"),
            ("outside(uint unit, vec2 st)", "outside(uint unit, highp vec2 st)"),
            ("    vec2 st = ", "    highp vec2 st = "),
            ("        vec2 uv = ", "        highp vec2 uv = "),
            ("    float depth = in_depth", "    highp float depth = in_depth"),
            ("    vec3 view = in_view.xyz", "    highp vec3 view = in_view.xyz"),
            ("vec3 offset = -view", "highp vec3 offset = -view"),
        ] {
            out = out.replace(from, to);
        }
    }
    if ADRENO.load(std::sync::atomic::Ordering::Relaxed) {
        out = out.replace(SWITCH_COMPARE, ADRENO_COMPARE);
    }
    out
}


/// Vertex shader for direct hardware-bilinear upscaling of a full screen texture.
pub(super) const FAST_PRESENT_VERTEX_SOURCE: &str = r#"#version 310 es
uniform highp sampler2D source;
uniform ivec4 screen;
uniform int upright;
uniform vec2 covers;
out highp vec2 v_uv;
// a quarter of what a pixel covers, and the middles of the screen's
// outermost pixels
flat out highp vec2 apart;
flat out highp vec4 inside;
vec2 place(vec2 at) {
    return (upright != 0 ? at : vec2(float(screen.y) - at.y, float(screen.z - screen.w) - at.x)) / vec2(textureSize(source, 0));
}
void main() {
    vec2 corner = vec2(float((gl_VertexID & 1) * 4 - 1), float((gl_VertexID & 2) * 2 - 1));
    vec2 p = corner * 0.5 + 0.5;
    // screen as PRESENT_SOURCE has it: the width, the height, the buffer's
    // length and where in it the screen starts
    v_uv = place(vec2(p.x, 1.0 - p.y) * vec2(screen.xy));
    apart = abs(place(covers * 0.25) - place(vec2(0.0)));
    vec2 one = place(vec2(0.5));
    vec2 other = place(vec2(screen.xy) - 0.5);
    inside = vec4(min(one, other), max(one, other));
    gl_Position = vec4(corner, 0.0, 1.0);
}
"#;

/// Single-tap mediump bilinear present shader for upscaled full-screen panels.
pub(super) const FAST_PRESENT_FRAGMENT_SOURCE: &str = r#"#version 310 es
precision mediump float;
uniform highp sampler2D source;
in highp vec2 v_uv;
layout(location = 0) out vec4 color;
void main() {
    color = vec4(texture(source, v_uv).rgb, 1.0);
}
"#;

/// PRESENT_SOURCE for a smooth screen up to twice the area's size, the same
/// four reads a pixel without working out where each goes.
pub(super) const SHRINK_FRAGMENT_SOURCE: &str = r#"#version 310 es
precision mediump float;
uniform highp sampler2D source;
in highp vec2 v_uv;
flat in highp vec2 apart;
flat in highp vec4 inside;
layout(location = 0) out vec4 color;
void main() {
    highp vec4 at = clamp(vec4(v_uv - apart, v_uv + apart), inside.xyxy, inside.zwzw);
    vec3 sum = texture(source, at.xy).rgb + texture(source, at.zy).rgb + texture(source, at.xw).rgb + texture(source, at.zw).rgb;
    color = vec4(sum * 0.25, 1.0);
}
"#;

pub(super) const PRESENT_SOURCE: &str = r#"#version 310 es
precision highp float;
precision highp int;
uniform highp sampler2D source;
uniform ivec4 area;
uniform ivec4 screen;
uniform int upright;
uniform int smooth_scale;
layout(location = 0) out vec4 color;
void main() {
    if (smooth_scale != 0) {
        // each pixel of the area blends the screen's pixels it covers, so
        // they come out even when the area is not a whole multiple
        vec2 size = vec2(screen.xy);
        vec2 s = size / vec2(area.zw);
        vec2 pixel = vec2(gl_FragCoord.x - float(area.x), float(area.y + area.w) - gl_FragCoord.y) - 0.5;
        vec2 start = pixel * s;
        // more of the screen's pixels than the area's, as one drawn bigger
        // than shown: each of the area's averages a grid of reads spread
        // over all the screen's pixels it covers
        if (s.x > 1.0 || s.y > 1.0) {
            ivec2 n = ivec2(min(ceil(s), vec2(4.0)));
            vec3 sum = vec3(0.0);
            for (int j = 0; j < n.y; j++) {
                for (int i = 0; i < n.x; i++) {
                    vec2 at = clamp(start + (vec2(float(i), float(j)) + 0.5) * s / vec2(n), vec2(0.5), size - 0.5);
                    vec2 texel = upright != 0 ? at : vec2(float(screen.y) - at.y, float(screen.z - screen.w) - at.x);
                    sum += texture(source, texel / vec2(textureSize(source, 0))).rgb;
                }
            }
            color = vec4(sum / float(n.x * n.y), 1.0);
            return;
        }
        vec2 first = floor(start);
        vec2 past = clamp(((pixel + 1.0) * s - first - 1.0) / s, 0.0, 1.0);
        vec2 at = clamp(mix(first + 0.5 + past, start + 0.5 * s, step(1.0, s)), vec2(0.5), size - 0.5);
        vec2 texel = upright != 0 ? at : vec2(float(screen.y) - at.y, float(screen.z - screen.w) - at.x);
        color = vec4(texture(source, texel / vec2(textureSize(source, 0))).rgb, 1.0);
        return;
    }
    int sx = int(floor((gl_FragCoord.x - float(area.x)) * float(screen.x) / float(area.z)));
    int sy = int(floor((float(area.y + area.w) - gl_FragCoord.y) * float(screen.y) / float(area.w)));
    ivec2 at = upright != 0 ? ivec2(sx, sy) : ivec2(screen.y - 1 - sy, screen.z - 1 - screen.w - sx);
    color = vec4(texelFetch(source, at, 0).rgb, 1.0);
}
"#;

pub(super) const OVERLAY_VERTEX_SOURCE: &str = r#"#version 310 es
precision highp float;
layout(location = 0) in vec2 position;
layout(location = 1) in vec2 uv;
layout(location = 2) in vec4 color;
uniform vec2 size;
out vec2 at;
out vec4 tint;
void main() {
    at = uv;
    tint = color;
    gl_Position = vec4(position.x / size.x * 2.0 - 1.0, 1.0 - position.y / size.y * 2.0, 0.0, 1.0);
}
"#;

pub(super) const OVERLAY_FRAGMENT_SOURCE: &str = r#"#version 310 es
precision mediump float;
uniform sampler2D source;
in vec2 at;
in vec4 tint;
layout(location = 0) out vec4 color;
void main() {
    color = texture(source, at) * tint;
}
"#;

pub(super) const ROTATE_SOURCE: &str = r#"#version 310 es
precision highp float;
uniform highp sampler2D canvas;
uniform vec4 rect;
uniform int turn;
layout(location = 0) out vec4 color;
void main() {
    vec2 p = (gl_FragCoord.xy - rect.xy) / rect.zw;
    if (p.x < 0.0 || p.y < 0.0 || p.x > 1.0 || p.y > 1.0) {
        color = vec4(0.0, 0.0, 0.0, 1.0);
        return;
    }
    vec2 uv = turn == 2 ? 1.0 - p : turn == 0 ? vec2(1.0 - p.y, p.x) : vec2(p.y, 1.0 - p.x);
    color = vec4(texture(canvas, uv).rgb, 1.0);
}
"#;

#[cfg(feature = "vulkan")]
use super::super::vulkan;

#[cfg(feature = "vulkan")]
/// bytes and shorts, read as parts of one, whole again: the kind is the
/// type and how many, as the pipeline's key has them
const WHOLE: &str = "vec4 whole(vec4 raw, uint kind) {
    if (kind >= 48u) {
        return raw;
    }
    float range = kind < 32u ? 256.0 : 65536.0;
    vec4 value = roundEven(raw * (range - 1.0));
    if (kind >> 4u != 1u) {
        value -= step(vec4(range * 0.5), value) * range;
    }
    return vec4(value.xyz, (kind & 15u) < 4u ? 1.0 : value.w);
}
";

#[cfg(feature = "vulkan")]
pub(super) fn vulkan_glsl(gl: &str) -> String {
    let pushes = vulkan::PUSHES.load(std::sync::atomic::Ordering::Relaxed);
    let mut out = String::with_capacity(gl.len() + 1024);
    out += "#version 450\n";
    // lit ones stay at full: on Mali what they convert between the two costs
    // them a sixth more than full
    if gl.contains("precision mediump float;") && gl.contains("const uint LIGHTING = 0u;") && gl.contains("const uint DYNAMIC = 0u;") {
        let full = |line: &str| line.split_once("layout(location = ")?.1.split_once(") in highp ").map(|(location, _)| location.to_owned());
        out += &format!("// half but for {}\n", gl.lines().filter_map(full).collect::<Vec<_>>().join(" "));
    }
    // naga drops calls after a return in the same block and then fails them
    let gl = gl.replace("shadow_write(uint(color.g));\n    return;", "shadow_write(uint(color.g));\n    if (gl_FragCoord.x >= 0.0) {\n        return;\n    }");
    let gl = if vulkan::GL_DEPTH.load(std::sync::atomic::Ordering::Relaxed) { gl } else { gl.replace("-2.0 * position.z - position.w, position.w)", "-position.z, position.w)").replace("(depth * 2.0 - 1.0) * position.w, position.w)", "depth * position.w, position.w)") };
    let raw = !vulkan::SCALED.load(std::sync::atomic::Ordering::Relaxed);
    let mut inputs = Vec::new();
    for line in gl.lines().skip(1) {
        if let Some((slot, _)) = line.strip_prefix("layout(location = ").filter(|_| raw).and_then(|rest| rest.split_once(") in vec4 in_")).filter(|(slot, name)| name.strip_suffix(';') == Some(slot)) {
            if inputs.is_empty() {
                out += WHOLE;
            }
            out += &format!("layout(location = {slot}) in vec4 raw_{slot};\nvec4 in_{slot};\n");
            inputs.extend(slot.parse::<u32>());
            continue;
        }
        if line == "void main() {" {
            out += "void main() {\n";
            inputs.iter().for_each(|slot| out += &format!("    in_{slot} = whole(raw_{slot}, {}u);\n", vulkan::KIND | slot));
            continue;
        }
        if line.starts_with("precision ") || line.starts_with("#extension") {
            continue;
        }
        if !line.contains("layout(") {
            // most lines: only the precisions and the shadow swap to change
            if line.contains("p ") || line.contains("imageAtomicCompSwap(") {
                out += &line.replace("imageAtomicCompSwap(shadow_map, ", "shadow_swap(").replace("highp ", "").replace("mediump ", "").replace("lowp ", "");
            } else {
                out += line;
            }
            out.push('\n');
            continue;
        }
        let mut line = line.to_owned();
        for (n, name) in ["texture0", "texture1", "texture2", "alpha0", "alpha1", "alpha2"].iter().enumerate() {
            if line == format!("layout(binding = {n}) uniform sampler2D {name};") {
                line = format!("layout(set = 0, binding = {n}) uniform texture2D {name}_t;\nlayout(set = 0, binding = {}) uniform sampler {name}_s;\n#define {name} sampler2D({name}_t, {name}_s)", n + 16);
            }
        }
        if line == "layout(binding = 6) uniform samplerCube cube0;" {
            line = "layout(set = 0, binding = 6) uniform textureCube cube0_t;\nlayout(set = 0, binding = 22) uniform sampler cube0_s;\n#define cube0 samplerCube(cube0_t, cube0_s)".into();
        }
        if pushes {
            line = line
                .replace("layout(std140, binding = 3) uniform Draw {", &format!("layout(push_constant) uniform Draw {{\n    uvec4 vertex_program[{}];", vulkan::DRAW_AT / 16))
                .replace("layout(std140, binding = 6) uniform Shading {", "layout(push_constant) uniform Shading {");
        }
        line = line
            .replace("layout(std140, binding = 3) uniform Draw", "layout(std140, set = 0, binding = 8) uniform Draw")
            .replace("layout(std430, binding = 4) readonly buffer Tables", "layout(std430, set = 0, binding = 9) readonly buffer Tables")
            .replace("layout(std140, binding = 6) uniform Shading", "layout(std140, set = 0, binding = 10) uniform Shading")
            .replace("layout(binding = 0, r32ui) uniform uimage2D shadow_map;", vulkan::SHADOW_MAP)
            .replace("imageAtomicCompSwap(shadow_map, ", "shadow_swap(");
        out += &line.replace("highp ", "").replace("mediump ", "").replace("lowp ", "");
        out.push('\n');
    }
    out
}
