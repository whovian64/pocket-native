use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use recomp_abi::{folders::Folders, pieces};

use crate::build::Event;
use crate::codegen::bare::{self, Next, Work};
use crate::discover::Program;
use crate::rom::Title;

pub struct Options {
    pub jobs: usize,
    pub chunk: usize,
    pub piece: usize,
    /// the game's memory is wherever the engine has it, for a host whose low
    /// addresses are taken.
    pub far: bool,
}

impl Options {
    pub fn from_env() -> Options {
        let number = |name: &str, or: usize| std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(or);
        Options { jobs: number("RECOMP_JOBS", 1).max(1), chunk: number("RECOMP_CHUNK", 20_000), piece: number("RECOMP_PIECE", 2_500_000), far: number("RECOMP_FAR", 0) != 0 }
    }
}

macro_rules! sources {
    ($($file:literal)*) => {
        &[$(($file, include_str!($file)),)*]
    };
}

const SOURCES: &[(&str, &str)] = sources! {
    "codegen/a64.rs" "codegen/a64/direct.rs" "codegen/arm.rs" "codegen/bare.rs" "codegen/mod.rs" "codegen/thumb.rs"
    "codegen/vfp.rs" "codegen/words.rs" "discover.rs" "arm.rs" "thumb.rs" "image.rs" "cro.rs" "lib.rs"
    "../emit/src/lib.rs" "../abi/src/pieces.rs"
};

fn stamp(programs: &[(String, Program)], far: bool) -> u64 {
    let checks = SOURCES.iter().map(|(_, source)| source.as_bytes()).chain(programs.iter().flat_map(|(name, program)| [name.as_bytes(), &program.text.bytes]));
    let checks: Vec<u8> = checks.flat_map(|bytes| pieces::check(bytes).to_le_bytes()).chain([far as u8]).collect();
    pieces::check(&checks)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod host {
    extern "C" {
        fn getrusage(who: i32, usage: *mut i64) -> i32;
        fn setpriority(which: i32, who: u32, priority: i32) -> i32;
        fn syscall(number: i64, ...) -> i64;
        fn sync_file_range(file: i32, from: i64, count: i64, flags: u32) -> i32;
    }

    pub fn step_back() {
        const IOPRIO_SET: i64 = if cfg!(target_arch = "aarch64") { 30 } else { 251 };
        unsafe {
            setpriority(0, 0, 19);
            syscall(IOPRIO_SET, 1, 0, 3 << 13);
        }
    }

    const WAIT_WRITE_WAIT: u32 = 7;

    pub fn written(file: &std::fs::File, from: usize, length: usize) {
        use std::os::fd::AsRawFd;
        unsafe { sync_file_range(file.as_raw_fd(), from as i64, length as i64, WAIT_WRITE_WAIT) };
    }

    pub fn peak() -> i64 {
        let mut usage = [0i64; 18];
        unsafe { getrusage(0, usage.as_mut_ptr()) };
        usage[4]
    }
}

/// a PC has no game beside it to leave room for.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod host {
    pub fn step_back() {}

    pub fn written(_: &std::fs::File, _: usize, _: usize) {}

    pub fn peak() -> i64 {
        0
    }
}

const AT_ONCE: usize = 1 << 20;

fn put(bytes: &[u8], to: &Path) -> std::io::Result<()> {
    let mut name = to.as_os_str().to_owned();
    name.push(".new");
    let fresh = PathBuf::from(name);
    let mut file = std::fs::File::create(&fresh)?;
    for (n, part) in bytes.chunks(AT_ONCE).enumerate() {
        file.write_all(part)?;
        host::written(&file, n * AT_ONCE, part.len());
    }
    file.sync_data()?;
    std::fs::rename(&fresh, to)
}

const KINDS: [&str; 4] = ["analysis", "code", "pieces", "storage"];

#[derive(Default)]
struct Spent([std::sync::atomic::AtomicU64; KINDS.len()]);

impl Spent {
    fn on<T>(&self, kind: usize, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let done = work();
        self.0[kind].fetch_add(started.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        done
    }

    fn say(&self) -> String {
        let kinds = KINDS.iter().zip(&self.0).map(|(kind, spent)| format!("{kind} {:.2}", spent.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6));
        kinds.collect::<Vec<_>>().join(", ")
    }
}

fn made_of_it(library: &Path) -> Vec<u8> {
    std::fs::read(library.with_extension("code")).unwrap_or_default()
}

/// a game on the card with its update, its mods and the patches tested on it.
pub fn on_card(rom: &Path, update: Option<&Path>, folders: &Folders, titles: &Path, library: &Path, events: &(dyn Fn(Event) + Sync)) -> Result<Title, String> {
    let mut title = load(rom, update)?;
    let code = library.with_extension("code");
    match crate::build::code_mods(&mut title, folders, Some(titles), events)? {
        Some((_, patch)) if !patch.is_empty() => std::fs::write(&code, patch).map_err(|error| format!("{}, {error}", code.display()))?,
        _ => drop(std::fs::remove_file(&code)),
    }
    let jobs = std::thread::available_parallelism().map_or(1, |cores| cores.get() - 1).max(1);
    build(rom, update, library, &Options { jobs, ..Options::from_env() }, &|line| events(Event::Note(line)))?;
    Ok(title)
}

fn load(rom: &Path, update: Option<&Path>) -> Result<Title, String> {
    let mut title = Title::load(rom).map_err(|error| format!("could not load {}, {error}", rom.display()))?;
    if let Some(update) = update {
        title.with_update(update).map_err(|error| format!("could not take the update {}, {error}", update.display()))?;
    }
    Ok(title)
}

pub fn build(rom: &Path, update: Option<&Path>, library: &Path, options: &Options, say: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    while !build_with(&made_of_it(library), rom, update, library, options, say)? {
        say("the title starts with other code now: from the beginning".to_owned());
    }
    Ok(())
}

/// the same beside the running game, for one translator at a time: the next
/// waits for it and goes on with what it made.
#[cfg(unix)]
pub fn beside(rom: &Path, update: Option<&Path>, library: &Path, options: &Options, say: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let _held = library.parent().and_then(|folder| crate::update::held(folder, true).ok());
    build(rom, update, library, options, say)
}

fn build_with(patch: &[u8], rom: &Path, update: Option<&Path>, library: &Path, options: &Options, say: &(dyn Fn(String) + Sync)) -> Result<bool, String> {
    host::step_back();
    let start = Instant::now();
    let mut steps = Vec::new();
    let mut step = |name: &str| steps.push(format!("{name} {:.2}", start.elapsed().as_secs_f64()));
    let mut title = load(rom, update)?;
    if !patch.is_empty() {
        let mut code = title.code().map_err(|error| format!("could not read the code, {error}"))?;
        recomp_abi::mods::apply_ips(&mut code, patch).map_err(|error| format!("what is made of the code does not fit it, {error}"))?;
        title.patch_code(code);
    }
    step("read");
    let mut programs = crate::programs(&title).map_err(|error| format!("could not read the code, {error}"))?;
    programs.iter_mut().for_each(|(_, program)| program.far = options.far);
    let programs = programs;
    let hashes = crate::module_hashes(&title);
    let stamp = stamp(&programs, options.far);
    let whole = title.code().map_err(|error| format!("could not read the code, {error}"))?;
    let whole = pieces::check(&whole[..whole.len().min(title.exheader.text.size as usize)]);
    step("unpacked");
    let first = crate::build::hints(title.program_id());
    let bytes: usize = programs.iter().map(|(_, program)| program.text.bytes.len()).sum();
    let mut work = Work::new(&programs);
    let kept = pieces::keep(library, stamp).map_err(|error| format!("could not remove what an earlier run left, {error}"))?;
    kept.iter().for_each(|piece| work.had(piece));
    step("earlier pieces read");
    let spent = Spent::default();
    spent.0[0].store(start.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    say(format!("{} KiB of code after {:.2} s: {}; {} pieces are there", bytes >> 10, start.elapsed().as_secs_f64(), steps.join(", "), kept.len()));

    #[derive(Default)]
    struct Waiting {
        piece: bare::Piece,
        instructions: usize,
    }
    struct State<'a> {
        work: Work<'a>,
        waiting: Waiting,
        failed: Option<String>,
    }
    #[derive(Default)]
    struct Done {
        pieces: usize,
        instructions: usize,
        functions: usize,
        blocks: usize,
        bytes: usize,
        left: std::collections::BTreeMap<&'static str, usize>,
    }
    let state = Mutex::new(State { work, waiting: Waiting::default(), failed: None });
    let done = Mutex::new(Done { pieces: kept.len(), ..Done::default() });
    let hot = || -> Vec<u32> {
        let text = std::fs::read_to_string(library.with_extension("hot")).unwrap_or_default();
        text.lines().filter_map(|line| u32::from_str_radix(line, 16).ok()).chain(first.iter().copied()).collect()
    };
    let finish = |done: &mut Done, waiting: Waiting| -> Result<(), String> {
        let began = Instant::now();
        let functions = waiting.piece.taken.len();
        let blocks = waiting.piece.taken.iter().map(|(_, _, blocks)| blocks.len()).sum::<usize>();
        waiting.piece.left.iter().for_each(|(kind, count)| *done.left.entry(kind).or_default() += count);
        let file = spent.on(2, || waiting.piece.link(&programs, &hashes, stamp, whole).map(|contents| contents.to_bytes()))?;
        let linking = began.elapsed();
        spent.on(3, || put(&file, &pieces::path(library, done.pieces))).map_err(|error| format!("could not write {}, {error}", library.display()))?;
        done.pieces += 1;
        done.instructions += waiting.instructions;
        done.functions += functions;
        done.blocks += blocks;
        done.bytes += file.len();
        say(format!("piece {} with {} instructions after {:.2} s, joined in {:.3} s, written in {:.2} s; so far {}", done.pieces, done.instructions, start.elapsed().as_secs_f64(), linking.as_secs_f64(), (began.elapsed() - linking).as_secs_f64(), spent.say()));
        Ok(())
    };
    let translate = || -> Result<(), String> {
        loop {
            if made_of_it(library) != patch {
                return Ok(());
            }
            let wanted = hot();
            let (chunk, urgent) = {
                let mut state = state.lock().unwrap();
                if state.failed.is_some() {
                    return Ok(());
                }
                match spent.on(0, || state.work.next(&wanted, options.chunk)) {
                    Next::Hot(chunk) => (chunk, true),
                    Next::Translate(chunk) => (chunk, false),
                    Next::Looking => continue,
                    Next::Done => return Ok(()),
                }
            };
            let piece = spent.on(1, || bare::write(&programs[chunk.unit].1, &chunk))?;
            let ready = {
                let mut state = state.lock().unwrap();
                piece.goes_to(&mut state.work);
                let waiting = &mut state.waiting;
                waiting.piece.add(piece);
                waiting.instructions += chunk.instructions;
                (urgent && options.piece < usize::MAX || waiting.instructions >= options.piece).then(|| std::mem::take(waiting))
            };
            if let Some(waiting) = ready {
                finish(&mut done.lock().unwrap(), waiting)?;
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..options.jobs {
            let (translate, state) = (&translate, &state);
            scope.spawn(move || {
                if let Err(error) = translate() {
                    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).failed.get_or_insert(error);
                }
            });
        }
    });
    translate()?;
    let State { waiting, failed, work } = state.into_inner().unwrap();
    if let Some(error) = failed {
        return Err(error);
    }
    if made_of_it(library) != patch {
        return Ok(false);
    }
    let mut done = done.into_inner().unwrap();
    if done.pieces == 0 || !waiting.piece.taken.is_empty() {
        finish(&mut done, waiting)?;
    }
    let mark = pieces::whole(library);
    std::fs::write(&mark, pieces::whole_text(stamp, done.pieces)).map_err(|error| format!("{}, {error}", mark.display()))?;
    let mut left: Vec<_> = std::mem::take(&mut done.left).into_iter().collect();
    left.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    let kinds: Vec<_> = left.iter().map(|(kind, count)| format!("{count} {kind}")).collect();
    say(format!("{} instructions are the interpreter's: {}", left.iter().map(|(_, count)| count).sum::<usize>(), kinds.join(", ")));
    say(format!(
        "{} instructions in {} functions, {} blocks, {} pieces, {} KiB, {:.2} s, peak {} MiB, {} jobs",
        work.found,
        done.functions,
        done.blocks,
        done.pieces,
        done.bytes >> 10,
        start.elapsed().as_secs_f64(),
        host::peak() >> 10,
        options.jobs
    ));
    Ok(made_of_it(library) == patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn below(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                below(&path, found);
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                found.push(path);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn one_translator_at_a_time_works_beside_a_game() {
        let dir = std::env::temp_dir().join(format!("bare-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = crate::update::held(&dir, true).unwrap();
        let (rom, library) = (dir.join("none.3ds"), dir.join("title.so"));
        let next = std::thread::spawn(move || beside(&rom, None, &library, &Options::from_env(), &|_| ()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!next.is_finished());
        drop(held);
        assert!(next.join().unwrap().unwrap_err().starts_with("could not load"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_file_of_the_translator_s_is_in_the_stamp() {
        let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![own.join("../emit/src/lib.rs"), own.join("../abi/src/pieces.rs"), own.join("lib.rs"), own.join("cro.rs")];
        below(&own.join("codegen"), &mut files);
        let missing: Vec<_> = files.iter().map(|file| file.strip_prefix(&own).unwrap().to_str().unwrap()).filter(|file| !SOURCES.iter().any(|(name, _)| name == file)).collect();
        assert!(missing.is_empty(), "not in SOURCES: {missing:?}");
    }
}
