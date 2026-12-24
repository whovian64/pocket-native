//! the kit's scripts run from the window: a build, a rebuild of every game,
//! an update, their lines read as they come for the progress they tell.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Build,
    Rebuild,
    Update,
}

/// where a game is in its build.
#[derive(Clone, PartialEq)]
pub enum Stage {
    Waiting,
    Unpacking,
    Tools,
    Recompiling(u32, u32),
    Packing,
    Done,
}

pub struct GameProgress {
    pub id: String,
    pub name: String,
    pub stage: Stage,
}

pub struct Job {
    pub kind: Kind,
    child: Child,
    /// the kit and the build folder, for a cancel to put back what the
    /// script moved aside.
    #[cfg(windows)]
    places: (PathBuf, PathBuf),
    lines: Receiver<String>,
    pub log: Vec<String>,
    /// the log as it comes, in the build folder, which a crash of the PC
    /// leaves what was said up to it in.
    file: Option<std::fs::File>,
    pub games: Vec<GameProgress>,
    /// how many games the job was given, when it knows.
    pub expected: usize,
    /// the exit, Some(true) when it went through.
    pub finished: Option<bool>,
    started: std::time::Instant,
    /// how long it took, once it is done.
    took: Option<std::time::Duration>,
}

/// the kit's folder: the one the program sits in, or above it, with the
/// scripts in it. An AppImage runs from a mount of its own, the file it
/// came in sits in the kit. With no kit around, the one the program carries.
pub fn kit_root() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("POCKET_NATIVE_KIT") {
        return Ok(dir.into());
    }
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok());
    let found = exe.as_deref().and_then(Path::parent).and_then(|dir| dir.ancestors().find(|dir| dir.join("scripts").join("build.sh").is_file()).map(Path::to_path_buf));
    match found {
        Some(dir) => Ok(dir),
        None if PACK.is_empty() => Ok(std::env::current_dir().unwrap_or_default()),
        None => unpack().map_err(|error| format!("Could not unpack the kit this program carries: {error}")),
    }
}

/// the kit packed into the program by kit/build-release.sh, deflated: each file's
/// path length, path, mode and size, then its bytes.
static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kit.pack"));

/// the kit the program carries, in the user's data folder, unpacked again
/// when the program carries another. Its games go to a Pocket Native folder
/// in the user's own, where the kit didn't say otherwise before.
fn unpack() -> std::io::Result<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).ok_or_else(|| std::io::Error::other(format!("{name} isn't set")));
    let (data, home) = if cfg!(windows) { (var("LOCALAPPDATA")?.join("Pocket Native"), var("USERPROFILE")?) } else { (var("XDG_DATA_HOME").or_else(|_| var("HOME").map(|home| home.join(".local/share")))?.join("pocket-native"), var("HOME")?) };
    let kit = data.join("kit");
    let stamp = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        PACK.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    };
    if std::fs::read_to_string(kit.join(".pack")).is_ok_and(|had| had == stamp) {
        return Ok(kit);
    }
    let pack = miniz_oxide::inflate::decompress_to_vec_zlib(PACK).map_err(|_| std::io::Error::other("the pack doesn't inflate"))?;
    unpack_into(&pack, &kit)?;
    if !kit.join("kit.txt").exists() {
        std::fs::write(kit.join("kit.txt"), format!("out={}\n", home.join("Pocket Native").display()))?;
    }
    std::fs::write(kit.join(".pack"), stamp)?;
    Ok(kit)
}

/// what was there goes in .old, as scripts/update.sh does: a file gone since
/// would stay in use
fn unpack_into(mut pack: &[u8], kit: &Path) -> std::io::Result<()> {
    fn take<'a>(pack: &mut &'a [u8], n: usize) -> std::io::Result<&'a [u8]> {
        let (taken, rest) = pack.split_at_checked(n).ok_or_else(|| std::io::Error::other("the pack is cut short"))?;
        *pack = rest;
        Ok(taken)
    }
    let old = kit.join(".old");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(&old)?;
    let mut tops = std::collections::HashSet::new();
    while !pack.is_empty() {
        let len = u32::from_le_bytes(take(&mut pack, 4)?.try_into().unwrap()) as usize;
        let name = String::from_utf8_lossy(take(&mut pack, len)?).into_owned();
        let mode = u32::from_le_bytes(take(&mut pack, 4)?.try_into().unwrap());
        let size = u64::from_le_bytes(take(&mut pack, 8)?.try_into().unwrap()) as usize;
        let top = name.split('/').next().unwrap_or_default().to_owned();
        if !tops.contains(&top) {
            let _ = std::fs::rename(kit.join(&top), old.join(&top));
            tops.insert(top);
        }
        let path = name.split('/').fold(kit.to_path_buf(), |path, part| path.join(part));
        std::fs::create_dir_all(path.parent().unwrap_or(kit))?;
        std::fs::write(&path, take(&mut pack, size)?)?;
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        #[cfg(not(unix))]
        let _ = mode;
    }
    Ok(())
}

/// the script for a job on this system, and its arguments.
fn command(kit: &Path, kind: Kind, out: &Path, keys: Option<&Path>, precache: bool, game_only: bool, compile: bool, roms: &[PathBuf]) -> Command {
    let script = match kind {
        Kind::Build => "build",
        Kind::Rebuild => "batch-rebuild",
        Kind::Update => "update",
    };
    let mut command;
    if cfg!(windows) {
        command = Command::new("powershell");
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(kit.join("scripts").join(format!("{script}.ps1"))).arg("-Out").arg(out);
        if let Some(keys) = keys.filter(|_| kind == Kind::Build) {
            command.arg("-Keys").arg(keys);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // no console window over the kit's
            command.creation_flags(0x0800_0000);
        }
    } else {
        command = Command::new("bash");
        command.arg(kit.join("scripts").join(format!("{script}.sh"))).arg("--out").arg(out);
        if let Some(keys) = keys.filter(|_| kind == Kind::Build) {
            command.arg("--keys").arg(keys);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // its own group, which a cancel stops whole, the container's
            // client with it
            command.process_group(0);
        }
    }
    if kind == Kind::Build {
        command.args(roms);
    }
    command.env("PN_PRECACHE", if precache { "1" } else { "0" });
    if game_only {
        command.env("PN_GAME_ONLY", "1");
    } else {
        command.env_remove("PN_GAME_ONLY");
    }
    if compile {
        command.env("PN_COMPILE", "1");
    } else {
        command.env_remove("PN_COMPILE");
    }
    command.current_dir(kit).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

impl Job {
    pub fn start(kit: &Path, kind: Kind, out: &Path, keys: Option<&Path>, precache: bool, game_only: bool, compile: bool, roms: &[PathBuf], extras: Option<&Path>) -> std::io::Result<Job> {
        let mut command = command(kit, kind, out, keys, precache, game_only, compile, roms);
        match extras.filter(|_| kind == Kind::Build) {
            Some(file) => command.env("PN_EXTRAS", file),
            None => command.env_remove("PN_EXTRAS"),
        };
        let mut child = command.spawn()?;
        let (send, lines) = channel();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
            let send = send.clone();
            std::thread::spawn(move || {
                // progress lines end in a carriage return to be redrawn in
                // place, each one is a line here
                let mut reader = BufReader::new(stream);
                let mut buffer = Vec::new();
                while reader.read_until(b'\n', &mut buffer).is_ok_and(|n| n > 0) {
                    for part in String::from_utf8_lossy(&buffer).split('\r') {
                        let line = part.trim_end().to_owned();
                        if !line.is_empty() && send.send(line).is_err() {
                            return;
                        }
                    }
                    buffer.clear();
                }
            });
        }
        Ok(Job {
            kind,
            child,
            #[cfg(windows)]
            places: (kit.to_path_buf(), out.to_path_buf()),
            lines,
            log: Vec::new(),
            file: std::fs::File::create(out.join("pocket-native-kit-log.txt")).ok(),
            games: Vec::new(),
            expected: if kind == Kind::Build { roms.len() } else { 0 },
            finished: None,
            started: std::time::Instant::now(),
            took: None,
        })
    }

    /// how long it is at it, or took: "45 s", "12 min", "1 h 5 min".
    pub fn time(&self) -> String {
        time_text(self.took.unwrap_or_else(|| self.started.elapsed()).as_secs())
    }

    /// takes in what the script said since, true when something changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(line) = self.lines.try_recv() {
            self.read(&line);
            if let Some(file) = &mut self.file {
                let _ = writeln!(file, "{line}");
            }
            self.log.push(line);
            changed = true;
        }
        if self.log.len() > 4000 {
            self.log.drain(..self.log.len() - 4000);
        }
        if self.finished.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.finished = Some(status.success());
                self.took = Some(self.started.elapsed());
                if status.success() {
                    for game in &mut self.games {
                        game.stage = Stage::Done;
                    }
                }
                changed = true;
            }
        }
        changed
    }

    fn read(&mut self, line: &str) {
        if let Some(rest) = line.strip_prefix("== ") {
            let (first, name) = rest.split_once(' ').unwrap_or((rest, ""));
            if first.len() == 16 && first.chars().all(|c| c.is_ascii_hexdigit()) {
                if let Some(last) = self.games.last_mut() {
                    last.stage = Stage::Done;
                }
                self.games.push(GameProgress { id: first.to_owned(), name: name.to_owned(), stage: Stage::Waiting });
                return;
            }
            let stage = if rest.starts_with("decompressing") || rest.starts_with("decrypting") {
                Some(Stage::Unpacking)
            } else if rest.starts_with("building the recompiler") {
                Some(Stage::Tools)
            } else if rest.starts_with("recompiling") {
                Some(Stage::Recompiling(0, 0))
            } else if rest.starts_with("putting Pocket Native together") || rest.starts_with("finding the game's shaders") {
                Some(Stage::Packing)
            } else if rest.starts_with("done") {
                Some(Stage::Done)
            } else {
                None
            };
            if let (Some(stage), Some(game)) = (stage, self.games.last_mut()) {
                game.stage = stage;
            }
        } else if let Some(rest) = line.strip_prefix("compiled ") {
            let numbers: Vec<u32> = rest.split(" of ").filter_map(|n| n.trim().parse().ok()).collect();
            if let ([done, of], Some(game)) = (numbers.as_slice(), self.games.last_mut()) {
                game.stage = Stage::Recompiling(*done, *of);
            }
        }
    }

    /// how far the whole job is, from 0 to 1.
    pub fn fraction(&self) -> f32 {
        if self.finished == Some(true) {
            return 1.0;
        }
        let total = self.expected.max(self.games.len()).max(1) as f32;
        let done: f32 = self.games.iter().map(|game| stage_fraction(&game.stage)).sum();
        (done / total).min(0.99)
    }

    pub fn cancel(&mut self) {
        #[cfg(unix)]
        {
            let _ = Command::new("kill").args(["-TERM", &format!("-{}", self.child.id())]).status();
        }
        // PowerShell stopped from outside runs no finally: the whole tree
        // goes, the docker client with it, and the games a rebuild moved
        // aside are put back here, or the next rebuild builds them again
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &self.child.id().to_string()]).creation_flags(0x0800_0000).status();
            let _ = self.child.wait();
            restore(&self.places.0, &self.places.1);
        }
    }
}

/// what batch-rebuild does first: each game a rebuild from before 0.7.0
/// moved to the kit's .update\games goes to roms, or goes where the same
/// one is there.
#[cfg_attr(not(windows), allow(dead_code))]
fn restore(kit: &Path, out: &Path) {
    let roms = out.join("Pocket Native").join("roms");
    let staging = kit.join(".update").join("games");
    let Ok(copies) = std::fs::read_dir(&staging) else { return };
    for copy in copies.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "3ds")) {
        let Some(name) = copy.file_name() else { continue };
        let rom = roms.join(name);
        if !rom.exists() {
            let _ = std::fs::create_dir_all(&roms).and_then(|()| std::fs::rename(&copy, &rom));
        } else if same(&rom, &copy) {
            let _ = std::fs::remove_file(&copy);
        }
    }
    let _ = std::fs::remove_dir(&staging).and_then(|()| std::fs::remove_dir(kit.join(".update")));
}

/// whether two files hold the same bytes.
#[cfg_attr(not(windows), allow(dead_code))]
fn same(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let size = |path: &Path| std::fs::metadata(path).map(|meta| meta.len()).ok();
    let (Ok(mut a), Ok(mut b), true) = (std::fs::File::open(a), std::fs::File::open(b), size(a).is_some() && size(a) == size(b)) else { return false };
    let (mut one, mut two) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let read = a.read(&mut one).unwrap_or(0);
        if read == 0 {
            return true;
        }
        if b.read_exact(&mut two[..read]).is_err() || one[..read] != two[..read] {
            return false;
        }
    }
}

/// how far a game is through its build: the recompiling most of it.
pub fn stage_fraction(stage: &Stage) -> f32 {
    match stage {
        Stage::Waiting => 0.0,
        Stage::Unpacking => 0.03,
        Stage::Tools => 0.05,
        Stage::Recompiling(done, of) if *of > 0 => 0.1 + 0.8 * *done as f32 / *of as f32,
        Stage::Recompiling(..) => 0.1,
        Stage::Packing => 0.92,
        Stage::Done => 1.0,
    }
}

pub fn stage_text(stage: &Stage) -> String {
    match stage {
        Stage::Waiting => "starting".into(),
        Stage::Unpacking => "unpacking the game".into(),
        Stage::Tools => "building the recompiler".into(),
        Stage::Recompiling(done, of) if *of > 0 => format!("recompiling, {done} of {of} files"),
        Stage::Recompiling(..) => "recompiling".into(),
        Stage::Packing => "putting it together".into(),
        Stage::Done => "done".into(),
    }
}

/// what is said beside a bar that may stand still for minutes: the longest
/// files are started first and are done last.
pub fn stage_hint(stage: &Stage) -> &'static str {
    match stage {
        Stage::Recompiling(done, of) if done < of && done * 10 >= of * 9 => "The last files take longest.",
        _ => "",
    }
}

fn time_text(seconds: u64) -> String {
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) => format!("{seconds} s"),
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// a command run quietly, with no console window of its own on Windows.
fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

/// the container engine the build uses, and whether it is running.
#[derive(Clone, Copy, PartialEq)]
pub enum Engine {
    Missing,
    Stopped(&'static str),
    Running(&'static str),
    /// the kit carries its programs and builds on this PC, the compiler
    /// downloaded on the first build.
    Native,
}

pub fn engine(kit: &Path) -> Engine {
    let recomp = kit.join("bin").join(if cfg!(windows) { "3dsrecomp.exe" } else { "3dsrecomp" });
    if recomp.is_file() && kit.join("bin").join("aarch64").join("pocket-native").is_file() {
        return Engine::Native;
    }
    let order = if cfg!(windows) { ["docker", "podman"] } else { ["podman", "docker"] };
    let Some(name) = order.into_iter().find(|name| quiet(name).arg("--version").status().is_ok_and(|s| s.success())) else { return Engine::Missing };
    if quiet(name).arg("info").status().is_ok_and(|s| s.success()) {
        Engine::Running(name)
    } else {
        Engine::Stopped(name)
    }
}

/// Docker Desktop installed with winget, in a window of its own to follow.
pub fn install_docker() -> std::io::Result<()> {
    Command::new("cmd").args(["/c", "start", "powershell", "-NoExit", "-Command", "winget install -e --id Docker.DockerDesktop; Write-Host 'Start Docker Desktop, then press Check again in Pocket Native.'"]).spawn().map(drop)
}

/// what update's check says: the newer version out, None when this one is
/// the latest, or an error when it could not tell.
pub fn newer_version(kit: &Path) -> Result<Option<String>, ()> {
    let mut command = if cfg!(windows) {
        let mut command = quiet("powershell");
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(kit.join("scripts").join("update.ps1")).arg("-Check");
        command
    } else {
        let mut command = quiet("bash");
        command.arg(kit.join("scripts").join("update.sh")).arg("--check");
        command
    };
    let output = command.stdout(Stdio::piped()).current_dir(kit).output().map_err(drop)?;
    if !output.status.success() {
        return Err(());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().find(|line| line.contains(" is out")).and_then(|line| line.split_whitespace().skip_while(|word| *word != "Native").nth(1).map(str::to_owned)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_rebuild_puts_its_games_back() {
        let root = std::env::temp_dir().join(format!("pn-kit-restore-{}", std::process::id()));
        let (kit, out) = (root.join("kit"), root.join("out"));
        let staging = kit.join(".update").join("games");
        let roms = out.join("Pocket Native").join("roms");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&roms).unwrap();
        // A's build had copied it back already, B's had not started, C's
        // differs from the one there, which stays
        std::fs::write(roms.join("A.3ds"), b"aaaa").unwrap();
        std::fs::write(staging.join("A.3ds"), b"aaaa").unwrap();
        std::fs::write(staging.join("B.3ds"), b"bbbb").unwrap();
        std::fs::write(roms.join("C.3ds"), b"cccc").unwrap();
        std::fs::write(staging.join("C.3ds"), b"older").unwrap();
        restore(&kit, &out);
        assert_eq!(std::fs::read(roms.join("A.3ds")).unwrap(), b"aaaa");
        assert_eq!(std::fs::read(roms.join("B.3ds")).unwrap(), b"bbbb");
        assert_eq!(std::fs::read(roms.join("C.3ds")).unwrap(), b"cccc");
        assert_eq!(std::fs::read(staging.join("C.3ds")).unwrap(), b"older");
        assert!(!staging.join("A.3ds").exists() && !staging.join("B.3ds").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn job_reading(lines: &[&str]) -> Job {
        let child = Command::new("true").spawn().expect("true runs");
        let (_send, receiver) = channel();
        let mut job = Job { kind: Kind::Build, child, lines: receiver, log: Vec::new(), games: Vec::new(), expected: 2, finished: None, file: None, started: std::time::Instant::now(), took: None };
        for line in lines {
            job.read(line);
        }
        job
    }

    #[test]
    fn the_build_lines_tell_each_games_progress() {
        let job = job_reading(&[
            "== 0004000000030800 Mario Kart 7",
            "== building the recompiler and Pocket Native",
            "== recompiling the game for the handheld",
            "compiled 36 of 72",
        ]);
        assert_eq!(job.games.len(), 1);
        assert_eq!(job.games[0].name, "Mario Kart 7");
        assert!(job.games[0].stage == Stage::Recompiling(36, 72));
        assert!((job.fraction() - 0.25).abs() < 0.01, "{}", job.fraction());
        let job = job_reading(&["== 0004000000030800 Mario Kart 7", "compiled 72 of 72", "== 00040000000EC300 The Legend of Zelda: A Link Between Worlds"]);
        assert!(job.games[0].stage == Stage::Done && job.games[1].stage == Stage::Waiting);
    }

    #[test]
    fn a_pack_unpacks_into_its_folders() {
        let mut pack = Vec::new();
        for (name, mode, body) in [("scripts/build.sh", 0o755u32, &b"#!/bin/bash\n"[..]), ("README.md", 0o644, b"kit")] {
            pack.extend((name.len() as u32).to_le_bytes());
            pack.extend(name.as_bytes());
            pack.extend(mode.to_le_bytes());
            pack.extend((body.len() as u64).to_le_bytes());
            pack.extend(body);
        }
        let kit = std::env::temp_dir().join(format!("pn-kit-unpack-{}", std::process::id()));
        std::fs::create_dir_all(kit.join("scripts")).unwrap();
        std::fs::create_dir_all(kit.join("build")).unwrap();
        for left in ["scripts/gone.sh", "kit.txt", "build/game"] {
            std::fs::write(kit.join(left), "had").unwrap();
        }
        unpack_into(&pack, &kit).unwrap();
        assert!(!kit.join("scripts/gone.sh").exists() && kit.join(".old/scripts/gone.sh").exists());
        assert!(kit.join("kit.txt").exists() && kit.join("build/game").exists());
        assert_eq!(std::fs::read(kit.join("scripts").join("build.sh")).unwrap(), b"#!/bin/bash\n");
        assert_eq!(std::fs::read(kit.join("README.md")).unwrap(), b"kit");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(kit.join("scripts").join("build.sh")).unwrap().permissions()) & 0o777, 0o755);
        assert!(unpack_into(&pack[..pack.len() - 1], &kit).is_err());
        std::fs::remove_dir_all(&kit).unwrap();
    }

    #[test]
    fn a_long_build_shows_it_is_going_on() {
        assert_eq!([45, 725, 3900].map(time_text), ["45 s", "12 min", "1 h 5 min"]);
        assert_eq!([0, 100, 215, 218].map(|done| stage_hint(&Stage::Recompiling(done, 218)).is_empty()), [true, true, false, true]);
    }
}
