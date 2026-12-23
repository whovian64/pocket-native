//! which setups are one shader, for a list to have each once.

/// what the engine makes a setup's fragment program from, without the
/// registers of what is off: two setups with the same are one shader. what
/// it doesn't look into keeps two apart that needn't be.
pub(super) fn shader(setup: &str) -> Vec<u32> {
    let mut fields = setup.split(' ');
    let hex = |text: &str| u32::from_str_radix(text, 16).ok();
    let flags = fields.next().and_then(hex).unwrap_or(0);
    let mut r = [0u32; 0x300];
    for (register, value) in fields.filter_map(|field| field.split_once('=')) {
        if let (Some(register @ 0..0x300), Some(value)) = (hex(register), hex(value)) {
            r[register as usize] = value;
        }
    }
    let mut key = vec![flags, r[0xE0] & 0x1_FF07, r[0x80] & 0x2700, r[0x104] & 0x71, outputs(&r)];
    for stage in [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8] {
        key.extend([r[stage] & 0x0FFF_0FFF, r[stage + 1] & 0x0077_7FFF, r[stage + 2] & 0x000F_000F, r[stage + 4] & 0x0003_0003]);
    }
    // a unit's border, and how the first one's coordinates go
    for (unit, config) in [0x83, 0x93, 0x9B].into_iter().enumerate().filter(|(unit, _)| flags >> unit & 1 != 0) {
        let border = r[config] >> 8 & 3 == 1 || r[config] >> 12 & 3 == 1;
        key.push((border as u32) | if unit == 0 { r[config] >> 28 << 4 } else { 0 });
    }
    if flags >> 17 & 1 != 0 {
        lighting(&r, &mut key);
    }
    key
}

/// whether anything reads the color and the alpha a draw's stages end in,
/// blended or not, and whether it goes into a shadow map.
fn outputs(r: &[u32; 0x300]) -> u32 {
    let (operation, blend) = (r[0x100], r[0x101]);
    let blends = operation & 0x100 != 0;
    let mask = if r[0x113] != 0 && (blends || r[0x102] & 0xF != 6) { r[0x107] >> 8 & 0xF } else { 0 };
    let (color, alpha) = (mask & 7 != 0, mask & 8 != 0);
    let factor = |shift: u32| blend >> shift & 0xF;
    let min_max = |shift: u32| matches!(blend >> shift & 7, 3 | 4);
    let reads_alpha = |shift: u32| matches!(factor(shift), 6 | 7 | 14);
    let color_used = color && (!blends || min_max(0) || factor(16) != 0 || matches!(factor(20), 2 | 3));
    let alpha_used = alpha && (!blends || min_max(8) || factor(24) != 0 || matches!(factor(28), 2 | 3) || reads_alpha(28));
    let alpha_blends = blends && color && !min_max(0) && (reads_alpha(16) || reads_alpha(20));
    color_used as u32 | ((alpha_used || alpha_blends || r[0x104] & 1 != 0) as u32) << 1 | ((operation & 3 == 3) as u32) << 2
}

fn lighting(r: &[u32; 0x300], key: &mut Vec<u32>) {
    let (config0, config1) = (r[0x1C3], r[0x1C4]);
    let config = config0 >> 4 & 0xF;
    let bump = config0 >> 28 & 3;
    // the bump map's unit and the shadow's with what it goes on
    key.extend([r[0x8F] & 1, r[0x1C6] & 1, config, config0 & 0x0800_000C]);
    key.push(if bump != 0 { config0 & 0x70C0_0000 } else { 0 });
    key.push(if config0 & 1 != 0 { config0 & 0x030F_0001 } else { 0 });
    // each table's place in the registers and the bit that turns it off, the
    // spotlights' always counted
    let has = [config != 1, !matches!(config, 0 | 1 | 5), true, !matches!(config, 0 | 2 | 4), matches!(config, 4 | 5 | 8), matches!(config, 4 | 5 | 8), config != 3];
    for (field, off) in [Some(16), Some(17), None, Some(19), Some(22), Some(21), Some(20)].into_iter().enumerate() {
        let on = has[field] && off.is_none_or(|off| config1 >> off & 1 == 0);
        key.push(if on { 1 | (r[0x1D1] >> (field * 4) & 7) << 1 | (r[0x1D0] >> (field * 4 + 1) & 1) << 4 } else { 0 });
    }
    for slot in 0..(r[0x1C2] & 7) + 1 {
        let light = r[0x1D9] >> (slot * 4) & 7;
        key.push(light << 16 | (config1 >> light & 0x0101_0101 & !0x0001_0000) << 4 | r[0x149 + light as usize * 0x10] & 0xF);
    }
}
