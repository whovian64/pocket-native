//! Manage Games, a launcher beside the games': the games on the card, each
//! built again with this version by engine/tools, or taken off, and new ones
//! added.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufRead;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zakuro_core::folders::{self, Folders};
use zakuro_core::System;

use crate::font::{rgba, Canvas, Font};
use crate::input::{self, Pad, A, B, DOWN, LEFT, LEFT_STICK, RIGHT, UP};
use crate::installed::{self, size_text, Found, Installed};
use crate::menu::{self, ACCENT, BIG, DIM, HEADER, HIGHLIGHT, SMALL, TEXT, WARNING};
use crate::settings::Settings;

const PANEL: (u32, u32) = crate::PANEL;
/// a row of the list, and how many fit.
const ROW: f32 = 52.0;
const ROWS: usize = 7;
/// the battery an update starts from and is stopped at, in percent, when
/// nothing charges it.
const STARTS: i64 = 20;
const STOPS: i64 = 8;
/// bytes free it takes to build a game without a compiler, about.
const NEEDS: u64 = 128 << 20;

/// what 3dsrecomp is doing to a game, read from what it prints.
#[derive(Default, Debug, PartialEq)]
struct Progress {
    step: &'static str,
    done: usize,
    total: usize,
    error: Option<String>,
}

impl Progress {
    fn take(&mut self, line: &str) {
        if let Some(error) = line.strip_prefix("== failed ") {
            self.error = Some(error.to_owned());
        } else if let Some((done, total)) = line.strip_prefix("compiled ").and_then(|counts| counts.split_once(" of ")) {
            if let (Ok(done), Ok(total)) = (done.parse(), total.parse()) {
                (self.step, self.done, self.total) = ("Compiling", done, total);
            }
        } else if let Some(step) = line.strip_prefix("== ") {
            self.step = match step {
                _ if step.starts_with("recompiling") => "Recompiling",
                _ if step.starts_with("linking") => "Linking",
                _ if step.starts_with("finding") => "Finding shaders",
                _ => return,
            };
        }
    }
}

/// what went wrong, in the list's words.
fn reason(error: &str) -> &'static str {
    let any = |texts: &[&str]| texts.iter().any(|text| error.contains(text));
    match () {
        _ if any(&["os error 28", "No space left"]) => "Card full",
        _ if any(&["os error 30", "Read-only file system"]) => "Card is read-only",
        _ if any(&["no ROM"]) => "ROM missing",
        _ if any(&["encrypted", "aes_keys"]) => "Encrypted ROM",
        _ if any(&["on a PC"]) => "Too big, update on a PC",
        _ if any(&["signal: 9", "os error 12", "out of memory"]) => "Not enough memory",
        _ if any(&["still running"]) => "Already updating",
        _ => "Update failed",
    }
}

/// 3dsrecomp building one game, in a process group with its compilers.
struct Build {
    /// the game's, none for one it adds.
    id: Option<String>,
    name: String,
    child: Child,
    lines: Receiver<String>,
    progress: Progress,
    /// when the first file was compiled, for the time left to go by.
    from: Option<(Instant, usize)>,
}

impl Build {
    /// updates the game id, or adds the one of the ROM first in of.
    fn start(folders: &Folders, id: Option<&str>, name: &str, of: &[&std::ffi::OsStr], direct: bool) -> std::io::Result<Build> {
        let tools = folders.engine().join(folders::TOOLS);
        let llvm = tools.join("llvm");
        let mut command = Command::new(tools.join("3dsrecomp"));
        command.arg(if id.is_some() { "update" } else { "add" }).arg(folders.root()).args(id).args(of);
        if direct {
            command.env("RECOMP_DIRECT", "1").env("RECOMP_FAR", if zakuro_core::low::possible() { "0" } else { "1" });
        }
        command.env("CC", &llvm).env("RECOMP_LD", &llvm).env("RECOMP_TARGET", "aarch64-linux-gnu").env("RECOMP_A64", "1");
        // no space in it, as it is split at them: from the card's folder
        command.current_dir(&tools).env("RECOMP_CFLAGS", "-DRECOMP_FASTMEM -ffreestanding -nostdlibinc -isystem include");
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit()).process_group(0);
        let mut child = command.spawn()?;
        let (send, lines) = mpsc::channel();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || output.lines().map_while(Result::ok).all(|line| send.send(line).is_ok()));
        Ok(Build { id: id.map(str::to_owned), name: name.to_owned(), child, lines, progress: Progress::default(), from: None })
    }

    /// reads what it printed; how it went once it ended.
    fn poll(&mut self) -> Option<Result<(), String>> {
        loop {
            match self.lines.try_recv() {
                Ok(line) => {
                    self.progress.take(&line);
                    if !line.starts_with("compiled ") {
                        log::info!("{line}");
                    } else if self.from.is_none() {
                        self.from = Some((Instant::now(), self.progress.done));
                    }
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // killed for memory it leaves its compilers, which the next game's
        // would run beside
        self.end();
        Some(match self.child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(self.progress.error.take().unwrap_or_else(|| status.signal().map_or("it ended".to_owned(), |signal| format!("signal: {signal}")))),
            Err(error) => Err(error.to_string()),
        })
    }

    /// ends it, when it hasn't, with its compilers.
    fn end(&self) {
        // SAFETY: a signal to the group this started, its leader not waited
        // for yet
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
    }

    fn remaining(&self) -> Option<Duration> {
        let (at, then) = self.from?;
        let (done, total) = (self.progress.done, self.progress.total);
        (done > then && at.elapsed() >= Duration::from_secs(3)).then(|| at.elapsed().mul_f64((total - done) as f64 / (done - then) as f64))
    }
}

impl Drop for Build {
    /// ends it with its compilers. what they made so far is on the card for
    /// the next time.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.end();
            let _ = self.child.wait();
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Page {
    List,
    Add,
    /// a game to add.
    Found,
    Game,
    Remove,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Choice {
    Update,
    Add,
    /// whether the game's file stays where it is.
    Keep,
    Remove,
    Saves,
    Back,
}

struct Manage {
    folders: Folders,
    games: Vec<Installed>,
    found: Vec<Found>,
    /// whether games are built without a compiler here, which adding one takes.
    direct: bool,
    free: u64,
    page: Page,
    /// the row of the list, Update all the first when there is any, then
    /// Add games.
    cursor: usize,
    /// the row of the games to add.
    adds: usize,
    keep: bool,
    /// the choice on the pages of a game.
    choice: usize,
    delete_saves: bool,
    /// the games to update yet, and of how many.
    queue: VecDeque<String>,
    queued: usize,
    build: Option<Build>,
    failed: HashMap<String, String>,
    note: String,
}

impl Manage {
    fn new(folders: Folders) -> Manage {
        let direct = cfg!(all(target_os = "linux", target_arch = "aarch64", not(test)));
        let mut manage = Manage { folders, games: Vec::new(), found: Vec::new(), direct, free: 0, page: Page::List, cursor: 0, adds: 0, keep: true, choice: 0, delete_saves: false, queue: VecDeque::new(), queued: 0, build: None, failed: HashMap::new(), note: String::new() };
        manage.reload();
        manage
    }

    fn reload(&mut self) {
        self.games = installed::list(&self.folders);
        self.free = installed::free(self.folders.root()).unwrap_or(u64::MAX);
        self.cursor = self.cursor.min(self.rows().saturating_sub(1));
    }

    fn outdated(&self) -> usize {
        self.games.iter().filter(|game| game.outdated()).count()
    }

    /// whether Update all is there, one row above the games.
    fn all(&self) -> usize {
        (self.outdated() > 0) as usize
    }

    /// the rows above the games.
    fn above(&self) -> usize {
        self.all() + self.direct as usize
    }

    fn rows(&self) -> usize {
        self.games.len() + self.above()
    }

    fn game(&self) -> Option<&Installed> {
        self.games.get(self.cursor.checked_sub(self.above())?)
    }

    fn choices(&self) -> Vec<Choice> {
        if self.page == Page::Found {
            return vec![Choice::Add, Choice::Keep, Choice::Back];
        }
        let Some(game) = self.game() else { return Vec::new() };
        match self.page {
            Page::List | Page::Add | Page::Found => Vec::new(),
            Page::Game => [(Choice::Update, game.outdated()), (Choice::Remove, true), (Choice::Back, true)].into_iter().filter(|(_, shown)| *shown).map(|(choice, _)| choice).collect(),
            Page::Remove => [(Choice::Back, true), (Choice::Saves, game.saves > 0), (Choice::Remove, true)].into_iter().filter(|(_, shown)| *shown).map(|(choice, _)| choice).collect(),
        }
    }

    /// whether a build may start, noting why not.
    fn ready(&mut self) -> bool {
        if !self.folders.engine().join(folders::TOOLS).join("3dsrecomp").is_file() {
            self.note = "Update tools missing".to_owned();
        } else if menu::draining().is_some_and(|left| left < STARTS) {
            self.note = format!("Charge to {STARTS}% first");
        }
        self.note.is_empty()
    }

    fn update(&mut self, ids: Vec<String>) {
        if self.ready() {
            self.failed.clear();
            (self.queued, self.queue) = (ids.len(), ids.into());
            self.next();
        }
    }

    fn add(&mut self) {
        let Some(game) = self.found.get(self.adds) else { return };
        let needs = NEEDS + if self.keep { game.size } else { 0 };
        if needs > self.free {
            self.note = format!("Needs {} free", size_text(needs));
        } else if self.ready() {
            let game = &self.found[self.adds];
            let moves = if self.keep { [].as_slice() } else { &["move".as_ref()] };
            match Build::start(&self.folders, None, &game.name, &[&[game.path.as_os_str()], moves].concat(), true) {
                Ok(build) => (self.build, self.queued) = (Some(build), 1),
                Err(error) => self.note = reason(&error.to_string()).to_owned(),
            }
        }
    }

    /// starts the next game of the queue, or says how they all went.
    fn next(&mut self) {
        while let Some(id) = self.queue.pop_front() {
            let Some(game) = self.games.iter().find(|game| game.id == id) else { continue };
            let needs = if self.direct { NEEDS } else { game.needs };
            if needs > self.free {
                self.failed.insert(id, format!("Needs {} free", size_text(needs)));
                continue;
            }
            match Build::start(&self.folders, Some(&id), &game.name, &[], self.direct) {
                Ok(build) => {
                    self.build = Some(build);
                    return;
                }
                Err(error) => {
                    log::error!("could not start the update, {error}");
                    self.failed.insert(id, reason(&error.to_string()).to_owned());
                }
            }
        }
        let failed = self.failed.len();
        self.note = match self.queued - failed {
            updated if failed > 0 => format!("{updated} updated, {failed} failed"),
            1 => "Updated".to_owned(),
            updated => format!("{updated} updated"),
        };
        self.page = Page::List;
    }

    fn stop(&mut self, note: &str) {
        self.build = None;
        self.queue.clear();
        self.page = Page::List;
        self.note = note.to_owned();
        self.reload();
    }

    /// takes up what the build did since the last look, whether there is
    /// anything new to show.
    fn poll(&mut self) -> bool {
        let Some(build) = &mut self.build else { return false };
        let before = (build.progress.step, build.progress.done);
        let Some(ended) = build.poll() else {
            let changed = before != (build.progress.step, build.progress.done);
            if menu::draining().is_some_and(|left| left < STOPS) {
                self.stop("Battery low, update stopped");
                return true;
            }
            return changed;
        };
        let (id, name) = self.build.take().map(|mut build| (build.id.take(), std::mem::take(&mut build.name))).unwrap_or_default();
        let mut failed = None;
        if let Err(error) = ended {
            log::error!("{} was not built, {error}", id.as_ref().unwrap_or(&name));
            // the linker crashes on a full card rather than say so
            let full = installed::free(self.folders.root()).is_some_and(|free| free < 32 << 20);
            let why = if full { "Card full" } else { reason(&error) };
            if why == "Card full" {
                let _ = std::fs::remove_dir_all(self.folders.root().join(folders::WORK));
            }
            failed = Some(why.to_owned());
        }
        self.reload();
        match (id, failed) {
            (None, failed) => {
                self.note = failed.map_or(format!("{name} added"), |why| format!("Could not add {name}: {why}"));
                self.look();
            }
            (Some(id), failed) => {
                self.failed.extend(failed.map(|why| (id, why)));
                self.next();
            }
        }
        true
    }

    /// the buttons just pressed; false once the player leaves.
    fn input(&mut self, key: u16) -> bool {
        if self.build.is_some() {
            if key == B {
                let updates = self.build.as_ref().is_some_and(|build| build.id.is_some());
                self.stop(if updates { "Stopped, continues next time" } else { "Stopped" });
            }
            return true;
        }
        self.note.clear();
        let (rows, choices) = (self.rows(), self.choices());
        let on = choices.get(self.choice).copied();
        let list = self.page == Page::List;
        match key {
            UP | DOWN => {
                let (at, len) = match self.page {
                    Page::List => (&mut self.cursor, rows),
                    Page::Add => (&mut self.adds, self.found.len()),
                    _ => (&mut self.choice, choices.len()),
                };
                *at = (*at + if key == UP { len.max(1) - 1 } else { 1 }) % len.max(1);
            }
            LEFT | RIGHT if on == Some(Choice::Saves) => self.delete_saves = !self.delete_saves,
            LEFT | RIGHT if on == Some(Choice::Keep) => self.keep = !self.keep,
            B if list => return false,
            B => self.back(),
            A if self.page == Page::Add => {
                if !self.found.is_empty() {
                    (self.page, self.choice, self.keep) = (Page::Found, 0, true);
                }
            }
            A if list && rows > 0 => match self.game() {
                None if self.cursor >= self.all() => self.look(),
                None => self.update(self.games.iter().filter(|game| game.outdated()).map(|game| game.id.clone()).collect()),
                Some(_) => (self.page, self.choice) = (Page::Game, 0),
            },
            A => match on {
                Some(Choice::Update) => {
                    let id = self.game().map(|game| game.id.clone());
                    self.update(id.into_iter().collect());
                }
                Some(Choice::Remove) if self.page == Page::Game => (self.page, self.choice, self.delete_saves) = (Page::Remove, 0, false),
                Some(Choice::Remove) => self.remove(),
                Some(Choice::Saves) => self.delete_saves = !self.delete_saves,
                Some(Choice::Add) => self.add(),
                Some(Choice::Keep) => self.keep = !self.keep,
                Some(Choice::Back) => self.back(),
                None => {}
            },
            _ => {}
        }
        true
    }

    /// the games there are to add.
    fn look(&mut self) {
        self.found = installed::found(&self.folders);
        (self.page, self.adds) = (Page::Add, self.adds.min(self.found.len().saturating_sub(1)));
    }

    fn back(&mut self) {
        let to = match self.page {
            Page::Remove => Page::Game,
            Page::Found => Page::Add,
            _ => Page::List,
        };
        (self.page, self.choice) = (to, 0);
    }

    fn remove(&mut self) {
        let Some(game) = self.game() else { return };
        let (id, name) = (game.id.clone(), game.name.clone());
        self.note = match installed::remove(&self.folders, &id, self.delete_saves) {
            Ok(()) => format!("{name} removed"),
            Err(error) => {
                log::error!("could not remove {id}, {error}");
                format!("Could not remove {name}")
            }
        };
        (self.page, self.choice) = (Page::List, 0);
        self.reload();
    }

    /// a game's line under its name.
    fn state(&self, game: &Installed) -> (String, [u8; 3]) {
        match self.failed.get(&game.id) {
            Some(failed) => (failed.clone(), WARNING),
            None if game.rom == 0 => ("ROM missing".to_owned(), WARNING),
            None if game.outdated() => ("Update available".to_owned(), ACCENT),
            None => ("Up to date".to_owned(), DIM),
        }
    }

    fn draw(&self, canvas: &mut Canvas) {
        let (width, height) = (PANEL.0 as f32, PANEL.1 as f32);
        canvas.fill([0.0, 0.0, width, height], rgba(menu::PANEL, 255));
        if let Some(build) = &self.build {
            let game = build.id.as_ref().and_then(|id| self.games.iter().find(|game| game.id == *id));
            let name = game.map_or(build.name.as_str(), |game| named(canvas, game));
            let title = menu::shortened(canvas, BIG, &format!("{} {name}", if build.id.is_some() { "Updating" } else { "Adding" }), width - 40.0);
            let progress = &build.progress;
            let (part, line) = match progress.step {
                "Compiling" => (progress.done as f32 / progress.total.max(1) as f32, menu::counted(progress.done, progress.total, build.remaining())),
                step => (if step == "Linking" || step == "Finding shaders" { 1.0 } else { 0.0 }, step.to_owned()),
            };
            let game = if self.queued > 1 { format!("Game {} of {}", self.queued - self.queue.len(), self.queued) } else { String::new() };
            menu::progress(canvas, PANEL, &title, part, [&line, &game, "Press B to stop"]);
            return;
        }
        canvas.fill([0.0, 0.0, width, 44.0], rgba(HEADER, 255));
        canvas.text(BIG, if matches!(self.page, Page::Add | Page::Found) { "Add games" } else { "Manage Games" }, 20.0, 10.0, rgba(TEXT, 255), false);
        if self.free != u64::MAX {
            canvas.text(SMALL, &format!("{} free", size_text(self.free)), width - 20.0, 14.0, rgba(DIM, 255), true);
        }
        match self.page {
            Page::List => self.draw_list(canvas),
            Page::Add => self.draw_add(canvas),
            Page::Found => self.draw_found(canvas),
            _ => self.draw_game(canvas),
        }
        canvas.text(SMALL, &self.note, 20.0, height - 48.0, rgba(WARNING, 255), false);
        let hint = if self.page == Page::List { "A Select   B Quit" } else { "A Select   B Back" };
        canvas.text(SMALL, hint, width - 20.0, height - 26.0, rgba(DIM, 255), true);
    }

    fn draw_list(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        if self.games.is_empty() {
            canvas.text(BIG, "No games", 20.0, 64.0, rgba(DIM, 255), false);
        }
        for (line, row, top) in shown(canvas, self.cursor, self.rows()) {
            let Some(game) = row.checked_sub(self.above()).map(|index| &self.games[index]) else {
                if row >= self.all() {
                    canvas.text(BIG, "Add games", 76.0, top + 14.0, rgba(TEXT, 255), false);
                    continue;
                }
                canvas.text(BIG, "Update all", 76.0, top + 14.0, rgba(TEXT, 255), false);
                let count = self.outdated();
                canvas.text(SMALL, &format!("{count} update{}", if count == 1 { "" } else { "s" }), width - 20.0, top + 17.0, rgba(ACCENT, 255), true);
                continue;
            };
            if let Some((across, down, pixels)) = &game.icon {
                canvas.picture(line as u64, [*across, *down], pixels, [20.0, top + 4.0, 64.0, top + 48.0]);
            }
            let version = if game.built.is_empty() { "Older" } else { &game.built };
            let name = menu::shortened(canvas, BIG, named(canvas, game), width - 116.0 - canvas.measure(SMALL, version));
            canvas.text(BIG, &name, 76.0, top + 4.0, rgba(TEXT, 255), false);
            canvas.text(SMALL, version, width - 20.0, top + 7.0, rgba(DIM, 255), true);
            let (state, color) = self.state(game);
            canvas.text(SMALL, &state, 76.0, top + 28.0, rgba(color, 255), false);
            canvas.text(SMALL, &size_text(game.build + game.rom + game.saves), width - 20.0, top + 28.0, rgba(DIM, 255), true);
        }
    }

    fn draw_add(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        if self.found.is_empty() {
            canvas.text(BIG, "No new games", 20.0, 64.0, rgba(DIM, 255), false);
            let place = installed::own_roms(&self.folders);
            canvas.text(SMALL, &menu::shortened(canvas, SMALL, &format!("ROM folder: {}", place.display()), width - 40.0), 20.0, 96.0, rgba(DIM, 255), false);
        }
        for (line, row, top) in shown(canvas, self.adds, self.found.len()) {
            let game = &self.found[row];
            if let Some(icon) = &game.icon {
                canvas.picture(line as u64, [48, 48], icon, [20.0, top + 4.0, 64.0, top + 48.0]);
            }
            canvas.text(BIG, &menu::shortened(canvas, BIG, game.shown(canvas), width - 96.0), 76.0, top + 4.0, rgba(TEXT, 255), false);
            let size = size_text(game.size);
            let file = menu::shortened(canvas, SMALL, &game.file(), width - 116.0 - canvas.measure(SMALL, &size));
            canvas.text(SMALL, &file, 76.0, top + 28.0, rgba(DIM, 255), false);
            canvas.text(SMALL, &size, width - 20.0, top + 28.0, rgba(DIM, 255), true);
        }
    }

    fn draw_found(&self, canvas: &mut Canvas) {
        let (width, Some(game)) = (PANEL.0 as f32, self.found.get(self.adds)) else { return };
        if let Some(icon) = &game.icon {
            canvas.picture(0, [48, 48], icon, [20.0, 60.0, 84.0, 124.0]);
        }
        canvas.text(BIG, &menu::shortened(canvas, BIG, game.shown(canvas), width - 120.0), 100.0, 66.0, rgba(TEXT, 255), false);
        canvas.text(SMALL, &menu::shortened(canvas, SMALL, &format!("{}   {}", size_text(game.size), game.file()), width - 120.0), 100.0, 96.0, rgba(DIM, 255), false);
        let keep = if self.keep { "On" } else { "Off" };
        for (index, (label, value)) in [("Add", ""), ("Keep original ROM", keep), ("Back", "")].into_iter().enumerate() {
            let top = 144.0 + index as f32 * 36.0;
            if index == self.choice {
                canvas.fill([84.0, top - 6.0, 400.0, top + 28.0], rgba(HIGHLIGHT, 255));
            }
            canvas.text(BIG, label, 100.0, top, rgba(TEXT, 255), false);
            canvas.text(BIG, value, 380.0, top, rgba(TEXT, 255), true);
        }
    }

    fn draw_game(&self, canvas: &mut Canvas) {
        let (width, Some(game)) = (PANEL.0 as f32, self.game()) else { return };
        if let Some((across, down, pixels)) = &game.icon {
            canvas.picture(0, [*across, *down], pixels, [20.0, 60.0, 84.0, 124.0]);
        }
        let removing = self.page == Page::Remove;
        let name = named(canvas, game);
        let title = if removing { format!("Remove {name}?") } else { name.to_owned() };
        canvas.text(BIG, &menu::shortened(canvas, BIG, &title, width - 120.0), 100.0, 66.0, rgba(TEXT, 255), false);
        let (line, color) = match removing {
            true => (format!("Frees {}", size_text(game.build + game.rom + if self.delete_saves { game.saves } else { 0 })), DIM),
            false => self.state(game),
        };
        canvas.text(SMALL, &line, 100.0, 96.0, rgba(color, 255), false);
        let mut top = 144.0;
        if !removing {
            let built = if game.built.is_empty() { "Older" } else { &game.built };
            let build = size_text(game.build);
            for (label, value) in [("Version", built), ("New version", env!("CARGO_PKG_VERSION")), ("Build", &build), ("ROM", &size_text(game.rom)), ("Saves", &size_text(game.saves))] {
                if label == "New version" && !game.outdated() {
                    continue;
                }
                canvas.text(SMALL, label, 100.0, top, rgba(DIM, 255), false);
                canvas.text(SMALL, value, 340.0, top, rgba(TEXT, 255), true);
                top += 24.0;
            }
            top += 14.0;
        }
        for (index, choice) in self.choices().into_iter().enumerate() {
            if index == self.choice {
                canvas.fill([84.0, top - 6.0, 360.0, top + 28.0], rgba(HIGHLIGHT, 255));
            }
            let label = match choice {
                Choice::Update => "Update",
                Choice::Add | Choice::Keep => continue,
                Choice::Remove => "Remove",
                Choice::Saves => "Saves",
                Choice::Back if removing => "Cancel",
                Choice::Back => "Back",
            };
            canvas.text(BIG, label, 100.0, top, rgba(TEXT, 255), false);
            if choice == Choice::Saves {
                let (value, color) = if self.delete_saves { ("Delete", WARNING) } else { ("Keep", TEXT) };
                canvas.text(BIG, value, 340.0, top, rgba(color, 255), true);
            }
            top += 36.0;
        }
    }
}

impl Found {
    /// its name, its file's for one the font has nothing of.
    fn shown(&self, canvas: &Canvas) -> &str {
        if canvas.draws(&self.name) { &self.name } else { self.path.file_stem().and_then(|name| name.to_str()).unwrap_or("?") }
    }

    fn file(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// the rows of a list around the one on, with their lines and tops, that one
/// lit.
fn shown(canvas: &mut Canvas, on: usize, rows: usize) -> impl Iterator<Item = (usize, usize, f32)> {
    let first = (on + 1).saturating_sub(ROWS).max(on.saturating_sub(ROWS / 2)).min(rows.saturating_sub(ROWS));
    let top = move |line: usize| 50.0 + line as f32 * ROW;
    if rows > 0 {
        let top = top(on - first);
        canvas.fill([8.0, top, PANEL.0 as f32 - 8.0, top + ROW], rgba(HIGHLIGHT, 255));
    }
    (first..rows).take(ROWS).enumerate().map(move |(line, row)| (line, row, top(line)))
}

/// the game's name, its id for one the font has nothing of.
fn named<'a>(canvas: &Canvas, game: &'a Installed) -> &'a str {
    if canvas.draws(&game.name) { &game.name } else { &game.id }
}

/// shows the games till the player leaves.
pub fn run(system: &mut System, font: &Font, settings: &Settings, pad: &Mutex<Pad>, folders: Folders) {
    let mut manage = Manage::new(folders);
    log::info!("{} games, {} to update, {} free", manage.games.len(), manage.outdated(), size_text(manage.free));
    let (mut held, mut since, mut redraw, mut drawn) = (pad.lock().unwrap().keys.clone(), 0u32, true, Instant::now());
    let mut overlay = None;
    while !input::QUIT.load(std::sync::atomic::Ordering::Relaxed) {
        let mut keys: HashSet<u16> = {
            let mut pad = pad.lock().unwrap();
            let mut keys: HashSet<u16> = pad.keys.union(&pad.let_go).copied().collect();
            pad.let_go.clear();
            pad.lifted.clear();
            input::stick_keys(&mut keys, &held, &pad.axes, settings);
            keys
        };
        for (stick, key) in LEFT_STICK.into_iter().zip([UP, DOWN, LEFT, RIGHT]) {
            if keys.contains(&stick) {
                keys.insert(key);
            }
        }
        // up and down go on while held, as in the menu
        let moving = [UP, DOWN].into_iter().find(|key| keys.contains(key) && held.contains(key));
        since = if moving.is_some() { since + 1 } else { 0 };
        let again = moving.filter(|_| since >= 18 && since.is_multiple_of(5));
        for key in [UP, DOWN, LEFT, RIGHT, A, B] {
            if again == Some(key) || keys.contains(&key) && !held.contains(&key) {
                redraw = true;
                if !manage.input(key) {
                    return;
                }
            }
        }
        held = keys;
        redraw |= manage.poll();
        // the time left goes down between two files too
        if redraw || manage.build.is_some() && drawn.elapsed() >= Duration::from_secs(1) {
            let mut canvas = Canvas::new(font, PANEL);
            manage.draw(&mut canvas);
            overlay = Some(Arc::new(canvas.finish()));
            (redraw, drawn) = (false, Instant::now());
        }
        system.present_panel(crate::layout::shown(settings), None, crate::overlays(&overlay, &None), settings.smooth, None, false);
        // the compilers have the processor
        std::thread::sleep(Duration::from_millis(if manage.build.is_some() { 50 } else { 16 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installed::tests::{card, ONE, TWO};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn how_far_a_build_is_and_why_it_failed() {
        let mut progress = Progress::default();
        for line in ["== 0004000000AA0100 Game", "== recompiling the game for the handheld", "wrote 3 files"] {
            progress.take(line);
        }
        assert_eq!(progress, Progress { step: "Recompiling", ..Default::default() });
        progress.take("compiled 3 of 12");
        assert_eq!(progress, Progress { step: "Compiling", done: 3, total: 12, error: None });
        progress.take("== failed title.so, No space left on device (os error 28)");
        assert_eq!(reason(progress.error.as_deref().unwrap()), "Card full");
        assert_eq!(reason("no ROM at roms/0004000000AA0100.3ds"), "ROM missing");
        assert_eq!(reason("clang, signal: 9 (SIGKILL)"), "Not enough memory");
        assert_eq!(reason("a function too big to compile here, update on a PC"), "Too big, update on a PC");
        assert_eq!(reason("another update is still running"), "Already updating");
        assert_eq!(reason("something else"), "Update failed");
    }

    /// polls till no game builds or is so far.
    fn until(manage: &mut Manage, seconds: u64, there: impl Fn(&Manage) -> bool) {
        let started = Instant::now();
        while !there(manage) {
            assert!(started.elapsed() < Duration::from_secs(seconds), "it took too long");
            manage.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// a stand-in for 3dsrecomp: stopped with what it started, then run to
    /// its end, then failing on one game and going on to the next.
    #[test]
    fn updates_stop_go_on_and_fail_one_by_one() {
        let (dir, folders) = card("update");
        let tools = folders.engine().join(folders::TOOLS);
        std::fs::create_dir_all(&tools).unwrap();
        let tool = |script: &str| {
            std::fs::write(tools.join("3dsrecomp"), format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(tools.join("3dsrecomp"), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let mut manage = Manage::new(Folders::new(folders.root()));
        // apple, the first under Update all
        tool("sleep 100 & echo $! > pid; echo 'compiled 1 of 3'; wait");
        [DOWN, A, A].iter().for_each(|&key| assert!(manage.input(key)));
        until(&mut manage, 20, |manage| manage.build.as_ref().is_some_and(|build| build.progress.done == 1));
        let ended = || {
            let (pid, started) = (std::fs::read_to_string(tools.join("pid")).unwrap(), Instant::now());
            while std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|stat| !stat.contains(") Z ")) {
                assert!(started.elapsed() < Duration::from_secs(5), "its compiler runs on");
            }
        };
        manage.input(DOWN);
        assert!(manage.build.is_some(), "only B stops it");
        manage.input(B);
        assert!(manage.build.is_none() && manage.page == Page::List && manage.outdated() == 2);
        ended();

        // the kernel took it for its memory and left its compiler
        tool("sleep 100 >/dev/null 2>&1 & echo $! > pid; echo 'compiled 1 of 3'; kill -9 $$");
        [A, A].iter().for_each(|&key| assert!(manage.input(key)));
        until(&mut manage, 20, |manage| manage.build.is_none());
        assert_eq!(manage.failed.values().map(String::as_str).collect::<Vec<_>>(), ["Not enough memory"]);
        ended();

        let done = format!("printf '%s' '{}' > \"$2/games/$3/built.txt\"; echo '== done'", env!("CARGO_PKG_VERSION"));
        tool(&done);
        [A, A].iter().for_each(|&key| assert!(manage.input(key)));
        until(&mut manage, 20, |manage| manage.build.is_none());
        assert_eq!((manage.note.as_str(), manage.outdated()), ("Updated", 1));

        std::fs::remove_file(folders.game(TWO).join("built.txt")).unwrap();
        manage.reload();
        manage.cursor = 0;
        tool(&format!("if [ $3 = {TWO} ]; then echo '== failed title.so, os error 28'; exit 1; fi; {done}"));
        assert!(manage.input(A));
        until(&mut manage, 20, |manage| manage.build.is_none());
        assert_eq!((manage.note.as_str(), manage.failed.get(TWO).map(String::as_str)), ("1 updated, 1 failed", Some("Card full")));
        assert!(!manage.failed.contains_key(ONE));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the games around the folder that aren't built, one built then.
    #[test]
    fn a_game_is_added_and_leaves_the_list() {
        let (dir, folders) = card("add");
        let tools = folders.engine().join(folders::TOOLS);
        std::fs::create_dir_all(&tools).unwrap();
        // apple's own file and a new game's, which names nothing
        let new = "0004000000AA0300";
        for (id, file) in [(TWO, "apple.3ds"), (new, "a new one.3DS")] {
            std::fs::write(dir.join(file), installed::tests::image(id)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "text").unwrap();
        let tool = |script: &str| {
            std::fs::write(tools.join("3dsrecomp"), format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(tools.join("3dsrecomp"), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let mut manage = Manage::new(Folders::new(folders.root()));
        manage.direct = true;
        [DOWN, A].iter().for_each(|&key| _ = manage.input(key));
        assert_eq!(manage.found.iter().map(|game| game.name.as_str()).collect::<Vec<_>>(), ["a new one"]);
        tool("echo \"$@\" > args; echo '== failed the .cia is encrypted'; exit 1");
        [A, A].iter().for_each(|&key| _ = manage.input(key));
        until(&mut manage, 20, |manage| manage.build.is_none());
        assert_eq!((manage.page, manage.note.as_str()), (Page::Add, "Could not add a new one: Encrypted ROM"));
        let args = || std::fs::read_to_string(tools.join("args")).unwrap();
        assert!(args().starts_with("add ") && args().ends_with("a new one.3DS\n"));
        tool(&format!("echo \"$@\" > args; mkdir -p \"$2/games/{new}\"; echo code > \"$2/games/{new}/title.so\"; mv \"$3\" \"$2/roms/{new}.3ds\"; echo '== done'"));
        [A, DOWN, RIGHT, UP, A].iter().for_each(|&key| _ = manage.input(key));
        until(&mut manage, 20, |manage| manage.build.is_none());
        assert!(args().ends_with("a new one.3DS move\n") && manage.note == "a new one added" && manage.found.is_empty());
        assert!(manage.games.len() == 3 && manage.input(A) && manage.input(B) && manage.page == Page::List);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the choice first on is no removal, and saves go only when told to.
    #[test]
    fn removing_asks_and_keeps_the_saves() {
        let (dir, folders) = card("asks");
        let mut manage = Manage::new(Folders::new(folders.root()));
        [DOWN, A].iter().for_each(|&key| _ = manage.input(key));
        assert_eq!(manage.choices(), [Choice::Update, Choice::Remove, Choice::Back]);
        [DOWN, A, A].iter().for_each(|&key| _ = manage.input(key));
        assert!(manage.page == Page::Game && folders.game(TWO).exists(), "Cancel is the first");
        [DOWN, A, DOWN, DOWN, A].iter().for_each(|&key| _ = manage.input(key));
        assert!(!folders.game(TWO).exists() && folders.saves(TWO).exists() && folders.game(ONE).exists());
        [A, DOWN, A, DOWN, RIGHT, DOWN, A].iter().for_each(|&key| _ = manage.input(key));
        assert!(!folders.game(ONE).exists() && !folders.saves(ONE).exists() && folders.saves(TWO).exists());
        assert!(manage.games.is_empty() && manage.input(DOWN) && manage.input(A) && !manage.input(B));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the overlay as the panel shows it, a PPM.
    fn picture(overlay: &zakuro_gpu::Overlay) -> Vec<u8> {
        let (width, height) = (PANEL.0 as usize, PANEL.1 as usize);
        let mut out = vec![0u8; width * height * 3];
        for mesh in &overlay.meshes {
            let texture = overlay.textures.iter().find(|texture| texture.id == mesh.texture).unwrap();
            let [across, down] = texture.size.map(|side| side as usize);
            for corners in mesh.vertices.chunks(4) {
                let (from, to) = (corners.iter().fold([f32::MAX; 4], |a, v| [a[0].min(v.position[0]), a[1].min(v.position[1]), a[2].min(v.uv[0]), a[3].min(v.uv[1])]), corners.iter().fold([0.0f32; 4], |a, v| [a[0].max(v.position[0]), a[1].max(v.position[1]), a[2].max(v.uv[0]), a[3].max(v.uv[1])]));
                for y in from[1].round() as usize..(to[1].round() as usize).min(height) {
                    for x in from[0].round() as usize..(to[0].round() as usize).min(width) {
                        let at = |p: usize, from: f32, to: f32, u: f32, v: f32| u + (p as f32 + 0.5 - from) / (to - from) * (v - u);
                        let (u, v) = (at(x, from[0], to[0], from[2], to[2]), at(y, from[1], to[1], from[3], to[3]));
                        let texel = &texture.pixels[(((v * down as f32) as usize).min(down - 1) * across + ((u * across as f32) as usize).min(across - 1)) * 4..][..4];
                        let color = corners[0].color;
                        let alpha = texel[3] as u32 * color[3] as u32 / 255;
                        for c in 0..3 {
                            let under = &mut out[(y * width + x) * 3 + c];
                            *under = (texel[c] as u32 * color[c] as u32 / 255 + *under as u32 * (255 - alpha) / 255).min(255) as u8;
                        }
                    }
                }
            }
        }
        [format!("P6\n{width} {height}\n255\n").into_bytes(), out].concat()
    }

    /// the screens of the card at PN_CARD, into PN_SHOTS.
    #[test]
    #[ignore = "draws the screens to look at"]
    fn screens() {
        let (card, out) = (std::env::var("PN_CARD").unwrap(), std::path::PathBuf::from(std::env::var("PN_SHOTS").unwrap()));
        let font = Font::load();
        let shot = |manage: &Manage, name: &str| {
            let mut canvas = Canvas::new(&font, PANEL);
            manage.draw(&mut canvas);
            std::fs::write(out.join(format!("{name}.ppm")), picture(&canvas.finish())).unwrap();
        };
        let mut manage = Manage::new(Folders::new(card));
        shot(&manage, "1-list");
        [DOWN, A].iter().for_each(|&key| _ = manage.input(key));
        shot(&manage, "2-game");
        [DOWN, A, DOWN].iter().for_each(|&key| _ = manage.input(key));
        shot(&manage, "3-remove");
        [B, B].iter().for_each(|&key| _ = manage.input(key));
        manage.cursor = 0;
        manage.input(A);
        until(&mut manage, 1200, |manage| manage.build.as_ref().is_none_or(|build| build.progress.done > 4 && build.remaining().is_some()));
        shot(&manage, "4-updating");
        manage.input(B);
        let id = manage.games[1].id.clone();
        manage.failed.insert(id, reason("os error 28").to_owned());
        shot(&manage, "5-stopped-and-failed");
        manage.direct = true;
        manage.cursor = manage.all();
        shot(&manage, "6-add-games");
        manage.input(A);
        shot(&manage, "7-games-to-add");
        manage.input(A);
        shot(&manage, "8-one-to-add");
        manage.input(A);
        until(&mut manage, 20, |manage| manage.build.as_ref().is_none_or(|build| !build.progress.step.is_empty()));
        shot(&manage, "10-adding");
        manage.input(B);
        manage.found.clear();
        manage.page = Page::Add;
        shot(&manage, "9-none-to-add");
    }
}
