//! patches found by the game's code instead of its addresses, so one fits
//! every version and region whose code has it. a patch is anchors, each a
//! run of ARM words known by its hash, with branch targets and pc-relative
//! offsets left out since those move between builds, and the words changed
//! at fixed distances from it, each as it must be before. one goes in only
//! where each anchor is in the code once and each word is as it must be.
//! a new word written @n+distance is the game's own word that far from the
//! patch's nth anchor, such as an address in another function's literals,
//! and fps or ms the pictures a second the game is let make, or the
//! milliseconds a picture, as a float. on:count:hash is a run of words of a
//! game the patch was tested on, which has it on from its first start: a
//! patch can fit other games made with the same engine, where it is off.
//! titles/patches.txt has those looked for in every game, a line each,
//! "name = patch", and a cheat made from one keeps its patch in a note, so
//! a build finds it again in the code it builds.

use crate::cheats::Cheat;

/// what starts a cheat's note that has the patch its codes were found by.
pub const NOTE: &str = "pocket-native found ";

const PRIME: u64 = 0x0000_0100_0000_01B3;

/// a word as the anchors have it: a branch's target, and a load's offset
/// from the pc, left out.
fn masked(word: u32) -> u64 {
    let word = if (word >> 25) & 7 == 5 && word >> 28 != 0xF {
        word & 0xFF00_0000
    } else if word & 0x0F7F_0000 == 0x051F_0000 {
        word & 0xFFFF_F000
    } else if word & 0x0F3F_0E00 == 0x0D1F_0A00 {
        word & 0xFFFF_FF00
    } else {
        word
    };
    word as u64
}

/// where in the words a run of `count` has the hash, when once.
fn once(words: &[u64], count: usize, hash: u64) -> Option<usize> {
    if count == 0 || words.len() < count {
        return None;
    }
    let top = (1..count).fold(1u64, |power, _| power.wrapping_mul(PRIME));
    let mut sum = words[..count].iter().fold(0u64, |sum, &word| sum.wrapping_mul(PRIME).wrapping_add(word));
    let mut found = (sum == hash).then_some(0);
    for at in count..words.len() {
        sum = sum.wrapping_sub(words[at - count].wrapping_mul(top)).wrapping_mul(PRIME).wrapping_add(words[at]);
        if sum == hash {
            if found.is_some() {
                return None;
            }
            found = Some(at + 1 - count);
        }
    }
    found
}

/// whether a patch's words follow the pictures a second.
pub fn follows_rate(patch: &str) -> bool {
    patch.split_whitespace().any(|part| part.ends_with(":fps") || part.ends_with(":ms"))
}

/// the cheat's codes the patch makes in the code at base, at rate pictures
/// a second: a 32-bit write each, none when it doesn't fit.
pub fn find(patch: &str, code: &[u8], base: u32, rate: u32) -> Option<Vec<(u32, u32)>> {
    let words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    let masks: Vec<u64> = words.iter().map(|&word| masked(word)).collect();
    let hex = |text: &str| u32::from_str_radix(text, 16).ok();
    let mut anchors: Vec<usize> = Vec::new();
    let mut codes = Vec::new();
    // the word a distance from an anchor, written +4 or -4
    let from = |anchor: usize, place: &str| {
        let (sign, distance) = place.split_at_checked(1)?;
        let distance = hex(distance).filter(|distance| distance.is_multiple_of(4))? as usize / 4;
        match sign {
            "+" => anchor.checked_add(distance),
            "-" => anchor.checked_sub(distance),
            _ => None,
        }
    };
    for part in patch.split_whitespace().filter(|part| !part.starts_with("on:")) {
        if part.starts_with(['+', '-']) {
            let mut fields = part.split(':');
            let at = from(*anchors.last()?, fields.next()?)?;
            let (before, after) = (fields.next()?, fields.next()?);
            let (was, mask) = match before.split_once('/') {
                Some((was, mask)) => (hex(was)?, hex(mask)?),
                None => (hex(before)?, u32::MAX),
            };
            let after = match after.strip_prefix('@') {
                _ if after == "fps" => (rate as f32).to_bits(),
                _ if after == "ms" => ((1000 / rate.max(1)) as f32).to_bits(),
                Some(place) => {
                    let split = place.find(['+', '-'])?;
                    let nth: usize = place[..split].parse().ok()?;
                    *words.get(from(*anchors.get(nth.checked_sub(1)?)?, &place[split..])?)?
                }
                None => hex(after)?,
            };
            if fields.next().is_some() || words.get(at)? & mask != was {
                return None;
            }
            codes.push((base.checked_add(at as u32 * 4)?, after));
        } else {
            let (count, hash) = part.split_once(':')?;
            anchors.push(once(&masks, count.parse().ok()?, u64::from_str_radix(hash, 16).ok()?)?);
        }
    }
    (!codes.is_empty()).then_some(codes)
}

/// a file's patches, by name.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once(" = "))
        .map(|(name, patch)| (name.trim().to_owned(), patch.trim().to_owned()))
        .filter(|(name, patch)| !name.is_empty() && !patch.is_empty())
        .collect()
}

/// whether the code is of a game the patch was tested on.
pub fn tested(patch: &str, code: &[u8]) -> bool {
    let runs: Vec<(usize, u64)> = patch
        .split_whitespace()
        .filter_map(|part| part.strip_prefix("on:")?.split_once(':'))
        .filter_map(|(count, hash)| Some((count.parse().ok()?, u64::from_str_radix(hash, 16).ok()?)))
        .collect();
    if runs.is_empty() {
        return false;
    }
    let masks: Vec<u64> = code.as_chunks::<4>().0.iter().map(|word| masked(u32::from_le_bytes(*word))).collect();
    runs.iter().any(|&(count, hash)| once(&masks, count, hash).is_some())
}

/// the patches in titles, which any game's code is searched for.
pub fn shipped(titles: &std::path::Path) -> Vec<(String, String)> {
    std::fs::read_to_string(titles.join("patches.txt")).map_or_else(|_| Vec::new(), |text| parse(&text))
}

/// the patch a cheat was found by.
pub fn patch_of(cheat: &Cheat) -> Option<&str> {
    cheat.notes.iter().find_map(|note| note.strip_prefix(NOTE))
}

/// the cheat a patch makes in the code, off.
pub fn cheat(name: &str, patch: &str, codes: &[(u32, u32)]) -> Cheat {
    let mut cheat = Cheat { name: name.to_owned(), notes: vec![format!("{NOTE}{patch}")], ..Cheat::default() };
    set(&mut cheat, codes);
    cheat
}

/// a found cheat's codes, those of the code it is found in now.
pub fn set(cheat: &mut Cheat, codes: &[(u32, u32)]) {
    cheat.lines = codes.to_vec();
    cheat.codes = codes.iter().map(|(address, value)| format!("{address:08X} {value:08X}")).collect();
}

/// the cheats found by a patch, each with its codes as the code has them
/// now: the names of those it doesn't fit, which are left out.
pub fn refresh(cheats: &mut Vec<Cheat>, code: &[u8], base: u32, rate: u32) -> Vec<String> {
    let mut lost = Vec::new();
    cheats.retain_mut(|cheat| {
        let Some(patch) = patch_of(cheat).map(str::to_owned) else { return true };
        match find(&patch, code, base, rate) {
            Some(codes) => {
                set(cheat, &codes);
                true
            }
            None => {
                lost.push(cheat.name.clone());
                false
            }
        }
    });
    lost
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u32 = 0x0010_0000;

    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn hash(words: &[u32]) -> u64 {
        words.iter().fold(0u64, |sum, &word| sum.wrapping_mul(PRIME).wrapping_add(masked(word)))
    }

    #[test]
    fn a_patch_is_found_by_its_anchor_wherever_the_code_moved() {
        // a literal pool, then code with a call and a pc-relative load
        let anchor = [0xE92D_4010, 0xEB00_0123, 0xE59F_0010, 0xE1A0_0004, 0xE8BD_8010];
        let patch = format!("5:{:x} -8:BF800000:00000000 -4:3F800000:00000000 +4:EB000000/FF000000:E320F000", hash(&anchor));
        let mut words = vec![0xE1A0_0000; 7];
        words.extend([0xBF80_0000, 0x3F80_0000]);
        words.extend(anchor);
        assert_eq!(find(&patch, &code(&words), BASE, 60), Some(vec![(BASE + 28, 0), (BASE + 32, 0), (BASE + 40, 0xE320_F000)]));
        // another build: moved, with another call target and load offset
        let mut moved = vec![0xE1A0_0000; 3];
        moved.extend([0xBF80_0000, 0x3F80_0000, 0xE92D_4010, 0xEB00_0456, 0xE59F_0024, 0xE1A0_0004, 0xE8BD_8010, 0xE1A0_0000]);
        assert_eq!(find(&patch, &code(&moved), BASE, 60), Some(vec![(BASE + 12, 0), (BASE + 16, 0), (BASE + 24, 0xE320_F000)]));
        // not where a word isn't as it must be, nor where the anchor is twice
        let mut changed = moved.clone();
        changed[4] = 0x4000_0000;
        assert_eq!(find(&patch, &code(&changed), BASE, 60), None);
        let mut twice = words.clone();
        twice.extend(anchor);
        assert_eq!(find(&patch, &code(&twice), BASE, 60), None);
        assert_eq!(find(&patch, &code(&anchor[..4]), BASE, 60), None);
    }

    /// a word can be the pictures a second or the milliseconds a picture.
    #[test]
    fn a_new_word_can_follow_the_rate() {
        let anchor = [0xE92D_4010, 0xE1A0_0004, 0xE8BD_8010];
        let patch = format!("3:{:x} +0:E92D4010:fps +4:E1A00004:ms", hash(&anchor));
        assert!(follows_rate(&patch) && !follows_rate("3:1 +0:0:0"));
        assert_eq!(find(&patch, &code(&anchor), BASE, 120), Some(vec![(BASE, 120f32.to_bits()), (BASE + 4, 8f32.to_bits())]));
        assert_eq!(find(&patch, &code(&anchor), BASE, 60), Some(vec![(BASE, 60f32.to_bits()), (BASE + 4, 16f32.to_bits())]));
    }

    #[test]
    fn a_new_word_can_be_the_games_own_from_another_anchor() {
        // a function with an address in its literals, and another that wants it
        let first = [0xE59F_1000, 0xE591_0000, 0xE12F_FF1E, 0x004B_DEF0];
        let second = [0xE92D_4010, 0xE1A0_0004, 0xE8BD_8010, 0x0000_0000];
        let patch = format!("3:{:x} 3:{:x} +C:0:@1+C", hash(&first[..3]), hash(&second[..3]));
        let mut words = vec![0xE1A0_0000; 2];
        words.extend(first);
        words.extend(second);
        assert_eq!(find(&patch, &code(&words), BASE, 60), Some(vec![(BASE + 36, 0x004B_DEF0)]));
        // another build, the address elsewhere
        let mut moved = second.to_vec();
        moved.extend([0xE1A0_0000, 0xE59F_1000, 0xE591_0000, 0xE12F_FF1E, 0x0050_0000]);
        assert_eq!(find(&patch, &code(&moved), BASE, 60), Some(vec![(BASE + 12, 0x0050_0000)]));
        assert_eq!(find(&patch.replace("@1+C", "@3+C"), &code(&words), BASE, 60), None);
        assert_eq!(find(&patch.replace("@1+C", "@1+2"), &code(&words), BASE, 60), None);
    }

    #[test]
    fn found_cheats_follow_the_code_and_go_where_it_doesnt_fit() {
        let anchor = [0xE92D_4010, 0xE1A0_0004, 0xE8BD_8010];
        let patch = format!("3:{:x} -4:3F800000:00000000", hash(&anchor));
        let (name, file) = parse(&format!("# a note\nNo outlines = {patch}\n= x\n")).remove(0);
        assert_eq!((name.as_str(), file.as_str()), ("No outlines", patch.as_str()));
        let mut first = vec![0x3F80_0000];
        first.extend(anchor);
        let mut found = cheat(&name, &patch, &find(&patch, &code(&first), BASE, 60).unwrap());
        assert_eq!((found.codes.as_slice(), patch_of(&found)), (&["00100000 00000000".to_owned()][..], Some(patch.as_str())));
        let parsed = crate::cheats::parse(&format!("[No outlines]\n*{NOTE}{patch}\n00100000 00000000\n"));
        assert!(parsed[0].same(&found));
        let mut cheats = vec![found.clone(), Cheat { name: "mine".into(), codes: vec!["00100000 00000001".into()], lines: vec![(BASE, 1)], ..Cheat::default() }];
        let mut moved = vec![0; 3];
        moved.extend(&first);
        assert!(refresh(&mut cheats, &code(&moved), BASE, 60).is_empty());
        set(&mut found, &[(BASE + 12, 0)]);
        assert_eq!(cheats[0], found);
        assert_eq!(refresh(&mut cheats, &code(&anchor), BASE, 60), ["No outlines"]);
        assert_eq!(cheats.len(), 1);
    }
}
