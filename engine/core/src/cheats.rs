//! Gateway (Action Replay) codes, as Citra's and Azahar's cheat files hold
//! them, run against the game's memory once a frame.

/// what marks a cheat that is on in its file.
const ENABLED: &str = "*citra_enabled";

/// a cheat from the file: its name, whether the file has it on, its notes,
/// its lines as the file has them, and the two words of each that reads as
/// a code.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cheat {
    pub name: String,
    pub enabled: bool,
    pub notes: Vec<String>,
    pub codes: Vec<String>,
    pub lines: Vec<(u32, u32)>,
}

impl Cheat {
    /// the same cheat but for being on or off.
    pub fn same(&self, other: &Cheat) -> bool {
        (&self.name, &self.notes, &self.codes) == (&other.name, &other.notes, &other.codes)
    }
}

fn words(line: &str) -> Option<(u32, u32)> {
    let (first, second) = line.split_once(char::is_whitespace)?;
    Some((u32::from_str_radix(first, 16).ok()?, u32::from_str_radix(second.trim(), 16).ok()?))
}

/// the cheats in a file, read as Azahar reads them: "[name]", then
/// "*citra_enabled" for one that is on, "*" and a note, and a code a line,
/// two words in hex. a line that isn't one is kept, and skipped when it
/// runs, and a cheat with no lines is left out.
pub fn parse(text: &str) -> Vec<Cheat> {
    let mut cheats = Vec::new();
    let mut cheat = Cheat::default();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.replace('\0', "");
        let line = line.trim();
        if line.len() >= 2 && line.starts_with('[') {
            let name = line[1..].strip_suffix(']').unwrap_or(&line[1..]).trim().to_owned();
            let done = std::mem::replace(&mut cheat, Cheat { name, ..Cheat::default() });
            if !done.codes.is_empty() {
                cheats.push(done);
            }
        } else if line == ENABLED {
            cheat.enabled = true;
        } else if let Some(note) = line.strip_prefix('*') {
            cheat.notes.push(note.to_owned());
        } else if !line.is_empty() {
            cheat.lines.extend(words(line));
            cheat.codes.push(line.to_owned());
        }
    }
    if !cheat.codes.is_empty() {
        cheats.push(cheat);
    }
    cheats
}

/// the file of the cheats, as Azahar writes one.
pub fn file(cheats: &[Cheat]) -> String {
    let mut text = String::new();
    for cheat in cheats {
        text.push_str(&format!("[{}]\n", cheat.name));
        if cheat.enabled {
            text.push_str(ENABLED);
            text.push('\n');
        }
        for note in &cheat.notes {
            text.push_str(&format!("*{note}\n"));
        }
        for code in &cheat.codes {
            text.push_str(code);
            text.push('\n');
        }
        text.push('\n');
    }
    text
}

/// adds the cheats whose names the list doesn't have, on or off as they
/// come, and gives how many.
pub fn merge(into: &mut Vec<Cheat>, from: Vec<Cheat>) -> usize {
    let before = into.len();
    for cheat in from {
        if !into.iter().any(|have| have.name == cheat.name) {
            into.push(cheat);
        }
    }
    into.len() - before
}

/// whether a cheat writes into code, the game's own: what a recompiled game
/// never reads again. an offset from a pointer can't be known before it
/// runs, writes after one are left out.
pub fn writes_into(lines: &[(u32, u32)], code: &std::ops::Range<u32>) -> bool {
    let (mut offset, mut at) = (Some(0u32), 0);
    while at < lines.len() {
        let (first, value) = lines[at];
        at += 1;
        let addr = offset.map(|offset| (first & 0x0FFF_FFFF).wrapping_add(offset));
        let to = match first >> 28 {
            0x0..=0x2 => addr,
            0xE => {
                at += (value as usize).div_ceil(8);
                addr
            }
            0xB => {
                offset = None;
                None
            }
            0xD => match first >> 24 {
                0xD2 => {
                    offset = Some(0);
                    None
                }
                0xD3 => {
                    offset = Some(value);
                    None
                }
                0xDC => {
                    offset = offset.map(|offset| offset.wrapping_add(value));
                    None
                }
                0xD6..=0xD8 => offset.map(|offset| value.wrapping_add(offset)),
                _ => None,
            },
            _ => None,
        };
        if to.is_some_and(|to| code.contains(&to)) {
            return true;
        }
    }
    false
}

/// the game's memory as cheats see it: unmapped reads as zero, writes there
/// go nowhere, read-only pages are written.
pub trait Space {
    fn read(&mut self, addr: u32, out: &mut [u8]);
    fn write(&mut self, addr: u32, data: &[u8]);
}

impl Space for crate::memory::Memory {
    fn read(&mut self, addr: u32, out: &mut [u8]) {
        self.read_bytes_quiet(addr, out);
    }

    fn write(&mut self, addr: u32, data: &[u8]) {
        self.poke_bytes(addr, data);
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
    fn read_only_pages_take_cheat_writes() {
        use crate::memory::{Memory, MemoryState, Permission};
        let mut memory = Memory::new(false, 64 * 1024 * 1024);
        memory.map(0x0010_0000, zakuro_common::memory_map::FCRAM_PADDR, 0x1000, Permission::READ, MemoryState::Code);
        assert!(!memory.write_bytes_quiet(0x0010_0010, &[1, 2, 3, 4]));
        run(&[(0x0010_0010, 0x1234_5678)], &mut memory, 0);
        let mut out = [0; 4];
        memory.read_bytes_quiet(0x0010_0010, &mut out);
        assert_eq!(u32::from_le_bytes(out), 0x1234_5678);
    }

    #[test]
    fn a_file_gives_its_cheats_names_states_notes_and_codes() {
        let text = "[Max money]\n*citra_enabled\n*a note\n00123456 0098967F\n\n[ Moon jump ]\nDD000000 00000002\n# not a code\n10001000 0000FFFF\nD0000000 00000000\n[No codes]\n*nothing\n";
        let cheats = parse(text);
        assert_eq!(cheats.len(), 2);
        assert_eq!((cheats[0].name.as_str(), cheats[0].enabled, cheats[0].notes.as_slice(), cheats[0].lines.as_slice()), ("Max money", true, &["a note".to_owned()][..], &[(0x0012_3456, 0x0098_967F)][..]));
        assert_eq!((cheats[1].name.as_str(), cheats[1].enabled, cheats[1].codes.len(), cheats[1].lines.len()), ("Moon jump", false, 4, 3));
    }

    /// what Azahar writes reads back the same, CRLF, blank lines, a byte
    /// order mark and stray spaces read as it does, and written again as it
    /// writes them.
    #[test]
    fn a_file_reads_and_writes_back_as_azahar_does() {
        let azahar = "[Max money]\n*citra_enabled\n*first note\n*second note\n00123456 0098967F\n\n[Moon jump (hold L)]\nDD000000 00000200\n10001000 0000FFFF\nnot a code\nD0000000 00000000\n\n";
        assert_eq!(file(&parse(azahar)), azahar);
        let messy = "\u{feff}[Max money]\r\n*citra_enabled\r\n*first note\r\n\r\n*second note\r\n  00123456 0098967F  \r\n\r\n\r\n[Moon jump (hold L)]\r\nDD000000 00000200\r\n10001000 0000FFFF\r\nnot a code\r\nD0000000 00000000";
        assert_eq!(parse(messy), parse(azahar));
        assert_eq!(file(&parse(messy)), azahar);
        let cheats = parse(azahar);
        assert_eq!(parse(&file(&cheats)), cheats);
    }

    /// new names come in as their file has them, ones the list has stay.
    #[test]
    fn a_merge_adds_only_new_names() {
        let mut have = parse("[Max money]\n*citra_enabled\n00123456 0098967F\n[Moon jump]\nDD000000 00000002\n");
        let added = merge(&mut have, parse("[Moon jump]\n*citra_enabled\n20001000 00000001\n[All items]\n*citra_enabled\n00200000 00000063\n[Max money]\n00123456 00000000\n"));
        assert_eq!(added, 1);
        assert_eq!(have.iter().map(|cheat| (cheat.name.as_str(), cheat.enabled)).collect::<Vec<_>>(), [("Max money", true), ("Moon jump", false), ("All items", true)]);
        assert_eq!(have[1].lines, [(0xDD00_0000, 2)]);
        assert_eq!(merge(&mut have, parse("[All items]\n00200000 00000063\n")), 0);
    }

    #[test]
    fn writes_into_code_are_told_apart() {
        let code = 0x0010_0000..0x0030_0000;
        let says = |text: &str| writes_into(&parse(text)[0].lines, &code);
        assert!(says("[a]\n0012A3C4 E3A00001\n"));
        assert!(says("[a]\nDD000000 00000FFF\nE0101000 00000008\nE3A00001 E12FFF1E\nD2000000 00000000\n"));
        assert!(says("[a]\nD3000000 00100000\nD5000000 00000001\nD6000000 00000010\n"));
        assert!(!says("[a]\n08123456 0098967F\n"));
        assert!(!says("[a]\nD3000000 08000000\n20200000 00000001\n"));
        assert!(!says("[a]\nB8123456 00000000\n00000010 00000001\n"));
        assert!(!says("[a]\nE8000000 00000008\n00100000 00100000\n"));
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
