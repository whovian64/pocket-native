//! recompiling a title from end to end, writing the C, compiling it and
//! installing the library, for the command line and for programs that run
//! it themselves and follow it through its events.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::discover::{self, Analysis, Mode, Program, Source};
use crate::overrides::{self, Override};
use crate::parts::{self, Parts};
use crate::rom::Title;
use crate::{abi, codegen, compile};

/// what happens along the way.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// the C is written.
    Generated { files: usize, bytes: usize, overrides: usize },
    /// something worth knowing that does not stop it.
    Note(String),
    Compiled { done: usize, total: usize },
    /// the library is linked.
    Built { library: PathBuf, took: Duration },
    Installed(PathBuf),
}

/// what a build is to do.
#[derive(Default)]
pub struct Options<'a> {
    /// where to work, the cache when none, and then the library gets
    /// installed where hosts find it.
    pub dir: Option<&'a Path>,
    /// C files of functions written by hand, see docs/overrides.md.
    pub overrides: Option<&'a Path>,
    /// the folder of the games, whose code mods and code cheats on for
    /// the title go into the code.
    pub mods: Option<&'a abi::folders::Folders>,
    /// the kit's titles, whose tested patches go into the code too.
    pub titles: Option<&'a Path>,
    /// set from elsewhere to stop it.
    pub cancel: Option<&'a AtomicBool>,
    /// the game's update, decrypted, whose code it builds.
    pub update: Option<&'a Path>,
}

/// the title's code written as C.
pub struct Generated {
    pub title: Title,
    pub dir: PathBuf,
    /// the files to compile, names inside dir.
    pub sources: Vec<String>,
    /// what each function and file in them was made from.
    pub parts: Parts,
    /// how many functions are in the files, and the share of the whole
    /// compile they and the files take.
    pub changed: (usize, f64),
    /// the most branches in one of them the C compiler gets, whose memory
    /// goes by their square.
    pub branches: usize,
}

/// writes the title at rom as C in the dir pick chooses, the overrides with
/// it, and the code with the game's code mods in the folder mods.
pub fn generate(
    rom: &Path,
    pick: impl FnOnce(&Title) -> PathBuf,
    overrides: Option<&Path>,
    mods: Option<&abi::folders::Folders>,
    titles: Option<&Path>,
    update: Option<&Path>,
    events: &(dyn Fn(Event) + Sync),
) -> Result<Generated, String> {
    generate_since(rom, pick, overrides, mods, titles, update, None, events)
}

/// generate, with only what isn't in the parts of a library built before,
/// for its objects to be linked with.
#[allow(clippy::too_many_arguments)]
pub fn generate_since(
    rom: &Path,
    pick: impl FnOnce(&Title) -> PathBuf,
    overrides: Option<&Path>,
    mods: Option<&abi::folders::Folders>,
    titles: Option<&Path>,
    update: Option<&Path>,
    since: Option<&Parts>,
    events: &(dyn Fn(Event) + Sync),
) -> Result<Generated, String> {
    let mut title = Title::load(rom).map_err(|error| format!("could not load {}, {error}", rom.display()))?;
    if let Some(update) = update {
        title.with_update(update).map_err(|error| format!("could not take the update {}, {error}", update.display()))?;
    }
    let patch = match mods {
        Some(folders) => code_mods(&mut title, folders, titles, events)?,
        None => None,
    };
    let mut programs = crate::programs(&title).map_err(|error| format!("could not read the code, {error}"))?;
    let dir = pick(&title);
    let mut files = match overrides {
        Some(path) => overrides::load(path)?,
        None => Vec::new(),
    };
    files.extend(overrides::builtins(&programs, &files)?);
    let replaced: Vec<Override> = files.iter().flat_map(|file| file.overrides.iter().cloned()).collect();
    // whatever an override replaces has to be generated too, for it to call
    for item in &replaced {
        let name = item.module.as_deref().unwrap_or("executable");
        let Some((_, program)) = programs.iter_mut().find(|(program, _)| program == name) else {
            return Err(format!("the title has no module called {name}"));
        };
        program.seeds.insert(0, (item.address, Source::Override));
    }

    let mut analyses: Vec<Analysis> = programs.iter().map(|(_, program)| discover::analyze(program)).collect();
    let (labels, functions) = apply_hints(&hints(title.program_id()), &mut programs, &mut analyses);
    if labels + functions > 0 {
        events(Event::Note(format!(
            "of the places Zakuro interpreted, {labels} become ways into functions and {functions} start new ones"
        )));
    }
    for item in &replaced {
        let index = programs.iter().position(|(name, _)| Some(name.as_str()) == item.module.as_deref()).unwrap_or(0);
        let thumb = item.address & 1 != 0;
        let found = analyses[index]
            .functions
            .values()
            .any(|f| (f.mode == Mode::Thumb) == thumb && f.labels.contains(&(item.address & !1)));
        if !found {
            events(Event::Note(format!(
                "no code at 0x{:08X} for {} to replace, so it cannot call the original",
                item.address, item.name
            )));
        }
    }
    let units: Vec<codegen::Unit> = programs
        .iter()
        .zip(&analyses)
        .enumerate()
        .map(|(i, ((name, program), analysis))| codegen::Unit { module: (i > 0).then_some(name.as_str()), program, analysis })
        .collect();
    let flags = compile::flags();
    let (header, assembly) = (parts::Header::new(&format!("{flags};\n{}\n{}", abi::HEADER, codegen::around())), parts::hash(format!("{flags}{}", codegen::a64::around()).as_bytes()));
    let mut made = Parts::default();
    // assembling takes a twentieth of the time a byte that compiling does
    let (mut functions, mut cost, mut whole_cost, mut branches) = (0, 0, 0, 0);
    let mut keep = |name: &str, text: &str| {
        let assembled = codegen::a64::named(name);
        let hash = if assembled { parts::hash(text.as_bytes()) ^ assembly } else { header.hash(text) };
        let changed = since.is_none_or(|parts| parts.functions.get(name) != Some(&hash));
        made.functions.insert(name.to_owned(), hash);
        let took = if assembled { text.len() / 20 } else { text.len() };
        whole_cost += took;
        if changed {
            functions += 1;
            cost += took;
            if !assembled {
                branches = branches.max(text.matches("goto ").count());
            }
        }
        changed
    };
    let mut generated = codegen::generate_some(&units, &replaced, codegen::a64_wanted(), &mut keep);
    // an engine from before code mods would run the code on the game's own
    if patch.is_some() {
        for (_, source) in generated.iter_mut() {
            *source = source.replace("recomp_abi = RECOMP_ABI;", &format!("recomp_abi = {};", abi::ABI_MODS));
        }
    }

    let write = |path: &Path, contents: &[u8]| {
        std::fs::write(path, contents).map_err(|error| format!("could not write {}, {error}", path.display()))
    };
    let folder = if files.is_empty() { dir.clone() } else { dir.join("hand") };
    std::fs::create_dir_all(&folder).map_err(|error| format!("could not create {}, {error}", folder.display()))?;
    for (name, contents) in &generated {
        write(&dir.join(name), contents.as_bytes())?;
    }
    // the code files an earlier build wrote past this one's, and objects of
    // them, which would only take room
    let fresh: std::collections::BTreeSet<&str> = generated.iter().map(|(name, _)| name.as_str()).collect();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let stem = file.strip_suffix(".o").or_else(|| file.strip_suffix(".c")).or_else(|| file.strip_suffix(".S")).or_else(|| file.strip_suffix(".key")).unwrap_or("");
        let ours = (stem.starts_with("code") || stem.starts_with("a64_")) && stem.len() > 4 && stem[4..].bytes().all(|b| b.is_ascii_digit() || b == b'_');
        if ours && !fresh.contains(format!("{stem}.c").as_str()) && !fresh.contains(format!("{stem}.S").as_str()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let mut sources: Vec<String> = generated.iter().map(|(name, _)| name.clone()).filter(|name| name.ends_with(".c") || name.ends_with(".S")).collect();
    for file in &files {
        let name = format!("hand/{}", file.path.file_name().unwrap_or_default().to_string_lossy());
        write(&dir.join(&name), file.source.as_bytes())?;
        sources.push(name);
    }
    // each module with the hash of what it was translated from, for the
    // engine to place its code only over that one
    write(&dir.join("modules.c"), abi::mods::modules_source(&crate::module_hashes(&title)).as_bytes())?;
    sources.push("modules.c".to_owned());
    match &patch {
        Some((stamp, patch)) => {
            write(&dir.join("mods.c"), abi::mods::source(*stamp, patch).as_bytes())?;
            sources.push("mods.c".to_owned());
        }
        None => {
            let _ = std::fs::remove_file(dir.join("mods.c"));
        }
    }
    let bytes = generated.iter().map(|(_, contents)| contents.len()).sum();
    events(Event::Generated { files: generated.len(), bytes, overrides: replaced.len() });
    // the files compiled whole, an override with overrides.h where it calls
    // what it replaces
    let given = generated.iter().find(|(name, _)| name == "overrides.h").map_or("", |(_, contents)| contents.as_str());
    for source in sources.iter().filter(|source| parts::whole(source)) {
        let text = std::fs::read_to_string(dir.join(source)).map_err(|error| format!("could not read {source}, {error}"))?;
        let calls = source.starts_with("hand/") && (text.contains("ORIGINAL") || text.contains("original_"));
        made.files.insert(source.clone(), header.hash(&if calls { text + given } else { text }));
    }
    if let Some(since) = since {
        sources.retain(|source| !parts::whole(source) || since.files.get(source) != made.files.get(source));
        // and the code files nothing went into
        if functions == 0 {
            sources.retain(|source| parts::whole(source));
        }
    }
    made.write_made(&dir)?;
    Ok(Generated { title, dir, sources, parts: made, changed: (functions, cost as f64 / whole_cost.max(1) as f64), branches })
}

/// puts the game's code mods and code cheats on into the title's code,
/// giving their stamp and the patch of what they changed, none when there
/// are none.
pub fn code_mods(title: &mut Title, folders: &abi::folders::Folders, titles: Option<&Path>, events: &(dyn Fn(Event) + Sync)) -> Result<Option<(u64, Vec<u8>)>, String> {
    let text = title.exheader.text;
    let text = text.address..text.address + text.num_pages * 0x1000;
    let original = title.code().map_err(|error| format!("could not read the code, {error}"))?;
    let mut tested = titles.map_or_else(Vec::new, abi::found::shipped);
    tested.retain(|(_, patch)| abi::found::tested(patch, &original));
    let mut mods = abi::mods::CodeMods::find(folders, title.program_id(), &text, &original, &tested)?;
    for name in &mods.lost {
        events(Event::Note(format!("{name} doesn't fit this version of the game, it is built without it")));
    }
    if mods.is_empty() {
        return Ok(None);
    }
    let mut code = original.clone();
    for line in mods.apply(&mut code, &text) {
        events(Event::Note(format!("{line}. The game is built without it; if that's wrong, report it with this line.")));
    }
    let names: Vec<&str> = mods.patches.iter().map(|(name, _)| name.as_str()).chain(mods.cheats.iter().map(|(name, _)| name.as_str())).collect();
    if !names.is_empty() {
        events(Event::Note(format!("with the code mods and code cheats on: {}", names.join(", "))));
    }
    // the mods' modules, by the name each gives itself
    let mut modules = Vec::new();
    for (file, bytes) in &mods.modules {
        match crate::cro::parse(bytes).filter(|module| !module.name.is_empty() && module.name.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')) {
            Some(module) => {
                modules.push(module.name);
                title.mod_modules.push(bytes.clone());
            }
            None => events(Event::Note(format!("the mods' {file}.cro isn't a module this can read, it runs in the interpreter"))),
        }
    }
    if !modules.is_empty() {
        events(Event::Note(format!("with the mods' modules: {}", modules.join(", "))));
    }
    let patch = abi::mods::diff(&original, &code);
    title.patch_code(code);
    Ok(Some((mods.stamp(), patch)))
}

/// recompiles the title at rom into a library and returns where it ended
/// up, installed when the options name no dir.
pub fn build(rom: &Path, options: &Options, events: &(dyn Fn(Event) + Sync)) -> Result<PathBuf, String> {
    compile::check()?;
    let stopped = || options.cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed));
    let pick = |title: &Title| options.dir.map(Path::to_owned).unwrap_or_else(|| cache_dir(title.program_id()));
    let generated = generate(rom, pick, options.overrides, options.mods, options.titles, options.update, events)?;
    if stopped() {
        return Err("stopped".to_owned());
    }
    let program_id = generated.title.program_id();
    let library = generated.dir.join(abi::library_name(program_id));
    let start = Instant::now();
    let progress = |done, total| {
        events(Event::Compiled { done, total });
        !stopped()
    };
    events(Event::Note(format!("compiling {} files, {} at a time, the longest part", generated.sources.len(), compile::jobs())));
    compile::compile(&generated.dir, &generated.sources, &library, &progress, &|text| events(Event::Note(text)))?;
    events(Event::Built { library: library.clone(), took: start.elapsed() });
    if let Some(parts) = generated.title.mii_parts() {
        std::fs::write(generated.dir.join("CFL_Res.dat"), parts).map_err(|error| format!("could not write the Mii parts, {error}"))?;
        events(Event::Note("the game carries the console's Mii parts, kept for Mii heads (experimental)".to_owned()));
    }
    if options.dir.is_some() {
        return Ok(library);
    }
    let installed = install(&library, program_id)?;
    events(Event::Installed(installed.clone()));
    Ok(installed)
}

/// takes in where the emulator had to interpret the title's last library,
/// which only ever ran code. a place inside a function found already
/// becomes a way into it, and the rest start functions, found by analyzing
/// the executable again. says how many of each.
pub fn apply_hints(hints: &[u32], programs: &mut [(String, Program)], analyses: &mut [Analysis]) -> (usize, usize) {
    let Some(index) = programs.iter().position(|(name, _)| name == "executable") else { return (0, 0) };
    let program = &mut programs[index].1;
    let text = program.text.base..program.text.end();
    let hinted: Vec<u32> = hints.iter().copied().filter(|&address| text.contains(&(address & !1))).collect();
    if hinted.is_empty() {
        return (0, 0);
    }
    let owners = |analysis: &Analysis| {
        let mut owners = std::collections::HashMap::new();
        for (&entry, function) in &analysis.functions {
            let thumb = (function.mode == Mode::Thumb) as u32;
            for &address in &function.instructions {
                owners.entry(address | thumb).or_insert(entry);
            }
        }
        owners
    };
    let outside: Vec<u32> = {
        let owners = owners(&analyses[index]);
        hinted.iter().copied().filter(|address| !owners.contains_key(address)).collect()
    };
    if !outside.is_empty() {
        program.seeds.extend(outside.iter().map(|&address| (address, Source::Hint)));
        analyses[index] = discover::analyze(program);
    }
    let owners = owners(&analyses[index]);
    // the instruction after a way in is where the interpreter got to when a
    // block was more than the budget left, no code missing there: engines
    // before 0.7.0 wrote those down too, and each build took them in and
    // split its blocks further
    let hinted_at: std::collections::HashSet<u32> = hinted.iter().map(|address| address & !1).collect();
    let stepped = |address: u32, entry: u32, function: &discover::Function| {
        let (at, thumb) = (address & !1, function.mode == Mode::Thumb);
        [2, 4].into_iter().filter(|&back| thumb || back == 4).any(|back| {
            let before = at.wrapping_sub(back);
            let size = if thumb { program.text.read16(before).map(|half| crate::thumb::decode(half, program.text.read16(before + 2), before).1) } else { Some(4) };
            size == Some(back) && owners.get(&(before | thumb as u32)) == Some(&entry) && (function.labels.contains(&before) || hinted_at.contains(&before))
        })
    };
    let mut labels = 0;
    for address in hinted.iter().filter(|address| !outside.contains(address)) {
        let Some(&entry) = owners.get(address) else { continue };
        if analyses[index].functions.get(&entry).is_some_and(|function| stepped(*address, entry, function)) {
            continue;
        }
        if let Some(function) = analyses[index].functions.get_mut(&entry) {
            labels += function.labels.insert(address & !1) as usize;
        }
    }
    (labels, outside.len())
}

/// the addresses Zakuro wrote down next to a title's library, those it ran
/// in its interpreter for want of code, odd for Thumb.
/// RECOMP_HINTS names another file of them, as the kit gives the handheld's.
pub fn hints(program_id: u64) -> Vec<u32> {
    let path = match std::env::var_os("RECOMP_HINTS") {
        Some(path) => PathBuf::from(path),
        None => match abi::library_dir() {
            Some(dir) => dir.join(abi::library_name(program_id)).with_extension("hints"),
            None => return Vec::new(),
        },
    };
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| u32::from_str_radix(line.trim_start_matches("0x"), 16).ok())
        .collect()
}

/// where build works on a title whose library it installs.
pub fn cache_dir(program_id: u64) -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|home| home.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|home| home.join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("3dsrecomp").join(format!("{program_id:016X}"))
}

/// copies the library to where hosts look for it, under another name first
/// so that a host running the old one keeps it.
pub fn install(library: &Path, program_id: u64) -> Result<PathBuf, String> {
    let dir = abi::library_dir().ok_or("there is no place to install the library")?;
    let target = dir.join(abi::library_name(program_id));
    let partial = target.with_extension(format!("{}.new", std::env::consts::DLL_EXTENSION));
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::copy(library, &partial))
        .and_then(|_| std::fs::rename(&partial, &target))
        .map_err(|error| format!("could not install {}, {error}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a bare executable partition whose code is words at 0x00100000, in a
    /// page of its own.
    fn cxi(words: &[u32]) -> Vec<u8> {
        let mut image = vec![0u8; 0x1C00];
        let put = |image: &mut Vec<u8>, at: usize, value: u32| image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        image[0x100..0x104].copy_from_slice(b"NCCH");
        put(&mut image, 0x104, 0xE);
        image[0x118..0x120].copy_from_slice(&0x0004_0000_0005_5D00u64.to_le_bytes());
        image[0x18F] = 0x04 | 0x02;
        put(&mut image, 0x1A0, 5);
        put(&mut image, 0x1A4, 9);
        for (at, value) in [(0x210, 0x0010_0000), (0x214, 1), (0x218, 0x1000), (0x220, 0x0010_1000), (0x230, 0x0010_1000)] {
            put(&mut image, at, value);
        }
        image[0xA00..0xA05].copy_from_slice(b".code");
        put(&mut image, 0xA0C, 0x1000);
        for (i, &word) in words.iter().enumerate() {
            put(&mut image, 0xC00 + i * 4, word);
        }
        image
    }

    /// a hint one instruction past a way in, or past another such hint, is
    /// where the interpreter stepped for want of budget, not missing code.
    #[test]
    fn hints_past_ways_in_are_not_taken() {
        let dir = std::env::temp_dir().join(format!("recomp-build-hints-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rom = dir.join("game.cxi");
        // cmp; addeq; add; mov; mov; bx lr
        std::fs::write(&rom, cxi(&[0xE350_0000, 0x0280_0001, 0xE281_1001, 0xE3A0_2000, 0xE3A0_3000, 0xE12F_FF1E])).unwrap();
        let title = Title::load(&rom).unwrap();
        let mut programs = crate::programs(&title).unwrap();
        let mut analyses: Vec<Analysis> = programs.iter().map(|(_, program)| discover::analyze(program)).collect();
        assert_eq!(apply_hints(&[0x0010_0004, 0x0010_0008, 0x0010_0010], &mut programs, &mut analyses), (1, 0));
        let labels = &analyses[0].functions[&0x0010_0000].labels;
        assert!(labels.contains(&0x0010_0010) && !labels.contains(&0x0010_0004) && !labels.contains(&0x0010_0008));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the game's code mods on go into the code that is translated, and the
    /// patch of them into the library's sources.
    #[test]
    fn code_mods_are_translated_and_carried() {
        let dir = std::env::temp_dir().join(format!("recomp-build-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = abi::folders::Folders::new(dir.join("Pocket Native"));
        std::fs::create_dir_all(folder.mods("0004000000055D00").join("one")).unwrap();
        std::fs::create_dir_all(folder.cheats_folder()).unwrap();
        let rom = dir.join("game.cxi");
        // mov r0, #0; bx lr, which the mod makes mov r0, #7 and the cheat
        // mov r1, #9 after it
        std::fs::write(&rom, cxi(&[0xE3A0_0000, 0xE12F_FF1E])).unwrap();
        std::fs::write(folder.mods("0004000000055D00").join("one").join("code.ips"), b"PATCH\x00\x00\x00\x00\x04\x07\x00\xA0\xE3EOF").unwrap();
        std::fs::write(folder.cheats("0004000000055D00"), "[Code]\n*citra_enabled\n00100004 E3A01009\n00100008 E12FFF1E\n").unwrap();
        let events = |_| {};
        let generated = generate(&rom, |_| dir.join("c"), None, Some(&folder), None, None, &events).unwrap();
        assert!(generated.sources.contains(&"mods.c".to_owned()));
        let code = generated.title.code().unwrap();
        assert_eq!(code[..12], [0x07, 0x00, 0xA0, 0xE3, 0x09, 0x10, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]);
        let c: String = generated.sources.iter().filter(|name| name.starts_with("code")).map(|name| std::fs::read_to_string(dir.join("c").join(name)).unwrap()).collect();
        assert!(c.contains("E3A00007") && c.contains("E3A01009"), "{c}");
        let mods = std::fs::read_to_string(dir.join("c").join("mods.c")).unwrap();
        let text = 0x0010_0000..0x0010_1000;
        let stamp = abi::mods::CodeMods::find(&folder, 0x0004_0000_0005_5D00, &text, &[], &[]).unwrap().stamp();
        assert!(mods.contains(&format!("0x{stamp:016X}ull")));
        // a patch tested on the game goes in too, until the player's
        // file has a word on it
        let titles = dir.join("titles");
        std::fs::create_dir_all(&titles).unwrap();
        let anchor = 0xE3A0_0000u64;
        std::fs::write(titles.join("patches.txt"), format!("Tested = 1:{anchor:x} +0:E3A00000:E3A00005 on:1:{anchor:x}\nOther = 1:{anchor:x} +0:E3A00000:E3A00006\n")).unwrap();
        std::fs::write(folder.mods("0004000000055D00").join("one").join("off"), b"").unwrap();
        let first = |titles: Option<&Path>| generate(&rom, |_| dir.join("c"), None, Some(&folder), titles, None, &events).unwrap().title.code().unwrap()[0];
        assert_eq!((first(Some(&titles)), first(None)), (5, 0));
        std::fs::write(folder.cheats("0004000000055D00"), "[Tested]\n00100000 E3A00005\n").unwrap();
        assert_eq!(first(Some(&titles)), 0);
        // and with none on, none
        std::fs::write(folder.mods("0004000000055D00").join("one").join("off"), b"").unwrap();
        std::fs::remove_file(folder.cheats("0004000000055D00")).unwrap();
        let generated = generate(&rom, |_| dir.join("c"), None, Some(&folder), None, None, &events).unwrap();
        assert!(!generated.sources.contains(&"mods.c".to_owned()) && !dir.join("c").join("mods.c").exists());
        assert_eq!(generated.title.code().unwrap()[..4], [0x00, 0x00, 0xA0, 0xE3]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
