//! the shaders a title's models need, worked out from their materials as the
//! library sets the GPU up for them, NintendoWare's (CGFX) and the SDK's H3D
//! (BCH), for the engine to build before the game starts, with the lines of
//! titles' lists of what runs of the games built. what the title's own code
//! draws, its layouts, text and effects or a pass it sets up itself, is left
//! to be built as the game needs it, unless a list has it.

mod bch;
mod cgfx;
mod lists;
mod same;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

pub(crate) use lists::raw_key;
pub use lists::{learn, Files, TITLE_HEADER};

use crate::rom::Title;
use crate::shaders::{self, Shbin};

pub const HEADER: &str = "pocket-native precache 1";

const STAGES: [usize; 6] = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8];
const UNIT_PARAMS: [usize; 3] = [0x83, 0x93, 0x9B];
/// the coordinates units 2 and 3 read, for configs 0120, 0110, 0111, 0112,
/// 0121 and 0122.
const COORDINATES: [u32; 6] = [0, 0x2000, 0x2100, 0x2200, 0x100, 0x200];
/// the bit that turns each lookup table off: reflection red, green and blue,
/// distribution 0 and 1 and fresnel.
const DISABLE: [u32; 6] = [20, 21, 22, 16, 17, 19];
/// the scene's fog, which the titles set from their own code.
const FOG_MODES: [u32; 2] = [0, 5];
const ETC1A4: u32 = 13;
/// at most this many shaders, hardly one further down is ever drawn and a
/// Mali-G31 takes a third of a second for each.
const MOST: usize = 1000;

/// a line's rank counts the materials that give it, one likely drawn that way
/// more than any number of others.
const LIKELY: usize = 1 << 20;

/// what a title's files hold.
#[derive(Default)]
pub struct Found {
    /// textures' formats by name.
    formats: HashMap<String, u32>,
    cgfx: cgfx::Models,
    bch: bch::Models,
}

impl Found {
    /// what a file after these holds.
    fn add(&mut self, next: Found) {
        self.formats.extend(next.formats);
        self.cgfx.add(next.cgfx);
        self.bch.add(next.bch);
    }
}

enum Part {
    Binary(Shbin),
    Models(Box<Found>),
}

/// a title's shader binaries, as shaders::find has them, and its models.
pub fn search(title: &Title) -> (Vec<Shbin>, Found) {
    let parts = shaders::gather(title, &|_| true, &|data, source, parts| {
        let mut binaries = Vec::new();
        shaders::binaries(data, source, &mut binaries);
        parts.extend(binaries.into_iter().map(Part::Binary));
        let read = match data.get(..4) {
            Some(b"CGFX") => cgfx::read,
            Some(b"BCH\0") => bch::read,
            _ => return,
        };
        // one it can't make out leaves the others
        let models = std::panic::catch_unwind(|| {
            let mut models = Box::<Found>::default();
            read(data, source, &mut models);
            models
        });
        parts.extend(models.ok().map(Part::Models));
    });
    let (mut binaries, mut models) = (Vec::new(), Found::default());
    for part in parts {
        match part {
            Part::Binary(binary) => binaries.push(binary),
            Part::Models(next) => models.add(*next),
        }
    }
    (shaders::once(binaries), models)
}

/// writes precache.txt into dir, each line a vertex shader, file:entry, and a
/// setup as the engine's own list keeps them: the title's own list first, then
/// other titles' lines for shaders this one has too, then what its models need.
/// how many lines.
pub fn write(title: &Title, found: &[Shbin], models: Found, dir: &Path, lists: &[&Path]) -> std::io::Result<usize> {
    let named: HashSet<Vec<u8>> = title.code().map(|code| code.split(|&byte| byte == 0).map(<[u8]>::to_vec).collect()).unwrap_or_default();
    let mut lines = cgfx::lines(&models, found, &named);
    bch::lines(&models, found, &mut lines);
    lists::add(title, found, dir, lists, &mut lines)?;
    fold(&mut lines);
    let mut lines = once(lines);
    if lines.is_empty() {
        return Ok(0);
    }
    // the title's own list whole, each of its lines was drawn
    let most = MOST.max(lines.iter().take_while(|&&(_, rank)| rank == usize::MAX).count());
    if lines.len() > most {
        println!("{} shaders worked out, the {most} the most materials share kept", lines.len());
        lines.truncate(most);
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("precache.txt"), std::iter::once(HEADER).chain(lines.iter().map(|(line, _)| line.as_str())).collect::<Vec<_>>().join("\n") + "\n")?;
    Ok(lines.len())
}

/// each shader's line that ranks highest, with the materials of its other
/// lines, the most shared first.
fn once(lines: HashMap<String, usize>) -> Vec<(String, usize)> {
    let sorted = |mut lines: Vec<(String, usize)>| {
        lines.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        lines
    };
    let (mut shaders, mut kept) = (HashMap::new(), Vec::<(String, usize)>::new());
    for (line, rank) in sorted(lines.into_iter().collect()) {
        let Some((vertex, setup)) = line.split_once(' ') else { continue };
        let at = *shaders.entry((vertex.to_owned(), same::shader(setup))).or_insert(kept.len());
        match kept.get_mut(at) {
            // one of a list goes by the list alone
            Some((_, most)) if *most < usize::MAX - 1 => *most += rank,
            Some(_) => {}
            None => kept.push((line, rank)),
        }
    }
    sorted(kept)
}

/// gives the whole lines of a program the on/off uniforms the lists have for
/// it: those drawn with the same material, else the commonest.
fn fold(lines: &mut HashMap<String, usize>) {
    let mut sets: HashMap<(String, Option<String>), BTreeMap<String, usize>> = HashMap::new();
    for line in lines.keys() {
        let Some((vertex, setup)) = line.split_once(' ') else { continue };
        let Some((program, set)) = vertex.rsplit_once(":s") else { continue };
        for material in [None, Some(lists::material(setup))] {
            *sets.entry((program.to_owned(), material)).or_default().entry(set.to_owned()).or_default() += 1;
        }
    }
    if sets.is_empty() {
        return;
    }
    for (line, rank) in std::mem::take(lines) {
        let folded = line.split_once(' ').and_then(|(program, setup)| {
            let of = |material| sets.get(&(program.to_owned(), material));
            let (set, _) = of(Some(lists::material(setup))).or_else(|| of(None))?.iter().max_by_key(|&(set, count)| (*count, std::cmp::Reverse(set)))?;
            Some(format!("{program}:s{set} {setup}"))
        });
        let known = lines.entry(folded.unwrap_or(line)).or_default();
        *known = (*known).max(rank);
    }
}

/// the lighting registers for config 0 and 1, the tables' absolutes,
/// inputs and scales, a light's flags and how many lights.
fn light_regs(config0: u32, config1: u32, [absolute, inputs, scales]: [u32; 3], light: u32, count: u32) -> BTreeMap<usize, u32> {
    let slots = (0..count).fold(0, |slots, slot| slots | slot << (4 * slot));
    let mut regs = BTreeMap::from([(0x8F, 1), (0x1C2, count - 1), (0x1C3, config0), (0x1C4, config1), (0x1D0, absolute), (0x1D1, inputs), (0x1D2, scales), (0x1D9, slots)]);
    for slot in 0..8 {
        regs.insert(0x149 + 0x10 * slot, if slot < count as usize { light } else { 1 });
    }
    regs
}

/// a material's GPU commands, words long from at, into regs with their
/// byte masks.
fn commands(d: &[u8], at: usize, words: usize, regs: &mut BTreeMap<usize, u32>) -> Option<()> {
    let w = (0..words).map(|k| u32_at(d, at + 4 * k)).collect::<Option<Vec<u32>>>()?;
    let mut j = 0;
    while j + 1 < w.len() {
        let (param, header) = (w[j], w[j + 1]);
        let (register, mask, extra, sequential) = ((header & 0xFFFF) as usize, header >> 16 & 0xF, (header >> 20 & 0xFF) as usize, header >> 31 != 0);
        if header == 0 || register >= 0x300 || mask == 0 {
            break;
        }
        let bytes = (0..4).filter(|byte| mask >> byte & 1 != 0).fold(0u32, |bits, byte| bits | 0xFF << (8 * byte));
        for (k, value) in std::iter::once(param).chain(w[(j + 2).min(w.len())..(j + 2 + extra).min(w.len())].iter().copied()).enumerate() {
            let target = if sequential { register + k } else { register };
            let old = regs.get(&target).copied().unwrap_or(0);
            regs.insert(target, old & !bytes | value & bytes);
        }
        j += 2 + extra + (extra & 1);
    }
    Some(())
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn cstr(d: &[u8], at: usize) -> Option<String> {
    let end = d.get(at..)?.iter().position(|&byte| byte == 0)?;
    Some(d[at..at + end].iter().map(|&byte| byte as char).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_keep_what_their_byte_masks_leave() {
        let mut regs = BTreeMap::from([(0x107, 0x1F00)]);
        // 0x107's low byte alone, then 0x126 whole
        let words: Vec<u8> = [0x41u32, 0x0001_0107, 0x0300_0000, 0x000F_0126].iter().flat_map(|word| word.to_le_bytes()).collect();
        commands(&words, 0, 4, &mut regs).unwrap();
        assert_eq!(regs[&0x107], 0x1F41);
        assert_eq!(regs[&0x126], 0x0300_0000);
    }

    #[test]
    fn a_shader_goes_in_once() {
        let list = [
            // a register only the blending reads, a table that is off, a light that isn't there
            ("3:1c 20001 c0=a 101=76160000 113=f 107=f00 100=100 8f=1 1c4=10000 1d1=1", 5),
            ("3:1c 20001 c0=a 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000 1d1=2", 4),
            ("3:1c 20001 c0=a 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000 159=1", 3),
            // the spotlight's input, another material and another program
            ("3:1c 20001 c0=a 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000 1d1=100", 2),
            ("3:1c 20001 c0=b 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000", 1),
            ("4:1c 20001 c0=a 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000", usize::MAX),
            ("4:1c 20001 c0=a 101=76760000 113=f 107=f00 100=100 8f=1 1c4=10000 1d1=1", 7),
        ];
        let lines = once(list.iter().map(|&(line, rank)| (line.to_owned(), rank)).collect());
        assert_eq!(lines.iter().map(|(line, rank)| (line.as_str(), *rank)).collect::<Vec<_>>(), [(list[5].0, usize::MAX), (list[0].0, 12), list[3], list[4]]);
    }

    #[test]
    fn whole_lines_take_the_sets_a_program_is_drawn_with() {
        let list = [("3:1c:s5 1 c0=a", 9), ("3:1c:s5 1 c0=b", 9), ("3:1c:s9 1 c0=c", 9), ("3:1c 2 c0=c", 4), ("3:1c 1 c0=d", 3), ("3:1c 1 c0=a", 2), ("3:1d 1 c0=c", 1), ("0 1 c0=c", 1)];
        let mut lines: HashMap<String, usize> = list.iter().map(|&(line, rank)| (line.to_owned(), rank)).collect();
        fold(&mut lines);
        let mut lines: Vec<(&str, usize)> = lines.iter().map(|(line, &rank)| (line.as_str(), rank)).collect();
        lines.sort();
        // by its material, else the set most have, one drawn already once
        assert_eq!(lines, [("0 1 c0=c", 1), ("3:1c:s5 1 c0=a", 9), ("3:1c:s5 1 c0=b", 9), ("3:1c:s5 1 c0=d", 3), ("3:1c:s9 1 c0=c", 9), ("3:1c:s9 2 c0=c", 4), ("3:1d 1 c0=c", 1)]);
    }

    #[test]
    fn another_game_s_list_counts_where_its_materials_are_ours() {
        assert_eq!(lists::material("2000 c0=e3 c1=4 c2=1 83=6 f8=ff c8=1f d9=3 cc=2"), "c0=e3 c2=1 c8=1f f8=ff");
        let ours: HashSet<String> = ["1 c0=a c8=b", "1 c0=c"].into_iter().map(lists::material).collect();
        // the same material whatever else the draw set
        assert!(lists::shares_materials(&ours, ["2 83=6 c0=a c8=b 100=1", "1 c0=d", "1 c0=e", "1 c0=f"].into_iter()));
        assert!(!lists::shares_materials(&ours, ["1 c0=d", "1 c0=e", "1 c0=f", "1 c0=a 2=1", "1 c0=g"].into_iter()));
        assert!(lists::shares_materials(&HashSet::new(), ["1 c0=d"].into_iter()));
    }

    #[test]
    fn a_list_of_its_own_says_whether_the_models_are_drawn_as_they_are() {
        let line = |n: usize, entry: &str| format!("3:{entry} 2001 c0={n:x} c8=1");
        let played: Vec<String> = (0..40).map(|n| line(n, "1c:s5")).collect();
        let drawn = |entry: &str| lists::models_drawn(played.iter().map(String::as_str), (0..40).map(|n| line(n, entry)).collect::<Vec<_>>().iter().map(String::as_str));
        assert_eq!(drawn("1c"), (true, true));
        // the same materials with another vertex program
        assert_eq!(drawn("1d"), (false, false));
        assert_eq!(lists::models_drawn(["3:1c 1 c0=1"].into_iter(), ["3:1d 1 c0=1"].into_iter()), (true, true));
        // a run that never got to them says nothing of the models, but that
        // they don't tell what it draws
        assert_eq!(lists::models_drawn(played.iter().map(String::as_str), ["3:1d 1 c0=ff c8=1"].into_iter()), (false, true));
        assert_eq!(lists::models_drawn(played.iter().map(String::as_str), std::iter::empty()), (false, true));
    }

    #[test]
    fn a_list_line_s_switches_go_into_the_precache() {
        let files = HashMap::from([("00000000000000ab".to_owned(), 3)]);
        let raw = HashMap::from([("r12@code@8+9@30+4".to_owned(), 5)]);
        let numbered = |vertex: &str| lists::numbered(vertex, true, &files, &raw);
        assert_eq!(numbered("00000000000000ab:1c:s5").as_deref(), Some("3:1c:s5"));
        assert_eq!(numbered("r12@code@8+9@30+4:4:5:6:s1f").as_deref(), Some("5:4:5:6:s1f"));
        assert_eq!(numbered("00000000000000ab:1c").as_deref(), Some("3:1c"));
        assert_eq!(numbered("00000000000000cd:1c:s5"), None);
        assert_eq!(numbered("0").as_deref(), Some("0"));
    }
}

/// a run's shaders as a title list, added to what the list had, and what
/// that came to.
pub fn learn_into(rom: &Path, recorded: &Path, list: &Path) -> Result<String, String> {
    let title = Title::load(rom).map_err(|e| format!("{}: {e}", rom.display()))?;
    let found = shaders::find(&title);
    let (mut lines, unknown) = learn(&|file| shaders::files(&title, file), &found, recorded).map_err(|e| format!("{}: {e}", recorded.display()))?;
    let learned = lines.len();
    let before = std::fs::read_to_string(list).unwrap_or_default();
    if before.lines().next() == Some(TITLE_HEADER) {
        lines.extend(before.lines().skip(1).map(str::to_owned));
    }
    let added = lines.len() - before.lines().count().saturating_sub(1);
    let text = std::iter::once(TITLE_HEADER.to_owned()).chain(lines).collect::<Vec<_>>().join("\n") + "\n";
    list.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(list, text)).map_err(|e| format!("{}: {e}", list.display()))?;
    Ok(format!("{learned} shaders from the run, {added} new to {}{}", list.display(), if unknown > 0 { format!(", {unknown} with a vertex program the game's files have not") } else { String::new() }))
}
