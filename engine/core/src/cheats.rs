//! Gateway (Action Replay) codes, as Citra's and Azahar's cheat files hold
//! them, run against the game's memory once a frame.

/// a cheat from the file: its name, whether the file has it on, and its
/// codes, two words each.
#[derive(Debug, Clone, PartialEq)]
pub struct Cheat {
    pub name: String,
    pub enabled: bool,
    pub lines: Vec<(u32, u32)>,
}

/// the cheats in a file: "[name]", "*citra_enabled" for one that is on,
/// then a code a line, two words in hex. anything else is left out.
pub fn parse(text: &str) -> Vec<Cheat> {
    let mut cheats: Vec<Cheat> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            cheats.push(Cheat { name: name.trim().to_owned(), enabled: false, lines: Vec::new() });
            continue;
        }
        let Some(cheat) = cheats.last_mut() else { continue };
        if line == "*citra_enabled" {
            cheat.enabled = true;
        } else if let Some((first, second)) = line.split_once(char::is_whitespace) {
            if let (Ok(first), Ok(second)) = (u32::from_str_radix(first, 16), u32::from_str_radix(second.trim(), 16)) {
                cheat.lines.push((first, second));
            }
        }
    }
    cheats
}

/// the game's memory as cheats see it: unmapped reads as zero, writes there
/// go nowhere.
pub trait Space {
    fn read(&mut self, addr: u32, out: &mut [u8]);
    fn write(&mut self, addr: u32, data: &[u8]);
}

impl Space for crate::memory::Memory {
    fn read(&mut self, addr: u32, out: &mut [u8]) {
        self.read_bytes_quiet(addr, out);
    }

    fn write(&mut self, addr: u32, data: &[u8]) {
        self.write_bytes_quiet(addr, data);
    }
}

fn read<const N: usize>(space: &mut dyn Space, addr: u32) -> u32 {
    let mut bytes = [0u8; 4];
    space.read(addr, &mut bytes[..N]);
    u32::from_le_bytes(bytes)
}

fn write<const N: usize>(space: &mut dyn Space, addr: u32, value: u32) {
    space.write(addr, &value.to_le_bytes()[..N]);
}

/// the most lines one cheat runs a frame, loops and all.
const MOST: usize = 100_000;

/// runs a cheat's codes once, pad the buttons held as HID gives them.
pub fn run(lines: &[(u32, u32)], space: &mut dyn Space, pad: u32) {
    let (mut offset, mut data) = (0u32, 0u32);
    // each condition met or not, the codes running while all are
    let mut ifs: Vec<bool> = Vec::new();
    // where the loop goes back to and how many times more
    let mut repeat: Option<(usize, u32)> = None;
    let (mut at, mut ran) = (0, 0);
    while at < lines.len() && ran < MOST {
        let (code, value) = lines[at];
        at += 1;
        ran += 1;
        let running = ifs.iter().all(|&met| met);
        let addr = (code & 0x0FFF_FFFF).wrapping_add(offset);
        let condition = match code >> 28 {
            0x3 => Some(value > read::<4>(space, addr)),
            0x4 => Some(value < read::<4>(space, addr)),
            0x5 => Some(value == read::<4>(space, addr)),
            0x6 => Some(value != read::<4>(space, addr)),
            kind @ 0x7..=0xA => {
                let (wanted, masked) = (value & 0xFFFF, read::<2>(space, addr) & !(value >> 16) & 0xFFFF);
                Some(match kind {
                    0x7 => wanted > masked,
                    0x8 => wanted < masked,
                    0x9 => wanted == masked,
                    _ => wanted != masked,
                })
            }
            _ if code == 0xDD00_0000 => Some(pad & value == value),
            _ => None,
        };
        if let Some(met) = condition {
            ifs.push(running && met);
            continue;
        }
        match code >> 24 {
            0xD0 => {
                ifs.pop();
                continue;
            }
            0xD1 | 0xD2 => {
                match repeat {
                    Some((back, more)) if running && more > 0 => {
                        repeat = Some((back, more - 1));
                        at = back;
                    }
                    _ => {
                        repeat = None;
                        if code >> 24 == 0xD2 {
                            (offset, data) = (0, 0);
                            ifs.clear();
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        if !running {
            // a patch's bytes are skipped as one
            if code >> 28 == 0xE {
                at += (value as usize).div_ceil(8);
            }
            continue;
        }
        match code >> 28 {
            0x0 => write::<4>(space, addr, value),
            0x1 => write::<2>(space, addr, value),
            0x2 => write::<1>(space, addr, value),
            0xB => offset = read::<4>(space, addr),
            0xC => repeat = Some((at, value)),
            0xE => {
                let length = value as usize;
                let bytes: Vec<u8> = lines[at.min(lines.len())..].iter().take(length.div_ceil(8)).flat_map(|&(a, b)| a.to_le_bytes().into_iter().chain(b.to_le_bytes())).take(length).collect();
                space.write(addr, &bytes);
                at += length.div_ceil(8);
            }
            0xD => match code >> 24 {
                0xD3 => offset = value,
                0xD4 => data = data.wrapping_add(value),
                0xD5 => data = value,
                0xD6 => {
                    write::<4>(space, value.wrapping_add(offset), data);
                    offset = offset.wrapping_add(4);
                }
                0xD7 => {
                    write::<2>(space, value.wrapping_add(offset), data);
                    offset = offset.wrapping_add(2);
                }
                0xD8 => {
                    write::<1>(space, value.wrapping_add(offset), data);
                    offset = offset.wrapping_add(1);
                }
                0xD9 => data = read::<4>(space, value.wrapping_add(offset)),
                0xDA => data = read::<2>(space, value.wrapping_add(offset)),
                0xDB => data = read::<1>(space, value.wrapping_add(offset)),
                0xDC => offset = offset.wrapping_add(value),
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Flat(Vec<u8>);

    impl Space for Flat {
        fn read(&mut self, addr: u32, out: &mut [u8]) {
            for (i, byte) in out.iter_mut().enumerate() {
                *byte = self.0.get(addr as usize + i).copied().unwrap_or(0);
            }
        }

        fn write(&mut self, addr: u32, data: &[u8]) {
            for (i, &byte) in data.iter().enumerate() {
                if let Some(slot) = self.0.get_mut(addr as usize + i) {
                    *slot = byte;
                }
            }
        }
    }

    fn word(space: &mut Flat, addr: u32) -> u32 {
        read::<4>(space, addr)
    }

    #[test]
    fn a_file_gives_its_cheats_names_states_and_codes() {
        let text = "[Max money]\n*citra_enabled\n*citra_notes a note\n00123456 0098967F\n\n[ Moon jump ]\nDD000000 00000002\n# not a code\n10001000 0000FFFF\nD0000000 00000000\n";
        let cheats = parse(text);
        assert_eq!(cheats.len(), 2);
        assert_eq!((cheats[0].name.as_str(), cheats[0].enabled, cheats[0].lines.as_slice()), ("Max money", true, &[(0x0012_3456, 0x0098_967F)][..]));
        assert_eq!((cheats[1].name.as_str(), cheats[1].enabled, cheats[1].lines.len()), ("Moon jump", false, 3));
    }

    #[test]
    fn writes_go_where_the_offset_says() {
        let mut space = Flat(vec![0; 0x1000]);
        run(&[(0x0000_0100, 0x1122_3344), (0x1000_0104, 0xAABB_CCDD), (0x2000_0106, 0x0000_00EE), (0xD300_0000, 0x200), (0x0000_0010, 7)], &mut space, 0);
        assert_eq!(word(&mut space, 0x100), 0x1122_3344);
        assert_eq!(word(&mut space, 0x104), 0x00EE_CCDD);
        assert_eq!(word(&mut space, 0x210), 7);
    }

    #[test]
    fn a_condition_not_met_skips_to_its_terminator() {
        let mut space = Flat(vec![0; 0x1000]);
        write::<4>(&mut space, 0x40, 5);
        let codes = [
            (0x5000_0040, 5),
            (0x0000_0100, 1),
            (0x5000_0040, 6),
            (0x0000_0104, 2),
            (0xD000_0000, 0),
            (0x0000_0108, 3),
            (0xD000_0000, 0),
            (0x0000_010C, 4),
        ];
        run(&codes, &mut space, 0);
        assert_eq!([0x100, 0x104, 0x108, 0x10C].map(|addr| word(&mut space, addr)), [1, 0, 3, 4]);
    }

    #[test]
    fn sixteen_bit_conditions_leave_out_the_masked_bits() {
        let mut space = Flat(vec![0; 0x1000]);
        write::<2>(&mut space, 0x40, 0x12FF);
        run(&[(0x9000_0040, 0x00FF_1200), (0x0000_0100, 1), (0xD200_0000, 0)], &mut space, 0);
        assert_eq!(word(&mut space, 0x100), 1);
    }

    #[test]
    fn a_button_condition_needs_every_button_in_it() {
        let codes = [(0xDD00_0000, 0x0000_0003), (0x0000_0100, 1), (0xD200_0000, 0)];
        let mut space = Flat(vec![0; 0x1000]);
        run(&codes, &mut space, 1);
        assert_eq!(word(&mut space, 0x100), 0);
        run(&codes, &mut space, 3);
        assert_eq!(word(&mut space, 0x100), 1);
    }

    #[test]
    fn a_pointer_loads_the_offset_and_a_loop_stores_on() {
        let mut space = Flat(vec![0; 0x1000]);
        write::<4>(&mut space, 0x40, 0x300);
        // offset from the pointer, then four words of 9 stored on from it
        let codes = [(0xB000_0040, 0), (0xD500_0000, 9), (0xC000_0000, 3), (0xD600_0000, 0), (0xD100_0000, 0), (0xD200_0000, 0)];
        run(&codes, &mut space, 0);
        assert_eq!([0x300, 0x304, 0x308, 0x30C, 0x310].map(|addr| word(&mut space, addr)), [9, 9, 9, 9, 0]);
    }

    #[test]
    fn a_patch_writes_the_bytes_after_it() {
        let mut space = Flat(vec![0; 0x1000]);
        run(&[(0xE000_0100, 6), (0x4433_2211, 0x0000_6655), (0x0000_0200, 1)], &mut space, 0);
        let mut bytes = [0u8; 8];
        space.read(0x100, &mut bytes);
        assert_eq!(bytes, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0, 0]);
        assert_eq!(word(&mut space, 0x200), 1);
    }

    #[test]
    fn a_loop_that_never_ends_stops() {
        let mut space = Flat(vec![0; 0x10]);
        run(&[(0xC000_0000, u32::MAX), (0xD400_0000, 1), (0xD100_0000, 0)], &mut space, 0);
    }
}
