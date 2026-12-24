use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use crate::recompiled::Library;
use crate::System;

const LOOK_EVERY: Duration = Duration::from_millis(100);

const NOTE_EVERY: u32 = 509;
const TOLD: usize = 4096;
const TELL_EVERY: Duration = Duration::from_millis(250);
pub(crate) const FIRST: u64 = 4 << 20;

enum Message {
    Starts(u64),
    Interpreted(FxHashMap<u32, u32>),
    Done(Arc<Library>),
}

pub(crate) struct Newer {
    ready: Receiver<Library>,
    messages: Sender<Message>,
    instructions: u32,
    interpreted: FxHashMap<u32, u32>,
    told: Instant,
}

pub(crate) fn watches() -> bool {
    std::env::var_os("ZAKURO_TAKE_UP").is_some()
}

/// has 3dsrecomp translate what library doesn't have, at the lowest priority.
/// it goes on when the game ends.
pub(crate) fn translate(translator: PathBuf, rom: PathBuf, library: PathBuf, low: bool) {
    let jobs = std::thread::available_parallelism().map_or(1, |cores| cores.get() / 2).max(1);
    let mut command = std::process::Command::new(&translator);
    command.arg("bare").arg(&rom).arg(&library).env("RECOMP_JOBS", jobs.to_string()).env("RECOMP_FAR", if low { "0" } else { "1" }).stdout(std::process::Stdio::null());
    log::info!("translating the game beside it");
    let _ = std::thread::Builder::new().name("translator".into()).spawn(move || match command.status() {
        Ok(status) if status.success() => {}
        Ok(status) => log::warn!("the translator ended with {status}"),
        Err(error) => log::warn!("could not run {}, {error}", translator.display()),
    });
}

impl Newer {
    pub(crate) fn watch(path: &Path, running: Option<&Library>, low: bool) -> Option<Newer> {
        if !watches() {
            return None;
        }
        Newer::start(path.to_owned(), running.map_or_else(Vec::new, |library| library.parts().to_vec()), low)
    }

    fn start(path: PathBuf, parts: Vec<Arc<recomp_abi::Library>>, low: bool) -> Option<Newer> {
        let ((give, ready), (messages, told)) = (channel(), channel());
        std::thread::Builder::new().name("newer".into()).spawn(move || wait_for_pieces(&path, parts, low, &told, &give)).ok()?;
        Some(Newer { ready, messages, instructions: 0, interpreted: FxHashMap::default(), told: Instant::now() })
    }

    pub(crate) fn starts_with(&self, check: u64) {
        let _ = self.messages.send(Message::Starts(check));
    }

    pub(crate) fn interpreted(&mut self, pc: u32) {
        self.instructions += 1;
        if self.instructions == NOTE_EVERY {
            self.instructions = 0;
            *self.interpreted.entry(pc).or_default() += 1;
        }
    }
}

fn step_back() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
    }
}

fn wait_for_pieces(path: &Path, mut parts: Vec<Arc<recomp_abi::Library>>, low: bool, told: &Receiver<Message>, give: &Sender<Library>) {
    step_back();
    let (mut refused, mut code) = (None, None);
    loop {
        match told.recv_timeout(LOOK_EVERY) {
            Ok(Message::Interpreted(places)) => tell(path, places),
            Ok(Message::Done(library)) => drop(library),
            Ok(Message::Starts(check)) => {
                parts.retain(|part| part.title() == Some(check));
                code = Some(check);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if code.is_none() {
            continue;
        }
        let (started, before) = (Instant::now(), parts.len());
        loop {
            let made = std::fs::metadata(recomp_abi::pieces::path(path, parts.len())).and_then(|about| about.modified()).ok();
            if made.is_none() || made == refused {
                break;
            }
            match recomp_abi::Library::open_piece(path, parts.len()) {
                Ok(Some(part)) if part.title() == code && part.needs_low() == low && parts.first().is_none_or(|first| part.beside(first)) => {
                    touch(part.code());
                    parts.push(Arc::new(part));
                }
                Ok(None) => break,
                other => {
                    let error = other.err().unwrap_or_else(|| "it is of other code".to_owned());
                    log::warn!("could not take up piece {}, {error}, the game goes on as it was", parts.len());
                    refused = made;
                    break;
                }
            }
        }
        if parts.len() == before {
            continue;
        }
        let library = Library::join(parts.clone());
        library.tell_trouble();
        log::debug!("{} ready in {:.1?}", library.describe(), started.elapsed());
        if let Err(back) = give.send(library) {
            std::mem::forget(back.0);
            return;
        }
    }
}

fn touch(code: std::ops::Range<usize>) {
    for page in code.step_by(4096) {
        unsafe { std::ptr::read_volatile(page as *const u8) };
    }
}

fn tell(library: &Path, places: FxHashMap<u32, u32>) {
    let mut places: Vec<(u32, u32)> = places.into_iter().map(|(pc, count)| (count, pc)).collect();
    places.sort_unstable_by(|a, b| b.cmp(a));
    let text: String = places.iter().take(TOLD).map(|(_, pc)| format!("{pc:08X}\n")).collect();
    let partial = library.with_extension("hot.new");
    let _ = std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, library.with_extension("hot")));
}

impl System {
    pub(crate) fn take_up_newer(&mut self) {
        let Some(newer) = &mut self.newer else { return };
        if newer.told.elapsed() >= TELL_EVERY && !newer.interpreted.is_empty() {
            newer.told = Instant::now();
            let _ = newer.messages.send(Message::Interpreted(std::mem::take(&mut newer.interpreted)));
        }
        while let Ok(library) = newer.ready.try_recv() {
            let started = Instant::now();
            if !library.fits(self.memory.fastmem()) {
                log::warn!("what is translated is for a processor or a view of memory this host has not");
                std::mem::forget(library);
                self.newer = None;
                return;
            }
            for (name, base) in &self.cro.placed {
                library.place(name, *base);
            }
            let about = library.describe();
            if let Some(before) = self.recompiled.replace(Arc::new(library)) {
                let _ = newer.messages.send(Message::Done(before));
            }
            log::info!("took up {about} in {:.0?}, frame {}", started.elapsed(), self.frames);
        }
    }
}
