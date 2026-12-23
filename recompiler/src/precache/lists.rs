//! titles' shader lists, learned from what a run of the game built: each
//! line a setup and its vertex program, named by the key of the title's
//! shader binary it's in, or by where its words are in the title's files.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::u32_at;
use crate::rom::Title;
use crate::shaders::{self, Shbin};

/// a title's list: setups a run of the game used, each with its vertex
/// shader by the binary's key and where the shader starts in it, and the
/// on/off uniforms it was built with when it was built with them.
pub const TITLE_HEADER: &str = "pocket-native title shaders 1";

/// what goes through a title's files, each with where it came from.
pub type Files<'a> = dyn Fn(&mut dyn FnMut(&[u8], &str)) + 'a;

/// the lines of lists whose vertex programs the title has into lines, the
/// first list being the title's own: its lines first, then the other
/// titles', a line a model gives too taking the list's place.
pub(super) fn add(title: &Title, found: &[Shbin], dir: &Path, lists: &[&Path], lines: &mut HashMap<String, usize>) -> std::io::Result<()> {
    let files: HashMap<String, usize> = found.iter().enumerate().map(|(n, shbin)| (format!("{:016x}", shbin.key()), n)).collect();
    let mut raw = raw_programs(title, found.len(), dir, lists)?;
    joined_programs(found, dir, lists, &mut raw)?;
    let mut listed = HashSet::new();
    let mut ours: Option<HashSet<String>> = None;
    // whether a run drew anything guessed by the title's models
    let mut guessed = true;
    for (k, path) in lists.iter().enumerate() {
        let Some(text) = std::fs::read_to_string(path).ok().filter(|text| text.lines().next() == Some(TITLE_HEADER)) else { continue };
        // a line with no vertex program is the title's own alone
        let own = k == 0;
        let shared: Vec<(String, &str)> = text.lines().skip(1).filter_map(|line| line.split_once(' ')).filter_map(|(vertex, setup)| Some((numbered(vertex, own, &files, &raw)?, setup))).collect();
        if own {
            let played: Vec<String> = shared.iter().map(|(at, setup)| format!("{at} {setup}")).collect();
            let models;
            (guessed, models) = models_drawn(played.iter().map(String::as_str), lines.keys().map(String::as_str));
            if !models {
                println!("the models' shaders left out, a run drew next to nothing with them");
                lines.clear();
            }
        }
        // another game's list on binaries many games share, its materials
        // not this one's, goes after what this game's models draw
        let alike = own || shares_materials(ours.get_or_insert_with(|| lines.keys().filter_map(|line| line.split_once(' ')).map(|(_, setup)| material(setup)).collect()), shared.iter().map(|(_, setup)| *setup));
        let mut known = 0;
        for (at, setup) in shared {
            // of 2,800 for such games not one was ever drawn
            if !guessed && !alike && !ours.as_ref().is_some_and(|ours| ours.contains(&material(setup))) {
                continue;
            }
            if let Some(line) = Some(format!("{at} {setup}")).filter(|line| listed.insert(line.clone())) {
                known += 1;
                let rank = lines.entry(line).or_default();
                *rank = (*rank).max(if own { usize::MAX } else if alike { usize::MAX - 1 } else { 0 });
            }
        }
        if known > 0 {
            println!("{known} shaders from {}{}", if own { "the title's list".to_owned() } else { path.display().to_string() }, if alike { "" } else { ", after the models', few of its materials are this title's" });
        }
    }
    Ok(())
}

/// a setup's texture combiner stages, their sources and how they combine:
/// what a material is, whatever else the draw set.
pub(super) fn material(setup: &str) -> String {
    let mut stages: Vec<(u32, &str)> = setup.split(' ').filter_map(|field| Some((u32::from_str_radix(field.split_once('=')?.0, 16).ok()?, field))).filter(|&(reg, _)| (0xC0..=0xFF).contains(&reg) && reg & 5 == 0).collect();
    stages.sort_unstable();
    stages.iter().map(|&(_, field)| field).collect::<Vec<_>>().join(" ")
}

/// whether what a run played was among what the models give, one in twenty at
/// least, and whether the title draws its models as their files have it, its
/// code may have their materials with other vertex programs. a run too short
/// to tell says yes to both.
pub(super) fn models_drawn<'a>(played: impl Iterator<Item = &'a str>, models: impl Iterator<Item = &'a str>) -> (bool, bool) {
    let drawn = |line: &'a str| {
        let (vertex, setup) = line.split_once(' ').filter(|&(vertex, _)| vertex != "0")?;
        Some((vertex.split(':').take(2).collect::<Vec<_>>(), material(setup)))
    };
    let [played, models]: [HashSet<_>; 2] = [played.filter_map(drawn).collect(), models.filter_map(drawn).collect()];
    let materials: HashSet<&String> = models.iter().map(|(_, material)| material).collect();
    let seen = played.iter().filter(|(_, material)| materials.contains(material)).count();
    let known = played.intersection(&models).count() * 20;
    (played.len() < 20 || known >= played.len(), seen < 20 || known >= seen)
}

/// whether at least a quarter of another list's materials are among ours,
/// as a game and its other releases share them. with none of ours known
/// there is nothing to tell by.
pub(super) fn shares_materials<'a>(ours: &HashSet<String>, theirs: impl Iterator<Item = &'a str>) -> bool {
    let theirs: HashSet<String> = theirs.map(material).collect();
    ours.is_empty() || theirs.iter().filter(|material| ours.contains(*material)).count() * 4 >= theirs.len()
}

/// a list line's vertex program by the number of its file, as the vertex
/// list has them: a binary's by its key, then its entry, one with no DVLB
/// by where its words are, one joined from several by their keys, then its
/// entry and output map. the on/off uniforms it was built with, last, go
/// along.
pub(super) fn numbered(vertex: &str, own: bool, files: &HashMap<String, usize>, raw: &HashMap<String, usize>) -> Option<String> {
    match vertex.split_once(':') {
        None if vertex == "0" && own => Some("0".to_owned()),
        Some((key, rest)) if key.starts_with(['r', 'j']) => raw.get(key).map(|n| format!("{n}:{rest}")),
        Some((key, entry)) => files.get(key).map(|n| format!("{n}:{entry}")),
        None => None,
    }
}

/// the lists' programs the title holds with no DVLB, each read from where
/// its line says and checked against its key, written into dir after
/// found's as the vertex list writes those: by line key, its file number.
fn raw_programs(title: &Title, found: usize, dir: &Path, lists: &[&Path]) -> std::io::Result<HashMap<String, usize>> {
    let mut wanted: BTreeMap<String, (String, usize, usize, usize, usize, u64)> = BTreeMap::new();
    for path in lists {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for line in text.lines().skip(1) {
            let Some(key) = line.split([' ', ':']).next().filter(|key| key.starts_with('r')) else { continue };
            let mut parts = key.split('@');
            let (Some(hash), Some(source), Some(code), Some(descriptors)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
            let span = |field: &str| field.split_once('+').and_then(|(at, count)| Some((usize::from_str_radix(at, 16).ok()?, usize::from_str_radix(count, 16).ok()?)));
            let (Some((code, length)), Some((at, count)), Ok(hash)) = (span(code), span(descriptors), u64::from_str_radix(&hash[1..], 16)) else { continue };
            wanted.insert(key.to_owned(), (source.replace("%20", " ").replace("%25", "%"), code, length.min(4096), at, count.min(128), hash));
        }
    }
    let mut out = HashMap::new();
    if wanted.is_empty() {
        return Ok(out);
    }
    let sources: HashSet<String> = wanted.values().map(|(source, ..)| source.clone()).collect();
    let mut programs: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    shaders::files(title, &mut |data, source| {
        if !sources.contains(source) {
            return;
        }
        for (key, (from, code, length, at, count, hash)) in &wanted {
            let words = |at: usize, count: usize| (0..count).map(|k| u32_at(data, at + 4 * k)).collect::<Option<Vec<u32>>>();
            if from != source || programs.contains_key(key) {
                continue;
            }
            let (Some(code_words), Some(descriptor_words)) = (words(*code, *length), words(*at, *count)) else { continue };
            if raw_key(&code_words, &descriptor_words) == *hash {
                let mut memory = vec![0u32; 4096 + 128];
                memory[..code_words.len()].copy_from_slice(&code_words);
                memory[4096..4096 + descriptor_words.len()].copy_from_slice(&descriptor_words);
                programs.insert(key.clone(), memory);
            }
        }
    });
    for (key, memory) in programs {
        let n = found + out.len();
        shaders::write_program(&memory[..4096], &memory[4096..], dir, n)?;
        out.insert(key, n);
    }
    Ok(out)
}

/// the lists' programs the title joins from several of its binaries, written
/// into dir after found's and out's own: by line key, its file number.
fn joined_programs(found: &[Shbin], dir: &Path, lists: &[&Path], out: &mut HashMap<String, usize>) -> std::io::Result<()> {
    let files: HashMap<String, &Shbin> = found.iter().map(|shbin| (format!("{:016x}", shbin.key()), shbin)).collect();
    for path in lists {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for key in text.lines().skip(1).filter_map(|line| line.split([' ', ':']).next()).filter(|key| key.starts_with('j')) {
            if out.contains_key(key) {
                continue;
            }
            let Some(parts) = key[1..].split('+').map(|part| files.get(part).copied()).collect::<Option<Vec<_>>>() else { continue };
            let Some((code, descriptors)) = shaders::join(&parts) else { continue };
            let n = found.len() + out.len();
            shaders::write_program(&code, &descriptors, dir, n)?;
            out.insert(key.to_owned(), n);
        }
    }
    Ok(())
}

/// a run's shaders.txt, with the vertex programs it kept beside it, as a
/// title's list: each line's vertex program found among the title's shader
/// binaries and named by its key, or joined from some and named by theirs,
/// else among the words of its files, named by where they are and a key of
/// them, both with the output map the run saw. the lines and how many had a
/// program none of these is.
pub fn learn(files: &Files, found: &[Shbin], recorded: &Path) -> std::io::Result<(BTreeSet<String>, usize)> {
    let text = std::fs::read_to_string(recorded)?;
    let mut vertex_dir = recorded.as_os_str().to_owned();
    vertex_dir.push(".vertex");
    let vertex_dir = std::path::PathBuf::from(vertex_dir);
    let mut keys: HashMap<String, Option<u64>> = HashMap::new();
    let mut memories: HashMap<String, (Vec<u32>, Vec<u32>)> = HashMap::new();
    let mut raw: Vec<(String, String, String)> = Vec::new();
    let (mut lines, mut unknown) = (BTreeSet::new(), 0);
    let uploaded: HashMap<u64, u64> = found.iter().flat_map(|shbin| [(raw_key(shbin.uploaded(), &shbin.descriptors), shbin.key()), (shbin.key(), shbin.key())]).collect();
    // one that starts where its binary's table has no shader, as Federation
    // Force's all do, or draws with another output map than the vertex list
    // gives it, goes with the one the run saw
    let listed: HashSet<(u64, u32, [u32; 24])> = found.iter().flat_map(|shbin| shbin.entries.iter().filter(|entry| !entry.geometry).filter_map(|entry| Some((shbin.key(), entry.main, shaders::semantics(entry.outmap)?)))).collect();
    let named = |key: u64, vertex: &str| {
        let fields: Vec<&str> = vertex.split(':').skip(1).collect();
        let hex: Option<Vec<u32>> = fields.iter().take(25).map(|field| u32::from_str_radix(field, 16).ok()).collect();
        let known = fields.len() < 25 || hex.is_some_and(|hex| listed.contains(&(key, hex[0], std::array::from_fn(|k| hex[k + 1]))));
        format!("{key:016x}:{}", fields[..if known { 1 } else { 25 }].join(":"))
    };
    for line in text.lines().skip(1) {
        let Some((vertex, setup)) = line.split_once(' ') else { continue };
        if vertex == "0" {
            lines.insert(line.to_owned());
            continue;
        }
        // the on/off uniforms it was built with, last, kept last
        let (vertex, switches) = match vertex.rsplit_once(":s") {
            Some((vertex, switches)) => match u16::from_str_radix(switches, 16) {
                Ok(switches) => (vertex, format!(":s{switches:x}")),
                Err(_) => continue,
            },
            None => (vertex, String::new()),
        };
        let mut parts = vertex.split(':');
        let (Some(fingerprint), Some(_)) = (parts.next(), parts.next()) else { continue };
        // the key of the binary the title uploaded, after the output map's 24
        if let Some(key) = parts.nth(24).and_then(|key| uploaded.get(&u64::from_str_radix(key, 16).ok()?).copied()) {
            lines.insert(format!("{}{switches} {setup}", named(key, vertex)));
            continue;
        }
        // the program memory the run saw: the binary at its start, and what
        // an earlier, longer one left after it
        let key = *keys.entry(fingerprint.to_owned()).or_insert_with(|| {
            let number = u64::from_str_radix(fingerprint, 16).ok()?;
            let bytes = std::fs::read(vertex_dir.join(format!("{number:016x}.pica"))).ok()?;
            let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|chunk| u32::from_le_bytes(*chunk)).collect();
            let (program, descriptors) = words.split_at_checked(4096)?;
            let key = found.iter().filter(|shbin| program.starts_with(shbin.uploaded()) && descriptors.starts_with(&shbin.descriptors)).max_by_key(|shbin| shbin.code.len()).map(Shbin::key);
            if key.is_none() {
                memories.insert(fingerprint.to_owned(), (program.to_vec(), descriptors.to_vec()));
            }
            key
        });
        match key {
            Some(key) => _ = lines.insert(format!("{}{switches} {setup}", named(key, vertex))),
            None if memories.contains_key(fingerprint) => raw.push((fingerprint.to_owned(), vertex.split(':').skip(1).take(25).collect::<Vec<_>>().join(":") + &switches, setup.to_owned())),
            None => unknown += 1,
        }
    }
    // programs the title joins from several binaries
    let mut located: HashMap<String, String> = HashMap::new();
    for (fingerprint, (program, descriptors)) in &memories {
        if let Some(parts) = shaders::joined(program, descriptors, found) {
            located.insert(fingerprint.clone(), format!("j{}", parts.iter().map(|part| format!("{:016x}", part.key())).collect::<Vec<_>>().join("+")));
        }
    }
    // and those it uploads from its code or files with no DVLB around them:
    // where their words are, found once for all of them
    if located.len() < memories.len() {
        files(&mut |data, source| {
            for (fingerprint, (program, descriptors)) in &memories {
                if located.contains_key(fingerprint) {
                    continue;
                }
                let words = |at: usize, count: usize| (0..count).map(|k| u32_at(data, at + 4 * k)).collect::<Option<Vec<u32>>>();
                let head: Vec<u8> = program[..8].iter().flat_map(|word| word.to_le_bytes()).collect();
                let Some(code) = data.windows(32).position(|window| window == head.as_slice()) else { continue };
                let length = (0..4096).take_while(|&k| u32_at(data, code + 4 * k) == Some(program[k])).count();
                let head: Vec<u8> = descriptors[..4].iter().flat_map(|word| word.to_le_bytes()).collect();
                let Some(at) = data.windows(16).position(|window| window == head.as_slice()) else { continue };
                let count = (0..128).take_while(|&k| u32_at(data, at + 4 * k) == Some(descriptors[k])).count();
                let (Some(code_words), Some(descriptor_words)) = (words(code, length), words(at, count)) else { continue };
                let key = raw_key(&code_words, &descriptor_words);
                located.insert(fingerprint.clone(), format!("r{key:016x}@{}@{code:x}+{length:x}@{at:x}+{count:x}", source.replace('%', "%25").replace(' ', "%20")));
            }
        });
    }
    for (fingerprint, rest, setup) in raw {
        match located.get(&fingerprint) {
            Some(at) => _ = lines.insert(format!("{at}:{rest} {setup}")),
            None => unknown += 1,
        }
    }
    Ok((lines, unknown))
}

/// a key of a program's words and its descriptors, as Shbin::key makes.
pub(crate) fn raw_key(code: &[u32], descriptors: &[u32]) -> u64 {
    code.iter().chain(descriptors).flat_map(|word| word.to_le_bytes()).fold(0xCBF2_9CE4_8422_2325, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01B3))
}
