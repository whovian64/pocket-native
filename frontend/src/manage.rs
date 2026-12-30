//! the app, a launcher beside the games': the games on the card played, set
//! up, updated by engine/tools and taken off, new ones added from their files
//! and their shaders built, all on the handheld.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::BufRead;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zakuro_core::folders::{self, Folders};
use zakuro_core::System;

use crate::cheats::Cheats;
use crate::font::{rgba, Canvas, Font};
use crate::input::{self, Pad, A, B, DOWN, L1, LEFT, LEFT_STICK, R1, RIGHT, START, UP, X};
use crate::installed::{self, size_text, Found, Import, Installed};
use crate::keyboard::{Keyboard, Outcome};
use crate::menu::{self, Action, Menu, ACCENT, BIG, DIM, HEADER, HIGHLIGHT, SMALL, TEXT, WARNING};
use crate::profile::{self, Profile, Under};
use crate::settings::{self, Advanced, GameSettings, Settings};
use crate::Typing;

const PANEL: (u32, u32) = crate::PANEL;
/// a row of a list, how many fit, and how many of the games to add over
/// their choices.
const ROW: f32 = 52.0;
const ROWS: usize = 7;
const ADDS: usize = 4;
/// the battery a build starts from and is stopped at, in percent, when
/// nothing charges it.
const STARTS: i64 = 20;
const STOPS: i64 = 8;
/// bytes free it takes to build a game without a compiler, about.
const NEEDS: u64 = 128 << 20;
/// the game played last, in the app's own folder.
const LAST: &str = "last.txt";

/// how far a build is, read from what it prints.
#[derive(Default, Debug, PartialEq)]
struct Progress {
    step: &'static str,
    done: usize,
    total: usize,
    error: Option<String>,
}

impl Progress {
    fn take(&mut self, line: &str) {
        let counts = |line: &str| line.split_once(" of ").and_then(|(done, total)| Some((done.parse().ok()?, total.parse().ok()?)));
        for (begins, step) in [("compiled ", "Compiling"), ("shaders ", "Building shaders"), ("copied ", "Copying")] {
            if let Some((done, total)) = line.strip_prefix(begins).and_then(counts) {
                (self.step, self.done, self.total) = (step, done, total);
                return;
            }
        }
        if let Some(error) = line.strip_prefix("== failed ") {
            self.error = Some(error.to_owned());
        } else if let Some(step) = line.strip_prefix("== ") {
            self.step = match step {
                _ if step.starts_with("recompiling") => "Recompiling",
                _ if step.starts_with("linking") => "Linking",
                _ if step.starts_with("finding") => "Finding shaders",
                _ if step.starts_with("copying the game") => "Copying the ROM",
                _ if step.starts_with("decrypting") => "Decrypting",
                _ if step.starts_with("decompressing") => "Unpacking",
                _ => return,
            };
        }
    }

    fn counted(&self) -> bool {
        matches!(self.step, "Compiling" | "Building shaders" | "Copying")
    }

    /// as the screen says it, and the part of the bar.
    fn said(&self) -> (String, f32) {
        if self.counted() && self.total > 0 {
            return (format!("{} {} of {}", self.step, self.done, self.total), self.done as f32 / self.total as f32);
        }
        (self.step.to_owned(), (self.total > 0) as u8 as f32)
    }
}

/// what went wrong, in the list's words.
fn reason(error: &str) -> String {
    let any = |texts: &[&str]| texts.iter().any(|text| error.contains(text));
    match () {
        _ if any(&["os error 28", "No space left"]) => "Card full",
        _ if any(&["os error 30", "Read-only file system"]) => "Card is read-only",
        _ if any(&["no ROM"]) => "ROM missing",
        _ if any(&["encrypted", "aes_keys"]) => "Encrypted ROM",
        _ if any(&["on a PC"]) => "Too big, update on a PC",
        _ if any(&["signal: 9", "os error 12", "out of memory"]) => "Not enough memory",
        _ if any(&["still running"]) => "Already updating",
        _ => "Failed, see log.txt",
    }
    .to_owned()
}

#[derive(Debug, Clone, PartialEq)]
enum Job {
    /// a game's file.
    Add(PathBuf),
    /// games by their id.
    Update(String),
    Shaders(String),
    Import(String, Import, PathBuf),
}

impl Job {
    /// what a failure is kept under, the row it shows on.
    fn key(&self) -> String {
        match self {
            Job::Add(rom) => rom.to_string_lossy().into_owned(),
            Job::Update(id) | Job::Shaders(id) | Job::Import(id, ..) => id.clone(),
        }
    }

    fn doing(&self) -> &'static str {
        match self {
            Job::Add(_) => "Adding",
            Job::Update(_) => "Updating",
            Job::Shaders(_) => "Preparing",
            Job::Import(..) => "Importing for",
        }
    }
}

/// one job, in a process group with its compilers, or a copy's thread.
struct Build {
    job: Job,
    name: String,
    child: Option<Child>,
    lines: Receiver<String>,
    progress: Progress,
    /// when the first one was counted, for the time left to go by.
    from: Option<(Instant, usize)>,
}

impl Build {
    fn start(folders: &Folders, own: &Path, job: Job, name: String, direct: bool, moves: bool) -> std::io::Result<Build> {
        let (send, lines) = mpsc::channel();
        let made = |job, child| Build { job, name, child, lines, progress: Progress::default(), from: None };
        let mut command = match &job {
            Job::Add(rom) => {
                let mut command = recompiler(folders, true);
                command.arg("add").arg(folders.root()).arg(rom).args(moves.then_some("move"));
                command
            }
            Job::Update(id) => {
                let mut command = recompiler(folders, direct);
                command.arg("update").arg(folders.root()).arg(id).env("RECOMP_ROMS", own);
                command
            }
            Job::Shaders(id) => {
                let (data, game) = (folders.saves(id), folders.game(id));
                std::fs::create_dir_all(&data)?;
                let mut command = Command::new(folders.engine().join("pocket-native"));
                command.arg(crate::SHADERS).arg(folders.rom(id)).current_dir(&game);
                command.env("ZAKURO_DATA", &data).env("ZAKURO_SHADER_MANIFEST", data.join("shaders.txt")).env("ZAKURO_VERTEX_LIST", game.join("vertex").join("vertex.txt"));
                command.env_remove("ZAKURO_RECOMPILED").env_remove("POCKET_NATIVE_LOG");
                command
            }
            Job::Import(id, what, from) => {
                let (folders, id, what, from) = (Folders::new(folders.root()), id.clone(), *what, from.clone());
                std::thread::spawn(move || {
                    let ended = installed::import(&folders, &id, what, &from, &|line| send.send(line).is_ok());
                    let _ = send.send(ended.map_or_else(|error| format!("== failed {error}"), |()| "== done".to_owned()));
                });
                return Ok(made(job, None));
            }
        };
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit()).process_group(0);
        let mut child = command.spawn()?;
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || output.lines().map_while(Result::ok).all(|line| send.send(line).is_ok()));
        Ok(made(job, Some(child)))
    }

    /// reads what it printed; how it went once it ended.
    fn poll(&mut self) -> Option<Result<(), String>> {
        loop {
            match self.lines.try_recv() {
                Ok(line) => {
                    let before = self.progress.step;
                    self.progress.take(&line);
                    if !self.progress.counted() {
                        log::info!("{line}");
                    } else if self.from.is_none() || before != self.progress.step {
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
        let error = self.progress.error.take();
        let Some(child) = &mut self.child else { return Some(error.map_or(Ok(()), Err)) };
        Some(match child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(error.unwrap_or_else(|| status.signal().map_or("it ended".to_owned(), |signal| format!("signal: {signal}")))),
            Err(error) => Err(error.to_string()),
        })
    }

    /// ends it, when it hasn't, with its compilers.
    fn end(&self) {
        if let Some(child) = &self.child {
            // SAFETY: a signal to the group this started, its leader not waited
            // for yet
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        }
    }

    fn remaining(&self) -> Option<Duration> {
        let (at, then) = self.from.filter(|_| self.progress.counted())?;
        let (done, total) = (self.progress.done, self.progress.total);
        (done > then && at.elapsed() >= Duration::from_secs(3)).then(|| at.elapsed().mul_f64((total - done) as f64 / (done - then) as f64))
    }
}

impl Drop for Build {
    /// ends it with its compilers. what they made so far is on the card for
    /// the next time.
    fn drop(&mut self) {
        if matches!(self.child.as_mut().map(Child::try_wait), Some(Ok(None))) {
            self.end();
            let _ = self.child.as_mut().map(Child::wait);
        }
    }
}

/// 3dsrecomp, with the compiler beside it where the game needs one.
fn recompiler(folders: &Folders, direct: bool) -> Command {
    let tools = folders.engine().join(folders::TOOLS);
    let llvm = tools.join("llvm");
    let mut command = Command::new(tools.join("3dsrecomp"));
    if direct {
        command.env("RECOMP_DIRECT", "1").env("RECOMP_FAR", if zakuro_core::low::possible() { "0" } else { "1" });
    }
    command.env("CC", &llvm).env("RECOMP_LD", &llvm).env("RECOMP_TARGET", "aarch64-linux-gnu").env("RECOMP_A64", "1");
    // no space in it, as it is split at them: from the card's folder
    command.current_dir(&tools).env("RECOMP_CFLAGS", "-DRECOMP_FASTMEM -ffreestanding -nostdlibinc -isystem include");
    command
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Page {
    Games,
    Add,
    Settings,
    /// a game's own, and taking it off.
    Game,
    Remove,
    Storage,
    About,
    /// a folder on the card to pick.
    Browse,
}

const TABS: [(Page, &str); 3] = [(Page::Games, "Games"), (Page::Add, "Add games"), (Page::Settings, "Settings")];

#[derive(Debug, PartialEq, Clone, Copy)]
enum Choice {
    Play,
    Update,
    Shaders,
    Settings,
    Cheats,
    Buttons,
    Mods,
    Textures,
    Save,
    Again,
    Remove,
    /// on the page that asks first.
    Cancel,
    Saves,
    RemoveNow,
}

/// the choices under the games to add.
const ADDING: [&str; 4] = ["ROM folder", "Precache shaders", "Keep original ROM", "Add"];

/// what the settings tab opens, the menu's own pages and the app's.
enum Opens {
    Menu(menu::Page),
    Own(Page),
}

const SETTINGS: [(&str, &str, Opens); 6] = [
    ("Display", "Layout, resolution, aspect ratio, filters", Opens::Menu(menu::Page::Settings)),
    ("Controls", "Button mapping, sticks, shortcuts", Opens::Menu(menu::Page::Controls)),
    ("Graphics", "Graphics API, GPU driver, frame cap", Opens::Menu(menu::Page::Device)),
    ("Multiplayer", "Download Play, local wireless, rooms", Opens::Menu(menu::Page::Multiplayer)),
    ("Storage", "ROM folder, logs, keys", Opens::Own(Page::Storage)),
    ("About", concat!("Pocket Native ", env!("CARGO_PKG_VERSION")), Opens::Own(Page::About)),
];

/// a row of the folder looked in.
#[derive(Debug, PartialEq, Clone)]
enum Row {
    /// this folder.
    Use,
    /// the texture pack there is taken out.
    Clear,
    Above,
    Folder(String),
}

#[derive(Default)]
struct Browser {
    folder: PathBuf,
    rows: Vec<Row>,
    files: usize,
    /// what goes in from it, none for the ROM folder.
    what: Option<Import>,
    from: Option<Page>,
}

struct App {
    folders: Folders,
    settings: Settings,
    settings_path: PathBuf,
    games: Vec<Installed>,
    found: Vec<Found>,
    /// the files of the games ticked to add.
    ticked: BTreeSet<PathBuf>,
    /// whether games are built without a compiler here, which adding one takes.
    direct: bool,
    free: u64,
    page: Page,
    /// the row on, of each page.
    at: [usize; 8],
    /// the game its pages are of, with what it has set.
    id: String,
    game: GameSettings,
    profile: Profile,
    menu: Menu,
    typing: Option<(Keyboard, Typing)>,
    browser: Browser,
    delete_saves: bool,
    /// a row waiting for A again.
    confirm: bool,
    /// what is to do yet, and of how many games.
    jobs: VecDeque<Job>,
    of: usize,
    /// what the player picked, the shaders after it aside.
    began: Option<Job>,
    build: Option<Build>,
    failed: HashMap<String, String>,
    note: String,
    held: HashSet<u16>,
    /// how long up or down is held.
    since: u32,
    leaves: bool,
    /// the game that plays next.
    plays: Option<String>,
}

impl App {
    fn new(folders: Folders, settings: Settings, settings_path: PathBuf) -> App {
        let direct = cfg!(all(target_os = "linux", target_arch = "aarch64", not(test)));
        crate::filters::look(&folders);
        let mut app = App {
            folders,
            settings,
            settings_path,
            games: Vec::new(),
            found: Vec::new(),
            ticked: BTreeSet::new(),
            direct,
            free: 0,
            page: Page::Games,
            at: [0; 8],
            id: String::new(),
            game: GameSettings::default(),
            profile: Profile::default(),
            menu: Menu::default(),
            typing: None,
            browser: Browser::default(),
            delete_saves: false,
            confirm: false,
            jobs: VecDeque::new(),
            of: 0,
            began: None,
            build: None,
            failed: HashMap::new(),
            note: String::new(),
            held: HashSet::new(),
            since: 0,
            leaves: false,
            plays: None,
        };
        app.reload();
        if app.games.is_empty() && app.direct {
            app.go(Page::Add);
        }
        let last = std::fs::read_to_string(app.own().join(LAST)).unwrap_or_default();
        app.show(&last);
        app
    }

    /// the app's own folder.
    fn own(&self) -> PathBuf {
        self.folders.config().join(folders::MANAGE)
    }

    fn reload(&mut self) {
        self.games = installed::list(&self.folders, &settings::built_for(&self.settings));
        self.free = installed::free(self.folders.root()).unwrap_or(u64::MAX);
        let rows = self.rows();
        let at = &mut self.at[self.page as usize];
        *at = (*at).min(rows.saturating_sub(1));
    }

    /// the list on a game.
    fn show(&mut self, id: &str) {
        if let Some(row) = self.games.iter().position(|game| game.id == id) {
            self.at[Page::Games as usize] = row + self.all();
        }
    }

    fn outdated(&self) -> usize {
        self.games.iter().filter(|game| game.outdated()).count()
    }

    /// whether Update all is there, one row above the games.
    fn all(&self) -> usize {
        (self.outdated() > 0) as usize
    }

    fn on(&self) -> usize {
        self.at[self.page as usize]
    }

    fn rows(&self) -> usize {
        match self.page {
            Page::Games => self.games.len() + self.all(),
            Page::Add => self.found.len() + ADDING.len(),
            Page::Settings => SETTINGS.len(),
            Page::Game | Page::Remove => self.choices().len(),
            Page::Storage => 3,
            Page::About => 1,
            Page::Browse => self.browser.rows.len(),
        }
    }

    /// the game its row of the list is on.
    fn listed(&self) -> Option<&Installed> {
        self.games.get(self.at[Page::Games as usize].checked_sub(self.all())?)
    }

    /// the game its own pages are of.
    fn opened(&self) -> Option<&Installed> {
        self.games.iter().find(|game| game.id == self.id)
    }

    fn choices(&self) -> Vec<Choice> {
        let Some(game) = self.opened() else { return Vec::new() };
        let (plays, new) = (game.plays(), !game.outdated());
        let choices: &[(Choice, bool)] = match self.page {
            Page::Remove => &[(Choice::Cancel, true), (Choice::Saves, game.saves > 0), (Choice::RemoveNow, true)],
            _ => &[
                (Choice::Play, plays),
                (Choice::Update, !new),
                (Choice::Shaders, plays && new && !game.shaders),
                (Choice::Settings, plays),
                (Choice::Cheats, plays),
                (Choice::Buttons, plays),
                (Choice::Mods, plays),
                (Choice::Textures, plays),
                (Choice::Save, plays),
                (Choice::Again, plays && new),
                (Choice::Remove, true),
            ],
        };
        choices.iter().filter(|(_, shown)| *shown).map(|(choice, _)| *choice).collect()
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        if !TABS.iter().any(|(tab, _)| *tab == page) {
            self.at[page as usize] = 0;
        }
        if page == Page::Add {
            self.look();
        }
    }

    fn rom_folder(&self) -> PathBuf {
        self.settings.rom_folder.clone().filter(|folder| folder.is_dir()).unwrap_or_else(|| installed::own_roms(&self.folders))
    }

    /// the games there are to add.
    fn look(&mut self) {
        self.found = installed::found(&self.folders, &self.rom_folder());
        self.ticked.retain(|path| self.found.iter().any(|game| game.path == *path));
        self.at[Page::Add as usize] = self.at[Page::Add as usize].min(self.found.len() + ADDING.len() - 1);
    }

    /// a game's pages, with its settings, cheats and mods as its start finds
    /// them.
    fn open(&mut self, id: &str) {
        self.id = id.to_owned();
        let program = u64::from_str_radix(id, 16).unwrap_or(0);
        let data = self.folders.saves(id);
        self.game = crate::game_settings(&data.join("settings.toml"), &self.folders.rom(id));
        self.profile = Profile { under: Under::OneGame, ..profile::find(&profile::titles_dir(), program).unwrap_or_default() };
        self.settings.show_screens_of(&mut self.game);
        let (cheats, _) = Cheats::load(&self.folders, &data, program, 0..0, &mut self.game.cheats);
        crate::cheats::set(cheats);
        crate::mods::set(crate::mods::Mods::load(&self.folders, program));
    }

    /// a page of the menu's over every game's settings.
    fn open_settings(&mut self, page: menu::Page) {
        self.game = GameSettings::default();
        self.profile = Profile { under: Under::AllGames, ..Profile::default() };
        self.settings.screens = self.settings.default_screens();
        self.menu.show_page(page, Under::AllGames, &self.held);
    }

    fn save(&mut self) {
        settings::save(&self.settings_path, &self.settings);
        if self.profile.under == Under::OneGame && self.opened().is_some() {
            self.settings.keep_screens(&mut self.game);
            settings::save(&self.folders.saves(&self.id).join("settings.toml"), &self.game);
        }
    }

    /// how many of the game's settings aren't as they come.
    fn changed(&self) -> usize {
        let (game, usual) = (&self.game, GameSettings::default());
        let own = [game.screens.is_some(), game.frame_cap.is_some(), game.power.is_some()].into_iter().filter(|&set| set).count();
        let options = self.profile.options.iter().filter(|option| game.options.get(&option.name).is_some_and(|&on| on != option.default)).count();
        own + options + settings::unusual(&Advanced::of(game, &self.profile), &Advanced::of(&usual, &self.profile)).len()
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

    fn start(&mut self, jobs: Vec<Job>) {
        if jobs.first().is_some_and(|job| matches!(job, Job::Import(..))) || self.ready() {
            self.failed.clear();
            (self.of, self.began, self.jobs) = (jobs.len(), jobs.first().cloned(), jobs.into());
            self.next();
        }
    }

    /// bytes a job takes on the card.
    fn needs(&self, job: &Job) -> u64 {
        match job {
            Job::Add(rom) => {
                use std::os::unix::fs::MetadataExt;
                let disk = |path: &Path| std::fs::metadata(path).ok().map(|meta| meta.dev());
                let copies = !rom.starts_with(self.folders.roms()) && (self.settings.keep_rom || disk(rom) != disk(self.folders.root()));
                NEEDS + if copies { std::fs::metadata(rom).map_or(0, |meta| meta.len()) } else { 0 }
            }
            Job::Update(id) if !self.direct => self.games.iter().find(|game| game.id == *id).map_or(0, |game| game.needs),
            Job::Update(_) => NEEDS,
            Job::Shaders(_) | Job::Import(..) => 0,
        }
    }

    fn add(&mut self) {
        let jobs: Vec<Job> = self.found.iter().filter(|game| self.ticked.contains(&game.path)).map(|game| Job::Add(game.path.clone())).collect();
        let needs = jobs.iter().map(|job| self.needs(job)).sum::<u64>();
        if jobs.is_empty() {
            self.note = "Pick a game first".to_owned();
        } else if needs > self.free {
            self.note = format!("Needs {} free", size_text(needs));
        } else {
            self.start(jobs);
        }
    }

    /// starts the next job, or says how they all went.
    fn next(&mut self) {
        while let Some(job) = self.jobs.pop_front() {
            let name = match &job {
                Job::Add(rom) => self.found.iter().find(|game| game.path == *rom).map(|game| game.name.clone()),
                Job::Update(id) | Job::Shaders(id) | Job::Import(id, ..) => self.games.iter().find(|game| game.id == *id).map(|game| game.name.clone()),
            };
            let (Some(name), key, needs) = (name, job.key(), self.needs(&job)) else { continue };
            if needs > self.free {
                self.failed.insert(key, format!("Needs {} free", size_text(needs)));
                continue;
            }
            match Build::start(&self.folders, &self.rom_folder(), job, name, self.direct, !self.settings.keep_rom) {
                Ok(build) => {
                    self.build = Some(build);
                    return;
                }
                Err(error) => {
                    log::error!("could not start on {key}, {error}");
                    self.failed.insert(key, reason(&error.to_string()));
                }
            }
        }
        let failed = self.failed.len();
        let done = self.of.saturating_sub(failed);
        let done_to = |began: &Job| if matches!(began, Job::Add(_)) { "added" } else { "updated" };
        self.note = match (&self.began, self.failed.values().next()) {
            (_, Some(why)) if self.of == 1 => why.clone(),
            (Some(began), Some(_)) => format!("{done} {}, {failed} failed", done_to(began)),
            (Some(Job::Shaders(_)), _) => "Shaders built".to_owned(),
            (Some(Job::Import(_, what, _)), _) => format!("{} imported", what.name()),
            (Some(began), _) if self.of == 1 => format!("Game {}", done_to(began)),
            (Some(began), _) => format!("{done} games {}", done_to(began)),
            (None, _) => String::new(),
        };
        // what was added is among the games now
        if self.page == Page::Add {
            self.go(if failed == 0 { Page::Games } else { Page::Add });
        }
    }

    fn stop(&mut self, note: &str) {
        self.build = None;
        self.jobs.clear();
        self.note = note.to_owned();
        self.reload();
        if self.page == Page::Add {
            self.look();
        }
    }

    /// takes up what the build did since the last look, whether there is
    /// anything new to show.
    fn poll(&mut self) -> bool {
        let Some(build) = &mut self.build else { return false };
        let before = (build.progress.step, build.progress.done);
        let Some(ended) = build.poll() else {
            let changed = before != (build.progress.step, build.progress.done);
            if menu::draining().is_some_and(|left| left < STOPS) {
                self.stop("Battery low, stopped");
                return true;
            }
            return changed;
        };
        let Some(job) = self.build.take().map(|build| build.job.clone()) else { return false };
        let had: HashSet<String> = self.games.iter().map(|game| game.id.clone()).collect();
        self.reload();
        match (ended, job) {
            // the game is there without them, a start builds the rest
            (Err(error), Job::Shaders(id)) if !matches!(self.began, Some(Job::Shaders(_))) => log::error!("{id}'s shaders were not built, {error}"),
            (Err(error), job) => {
                log::error!("{} failed, {error}", job.key());
                // the linker crashes on a full card rather than say so
                let full = !matches!(job, Job::Import(..)) && installed::free(self.folders.root()).is_some_and(|free| free < 32 << 20);
                let why = match job {
                    _ if full => "Card full".to_owned(),
                    // these are for the player as they are
                    Job::Import(..) if !error.contains("os error") => error,
                    _ => reason(&error),
                };
                if why == "Card full" {
                    let _ = std::fs::remove_dir_all(self.folders.root().join(folders::WORK));
                }
                self.failed.insert(job.key(), why);
            }
            (Ok(()), Job::Add(rom)) => {
                self.ticked.remove(&rom);
                // one built before its file went missing was among them
                let named = self.found.iter().find(|game| game.path == rom).and_then(|game| game.id.clone());
                let new: Vec<String> = self.games.iter().filter(|game| game.plays() && (!had.contains(&game.id) || named.as_ref() == Some(&game.id))).map(|game| game.id.clone()).collect();
                if let Some(id) = new.first() {
                    self.show(id);
                }
                if self.settings.precache {
                    new.into_iter().for_each(|id| self.jobs.push_front(Job::Shaders(id)));
                }
            }
            (Ok(()), Job::Update(id)) => {
                if self.settings.precache && self.games.iter().any(|game| game.id == id && game.plays()) {
                    self.jobs.push_front(Job::Shaders(id));
                }
            }
            (Ok(()), Job::Import(id, ..)) => self.open(&id),
            (Ok(()), Job::Shaders(_)) => {}
        }
        self.next();
        true
    }

    /// the buttons held now, and a finger on the keyboard when that is up;
    /// whether there is anything new to show.
    fn step(&mut self, mut keys: HashSet<u16>, finger: Option<(f32, f32)>) -> bool {
        if let Some((open, asks)) = &mut self.typing {
            let outcome = open.input(&keys, finger);
            let asks = *asks;
            self.held = keys;
            match outcome {
                Outcome::Answer(text, button) => {
                    let next = asks.take(text, button, &mut self.settings, &mut self.menu, &self.profile);
                    self.typing = next.map(|asks| (asks.keyboard(&self.settings, &self.held, finger.is_some()), asks));
                }
                Outcome::None | Outcome::Paste => return false,
                Outcome::Redraw => {}
            }
            return true;
        }
        if !self.menu.binding() {
            for (stick, key) in LEFT_STICK.into_iter().zip([UP, DOWN, LEFT, RIGHT]) {
                if keys.contains(&stick) {
                    keys.insert(key);
                }
            }
        }
        let held = std::mem::replace(&mut self.held, keys.clone());
        if self.menu.open {
            return self.step_menu(&keys);
        }
        // up and down go on while held, as in the menu
        let moving = [UP, DOWN].into_iter().find(|key| keys.contains(key) && held.contains(key));
        self.since = if moving.is_some() { self.since + 1 } else { 0 };
        let again = moving.filter(|_| self.since >= 18 && self.since.is_multiple_of(5));
        let mut new = false;
        for key in [UP, DOWN, LEFT, RIGHT, L1, R1, A, B, X, START] {
            if !self.menu.open && !self.leaves && (again == Some(key) || keys.contains(&key) && !held.contains(&key)) {
                self.input(key);
                new = true;
            }
        }
        new
    }

    fn step_menu(&mut self, keys: &HashSet<u16>) -> bool {
        match self.menu.input(keys, &mut self.settings, &mut self.game, &self.profile) {
            Action::None => return false,
            Action::Type(asks) => self.typing = Some((asks.keyboard(&self.settings, keys, false), asks)),
            Action::SaveReport => {
                let id = self.id.clone();
                let said = self.report(&id);
                self.menu.say(said);
            }
            Action::ImportMod => {
                self.menu.open = false;
                self.browse(Some(Import::Mod));
            }
            Action::DownloadPlay => {
                self.menu.open = false;
                self.play(folders::DOWNLOAD_PLAY);
            }
            _ => {}
        }
        if !self.menu.open {
            self.save();
            // another driver's shaders are others
            self.reload();
        }
        true
    }

    fn report(&self, id: &str) -> &'static str {
        match crate::report::save(&self.folders, id, &self.folders.saves(id)) {
            Ok(()) => "Saved report.txt",
            Err(error) => {
                log::warn!("could not save report.txt, {error}");
                "Could not save the report"
            }
        }
    }

    fn play(&mut self, id: &str) {
        (self.plays, self.leaves) = (Some(id.to_owned()), true);
    }

    /// a button just pressed, on a page of the app's own.
    fn input(&mut self, key: u16) {
        if let Some(build) = &self.build {
            if key == B {
                // a compiler goes on where it was
                let goes_on = matches!(build.job, Job::Update(_)) && !self.direct;
                self.stop(if goes_on { "Stopped, continues next time" } else { "Stopped" });
            }
            return;
        }
        self.note.clear();
        let (rows, asked) = (self.rows().max(1), std::mem::take(&mut self.confirm));
        let tab = TABS.iter().position(|(page, _)| *page == self.page);
        match key {
            UP | DOWN => self.at[self.page as usize] = (self.on() + if key == UP { rows - 1 } else { 1 }) % rows,
            L1 | R1 => {
                let shown: Vec<Page> = TABS.iter().map(|(page, _)| *page).filter(|page| self.direct || *page != Page::Add).collect();
                if let Some(at) = shown.iter().position(|page| *page == self.page) {
                    self.go(shown[(at + if key == L1 { shown.len() - 1 } else { 1 }) % shown.len()]);
                }
            }
            B if tab.is_some() => self.leaves = true,
            B => self.back(),
            X if self.page == Page::Games => match self.listed() {
                Some(game) if game.plays() => {
                    let id = game.id.clone();
                    self.play(&id);
                }
                Some(game) => self.note = if game.rom == 0 { "ROM missing" } else { "Plays from Download Play" }.to_owned(),
                None => {}
            },
            X if self.page == Page::Add => {
                let all = self.found.iter().all(|game| self.ticked.contains(&game.path));
                self.ticked = if all { BTreeSet::new() } else { self.found.iter().map(|game| game.path.clone()).collect() };
            }
            START if self.page == Page::Add => self.add(),
            LEFT | RIGHT | A => self.pick(key == A, asked),
            _ => {}
        }
    }

    fn back(&mut self) {
        match self.page {
            Page::Remove => self.go(Page::Game),
            // onto the row it was opened from
            Page::Browse => self.page = self.browser.from.unwrap_or(Page::Games),
            Page::Storage | Page::About => self.go(Page::Settings),
            _ => self.go(Page::Games),
        }
    }

    /// A on the row, or left and right on one that switches.
    fn pick(&mut self, a: bool, asked: bool) {
        let on = self.on();
        match self.page {
            Page::Games if a && !self.games.is_empty() => match self.listed().map(|game| game.id.clone()) {
                None => self.start(self.games.iter().filter(|game| game.outdated()).map(|game| Job::Update(game.id.clone())).collect()),
                Some(id) => {
                    self.open(&id);
                    self.go(Page::Game);
                }
            },
            Page::Add if on < self.found.len() => {
                let path = self.found[on].path.clone();
                if a && !self.ticked.remove(&path) {
                    self.ticked.insert(path);
                }
            }
            Page::Add => {
                match on - self.found.len() {
                    0 if a => return self.browse(None),
                    1 => self.settings.precache = !self.settings.precache,
                    2 => self.settings.keep_rom = !self.settings.keep_rom,
                    3 if a => return self.add(),
                    _ => return,
                }
                settings::save(&self.settings_path, &self.settings);
            }
            Page::Settings if a => match SETTINGS[on].2 {
                Opens::Menu(page) => self.open_settings(page),
                Opens::Own(page) => self.go(page),
            },
            Page::Storage if a => match on {
                0 => self.browse(None),
                1 => {
                    if let Some(id) = self.last_run() {
                        self.note = self.report(&id).to_owned();
                    }
                }
                _ => {}
            },
            Page::Browse if a => self.pick_folder(on, asked),
            Page::Game | Page::Remove => {
                let id = self.id.clone();
                match self.choices().get(on) {
                    Some(Choice::Saves) => self.delete_saves = !self.delete_saves,
                    Some(choice) if a => match choice {
                        Choice::Play => self.play(&id),
                        Choice::Update | Choice::Again => self.start(vec![Job::Update(id)]),
                        Choice::Shaders => self.start(vec![Job::Shaders(id)]),
                        Choice::Settings => self.menu.show_page(menu::Page::OneGame, Under::OneGame, &self.held),
                        Choice::Cheats => self.menu.show_page(menu::Page::Cheats, Under::OneGame, &self.held),
                        Choice::Buttons => self.menu.show_page(menu::Page::Buttons, Under::OneGame, &self.held),
                        Choice::Mods => self.menu.show_page(menu::Page::Mods, Under::OneGame, &self.held),
                        Choice::Textures => self.browse(Some(Import::Textures)),
                        Choice::Save => self.browse(Some(Import::Save)),
                        Choice::Remove => {
                            self.delete_saves = false;
                            self.go(Page::Remove);
                        }
                        Choice::Cancel => self.back(),
                        Choice::RemoveNow => self.remove(),
                        Choice::Saves => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn remove(&mut self) {
        let Some(name) = self.opened().map(|game| game.name.clone()) else { return };
        self.note = match installed::remove(&self.folders, &self.id, self.delete_saves) {
            Ok(()) => format!("{name} removed"),
            Err(error) => {
                log::error!("could not remove {}, {error}", self.id);
                format!("Could not remove {name}")
            }
        };
        self.page = Page::Games;
        self.reload();
    }

    /// the game run last, by its log.
    fn last_run(&self) -> Option<String> {
        let time = |game: &&Installed| std::fs::metadata(self.folders.saves(&game.id).join("log.txt")).and_then(|meta| meta.modified()).ok();
        self.games.iter().filter(|game| time(game).is_some()).max_by_key(time).map(|game| game.id.clone())
    }

    /// a folder to pick, from where the last one was.
    fn browse(&mut self, what: Option<Import>) {
        let start = match what {
            None => self.rom_folder(),
            Some(_) if self.browser.what.is_some() && self.browser.folder.is_dir() => self.browser.folder.clone(),
            Some(_) => self.rom_folder(),
        };
        (self.browser.what, self.browser.from) = (what, Some(self.page));
        self.page = Page::Browse;
        self.look_in(start.canonicalize().unwrap_or(start), None);
    }

    /// the folder shown, on the row of the one come from.
    fn look_in(&mut self, folder: PathBuf, from: Option<Row>) {
        let entries: Vec<_> = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path().is_dir())).filter(|(name, _)| !name.starts_with('.')).collect();
        let mut inside: Vec<String> = entries.iter().filter(|(_, folder)| *folder).map(|(name, _)| name.clone()).collect();
        inside.sort_by_key(|name| name.to_lowercase());
        let pack = self.browser.what == Some(Import::Textures) && self.folders.textures(&self.id).is_dir();
        let top = [(Row::Use, true), (Row::Clear, pack), (Row::Above, folder.parent().is_some())];
        self.browser.rows = top.into_iter().filter(|(_, shown)| *shown).map(|(row, _)| row).chain(inside.into_iter().map(Row::Folder)).collect();
        self.browser.files = entries.iter().filter(|(_, folder)| !folder).count();
        self.browser.folder = folder;
        self.at[Page::Browse as usize] = from.and_then(|from| self.browser.rows.iter().position(|row| *row == from)).unwrap_or(0);
    }

    fn pick_folder(&mut self, on: usize, asked: bool) {
        let folder = self.browser.folder.clone();
        match self.browser.rows.get(on).cloned() {
            Some(Row::Folder(name)) => self.look_in(folder.join(name), None),
            Some(Row::Above) => {
                let from = folder.file_name().map(|name| Row::Folder(name.to_string_lossy().into_owned()));
                self.look_in(folder.parent().unwrap_or(&folder).to_owned(), from);
            }
            Some(Row::Clear) if !asked => self.confirm = true,
            Some(Row::Clear) => {
                self.note = match std::fs::remove_dir_all(self.folders.textures(&self.id)) {
                    Ok(()) => "Texture pack removed".to_owned(),
                    Err(error) => reason(&error.to_string()),
                };
                self.back();
            }
            Some(Row::Use) => {
                self.back();
                match self.browser.what {
                    Some(what) => self.start(vec![Job::Import(self.id.clone(), what, folder)]),
                    None => {
                        self.settings.rom_folder = Some(folder);
                        settings::save(&self.settings_path, &self.settings);
                        self.look();
                    }
                }
            }
            None => {}
        }
    }
}

impl App {
    /// a game's line under its name.
    fn state(&self, game: &Installed) -> (String, [u8; 3]) {
        match self.failed.get(&game.id) {
            Some(failed) => (failed.clone(), WARNING),
            None if game.rom == 0 => ("ROM missing".to_owned(), WARNING),
            None if game.outdated() => ("Update available".to_owned(), ACCENT),
            None if game.plays() && !game.shaders => ("Shaders not built".to_owned(), WARNING),
            None => ("Up to date".to_owned(), DIM),
        }
    }

    fn draw(&self, canvas: &mut Canvas) {
        let (width, height) = (PANEL.0 as f32, PANEL.1 as f32);
        if let (true, None) = (self.menu.open, &self.build) {
            let title = self.opened().filter(|_| self.profile.under == Under::OneGame).map_or("", |game| named(canvas, game));
            return self.menu.draw(canvas, &self.settings, &self.game, &self.profile, title);
        }
        canvas.fill([0.0, 0.0, width, height], rgba(menu::PANEL, 255));
        if let Some(build) = &self.build {
            return self.draw_build(canvas, build);
        }
        let free = if self.free == u64::MAX { String::new() } else { format!("{} free", size_text(self.free)) };
        let heading = match self.page {
            Page::Game | Page::Remove => self.opened().map_or("", |game| named(canvas, game)).to_owned(),
            Page::Storage => "Storage".to_owned(),
            Page::About => "About".to_owned(),
            Page::Browse => self.browser.what.map_or("ROM folder".to_owned(), |what| format!("Import {}", what.name().to_lowercase())),
            _ => String::new(),
        };
        if heading.is_empty() {
            self.draw_tabs(canvas);
        } else {
            let heading = menu::shortened(canvas, BIG, &heading, width - 110.0 - canvas.measure(SMALL, &free));
            menu::header(canvas, &heading);
        }
        canvas.text(SMALL, &free, width - 20.0, 14.0, rgba(DIM, 255), true);
        let hint = match self.page {
            Page::Games => "A Open   X Play   B Quit",
            Page::Add => "A Select   X All   START Add   B Quit",
            Page::Settings => "A Open   B Quit",
            Page::About => "B Back",
            _ => "A Select   B Back",
        };
        match self.page {
            Page::Games => self.draw_games(canvas),
            Page::Add => self.draw_add(canvas),
            Page::Settings => self.draw_settings(canvas),
            Page::Game | Page::Remove => self.draw_game(canvas),
            Page::Storage => self.draw_storage(canvas),
            Page::About => self.draw_about(canvas),
            Page::Browse => self.draw_browser(canvas),
        }
        canvas.text(SMALL, hint, width - 20.0, height - 26.0, rgba(DIM, 255), true);
        let note = if self.confirm { "Press A again to remove it" } else { &self.note };
        let note = menu::shortened(canvas, SMALL, note, width - 60.0 - canvas.measure(SMALL, hint));
        canvas.text(SMALL, &note, 20.0, height - 26.0, rgba(WARNING, 255), false);
    }

    fn draw_build(&self, canvas: &mut Canvas, build: &Build) {
        let (width, height) = (PANEL.0 as f32, PANEL.1 as f32);
        let doing = self.began.as_ref().map_or("", Job::doing);
        let name = if canvas.draws(&build.name) { build.name.clone() } else { build.job.key() };
        let title = menu::shortened(canvas, BIG, &format!("{doing} {name}"), width - 40.0);
        let (line, part) = build.progress.said();
        let games = (self.of > 1).then(|| format!("Game {} of {}", self.of - self.jobs.len(), self.of));
        let left = build.remaining().map(menu::time_left);
        let logo = 100.0;
        canvas.color_logo((width - logo) / 2.0, height / 2.0 - 52.0 - logo, logo);
        menu::bar(canvas, PANEL, &title, part, [&line, &games.into_iter().chain(left).collect::<Vec<_>>().join(", "), "Press B to stop"]);
    }

    fn draw_tabs(&self, canvas: &mut Canvas) {
        canvas.fill([0.0, 0.0, PANEL.0 as f32, 44.0], rgba(HEADER, 255));
        canvas.color_logo(14.0, 5.0, 34.0);
        canvas.text(SMALL, "L", 62.0, 14.0, rgba(DIM, 255), false);
        let mut x = 88.0;
        for (page, name) in TABS.iter().filter(|(page, _)| self.direct || *page != Page::Add) {
            let (wide, on) = (canvas.measure(BIG, name), *page == self.page);
            if on {
                canvas.fill([x - 10.0, 6.0, x + wide + 10.0, 38.0], rgba(HIGHLIGHT, 255));
            }
            canvas.text(BIG, name, x, 10.0, rgba(if on { TEXT } else { DIM }, 255), false);
            x += wide + 32.0;
        }
        canvas.text(SMALL, "R", x - 6.0, 14.0, rgba(DIM, 255), false);
    }

    fn draw_games(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        if self.games.is_empty() {
            canvas.text(BIG, "No games", 20.0, 64.0, rgba(DIM, 255), false);
        }
        for (line, row, top) in shown(canvas, self.on(), self.rows(), ROWS) {
            let Some(game) = row.checked_sub(self.all()).map(|index| &self.games[index]) else {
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
        let (width, on) = (PANEL.0 as f32, self.on());
        if self.found.is_empty() {
            canvas.text(BIG, "No new games", 20.0, 64.0, rgba(DIM, 255), false);
            canvas.text(SMALL, "Copy .3ds, .cia or .cci files into the ROM folder.", 20.0, 96.0, rgba(DIM, 255), false);
        }
        let in_list = on.min(self.found.len().saturating_sub(1));
        for (line, row, top) in shown_lit(canvas, in_list, self.found.len(), ADDS, on < self.found.len()) {
            let game = &self.found[row];
            canvas.fill([24.0, top + 16.0, 44.0, top + 36.0], rgba(DIM, 255));
            canvas.fill([26.0, top + 18.0, 42.0, top + 34.0], rgba(menu::PANEL, 255));
            if self.ticked.contains(&game.path) {
                canvas.fill([29.0, top + 21.0, 39.0, top + 31.0], rgba(ACCENT, 255));
            }
            if let Some(icon) = &game.icon {
                canvas.picture(line as u64, [48, 48], icon, [60.0, top + 4.0, 104.0, top + 48.0]);
            }
            let size = size_text(game.size);
            let room = width - 156.0 - canvas.measure(SMALL, &size);
            canvas.text(BIG, &menu::shortened(canvas, BIG, game.shown(canvas), room), 116.0, top + 4.0, rgba(TEXT, 255), false);
            let (state, color) = match self.failed.get(&Job::Add(game.path.clone()).key()) {
                Some(failed) => (failed.clone(), WARNING),
                None => (game.file(), DIM),
            };
            canvas.text(SMALL, &menu::shortened(canvas, SMALL, &state, room), 116.0, top + 28.0, rgba(color, 255), false);
            canvas.text(SMALL, &size, width - 20.0, top + 17.0, rgba(DIM, 255), true);
        }
        canvas.fill([20.0, 268.0, width - 20.0, 269.0], rgba([32, 48, 72], 255));
        let ticked: Vec<&Found> = self.found.iter().filter(|game| self.ticked.contains(&game.path)).collect();
        let switch = |on: bool| if on { "On" } else { "Off" }.to_owned();
        for (index, name) in ADDING.iter().enumerate() {
            let (name, value) = match index {
                0 => ((*name).to_owned(), self.rom_folder().display().to_string()),
                1 => ((*name).to_owned(), switch(self.settings.precache)),
                2 => ((*name).to_owned(), switch(self.settings.keep_rom)),
                _ => match ticked.len() {
                    0 => ((*name).to_owned(), String::new()),
                    count => (format!("Add {count} game{}", if count == 1 { "" } else { "s" }), size_text(ticked.iter().map(|game| game.size).sum())),
                },
            };
            option(canvas, 280.0 + index as f32 * 36.0, [8.0, width - 8.0], on == self.found.len() + index, &name, &value, if index == 0 || index == 3 { DIM } else { TEXT });
        }
    }

    fn draw_settings(&self, canvas: &mut Canvas) {
        for (_, row, top) in shown(canvas, self.on(), SETTINGS.len(), ROWS) {
            canvas.text(BIG, SETTINGS[row].0, 20.0, top + 4.0, rgba(TEXT, 255), false);
            canvas.text(SMALL, SETTINGS[row].1, 20.0, top + 28.0, rgba(DIM, 255), false);
        }
    }

    fn draw_game(&self, canvas: &mut Canvas) {
        let (width, Some(game)) = (PANEL.0 as f32, self.opened()) else { return };
        if let Some((across, down, pixels)) = &game.icon {
            canvas.picture(0, [*across, *down], pixels, [20.0, 58.0, 116.0, 154.0]);
        }
        let removing = self.page == Page::Remove;
        let size = game.build + game.rom + game.saves;
        let (first, (second, color)) = match removing {
            true => ("Remove this game?".to_owned(), (format!("Deletes its ROM too, frees {}", size_text(size - if self.delete_saves { 0 } else { game.saves })), DIM)),
            false => (format!("Version {}   {}", if game.built.is_empty() { "unknown" } else { &game.built }, size_text(size)), self.state(game)),
        };
        canvas.text(SMALL, &first, 132.0, 62.0, rgba(if removing { TEXT } else { DIM }, 255), false);
        canvas.text(SMALL, &menu::shortened(canvas, SMALL, &second, width - 152.0), 132.0, 84.0, rgba(color, 255), false);
        let choices = self.choices();
        let tall = (326.0 / choices.len().max(1) as f32).min(34.0);
        for (index, choice) in choices.into_iter().enumerate() {
            let (name, value) = match choice {
                Choice::Play => ("Play", String::new()),
                Choice::Update => ("Update", env!("CARGO_PKG_VERSION").to_owned()),
                Choice::Shaders => ("Build shaders", String::new()),
                Choice::Settings => ("Settings", some(self.changed(), "changed", "Default")),
                Choice::Cheats => {
                    let cheats = crate::cheats::lock();
                    let on = cheats.list.iter().filter(|cheat| cheat.enabled).count();
                    ("Cheats", if cheats.list.is_empty() { "None".to_owned() } else { format!("{on} of {} on", cheats.list.len()) })
                }
                Choice::Buttons => ("Button mapping", some(self.game.buttons.len(), "changed", "Default")),
                Choice::Mods => {
                    let mods = crate::mods::lock();
                    ("Mods", if mods.list.is_empty() { "None".to_owned() } else { format!("{} of {} on", mods.on(), mods.list.len()) })
                }
                Choice::Textures => ("Texture pack", if self.folders.textures(&self.id).is_dir() { "On" } else { "None" }.to_owned()),
                Choice::Save => ("Import save", String::new()),
                Choice::Again => ("Build again", String::new()),
                Choice::Remove | Choice::RemoveNow => ("Remove", String::new()),
                Choice::Cancel => ("Cancel", String::new()),
                Choice::Saves => ("Saves", if self.delete_saves { "Delete" } else { "Keep" }.to_owned()),
            };
            let color = if choice == Choice::Saves { if self.delete_saves { WARNING } else { TEXT } } else { DIM };
            option_in(canvas, 116.0 + index as f32 * tall, tall, [132.0, 612.0], index == self.on(), name, &value, color);
        }
    }

    fn draw_storage(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        let last = self.last_run().and_then(|id| self.games.iter().find(|game| game.id == id)).map_or("No game played yet".to_owned(), |game| named(canvas, game).to_owned());
        let keys = [self.rom_folder(), self.folders.root().to_owned()].iter().any(|place| place.join("aes_keys.txt").is_file());
        let rows = [
            ("ROM folder", self.rom_folder().display().to_string(), "Where new games are looked for."),
            ("Save report", last, "The last game's logs in report.txt, in the Pocket Native folder, for a bug report."),
            ("Console keys", if keys { "Found" } else { "None" }.to_owned(), "Your console's aes_keys.txt in the ROM folder. Only encrypted games need it."),
        ];
        for (index, (name, value, _)) in rows.iter().enumerate() {
            option(canvas, 56.0 + index as f32 * 36.0, [8.0, width - 8.0], index == self.on(), name, value, DIM);
        }
        canvas.fill([0.0, 408.0, width, 409.0], rgba([32, 48, 72], 255));
        for (line, text) in menu::wrap(canvas, SMALL, rows[self.on().min(2)].2, width - 40.0).iter().take(2).enumerate() {
            canvas.text(SMALL, text, 20.0, 415.0 + line as f32 * menu::line_height(canvas), rgba(DIM, 255), false);
        }
    }

    fn draw_about(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        canvas.color_logo((width - 120.0) / 2.0, 70.0, 120.0);
        let middle = |canvas: &mut Canvas, size: usize, text: &str, y: f32, color: [u8; 3]| canvas.text(size, text, (width - canvas.measure(size, text)) / 2.0, y, rgba(color, 255), false);
        middle(canvas, BIG, concat!("Pocket Native ", env!("CARGO_PKG_VERSION")), 210.0, TEXT);
        middle(canvas, SMALL, "github.com/whovian64/pocket-native", 240.0, DIM);
        middle(canvas, SMALL, settings::gpu(), 280.0, DIM);
        middle(canvas, SMALL, "Licenses and credits are in the engine folder.", 320.0, DIM);
    }

    fn draw_browser(&self, canvas: &mut Canvas) {
        let width = PANEL.0 as f32;
        let folder = self.browser.folder.display().to_string();
        canvas.text(SMALL, &menu::shortened_front(canvas, SMALL, &folder, width - 40.0), 20.0, 52.0, rgba(DIM, 255), false);
        let rows = &self.browser.rows;
        let fits = 9;
        let first = (self.on() + 1).saturating_sub(fits).max(self.on().saturating_sub(fits / 2)).min(rows.len().saturating_sub(fits));
        for (index, row) in rows.iter().enumerate().skip(first).take(fits) {
            let files = match self.browser.files {
                1 => "1 file".to_owned(),
                files => format!("{files} files"),
            };
            let (name, value) = match row {
                Row::Use => ("Use this folder", files),
                Row::Clear => ("Remove texture pack", String::new()),
                Row::Above => ("Previous folder", String::new()),
                Row::Folder(name) => (name.as_str(), "→".to_owned()),
            };
            let name = menu::shortened(canvas, BIG, name, width - 140.0);
            option(canvas, 76.0 + (index - first) as f32 * 36.0, [8.0, width - 8.0], index == self.on(), &name, &value, DIM);
        }
        let help = match self.browser.what {
            Some(Import::Save) => "A save folder from Checkpoint, JKSM or Citra. The save there is now is kept.",
            Some(Import::Textures) => "A Citra or Azahar texture pack folder. It replaces the one there is.",
            Some(Import::Mod) => "A folder with a romfs folder, code.ips or code.bps in it.",
            None => "New games are looked for in this folder.",
        };
        canvas.text(SMALL, help, 20.0, 424.0, rgba(DIM, 255), false);
    }
}

/// how many of something, or what none is.
fn some(count: usize, what: &str, none: &str) -> String {
    if count == 0 { none.to_owned() } else { format!("{count} {what}") }
}

/// a row with a value at its right, lit when it is the one on.
fn option(canvas: &mut Canvas, top: f32, across: [f32; 2], on: bool, name: &str, value: &str, color: [u8; 3]) {
    option_in(canvas, top, menu::TALL, across, on, name, value, color);
}

#[allow(clippy::too_many_arguments)]
fn option_in(canvas: &mut Canvas, top: f32, tall: f32, [left, right]: [f32; 2], on: bool, name: &str, value: &str, color: [u8; 3]) {
    if on {
        canvas.fill([left, top, right, top + tall - 2.0], rgba(HIGHLIGHT, 255));
    }
    let text = top + (tall - 2.0 - 22.0) / 2.0;
    canvas.text(BIG, name, left + 12.0, text, rgba(TEXT, 255), false);
    let room = right - left - 48.0 - canvas.measure(BIG, name);
    let value = menu::shortened_front(canvas, BIG, value, room);
    canvas.text(BIG, &value, right - 12.0, text, rgba(if on { TEXT } else { color }, 255), true);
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
fn shown(canvas: &mut Canvas, on: usize, rows: usize, fits: usize) -> impl Iterator<Item = (usize, usize, f32)> {
    shown_lit(canvas, on, rows, fits, true)
}

fn shown_lit(canvas: &mut Canvas, on: usize, rows: usize, fits: usize, lit: bool) -> impl Iterator<Item = (usize, usize, f32)> {
    let first = (on + 1).saturating_sub(fits).max(on.saturating_sub(fits / 2)).min(rows.saturating_sub(fits));
    let top = move |line: usize| 50.0 + line as f32 * ROW;
    if rows > 0 && lit {
        let top = top(on - first);
        canvas.fill([8.0, top, PANEL.0 as f32 - 8.0, top + ROW], rgba(HIGHLIGHT, 255));
    }
    (first..rows).take(fits).enumerate().map(move |(line, row)| (line, row, top(line)))
}

/// the game's name, its id for one the font has nothing of.
fn named<'a>(canvas: &Canvas, game: &'a Installed) -> &'a str {
    if canvas.draws(&game.name) { &game.name } else { &game.id }
}

/// shows the app till the player leaves it. the exit code, a game to play next
/// left for the launcher.
pub fn run(system: &mut System, font: &Font, settings: Settings, settings_path: &Path, pad: &Mutex<Pad>, folders: Folders) -> i32 {
    let mut app = App::new(folders, settings, settings_path.to_owned());
    log::info!("{} games, {} to update, {} free", app.games.len(), app.outdated(), size_text(app.free));
    app.held = pad.lock().unwrap().keys.clone();
    let (mut redraw, mut drawn) = (true, Instant::now());
    let mut overlay = None;
    while !app.leaves && !input::QUIT.load(std::sync::atomic::Ordering::Relaxed) {
        let (mut keys, axes, fingers, second_touch) = {
            let mut pad = pad.lock().unwrap();
            let keys: HashSet<u16> = pad.keys.union(&pad.pressed).copied().collect();
            let fingers: Vec<(i32, f32, f32)> = pad.fingers.iter().chain(&pad.lifted).copied().collect();
            pad.pressed.clear();
            pad.lifted.clear();
            (keys, pad.axes, fingers, pad.second_touch)
        };
        input::stick_keys(&mut keys, &app.held, &axes, &app.settings);
        let finger = app.typing.is_some().then(|| crate::on_keyboard(&app.settings, second_touch, &fingers)).flatten();
        redraw |= app.step(keys, finger);
        redraw |= app.poll();
        // the time left goes down between two files too
        if redraw || app.build.is_some() && drawn.elapsed() >= Duration::from_secs(1) {
            let mut canvas = Canvas::new(font, PANEL);
            match &app.typing {
                Some((open, _)) => open.draw(&mut canvas),
                None => {
                    canvas = canvas.sized(app.settings.text_size);
                    app.draw(&mut canvas);
                }
            }
            let mut finished = canvas.finish();
            finished.bottom = app.typing.is_some();
            overlay = Some(Arc::new(finished));
            (redraw, drawn) = (false, Instant::now());
        }
        let areas = if app.typing.is_some() { crate::layout::typing(&app.settings) } else { crate::layout::shown(&app.settings) };
        system.present_panel(areas, None, crate::overlays(&overlay, &None), app.settings.smooth, None, false);
        // what builds has the processor
        std::thread::sleep(Duration::from_millis(if app.build.is_some() { 50 } else { 16 }));
    }
    if app.menu.open {
        app.save();
    }
    let Some(id) = &app.plays else { return 0 };
    let _ = std::fs::create_dir_all(app.own()).and_then(|()| std::fs::write(app.own().join(LAST), id));
    match std::fs::write(app.folders.engine().join("next"), id) {
        Ok(()) => crate::NEXT,
        Err(error) => {
            log::error!("could not start {id}, {error}");
            1
        }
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
        assert_eq!(progress.said(), ("Recompiling".into(), 0.0));
        progress.take("compiled 3 of 12");
        assert_eq!(progress, Progress { step: "Compiling", done: 3, total: 12, error: None });
        progress.take("shaders 312 of 1248");
        assert_eq!(progress.said(), ("Building shaders 312 of 1248".into(), 0.25));
        progress.take("== failed title.so, No space left on device (os error 28)");
        assert_eq!(reason(progress.error.as_deref().unwrap()), "Card full");
        assert_eq!(reason("no ROM at roms/0004000000AA0100.3ds"), "ROM missing");
        assert_eq!(reason("clang, signal: 9 (SIGKILL)"), "Not enough memory");
        assert_eq!(reason("a function too big to compile here, update on a PC"), "Too big, update on a PC");
        assert_eq!(reason("another update is still running"), "Already updating");
        assert_eq!(reason("something else"), "Failed, see log.txt");
    }

    /// an app of the card, alone with the cheats and mods it shows.
    struct Alone(App, #[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl std::ops::Deref for Alone {
        type Target = App;
        fn deref(&self) -> &App {
            &self.0
        }
    }

    impl std::ops::DerefMut for Alone {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.0
        }
    }

    fn app(folders: &Folders, precache: bool) -> Alone {
        let one = crate::menu::tests::CHEATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut app = App::new(Folders::new(folders.root()), Settings { precache, ..Settings::default() }, folders.config().join("settings.toml"));
        app.direct = true;
        Alone(app, one)
    }

    /// the buttons pressed one after the other, each let go before the next.
    fn press(app: &mut App, keys: &[u16]) {
        for &key in keys {
            app.step(HashSet::from([key]), None);
            app.step(HashSet::new(), None);
        }
    }

    /// a stand-in for the recompiler, or for the engine that builds shaders.
    fn tool(path: PathBuf, script: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn recompiler_of(folders: &Folders) -> PathBuf {
        folders.engine().join(folders::TOOLS).join("3dsrecomp")
    }

    /// polls till no game builds or is so far.
    fn until(app: &mut App, seconds: u64, there: impl Fn(&App) -> bool) {
        let started = Instant::now();
        while !there(app) {
            assert!(started.elapsed() < Duration::from_secs(seconds), "it took too long");
            app.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// stopped with what it started, then run to its end, then failing on one
    /// game and going on to the next.
    #[test]
    fn updates_stop_go_on_and_fail_one_by_one() {
        let (dir, folders) = card("update");
        let tools = folders.engine().join(folders::TOOLS);
        let mut app = app(&folders, false);
        app.direct = false;
        // apple, the first under Update all, whose own first is Play
        tool(recompiler_of(&folders), "sleep 100 & echo $! > pid; echo 'compiled 1 of 3'; wait");
        press(&mut app, &[DOWN, A, DOWN, A]);
        until(&mut app, 20, |app| app.build.as_ref().is_some_and(|build| build.progress.done == 1));
        let ended = || {
            let (pid, started) = (std::fs::read_to_string(tools.join("pid")).unwrap(), Instant::now());
            while std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|stat| !stat.contains(") Z ")) {
                assert!(started.elapsed() < Duration::from_secs(5), "its compiler runs on");
            }
        };
        press(&mut app, &[DOWN, A, X, START]);
        assert!(app.build.is_some() && !app.leaves, "only B stops it");
        press(&mut app, &[B]);
        assert!(app.build.is_none() && app.page == Page::Game && app.outdated() == 2);
        assert_eq!(app.note, "Stopped, continues next time");
        ended();

        // the kernel took it for its memory and left its compiler
        tool(recompiler_of(&folders), "sleep 100 >/dev/null 2>&1 & echo $! > pid; echo 'compiled 1 of 3'; kill -9 $$");
        press(&mut app, &[A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.failed.get(TWO).map(String::as_str), app.note.as_str()), (Some("Not enough memory"), "Not enough memory"));
        ended();

        let done = format!("printf '%s' '{}' > \"$2/games/$3/built.txt\"; echo '== done'", env!("CARGO_PKG_VERSION"));
        tool(recompiler_of(&folders), &done);
        press(&mut app, &[A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.note.as_str(), app.outdated()), ("Game updated", 1));

        std::fs::remove_file(folders.game(TWO).join("built.txt")).unwrap();
        app.reload();
        app.at[Page::Games as usize] = 0;
        tool(recompiler_of(&folders), &format!("if [ $3 = {TWO} ]; then echo '== failed title.so, os error 28'; exit 1; fi; {done}"));
        press(&mut app, &[B, UP, UP]);
        app.at[Page::Games as usize] = 0;
        press(&mut app, &[A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.note.as_str(), app.failed.get(TWO).map(String::as_str)), ("1 updated, 1 failed", Some("Card full")));
        assert!(!app.failed.contains_key(ONE));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the games around the folder that aren't built, ticked and built one
    /// after the other, each with its shaders.
    #[test]
    fn games_are_added_with_their_shaders() {
        let (dir, folders) = card("add");
        let tools = folders.engine().join(folders::TOOLS);
        // apple's own file and two new games', which name nothing
        let new = ["0004000000AA0300", "0004000000AA0400"];
        for (id, file) in [(TWO, "apple.3ds"), (new[0], "a new one.3DS"), (new[1], "b new one.3ds")] {
            std::fs::write(dir.join(file), installed::tests::image(id)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "text").unwrap();
        let mut app = app(&folders, true);
        press(&mut app, &[R1]);
        assert_eq!((app.page, app.found.iter().map(|game| game.name.as_str()).collect::<Vec<_>>()), (Page::Add, vec!["a new one", "b new one"]));
        press(&mut app, &[START]);
        assert!(app.build.is_none() && app.note == "Pick a game first");
        // what it takes up: nothing twice from roms, or moved there
        let size = std::fs::metadata(dir.join("a new one.3DS")).unwrap().len();
        assert_eq!(app.needs(&Job::Add(dir.join("a new one.3DS"))), NEEDS + size);
        assert_eq!(app.needs(&Job::Add(folders.rom(TWO))), NEEDS);
        app.settings.keep_rom = false;
        assert_eq!(app.needs(&Job::Add(dir.join("a new one.3DS"))), NEEDS);
        app.settings.keep_rom = true;

        tool(recompiler_of(&folders), "echo \"$@\" > args; echo '== failed the .cia is encrypted'; exit 1");
        press(&mut app, &[A, START]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.page, app.note.as_str(), app.ticked.len()), (Page::Add, "Encrypted ROM", 1));
        let args = || std::fs::read_to_string(tools.join("args")).unwrap();
        assert!(args().starts_with("add ") && args().ends_with("a new one.3DS\n"));

        // both, their files not kept, the last row the one that adds
        let adds = "case \"$3\" in *a\\ new*) id=0004000000AA0300;; *) id=0004000000AA0400;; esac";
        tool(recompiler_of(&folders), &format!("echo \"$@\" >> args; {adds}; mkdir -p \"$2/games/$id\"; echo code > \"$2/games/$id/title.so\"; printf '%s' '{}' > \"$2/games/$id/built.txt\"; mv \"$3\" \"$2/roms/$id.3ds\"; echo '== done'", env!("CARGO_PKG_VERSION")));
        let draws = settings::built_for(&app.settings);
        tool(folders.engine().join("pocket-native"), &format!("echo \"$1 $2 $ZAKURO_VERTEX_LIST\" >> \"{}/shaders\"; echo 'shaders 1 of 2'; printf '%s' '{draws}' > \"$ZAKURO_DATA/shaders-built.txt\"", tools.display()));
        press(&mut app, &[X, UP, UP, A, DOWN]);
        assert!(app.ticked.len() == 2 && !app.settings.keep_rom && app.settings.precache);
        press(&mut app, &[A]);
        assert_eq!((app.of, app.jobs.len()), (2, 1));
        until(&mut app, 20, |app| app.build.is_none());
        assert!(args().contains("a new one.3DS move\n") && args().ends_with("b new one.3ds move\n"));
        assert_eq!((app.page, app.note.as_str(), app.found.len()), (Page::Games, "2 games added", 2));
        let shaders = std::fs::read_to_string(tools.join("shaders")).unwrap();
        for id in new {
            assert!(shaders.contains(&format!("{} {} {}", crate::SHADERS, folders.rom(id).display(), folders.game(id).join("vertex/vertex.txt").display())), "{shaders}");
            assert!(app.games.iter().any(|game| game.id == id && game.shaders && !game.outdated()));
        }
        press(&mut app, &[R1]);
        assert!(app.found.is_empty() && app.ticked.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// shaders that don't build leave the game added, to say so.
    #[test]
    fn a_game_without_its_shaders_is_there_all_the_same() {
        let (dir, folders) = card("shaders");
        let mut app = app(&folders, true);
        tool(recompiler_of(&folders), &format!("printf '%s' '{}' > \"$2/games/$3/built.txt\"; echo '== done'", env!("CARGO_PKG_VERSION")));
        tool(folders.engine().join("pocket-native"), "echo 'shaders 1 of 2'; kill -9 $$");
        press(&mut app, &[A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.note.as_str(), app.failed.len(), app.outdated()), ("2 games updated", 0, 0));
        let state = |app: &App| app.state(&app.games[0]).0;
        assert_eq!(state(&app), "Shaders not built");
        // picked by itself it says why
        press(&mut app, &[A]);
        assert_eq!(app.choices()[1], Choice::Shaders);
        press(&mut app, &[DOWN, A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.note.as_str(), state(&app).as_str()), ("Not enough memory", "Not enough memory"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// the choice first on is no removal, and saves go only when told to.
    #[test]
    fn removing_asks_and_keeps_the_saves() {
        let (dir, folders) = card("asks");
        let mut app = app(&folders, true);
        press(&mut app, &[DOWN, A, UP]);
        assert_eq!(app.choices().get(app.on()), Some(&Choice::Remove));
        press(&mut app, &[A, A]);
        assert!(app.page == Page::Game && folders.game(TWO).exists(), "Cancel is the first");
        press(&mut app, &[UP, A, DOWN, DOWN, A]);
        assert!(!folders.game(TWO).exists() && folders.saves(TWO).exists() && folders.game(ONE).exists());
        app.at[Page::Games as usize] = 1;
        press(&mut app, &[A, UP, A, DOWN, RIGHT, DOWN, A]);
        assert!(!folders.game(ONE).exists() && !folders.saves(ONE).exists() && folders.saves(TWO).exists());
        press(&mut app, &[DOWN, A]);
        assert!(app.games.is_empty() && app.page == Page::Games && !app.leaves);
        press(&mut app, &[B]);
        assert!(app.leaves && app.plays.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// X plays the game on, a Download Play child doesn't.
    #[test]
    fn a_game_plays_from_the_list() {
        let (dir, folders) = card("plays");
        std::fs::create_dir_all(folders.game("0004000100AA0100")).unwrap();
        std::fs::write(folders.game("0004000100AA0100").join("name.txt"), "Kid").unwrap();
        let mut app = app(&folders, true);
        app.show("0004000100AA0100");
        press(&mut app, &[X]);
        assert!(!app.leaves && !app.note.is_empty());
        press(&mut app, &[DOWN, X]);
        assert_eq!((app.leaves, app.plays.as_deref()), (true, Some(ONE)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// what every game starts from and one game's own, each in its file.
    #[test]
    fn settings_of_every_game_and_of_one() {
        let (dir, folders) = card("settings");
        let mut app = app(&folders, true);
        let kept = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
        // Display, its first the layout
        press(&mut app, &[L1, A, RIGHT]);
        assert!(app.menu.open && app.settings.default_screens.is_some());
        press(&mut app, &[B]);
        assert!(!app.menu.open && app.page == Page::Settings && !app.leaves);
        assert!(kept(folders.config().join("settings.toml")).contains("[screens]") && !folders.saves(ONE).join("settings.toml").exists());
        let everywhere = app.settings.default_screens();
        // apple's own layout, over that
        press(&mut app, &[L1, L1, DOWN, A]);
        let row = app.choices().iter().position(|choice| *choice == Choice::Settings).unwrap();
        app.at[Page::Game as usize] = row;
        press(&mut app, &[A, RIGHT, RIGHT, B]);
        assert_eq!((app.page, app.changed()), (Page::Game, 1));
        assert!(kept(folders.saves(TWO).join("settings.toml")).contains("[screens]"));
        assert_eq!(settings::load::<Settings>(&folders.config().join("settings.toml")).default_screens(), everywhere);
        // A opens each page and B comes back out of it
        for row in 0..app.rows() {
            app.at[Page::Game as usize] = row;
            if matches!(app.choices()[row], Choice::Settings | Choice::Cheats | Choice::Buttons | Choice::Mods) {
                press(&mut app, &[A]);
                assert!(app.menu.open);
                press(&mut app, &[B]);
                assert!(!app.menu.open && app.page == Page::Game);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// a folder looked through for what goes in from it.
    #[test]
    fn a_folder_is_picked_on_the_card() {
        let (dir, folders) = card("browse");
        for file in ["Packs/apple/tex1_8x8_0.png", "Other/new.3ds"] {
            std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
            std::fs::write(dir.join(file), installed::tests::image("0004000000AA0300")).unwrap();
        }
        let mut app = app(&folders, true);
        press(&mut app, &[R1, A]);
        assert_eq!((app.page, app.browser.rows[..2].to_vec()), (Page::Browse, vec![Row::Use, Row::Above]));
        assert_eq!(app.browser.rows[2..], ["Other", "Packs", "Pocket Native"].map(|name| Row::Folder(name.into())));
        press(&mut app, &[DOWN, DOWN, A, DOWN, A]);
        assert_eq!(app.browser.rows[app.on()], Row::Folder("Other".into()), "back up it is on the one come from");
        press(&mut app, &[A, A]);
        assert_eq!((app.page, app.found.len(), app.settings.rom_folder.as_ref().and_then(|folder| folder.file_name())), (Page::Add, 1, Some("Other".as_ref())));

        press(&mut app, &[L1, DOWN, A]);
        app.browse(Some(Import::Textures));
        app.look_in(dir.join("Packs/apple"), None);
        press(&mut app, &[A]);
        until(&mut app, 20, |app| app.build.is_none());
        assert_eq!((app.page, app.note.as_str()), (Page::Game, "Texture pack imported"));
        assert!(folders.textures(TWO).join("tex1_8x8_0.png").exists());
        app.browse(Some(Import::Textures));
        assert_eq!(app.browser.rows[1], Row::Clear);
        press(&mut app, &[DOWN, A]);
        assert!(app.confirm && folders.textures(TWO).exists());
        press(&mut app, &[A]);
        assert!(!folders.textures(TWO).exists() && app.page == Page::Game);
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
        let (card, out) = (std::env::var("PN_CARD").unwrap(), PathBuf::from(std::env::var("PN_SHOTS").unwrap()));
        let font = Font::load();
        let shot = |app: &App, name: &str| {
            let mut canvas = Canvas::new(&font, PANEL).sized(app.settings.text_size);
            app.draw(&mut canvas);
            std::fs::write(out.join(format!("{name}.ppm")), picture(&canvas.finish())).unwrap();
        };
        let mut app = app(&Folders::new(card), true);
        shot(&app, "01-games");
        press(&mut app, &[DOWN, DOWN, A]);
        shot(&app, "02-game");
        for (choice, name) in [(Choice::Settings, "03-game-settings"), (Choice::Cheats, "04-cheats"), (Choice::Buttons, "05-buttons"), (Choice::Mods, "06-mods")] {
            app.at[Page::Game as usize] = app.choices().iter().position(|at| *at == choice).unwrap();
            press(&mut app, &[A, DOWN]);
            shot(&app, name);
            press(&mut app, &[B]);
        }
        app.browse(Some(Import::Save));
        shot(&app, "07-import-save");
        press(&mut app, &[B]);
        app.at[Page::Game as usize] = app.choices().len() - 1;
        press(&mut app, &[A, DOWN]);
        shot(&app, "08-remove");
        press(&mut app, &[B, B, R1, A, DOWN, A, DOWN]);
        shot(&app, "09-add");
        press(&mut app, &[R1]);
        shot(&app, "10-settings");
        for (row, name) in ["11-display", "12-controls", "13-graphics", "14-multiplayer", "15-storage", "16-about"].into_iter().enumerate() {
            app.at[Page::Settings as usize] = row;
            press(&mut app, &[A, DOWN, DOWN]);
            shot(&app, name);
            press(&mut app, &[B]);
        }
        let (send, lines) = mpsc::channel();
        let job = Job::Add("Kingdom Hearts 3D.3ds".into());
        (app.of, app.began, app.jobs) = (2, Some(job.clone()), [Job::Add("another".into())].into());
        let from = Instant::now().checked_sub(Duration::from_secs(80)).map(|at| (at, 0));
        app.build = Some(Build { job, name: "Kingdom Hearts 3D".into(), child: None, lines, progress: Progress { step: "Building shaders", done: 312, total: 1000, error: None }, from });
        shot(&app, "17-adding");
        drop(send);
    }
}
