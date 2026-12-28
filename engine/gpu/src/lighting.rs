//! fragment lighting. per pixel, the lights set up in the lighting registers
//! shade the surface whose orientation the vertex shader hands over as a
//! quaternion, and the combiners read the result as the primary (diffuse)
//! and secondary (specular) fragment colors. how each term comes out of the
//! lookup tables follows what Citra worked out.

use serde::{Deserialize, Serialize};

pub const REG_ENABLE: usize = 0x08F;
const REG_LIGHTS: usize = 0x140;
const REG_GLOBAL_AMBIENT: usize = 0x1C0;
const REG_LIGHT_COUNT: usize = 0x1C2;
const REG_CONFIG0: usize = 0x1C3;
const REG_CONFIG1: usize = 0x1C4;
pub const REG_TABLE_INDEX: usize = 0x1C5;
const REG_DISABLE: usize = 0x1C6;
pub const REG_TABLE_DATA: usize = 0x1C8;
pub const REG_TABLE_DATA_END: usize = 0x1CF;
const REG_TABLE_ABSOLUTE: usize = 0x1D0;
const REG_TABLE_INPUT: usize = 0x1D1;
const REG_TABLE_SCALE: usize = 0x1D2;
const REG_LIGHT_SLOTS: usize = 0x1D9;

/// the registers the lighting's shape comes from, each light's flags with
/// them.
pub(crate) const SHAPE_REGISTERS: [usize; 17] = {
    let mut registers = [REG_ENABLE, REG_LIGHT_COUNT, REG_CONFIG0, REG_CONFIG1, REG_DISABLE, REG_TABLE_ABSOLUTE, REG_TABLE_INPUT, REG_TABLE_SCALE, REG_LIGHT_SLOTS, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut light = 0;
    while light < 8 {
        registers[9 + light] = REG_LIGHTS + light * 0x10 + 9;
        light += 1;
    }
    registers
};

/// the texture units the lighting reads, its bump map's and its shadow's.
pub(crate) fn units(registers: &[u32]) -> u32 {
    let config0 = registers[REG_CONFIG0];
    let bump = if config0 >> 28 & 3 != 0 { 1 << (config0 >> 22 & 3) } else { 0 };
    bump | (config0 & 1) << (config0 >> 24 & 3)
}

/// the tables, the specular distributions, fresnel, the reflections and a
/// spotlight and a distance attenuation for each light.
const DISTRIBUTION0: usize = 0;
const DISTRIBUTION1: usize = 1;
const FRESNEL: usize = 3;
const REFLECT_BLUE: usize = 4;
const REFLECT_GREEN: usize = 5;
const REFLECT_RED: usize = 6;
const SPOTLIGHT: usize = 8;
const DISTANCE: usize = 16;
const TABLES: usize = 24;

/// the lookup tables, each entry decoded as it arrives into its value and
/// the step to the next entry, which interpolates between them.
#[derive(Serialize, Deserialize)]
pub struct Tables {
    #[serde(with = "zakuro_common::serial::big")]
    entries: Box<[[[f32; 2]; 256]; TABLES]>,
    #[serde(with = "zakuro_common::serial::big")]
    raw: Box<[[u32; 256]; TABLES]>,
    /// goes up with every write that changes an entry, so a copy elsewhere
    /// knows it is stale. titles send the same tables over and over.
    generation: u64,
    changed: [u64; TABLES],
}

impl Default for Tables {
    fn default() -> Self {
        Tables { entries: Box::new([[[0.0; 2]; 256]; TABLES]), raw: Box::new([[0; 256]; TABLES]), generation: 0, changed: [0; TABLES] }
    }
}

impl Tables {
    /// takes a write to the table data registers, into the table and entry
    /// the index register names, which then moves on to the next entry.
    pub fn write(&mut self, registers: &mut [u32], values: &[u32]) {
        let index = registers[REG_TABLE_INDEX];
        let which = ((index >> 8) & 0x1F) as usize;
        let mut entry = (index & 0xFF) as usize;
        if let Some(raw) = self.raw.get_mut(which) {
            for &value in values {
                if raw[entry] != value {
                    raw[entry] = value;
                    // a 0.12 value and the step to the next one, an 11-bit
                    // magnitude with the sign above it
                    let step = ((value >> 12) & 0x7FF) as f32 / 2047.0;
                    let step = if value & (1 << 23) != 0 { -step } else { step };
                    self.entries[which][entry] = [(value & 0xFFF) as f32 / 4095.0, step];
                    self.generation += 1;
                    self.changed[which] = self.generation;
                }
                entry = (entry + 1) & 0xFF;
            }
        } else {
            entry = (entry + values.len()) & 0xFF;
        }
        registers[REG_TABLE_INDEX] = (index & !0xFF) | entry as u32;
    }

    /// every entry as a value and a step, table after table.
    pub(crate) fn entries(&self) -> &[[[f32; 2]; 256]; TABLES] {
        &self.entries
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// every table changed, counted on from after, for tables taking the
    /// place of ones a copy elsewhere was made from.
    pub(crate) fn renew(&mut self, after: u64) {
        self.generation = self.generation.max(after) + 1;
        self.changed = [self.generation; TABLES];
    }

    /// the generation each table last changed at.
    pub(crate) fn changed(&self) -> &[u64; TABLES] {
        &self.changed
    }

    fn lookup(&self, table: usize, entry: u8, delta: f32) -> f32 {
        let [value, step] = self.entries[table][entry as usize];
        value + step * delta
    }

    /// precomputed smoothness and culling bounds for hardware LINEAR LUTs
    /// and early-out sphere/cone tests.
    pub(crate) fn opt_metrics(&self) -> TableMetrics {
        let mut smooth = [true; TABLES];
        for t in 0..TABLES {
            let e = &self.entries[t];
            // unsigned smoothness: e[i][0] + e[i][1] matches e[i+1][0]
            let mut ok = true;
            for i in 0..255 {
                if (e[i][0] + e[i][1] - e[i + 1][0]).abs() > 0.002 {
                    ok = false;
                    break;
                }
            }
            smooth[t] = ok;
        }
        let mut smooth_signed = [true; 8];
        for &t in &[DISTRIBUTION0, DISTRIBUTION1, FRESNEL, REFLECT_BLUE, REFLECT_GREEN, REFLECT_RED] {
            let e = &self.entries[t];
            let mut ok = true;
            for col in 0..255 {
                let i = (col + 128) & 255;
                let next = (col + 129) & 255;
                if (e[i][0] + e[i][1] - e[next][0]).abs() > 0.002 {
                    ok = false;
                    break;
                }
            }
            smooth_signed[t] = ok;
        }
        let mut dist_max_place = [f32::INFINITY; 8];
        for n in 0..8 {
            let e = &self.entries[DISTANCE + n];
            if e[255][0] > 0.0 || (e[255][0] + e[255][1]) > 0.0 {
                dist_max_place[n] = f32::INFINITY;
            } else {
                let mut last: i32 = -1;
                for i in (0..255).rev() {
                    if e[i][0] > 0.0 || (e[i][0] + e[i][1]) > 0.0 {
                        last = i as i32;
                        break;
                    }
                }
                dist_max_place[n] = if last < 0 { -1.0 } else { (last + 1) as f32 / 256.0 };
            }
        }
        let mut spot_min_cos = [-2.0f32; 8];
        for n in 0..8 {
            let e = &self.entries[SPOTLIGHT + n];
            let mut first: i32 = -1;
            for i in 0..256 {
                if e[i][0] > 0.0 || (e[i][0] + e[i][1]) > 0.0 {
                    first = i as i32;
                    break;
                }
            }
            spot_min_cos[n] = if first < 0 { 2.0 } else if first == 0 { -2.0 } else { (first as f32 - 0.5) / 256.0 };
        }
        let rr_min_sq = {
            let e = &self.entries[REFLECT_RED];
            let mut first: i32 = -1;
            for i in 0..256 {
                if e[i][0] > 0.0 || (e[i][0] + e[i][1]) > 0.0 {
                    first = i as i32;
                    break;
                }
            }
            if first <= 0 {
                0.0
            } else {
                let c = (first as f32 - 0.5) / 256.0;
                (c * c).clamp(0.0, 0.9999)
            }
        };
        TableMetrics { smooth, smooth_signed, dist_max_place, spot_min_cos, rr_min_sq }
    }
}

/// per-table smoothness and zero-range culling thresholds derived from Tables.
#[derive(Clone, Copy)]
pub(crate) struct TableMetrics {
    pub(crate) smooth: [bool; TABLES],
    pub(crate) smooth_signed: [bool; 8],
    pub(crate) dist_max_place: [f32; 8],
    pub(crate) spot_min_cos: [f32; 8],
    pub(crate) rr_min_sq: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OptLayout {
    pub active: u8,
    pub dir_mask: u8,
    pub dist_mask: u8,
    pub amb_mask: u8,
    pub diff_mask: u8,
    pub shad_mask: u8,
    pub sp0_mask: u8,
    pub sp1_mask: u8,
    pub spot_nibbles: u32,
    pub dist_nibbles: u32,
}

/// exact PICA200 10-bit/channel color packing into 30 bits (255 = 1.0, range 0..4.01).
fn pack_c10(c: [f32; 3]) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1023.0 / 255.0) * 255.0).round().min(1023.0) as u32;
    (q(c[0]) << 20) | (q(c[1]) << 10) | q(c[2])
}

/// a PICA float with the given mantissa and exponent widths, where a zero
/// exponent is not denormal but just the smallest one.
fn pica_float(bits: u32, mantissa: u32, exponent: u32) -> f32 {
    let width = mantissa + exponent + 1;
    let sign = (bits >> (mantissa + exponent)) << 31;
    if bits & ((1 << (width - 1)) - 1) == 0 {
        return f32::from_bits(sign);
    }
    let mut biased = (bits >> mantissa) & ((1 << exponent) - 1);
    biased = if biased == (1 << exponent) - 1 { 255 } else { biased + 128 - (1 << (exponent - 1)) };
    f32::from_bits(sign | ((bits & ((1 << mantissa) - 1)) << (23 - mantissa)) | (biased << 23))
}

/// a light color, three 10-bit fields where 255 stands for one.
fn color(value: u32) -> [f32; 3] {
    [(value >> 20) & 0x3FF, (value >> 10) & 0x3FF, value & 0x3FF].map(|c| c as f32 / 255.0)
}

/// a component of a spotlight direction, a signed 1.11 fixed point number.
fn fixed(value: u32) -> f32 {
    (((value & 0x1FFF) as i32) << 19 >> 19) as f32 / 2047.0
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    v.map(|c| c / length)
}

/// v turned by the unit quaternion q.
fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let axis = [q[0], q[1], q[2]];
    let inner = cross(axis, v);
    let turn = cross(axis, std::array::from_fn(|i| inner[i] + v[i] * q[3]));
    std::array::from_fn(|i| v[i] + 2.0 * turn[i])
}

/// which tables a lighting configuration has room for.
fn supported(config: u32, table: usize) -> bool {
    match table {
        DISTRIBUTION0 => config != 1,
        DISTRIBUTION1 => !matches!(config, 0 | 1 | 5),
        SPOTLIGHT => !matches!(config, 2 | 3),
        FRESNEL => !matches!(config, 0 | 2 | 4),
        REFLECT_RED => config != 3,
        _ => matches!(config, 4 | 5 | 8),
    }
}

/// how a table is read, the dot product it takes, whether that is taken as
/// its absolute value, and the scale on the result.
#[derive(Debug, Clone, Copy)]
struct Lookup {
    input: u32,
    absolute: bool,
    scale: f32,
}

#[derive(Debug, Clone, Copy)]
struct Light {
    specular0: [f32; 3],
    specular1: [f32; 3],
    diffuse: [f32; 3],
    ambient: [f32; 3],
    position: [f32; 3],
    /// the unit vector toward a directional light.
    direction: [f32; 3],
    /// the inverse spotlight direction.
    spot: [f32; 3],
    directional: bool,
    two_sided: bool,
    geometric0: bool,
    geometric1: bool,
    /// bias and scale into the light's distance table, when it has one.
    distance: Option<(f32, f32)>,
    spotlight: bool,
    shadowed: bool,
    /// which light it is, which picks its spotlight and distance tables.
    number: usize,
}

#[derive(Debug, Clone, Copy)]
enum Bump {
    None,
    /// the texture unit holding the normals, and whether to rebuild z.
    Normal(usize, bool),
    Tangent(usize),
}

#[derive(Debug, Clone, Copy)]
struct Shadow {
    unit: usize,
    invert: bool,
    primary: bool,
    secondary: bool,
    alpha: bool,
}

/// the lighting of a draw, decoded from the registers once.
#[derive(Debug, Clone)]
pub struct Lighting {
    lights: Vec<Light>,
    global_ambient: [f32; 3],
    config: u32,
    distribution0: Option<Lookup>,
    distribution1: Option<Lookup>,
    fresnel: Option<Lookup>,
    reflect: [Option<Lookup>; 3],
    spotlight: Lookup,
    /// whether fresnel replaces the primary and the secondary alpha.
    fresnel_primary: bool,
    fresnel_secondary: bool,
    clamp_highlights: bool,
    /// whether anything reads the half vector, or the unit vector toward
    /// the viewer, most draws need neither and skip normalizing them.
    needs_half: bool,
    needs_view: bool,
    bump: Bump,
    shadow: Option<Shadow>,
}

impl Lighting {
    /// the lighting set up in the registers, or None when it is off.
    pub fn read(registers: &[u32]) -> Option<Lighting> {
        if registers[REG_ENABLE] & 1 == 0 || registers[REG_DISABLE] & 1 != 0 {
            return None;
        }
        let config0 = registers[REG_CONFIG0];
        let config1 = registers[REG_CONFIG1];
        let config = (config0 >> 4) & 0xF;
        let absolute = registers[REG_TABLE_ABSOLUTE];
        let inputs = registers[REG_TABLE_INPUT];
        let scales = registers[REG_TABLE_SCALE];
        // each table's input, abs and scale sit four bits apart, abs being
        // a disable bit one above
        let lookup = |field: u32| Lookup {
            input: (inputs >> (field * 4)) & 7,
            absolute: (absolute >> (field * 4 + 1)) & 1 == 0,
            scale: match (scales >> (field * 4)) & 7 {
                0 => 1.0,
                1 => 2.0,
                2 => 4.0,
                3 => 8.0,
                6 => 0.25,
                7 => 0.5,
                _ => 0.0,
            },
        };
        let table = |table: usize, disabled: u32, field: u32| {
            (config1 & (1 << disabled) == 0 && supported(config, table)).then(|| lookup(field))
        };

        let count = (registers[REG_LIGHT_COUNT] & 7) + 1;
        let lights: Vec<Light> = (0..count)
            .map(|slot| {
                let number = ((registers[REG_LIGHT_SLOTS] >> (slot * 4)) & 7) as usize;
                let block = &registers[REG_LIGHTS + number * 0x10..REG_LIGHTS + number * 0x10 + 0x10];
                let half = |value: u32| pica_float(value & 0xFFFF, 10, 5);
                let position = [half(block[4]), half(block[4] >> 16), half(block[5])];
                Light {
                    specular0: color(block[0]),
                    specular1: color(block[1]),
                    diffuse: color(block[2]),
                    ambient: color(block[3]),
                    position,
                    direction: normalized(position),
                    spot: [fixed(block[6]), fixed(block[6] >> 16), fixed(block[7])],
                    directional: block[9] & 1 != 0,
                    two_sided: block[9] & 2 != 0,
                    geometric0: block[9] & 4 != 0,
                    geometric1: block[9] & 8 != 0,
                    distance: (config1 & (1 << (24 + number)) == 0)
                        .then(|| (pica_float(block[10] & 0xF_FFFF, 12, 7), pica_float(block[11] & 0xF_FFFF, 12, 7))),
                    spotlight: config1 & (1 << (8 + number)) == 0 && supported(config, SPOTLIGHT),
                    shadowed: config1 & (1 << number) == 0,
                    number,
                }
            })
            .collect();

        let bump = match (config0 >> 28) & 3 {
            1 => Bump::Normal(((config0 >> 22) & 3) as usize, config0 & (1 << 30) == 0),
            2 => Bump::Tangent(((config0 >> 22) & 3) as usize),
            _ => Bump::None,
        };
        let shadow = (config0 & 1 != 0).then_some(Shadow {
            unit: ((config0 >> 24) & 3) as usize,
            invert: config0 & (1 << 18) != 0,
            primary: config0 & (1 << 16) != 0,
            secondary: config0 & (1 << 17) != 0,
            alpha: config0 & (1 << 19) != 0,
        });

        let distribution0 = table(DISTRIBUTION0, 16, 0);
        let distribution1 = table(DISTRIBUTION1, 17, 1);
        let fresnel = table(FRESNEL, 19, 3);
        let reflect = [table(REFLECT_RED, 20, 6), table(REFLECT_GREEN, 21, 5), table(REFLECT_BLUE, 22, 4)];
        let spotlight = lookup(2);

        // the dot products the tables that get read take
        let inputs: Vec<u32> = [distribution0, distribution1, fresnel]
            .into_iter()
            .chain(reflect)
            .flatten()
            .chain(lights.iter().any(|light| light.spotlight).then_some(spotlight))
            .map(|lookup| lookup.input)
            .collect();
        let needs_half = lights.iter().any(|light| light.geometric0 || light.geometric1)
            || inputs.iter().any(|&input| input == 0 || input == 1 || (input == 5 && config == 8));
        let needs_view = needs_half || inputs.iter().any(|&input| input == 1 || input == 2);

        Some(Lighting {
            lights,
            global_ambient: color(registers[REG_GLOBAL_AMBIENT]),
            config,
            distribution0,
            distribution1,
            fresnel,
            reflect,
            spotlight,
            fresnel_primary: config0 & (1 << 2) != 0,
            fresnel_secondary: config0 & (1 << 3) != 0,
            clamp_highlights: config0 & (1 << 27) != 0,
            needs_half,
            needs_view,
            bump,
            shadow,
        })
    }

    /// the lighting as the words of the hardware renderer's uniform block,
    /// in the order its shader declares them.
    pub(crate) fn pack(&self, words: &mut Vec<u32>) {
        let bump = match self.bump {
            Bump::None => 0,
            Bump::Normal(unit, rebuild) => 1 | (unit as u32) << 4 | (rebuild as u32) << 8,
            Bump::Tangent(unit) => 2 | (unit as u32) << 4,
        };
        let shadow = self.shadow.map_or(0, |shadow| {
            1 | (shadow.unit as u32) << 4
                | (shadow.invert as u32) << 8
                | (shadow.primary as u32) << 9
                | (shadow.secondary as u32) << 10
                | (shadow.alpha as u32) << 11
        });
        words.extend([self.config, self.lights.len() as u32, bump, shadow]);
        words.extend([
            self.fresnel_primary as u32,
            self.fresnel_secondary as u32,
            self.clamp_highlights as u32,
            self.needs_half as u32 | (self.needs_view as u32) << 1,
        ]);
        let lookup = |lookup: Option<Lookup>| {
            lookup.map_or([0; 4], |lookup| [1, lookup.input, lookup.absolute as u32, lookup.scale.to_bits()])
        };
        for table in [self.distribution0, self.distribution1, self.fresnel]
            .into_iter()
            .chain(self.reflect)
            .chain([Some(self.spotlight)])
        {
            words.extend(lookup(table));
        }
        let vector = |v: [f32; 3]| [v[0].to_bits(), v[1].to_bits(), v[2].to_bits(), 0];
        words.extend(vector(self.global_ambient));
        for slot in 0..8 {
            let Some(light) = self.lights.get(slot) else {
                words.extend([0; 36]);
                continue;
            };
            for v in [light.specular0, light.specular1, light.diffuse, light.ambient, light.position, light.direction, light.spot] {
                words.extend(vector(v));
            }
            let (bias, scale) = light.distance.unwrap_or((0.0, 0.0));
            words.extend([bias.to_bits(), scale.to_bits(), 0, 0]);
            let flags = light.directional as u32
                | (light.two_sided as u32) << 1
                | (light.geometric0 as u32) << 2
                | (light.geometric1 as u32) << 3
                | (light.distance.is_some() as u32) << 4
                | (light.spotlight as u32) << 5
                | (light.shadowed as u32) << 6;
            words.extend([flags, light.number as u32, 0, 0]);
        }
    }

    /// 132 words appended to the Draw UBO: 8 compacted OptLight entries
    /// (4 vec4 contiguous per active light: pb, sp, cull, col) + 1 metadata uvec4.
    pub(crate) fn pack_opt_tail(&self, words: &mut Vec<u32>, metrics: Option<&TableMetrics>, sec_mask: u8) -> OptLayout {
        let mut active = 0u32;
        let mut hw_lut_ok = metrics.is_some();
        if let Some(m) = metrics {
            if self.distribution0.is_some_and(|l| if l.absolute { !m.smooth[DISTRIBUTION0] } else { !m.smooth_signed[DISTRIBUTION0] }) {
                hw_lut_ok = false;
            }
            if self.reflect[0].is_some_and(|l| if l.absolute { !m.smooth[REFLECT_RED] } else { !m.smooth_signed[REFLECT_RED] }) {
                hw_lut_ok = false;
            }
        }
        let mut packed = [[0u32; 16]; 8];
        let mut dir_mask: u32 = 0;
        let mut spot_nibbles: u32 = 0xFFFF_FFFF;
        let mut dist_nibbles: u32 = 0xFFFF_FFFF;
        let mut layout = OptLayout { spot_nibbles: 0xFFFF_FFFF, dist_nibbles: 0xFFFF_FFFF, ..OptLayout::default() };
        let mut all_8bit = true;
        let fits_8bit = |c: u32| ((c >> 20) & 0x3FF) <= 255 && ((c >> 10) & 0x3FF) <= 255 && (c & 0x3FF) <= 255;
        let c10_to_c8 = |c: u32| ((c >> 20) & 0xFF) | (((c >> 10) & 0xFF) << 8) | ((c & 0xFF) << 16);
        for light in &self.lights {
            let c_diff = pack_c10(light.diffuse);
            let c_amb = pack_c10(light.ambient);
            let c_sp0 = pack_c10(light.specular0);
            let c_sp1 = pack_c10(light.specular1);
            let mask_c10 = |c: u32| -> u32 {
                let mut m = 0u32;
                if (sec_mask & 1) != 0 { m |= c & (0x3FF << 20); }
                if (sec_mask & 2) != 0 { m |= c & (0x3FF << 10); }
                if (sec_mask & 4) != 0 { m |= c & 0x3FF; }
                m
            };
            if (c_diff | c_amb | mask_c10(c_sp0) | mask_c10(c_sp1)) == 0 {
                continue;
            }
            if let Some(m) = metrics {
                if light.distance.is_some() && m.dist_max_place[light.number] < 0.0 {
                    continue;
                }
                if light.spotlight && m.spot_min_cos[light.number] > 1.0 {
                    continue;
                }
                if light.distance.is_some() && !m.smooth[DISTANCE + light.number] {
                    hw_lut_ok = false;
                }
                if light.spotlight && !m.smooth[SPOTLIGHT + light.number] {
                    hw_lut_ok = false;
                }
            }
            if all_8bit && !(fits_8bit(c_diff) && fits_8bit(c_amb) && fits_8bit(mask_c10(c_sp0)) && fits_8bit(mask_c10(c_sp1))) {
                all_8bit = false;
            }
            let (bias, scale) = light.distance.unwrap_or((0.0, 0.0));
            let r_max_sq = if let Some((b, s)) = light.distance {
                let place_max = metrics.map_or(f32::INFINITY, |m| m.dist_max_place[light.number]);
                if !place_max.is_finite() {
                    f32::MAX
                } else if place_max < 0.0 {
                    0.0
                } else if s > 0.0 {
                    let r = (place_max - b) / s;
                    if r <= 0.0 { 0.0 } else { r * r }
                } else {
                    f32::MAX
                }
            } else {
                f32::MAX
            };
            let spot_min_cos = if light.spotlight {
                metrics.map_or(-2.0, |m| m.spot_min_cos[light.number])
            } else {
                -2.0
            };
            let dist_v = if light.distance.is_some() { (16.5 + light.number as f32) / 30.0 } else { -1.0 };
            if light.spotlight {
                spot_nibbles = (spot_nibbles & !(0xFu32 << (active * 4))) | ((light.number as u32 & 7) << (active * 4));
            }
            if light.distance.is_some() {
                dist_nibbles = (dist_nibbles & !(0xFu32 << (active * 4))) | ((light.number as u32 & 7) << (active * 4));
                layout.dist_mask |= 1 << active;
            }
            let p = if light.directional { light.direction } else { light.position };
            if light.directional {
                dir_mask |= 1 << active;
                layout.dir_mask |= 1 << active;
            }
            if c_diff != 0 { layout.diff_mask |= 1 << active; }
            if c_amb != 0 { layout.amb_mask |= 1 << active; }
            if light.shadowed { layout.shad_mask |= 1 << active; }
            if mask_c10(c_sp0) != 0 { layout.sp0_mask |= 1 << active; }
            if mask_c10(c_sp1) != 0 { layout.sp1_mask |= 1 << active; }
            if (c_sp0 >> 20) & 1023 != 0 { dir_mask |= 1 << 8; }
            if (c_sp0 >> 10) & 1023 != 0 { dir_mask |= 1 << 9; }
            if c_sp0 & 1023 != 0 { dir_mask |= 1 << 10; }
            if (c_sp1 >> 20) & 1023 != 0 { dir_mask |= 1 << 11; }
            if (c_sp1 >> 10) & 1023 != 0 { dir_mask |= 1 << 12; }
            if c_sp1 & 1023 != 0 { dir_mask |= 1 << 13; }
            let smc_sq = if spot_min_cos > 0.0 { spot_min_cos * spot_min_cos } else { -1.0 };
            packed[active as usize] = [
                p[0].to_bits(), p[1].to_bits(), p[2].to_bits(), bias.to_bits(),
                r_max_sq.to_bits(), scale.to_bits(), dist_v.to_bits(), 0u32,
                light.spot[0].to_bits(), light.spot[1].to_bits(), light.spot[2].to_bits(), smc_sq.to_bits(),
                c_diff | ((light.directional as u32) << 30),
                c_amb | ((light.shadowed as u32) << 31),
                c_sp0,
                c_sp1,
            ];
            active += 1;
        }
        if all_8bit && active > 0 {
            dir_mask |= 1 << 14;
            for entry in &mut packed[..active as usize] {
                entry[12] = c10_to_c8(entry[12] & 0x3FFF_FFFF) | (entry[12] & (1 << 30));
                entry[13] = c10_to_c8(entry[13] & 0x3FFF_FFFF) | (entry[13] & (1 << 31));
                entry[14] = c10_to_c8(entry[14]);
                entry[15] = c10_to_c8(entry[15]);
            }
        }
        for entry in packed {
            words.extend(entry);
        }
        let rr_u16 = metrics.map_or(0u32, |m| (m.rr_min_sq.clamp(0.0, 0.9999) * 65535.0).floor() as u32);
        words.extend([active, (hw_lut_ok as u32) | (rr_u16 << 16), dir_mask, spot_nibbles]);
        layout.active = active as u8;
        layout.spot_nibbles = spot_nibbles;
        layout.dist_nibbles = dist_nibbles;
        layout
    }

    /// the primary and secondary fragment colors of a fragment whose
    /// surface quaternion and view vector the vertices interpolated,
    /// textures being what the texture units sampled there.
    pub fn shade(&self, tables: &Tables, quaternion: [f32; 4], view: [f32; 3], textures: &[[f32; 4]; 4]) -> ([f32; 4], [f32; 4]) {
        let length = quaternion.iter().map(|c| c * c).sum::<f32>().sqrt();
        let quaternion = if length > 0.0 { quaternion.map(|c| c / length) } else { [0.0, 0.0, 0.0, 1.0] };

        let shadow = self.shadow.map_or([1.0; 4], |shadow| {
            let texel = textures[shadow.unit];
            if shadow.invert { texel.map(|c| 1.0 - c) } else { texel }
        });

        let (surface_normal, surface_tangent) = match self.bump {
            Bump::None => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            Bump::Normal(unit, rebuild) => {
                let mut normal: [f32; 3] = std::array::from_fn(|i| textures[unit][i] * 2.0 - 1.0);
                if rebuild {
                    normal[2] = (1.0 - (normal[0] * normal[0] + normal[1] * normal[1])).max(0.0).sqrt();
                }
                (normal, [1.0, 0.0, 0.0])
            }
            Bump::Tangent(unit) => ([0.0, 0.0, 1.0], std::array::from_fn(|i| textures[unit][i] * 2.0 - 1.0)),
        };
        let normal = rotate(quaternion, surface_normal);
        // only the last configuration has a table that reads the tangent
        let tangent = if self.config == 8 { rotate(quaternion, surface_tangent) } else { surface_tangent };
        let norm_view = if self.needs_view { normalized(view) } else { [0.0; 3] };

        let mut diffuse_sum = [0.0, 0.0, 0.0, 1.0];
        let mut specular_sum = [0.0, 0.0, 0.0, 1.0];
        for (slot, light) in self.lights.iter().enumerate() {
            let light_vector = if light.directional {
                light.direction
            } else {
                normalized(std::array::from_fn(|i| light.position[i] + view[i]))
            };
            let (half, half_unit) = if self.needs_half {
                let half = std::array::from_fn(|i| norm_view[i] + light_vector[i]);
                (half, normalized(half))
            } else {
                ([0.0; 3], [0.0; 3])
            };

            let distance = light.distance.map_or(1.0, |(bias, scale)| {
                let offset: [f32; 3] = std::array::from_fn(|i| -view[i] - light.position[i]);
                let place = (scale * dot(offset, offset).sqrt() + bias).clamp(0.0, 1.0);
                let entry = (place * 256.0).floor().clamp(0.0, 255.0);
                tables.lookup(DISTANCE + light.number, entry as u8, place * 256.0 - entry)
            });

            let value = |lookup: Lookup, table: usize| {
                let result = match lookup.input {
                    0 => dot(normal, half_unit),
                    1 => dot(norm_view, half_unit),
                    2 => dot(normal, norm_view),
                    3 => dot(light_vector, normal),
                    4 => dot(light_vector, light.spot),
                    5 if self.config == 8 => {
                        let along = dot(normal, half_unit);
                        dot(std::array::from_fn(|i| half_unit[i] - normal[i] * along), tangent)
                    }
                    _ => 0.0,
                };
                let (entry, delta) = if lookup.absolute {
                    let result = if light.two_sided { result.abs() } else { result.max(0.0) };
                    let entry = (result * 256.0).floor().clamp(0.0, 255.0);
                    (entry as u8, result * 256.0 - entry)
                } else {
                    // the signed index wraps into the upper half of the table
                    let entry = (result * 128.0).floor().clamp(-128.0, 127.0);
                    (entry as i8 as u8, result * 128.0 - entry)
                };
                lookup.scale * tables.lookup(table, entry, delta)
            };

            let spot = if light.spotlight { value(self.spotlight, SPOTLIGHT + light.number) } else { 1.0 };
            let distribution0 = self.distribution0.map_or(1.0, |lookup| value(lookup, DISTRIBUTION0));
            let red = self.reflect[0].map_or(1.0, |lookup| value(lookup, REFLECT_RED));
            let reflect = [
                red,
                self.reflect[1].map_or(red, |lookup| value(lookup, REFLECT_GREEN)),
                self.reflect[2].map_or(red, |lookup| value(lookup, REFLECT_BLUE)),
            ];
            let distribution1 = self.distribution1.map_or(1.0, |lookup| value(lookup, DISTRIBUTION1));
            let mut specular0 = light.specular0.map(|c| c * distribution0);
            let mut specular1: [f32; 3] = std::array::from_fn(|i| distribution1 * reflect[i] * light.specular1[i]);

            // only the last light applies fresnel
            if slot == self.lights.len() - 1 {
                if let Some(lookup) = self.fresnel {
                    let fresnel = value(lookup, FRESNEL);
                    if self.fresnel_primary {
                        diffuse_sum[3] = fresnel;
                    }
                    if self.fresnel_secondary {
                        specular_sum[3] = fresnel;
                    }
                }
            }

            let facing = dot(light_vector, normal);
            let facing = if light.two_sided { facing.abs() } else { facing.max(0.0) };
            let highlights = if self.clamp_highlights && facing == 0.0 { 0.0 } else { 1.0 };
            if light.geometric0 || light.geometric1 {
                let length = dot(half, half);
                let factor = if length == 0.0 { 0.0 } else { (facing / length).min(1.0) };
                if light.geometric0 {
                    specular0 = specular0.map(|c| c * factor);
                }
                if light.geometric1 {
                    specular1 = specular1.map(|c| c * factor);
                }
            }

            let shadowed = |enabled: bool| {
                if enabled && light.shadowed { [shadow[0], shadow[1], shadow[2]] } else { [1.0; 3] }
            };
            let shadow_primary = shadowed(self.shadow.is_some_and(|s| s.primary));
            let shadow_secondary = shadowed(self.shadow.is_some_and(|s| s.secondary));
            for i in 0..3 {
                let diffuse = (light.diffuse[i] * facing + light.ambient[i]) * distance * spot;
                let specular = (specular0[i] + specular1[i]) * highlights * distance * spot;
                diffuse_sum[i] += diffuse * shadow_primary[i];
                specular_sum[i] += specular * shadow_secondary[i];
            }
        }

        if self.shadow.is_some_and(|s| s.alpha) {
            if self.fresnel_primary {
                diffuse_sum[3] *= shadow[3];
            }
            if self.fresnel_secondary {
                specular_sum[3] *= shadow[3];
            }
        }
        for (sum, ambient) in diffuse_sum.iter_mut().zip(self.global_ambient) {
            *sum += ambient;
        }
        // the unit hands the combiners 8-bit colors
        let quantize = |c: f32| ((c.clamp(0.0, 1.0) * 255.0) as u8) as f32 / 255.0;
        (diffuse_sum.map(quantize), specular_sum.map(quantize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_decode() {
        assert_eq!(pica_float(0x3C00, 10, 5), 1.0);
        assert_eq!(pica_float(0xC000, 10, 5), -2.0);
        assert_eq!(pica_float(0x0000, 10, 5), 0.0);
    }

    #[test]
    fn table_writes_advance_the_index() {
        let mut registers = vec![0u32; 0x200];
        registers[REG_TABLE_INDEX] = 3 << 8;
        let mut tables = Tables::default();
        tables.write(&mut registers, &[4095]);
        // half of the way down, the sign sits above the step
        tables.write(&mut registers, &[2048 | ((0x800 | 0x400) << 12)]);
        assert_eq!(tables.entries[3][0], [1.0, 0.0]);
        assert_eq!(tables.entries[3][1][1], -1024.0 / 2047.0);
        assert_eq!(registers[REG_TABLE_INDEX], (3 << 8) | 2);
    }

    /// titles send the same tables again and again, which leaves what the
    /// GPU has of them as it is, and only a changed entry makes it stale.
    #[test]
    fn only_a_changed_entry_makes_the_tables_stale() {
        let mut registers = vec![0u32; 0x200];
        let mut tables = Tables::default();
        let values = [4095, 2048 | ((0x800 | 0x400) << 12), 0];
        registers[REG_TABLE_INDEX] = 5 << 8;
        tables.write(&mut registers, &values);
        let sent = tables.generation();
        registers[REG_TABLE_INDEX] = 5 << 8;
        tables.write(&mut registers, &values);
        assert_eq!(tables.generation(), sent);
        registers[REG_TABLE_INDEX] = (5 << 8) | 1;
        tables.write(&mut registers, &[2048]);
        assert_ne!(tables.generation(), sent);
    }

    #[test]
    fn a_quaternion_turns_a_vector() {
        // a quarter turn about z takes x to y
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let turned = rotate([0.0, 0.0, half, half], [1.0, 0.0, 0.0]);
        assert!((turned[0]).abs() < 1e-6 && (turned[1] - 1.0).abs() < 1e-6);
    }
}
