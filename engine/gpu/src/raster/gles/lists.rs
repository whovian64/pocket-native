//! the title lists that come with the engine: what runs recorded since a
//! game was recompiled, as its own list is as old as its files are. a line
//! names its vertex program by a key of its words, one of the game's files.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// the folder with the titles' lists and the game's title id, as the folders
/// in it are named.
pub(crate) static TITLES: std::sync::OnceLock<(PathBuf, String)> = std::sync::OnceLock::new();

/// other titles' lines go in up to this many in all.
const MOST: usize = 2000;

/// the title's own list, empty without one.
pub(super) fn own() -> String {
    TITLES.get().and_then(|(titles, id)| list(&titles.join(id))).unwrap_or_default()
}

fn list(title: &Path) -> Option<String> {
    std::fs::read_to_string(title.join("shaders.txt")).ok().filter(|text| text.lines().next() == Some("pocket-native title shaders 1"))
}

/// a game's precache list with what the title's own list has that it lacks,
/// first, and what other titles with its materials have, last, as the kit
/// puts them in. one with no list at all takes those of the titles it shares
/// its programs with, as a game's other releases do.
pub(super) fn newest(text: &str, own: &str, dir: &Path) -> String {
    let others = TITLES.get().map(|(titles, id)| {
        let mut others: Vec<PathBuf> = std::fs::read_dir(titles).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.file_name().is_some_and(|name| name != id.as_str())).collect();
        others.sort();
        others
    });
    merged(text, own, &programs(dir), others.into_iter().flatten().filter_map(|path| list(&path)))
}

fn merged(text: &str, own: &str, programs: &HashMap<u64, usize>, others: impl Iterator<Item = String>) -> String {
    let named = |line: &str, own: bool| {
        let (vertex, setup) = line.split_once(' ')?;
        let Some((key, entry)) = vertex.split_once(':') else { return (own && vertex == "0").then(|| line.to_owned()) };
        Some(format!("{}:{entry} {setup}", programs.get(&key_of(key)?)?))
    };
    let program = |line: &str| line.split(' ').next().map(|vertex| vertex.rsplit_once(":s").map_or((vertex.to_owned(), false), |(vertex, _)| (vertex.to_owned(), true)));
    let own: Vec<String> = own.lines().skip(1).filter_map(|line| named(line, true)).collect();
    // a program it only has whole is whole in every line, or the game's own
    // lines with on/off uniforms would leave the title's out
    let [folded, whole]: [HashSet<String>; 2] = [true, false].map(|with| own.iter().filter_map(|line| program(line)).filter(|&(_, folded)| folded == with).map(|(program, _)| program).collect());
    let old = text.lines().skip(1).map(|line| match program(line) {
        Some((vertex, true)) if whole.contains(&vertex) && !folded.contains(&vertex) => format!("{vertex} {}", line.split_once(' ').map_or("", |(_, setup)| setup)),
        _ => line.to_owned(),
    });
    let (mut seen, mut lines) = (HashSet::new(), Vec::new());
    lines.extend(own.iter().cloned().chain(old).filter(|line| seen.insert(line.clone())));
    let ours: HashSet<String> = lines.iter().filter_map(|line| line.split_once(' ')).map(|(_, setup)| material(setup)).collect();
    for other in others {
        let release = ours.is_empty() && {
            let keys: HashSet<u64> = other.lines().skip(1).filter_map(|line| key_of(line.split(':').next()?)).collect();
            // many games have a few of the console library's
            keys.len() >= 5 && keys.iter().filter(|key| programs.contains_key(key)).count() * 10 >= keys.len() * 9
        };
        let shared: Vec<String> = other.lines().skip(1).filter_map(|line| named(line, release)).collect();
        let theirs: HashSet<String> = shared.iter().filter_map(|line| line.split_once(' ')).map(|(_, setup)| material(setup)).collect();
        // a game's other releases have most of its materials
        if release || !ours.is_empty() && theirs.iter().filter(|material| ours.contains(*material)).count() * 4 >= theirs.len() {
            let room = MOST.saturating_sub(lines.len());
            lines.extend(shared.into_iter().filter(|line| seen.insert(line.clone())).take(room));
        }
    }
    text.lines().take(1).map(str::to_owned).chain(lines).collect::<Vec<_>>().join("\n") + "\n"
}

/// a program's key in a list, one with no DVLB's before where its words are.
fn key_of(name: &str) -> Option<u64> {
    u64::from_str_radix(name.strip_prefix('r').and_then(|key| key.split('@').next()).unwrap_or(name), 16).ok()
}

/// a setup's texture combiner stages, their sources and how they combine.
fn material(setup: &str) -> String {
    let mut stages: Vec<(u32, &str)> = setup.split(' ').filter_map(|field| Some((u32::from_str_radix(field.split_once('=')?.0, 16).ok()?, field))).filter(|&(register, _)| (0xC0..=0xFF).contains(&register) && register & 5 == 0).collect();
    stages.sort_unstable();
    stages.iter().map(|&(_, field)| field).collect::<Vec<_>>().join(" ")
}

/// a game's vertex programs by the key a title's list has for each: FNV-1a
/// over its words and its descriptors, which its file has zeros after.
fn programs(dir: &Path) -> HashMap<u64, usize> {
    let files = (0..).map_while(|n: usize| Some((n, std::fs::read(dir.join(format!("{n}.pica"))).ok()?)));
    files.filter_map(|(n, bytes)| Some((key(bytes.split_at_checked(super::PROGRAM_SIZE * 4)?), n))).collect()
}

fn key((code, descriptors): (&[u8], &[u8])) -> u64 {
    let words = |bytes: &[u8]| bytes.chunks(4).rposition(|word| word != [0; 4]).map_or(0, |last| (last + 1) * 4);
    code[..words(code)].iter().chain(&descriptors[..words(descriptors)]).fold(0xCBF2_9CE4_8422_2325, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01B3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_s_list_takes_what_newer_lists_have() {
        let dir = std::env::temp_dir().join(format!("pn-lists-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (n, word) in [7u32, 9].into_iter().enumerate() {
            let mut words = vec![0u32; super::super::PROGRAM_SIZE + 128];
            (words[0], words[2], words[super::super::PROGRAM_SIZE]) = (word, 1, 5);
            std::fs::write(dir.join(format!("{n}.pica")), words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let programs = programs(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        // as the kit's raw_key makes them, of three words and a descriptor
        let known = |word: u32| [word, 0, 1, 5].iter().flat_map(|word| word.to_le_bytes()).fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01B3));
        let (a, b) = (known(7), known(9));
        assert_eq!(programs, HashMap::from([(a, 0), (b, 1)]));

        let text = "pocket-native precache 1\n0:1c:s5 1 c0=a\n1:2 1 c0=b\n1:2:s3 1 c0=c\n";
        let own = format!("pocket-native title shaders 1\n{a:016x}:1c 1 c0=a\n{a:016x}:1c 1 c0=d\nr{b:x}@code@1+3@4+1:2:s3 1 c0=e\n{:016x}:0 1 c0=a\n0 1 c0=f\n", a ^ 1);
        let others = ["c0=a", "c0=x"].map(|material| format!("pocket-native title shaders 1\n{b:016x}:2 1 {material} 83=1\n0 1 c0=a\n"));
        // whole where the title's own is, the other's with none of our materials left out
        assert_eq!(merged(text, &own, &programs, others.into_iter()), "pocket-native precache 1\n0:1c 1 c0=a\n0:1c 1 c0=d\n1:2:s3 1 c0=e\n0 1 c0=f\n1:2 1 c0=b\n1:2:s3 1 c0=c\n1:2 1 c0=a 83=1\n");
        assert_eq!(merged(text, "", &programs, std::iter::empty()), text);

        // with no list, what another release of it has: nearly all of its programs are here
        let programs: HashMap<u64, usize> = (0..9).map(|n| (0x10 + n as u64, n)).collect();
        let list = |keys: std::ops::Range<u64>| format!("pocket-native title shaders 1\n{}0 1 c0=z\n", keys.map(|key| format!("{key:016x}:0 1 c0={key:x}\n")).collect::<String>());
        let took = |keys| merged("pocket-native precache 1\n", "", &programs, std::iter::once(list(keys))).lines().count() - 1;
        assert_eq!((took(0x10..0x15), took(0x10..0x14), took(0x14..0x1E)), (6, 0, 0));
    }
}
