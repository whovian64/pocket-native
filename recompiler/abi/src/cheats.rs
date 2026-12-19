//! the cheat files Citra and Azahar keep, as the host runs them and as a
//! build reads them for the cheats that write into the code.

/// what marks a cheat that is on in its file.
pub const ENABLED: &str = "*citra_enabled";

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

/// the writes a cheat makes whatever the game's memory holds, which a
/// build can put in the code: codes 0, 1 and 2 outside any condition or
/// loop, with no offset set, as the line, the address and the bytes.
pub fn fixed_writes(lines: &[(u32, u32)]) -> Vec<(usize, u32, Vec<u8>)> {
    // conditions open, whether in a loop, whether the offset is still 0
    let (mut depth, mut looping, mut zero) = (0usize, false, true);
    let mut writes = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let (code, value) = lines[at];
        at += 1;
        let fixed = depth == 0 && !looping;
        match code >> 28 {
            kind @ 0x0..=0x2 if fixed && zero => writes.push((at - 1, code & 0x0FFF_FFFF, value.to_le_bytes()[..4 >> kind].to_vec())),
            0x3..=0xA => depth += 1,
            0xB => zero = false,
            0xC => looping = true,
            0xE => at += (value as usize).div_ceil(8),
            0xD => match code >> 24 {
                0xD0 => depth = depth.saturating_sub(1),
                0xD1 => looping = false,
                0xD2 => (depth, looping, zero) = (0, false, true),
                0xD3 => zero = fixed && value == 0,
                0xDC => zero &= value == 0,
                0xD6..=0xD8 => zero = false,
                _ if code == 0xDD00_0000 => depth += 1,
                _ => {}
            },
            _ => {}
        }
    }
    writes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(text: &str) -> Vec<(u32, Vec<u8>)> {
        fixed_writes(&parse(text)[0].lines).into_iter().map(|(_, address, bytes)| (address, bytes)).collect()
    }

    #[test]
    fn plain_writes_are_fixed_by_their_size() {
        let writes = fixed("[a]\n0012A3C4 E3A00001\n1012A3C8 0000BEEF\n2012A3CA 00000042\n");
        assert_eq!(writes, [(0x0012_A3C4, vec![0x01, 0x00, 0xA0, 0xE3]), (0x0012_A3C8, vec![0xEF, 0xBE]), (0x0012_A3CA, vec![0x42])]);
    }

    #[test]
    fn writes_under_a_condition_a_loop_or_an_offset_are_not() {
        assert!(fixed("[a]\nDD000000 00000002\n0012A3C4 E3A00001\nD0000000 00000000\n").is_empty());
        assert!(fixed("[a]\n5012A000 00000001\n0012A3C4 E3A00001\nD2000000 00000000\n").is_empty());
        assert!(fixed("[a]\nC0000000 00000003\n0012A3C4 E3A00001\nD1000000 00000000\n").is_empty());
        assert!(fixed("[a]\nD3000000 00000010\n0012A3C4 E3A00001\n").is_empty());
        assert!(fixed("[a]\nB8123456 00000000\n0012A3C4 E3A00001\n").is_empty());
        assert!(fixed("[a]\nD3000000 00000010\nDD000000 00000002\nD3000000 00000000\nD0000000 00000000\n0012A3C4 E3A00001\n").is_empty());
    }

    #[test]
    fn writes_after_a_block_ends_or_a_reset_are_fixed_again() {
        let after = fixed("[a]\nDD000000 00000002\n0012A000 00000001\nD0000000 00000000\n0012A3C4 E3A00001\n");
        assert_eq!(after, [(0x0012_A3C4, vec![0x01, 0x00, 0xA0, 0xE3])]);
        let reset = fixed("[a]\nD3000000 00000010\nD2000000 00000000\n2012A3C4 00000001\n");
        assert_eq!(reset, [(0x0012_A3C4, vec![1])]);
        let zero = fixed("[a]\nD3000000 00000000\nDC000000 00000000\n2012A3C4 00000001\n");
        assert_eq!(zero, [(0x0012_A3C4, vec![1])]);
    }

    #[test]
    fn a_patchs_bytes_are_not_codes() {
        let writes = fixed("[a]\nE0101000 00000008\n0012A3C4 E3A00001\n2012A3C4 00000005\n");
        assert_eq!(writes, [(0x0012_A3C4, vec![5])]);
    }
}
