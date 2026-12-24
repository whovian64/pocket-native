//! the console's second core, ZAKURO_SECOND_CORE=1, and a New 3DS title's
//! third, ZAKURO_THIRD_CORE=1, each on a thread of its own once the title
//! makes a thread there: their threads' recompiled code runs beside the
//! first core's, and all else one core at a time under one lock. whichever
//! core holds it has its registers and its scheduling in the system, the
//! others' kept here. what runs on the second core is mostly what the first
//! waits for, which runs no sooner beside it, so that one is off unless a
//! title gains by it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use zakuro_cpu::Cpu;

use crate::kernel::thread::ThreadId;
use crate::System;

/// the cores, the first's thread being the program's.
const CORES: usize = 3;

/// whether core gets a thread of its own once used, 1 the second, 2 the
/// third.
pub fn enabled(core: u8) -> bool {
    static ON: OnceLock<[bool; CORES]> = OnceLock::new();
    ON.get_or_init(|| {
        let on = |name: &str| std::env::var(name).is_ok_and(|value| value == "1");
        let on = [false, on("ZAKURO_SECOND_CORE"), on("ZAKURO_THIRD_CORE")];
        for (core, name) in [(1, "second"), (2, "third")] {
            if on[core] {
                log::info!("the {name} core gets a thread of its own once used");
            }
        }
        on
    })[core as usize]
}

/// whether core's thread runs.
pub fn active(core: u8) -> bool {
    STARTED[core as usize].load(Ordering::Relaxed)
}

/// whether any core has a thread of its own, and so the lock is taken.
pub fn any_active() -> bool {
    ANY.load(Ordering::Relaxed)
}

static STARTED: [AtomicBool; CORES] = [const { AtomicBool::new(false) }; CORES];
static ANY: AtomicBool = AtomicBool::new(false);

static LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    /// how many times over this thread holds the lock.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static CORE: Cell<u8> = const { Cell::new(0) };
}

/// the core this thread runs.
pub fn core() -> u8 {
    CORE.with(Cell::get)
}

/// a core's own part of the system.
struct Own {
    cpu: Box<Cpu>,
    current_thread: Option<ThreadId>,
    reschedule_pending: bool,
    all_blocked: bool,
    core: u8,
    clock_floor: u64,
    next_preempt: u64,
}

/// whose part the system has.
static OWNER: AtomicU8 = AtomicU8::new(0);
/// the other cores' parts, while not in the system.
static PARKED: [Mutex<Option<Own>>; CORES] = [const { Mutex::new(None) }; CORES];
/// a core another may have woken threads for, which schedules first.
static KICK: [AtomicBool; CORES] = [const { AtomicBool::new(false) }; CORES];
/// the threads waiting for the lock.
static WAITERS: AtomicU8 = AtomicU8::new(0);

/// the first core's time each core has caught up to.
static BASE: [AtomicU64; CORES] = [const { AtomicU64::new(0) }; CORES];
/// the windows the first core handed each core, the first core's time at
/// each, oldest first, and how many are not done yet.
static WINDOWS: [Mutex<VecDeque<u64>>; CORES] = [const { Mutex::new(VecDeque::new()) }; CORES];
static PENDING: [AtomicU64; CORES] = [const { AtomicU64::new(0) }; CORES];
/// windows a core may fall behind before the first waits for it.
const LAG: u64 = 8;
/// a core's thread waits for something to do.
static IDLE: [AtomicBool; CORES] = [const { AtomicBool::new(false) }; CORES];
/// the first core waits for another to catch up.
static WAITING: AtomicBool = AtomicBool::new(false);
static THREADS: [OnceLock<std::thread::Thread>; CORES] = [const { OnceLock::new() }; CORES];
static STOP: AtomicBool = AtomicBool::new(false);
static JOIN: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());
/// for the log, by core: cycles run, windows on its thread and the
/// nanoseconds in them, and the first core's waits for it by why.
static CYCLES_RUN: [AtomicU64; CORES] = [const { AtomicU64::new(0) }; CORES];
static WINDOWS_RUN: [[AtomicU64; 2]; CORES] = [const { [const { AtomicU64::new(0) }; 2] }; CORES];
static WAITS: [[AtomicU64; 3]; CORES] = [const { [const { AtomicU64::new(0) }; 3] }; CORES];

/// why the first core waits for another, for the log.
pub const FRAME_END: usize = 0;
pub const NOTHING_TO_RUN: usize = 1;
pub const AHEAD: usize = 2;

fn swap(system: &mut System, own: &mut Own) {
    std::mem::swap(&mut system.cpu, &mut own.cpu);
    std::mem::swap(&mut system.kernel.current_thread, &mut own.current_thread);
    std::mem::swap(&mut system.kernel.reschedule_pending, &mut own.reschedule_pending);
    std::mem::swap(&mut system.kernel.all_blocked, &mut own.all_blocked);
    std::mem::swap(&mut system.kernel.core, &mut own.core);
    std::mem::swap(&mut system.kernel.clock_floor, &mut own.clock_floor);
    std::mem::swap(&mut system.next_preempt, &mut own.next_preempt);
}

/// takes the lock for this thread's core, with its part put in the system.
pub fn acquire(system: &mut System) {
    if !any_active() {
        return;
    }
    let depth = DEPTH.with(|depth| depth.replace(depth.get() + 1));
    if depth > 0 {
        return;
    }
    let me = core();
    let guard = match LOCK.try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            WAITERS.fetch_add(1, Ordering::SeqCst);
            let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            WAITERS.fetch_sub(1, Ordering::SeqCst);
            guard
        }
    };
    HELD.with(|held| *held.borrow_mut() = Some(guard));
    put_in(system, me);
    if KICK[me as usize].swap(false, Ordering::Relaxed) {
        system.kernel.reschedule_pending = true;
    }
}

/// whether another core woke threads for core, which it schedules for
/// when it next takes the lock.
pub fn kicked(core: u8) -> bool {
    KICK[core as usize].load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn this_thread_is(core: u8) {
    CORE.with(|me| me.set(core));
}

/// the part of core me in the system, the one there parked.
fn put_in(system: &mut System, me: u8) {
    let owner = OWNER.load(Ordering::Relaxed);
    if owner != me {
        let mut own = PARKED[me as usize].lock().unwrap().take().expect("the core's own part, parked");
        swap(system, &mut own);
        *PARKED[owner as usize].lock().unwrap() = Some(own);
        OWNER.store(me, Ordering::Relaxed);
    }
}

/// the first core runs as core, holding the lock, while that core's thread
/// has nothing to do.
pub fn run_as(system: &mut System, core: u8, run: impl FnOnce(&mut System)) {
    CORE.with(|me| me.set(core));
    put_in(system, core);
    run(system);
    put_in(system, 0);
    CORE.with(|me| me.set(0));
}

/// lets the lock go.
pub fn release(_system: &mut System) {
    if !any_active() {
        return;
    }
    let depth = DEPTH.with(|depth| depth.replace(depth.get() - 1));
    if depth > 1 {
        return;
    }
    HELD.with(|held| held.borrow_mut().take());
}

/// whether this core lets the lock go while its code runs: every core,
/// the lock kept for the kernel's work, so none waits out another's code.
pub fn lets_go() -> bool {
    any_active()
}

/// the first core looks at what the others did, and between its steps lets
/// a core waiting for the lock have it, as stretches it interprets hold it.
pub fn first_step(system: &mut System) {
    if WAITERS.load(Ordering::SeqCst) > 0 {
        release(system);
        std::thread::yield_now();
        acquire(system);
    }
    if KICK[0].swap(false, Ordering::Relaxed) {
        system.kernel.reschedule_pending = true;
    }
}

/// how long a waiting thread spins before it sleeps: not at all with four
/// host cores or fewer, where a spin takes one from the game or the GPU.
fn spin_budget(most: u32) -> u32 {
    static CORES_HERE: OnceLock<usize> = OnceLock::new();
    if *CORES_HERE.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get())) <= 4 { 0 } else { most }
}

/// notes that this core ran an svc or raised an interrupt, which may have
/// woken the others' threads.
pub fn touched() {
    if any_active() {
        let me = core() as usize;
        for (core, kick) in KICK.iter().enumerate() {
            if core != me {
                kick.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// the first core's time core has caught up to.
pub fn base(core: u8) -> u64 {
    BASE[core as usize].load(Ordering::Acquire)
}

/// core caught up to the first core's time now, having run cycles.
pub fn caught_up(core: u8, now: u64, cycles: u64) {
    CYCLES_RUN[core as usize].fetch_add(cycles, Ordering::Relaxed);
    BASE[core as usize].store(now, Ordering::Release);
}

/// windows core has not done yet.
pub fn pending(core: u8) -> u64 {
    PENDING[core as usize].load(Ordering::SeqCst)
}

/// hands core a window, up to the first core's time now.
pub fn request(core: u8, now: u64) {
    WINDOWS[core as usize].lock().unwrap().push_back(now);
    PENDING[core as usize].fetch_add(1, Ordering::Release);
    if IDLE[core as usize].load(Ordering::Relaxed) {
        if let Some(thread) = THREADS[core as usize].get() {
            thread.unpark();
        }
    }
}

/// the first core lets the lock go until core is done with its windows, or
/// when it fell too far AHEAD down to half that many.
pub fn wait_for(system: &mut System, core: u8, why: usize) {
    let (most, left) = if why == AHEAD { (LAG, LAG / 2) } else { (0, 0) };
    if pending(core) <= most {
        return;
    }
    WAITING.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    release(system);
    if let Some(thread) = THREADS[core as usize].get() {
        thread.unpark();
    }
    let mut spins = 0u32;
    while pending(core) > left && !STOP.load(Ordering::Relaxed) {
        spins += 1;
        if spins < spin_budget(256) {
            std::hint::spin_loop();
        } else {
            std::thread::park_timeout(std::time::Duration::from_micros(100));
        }
    }
    WAITING.store(false, Ordering::SeqCst);
    WAITS[core as usize][why].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    acquire(system);
}

struct Shared(*mut System);
// SAFETY: the system is only reached under the lock, but for what the
// recompiled code does to memory
unsafe impl Send for Shared {}

/// starts core's thread, once, the first core holding the lock from the
/// first of them. the system must stay where it is until finish.
pub fn start(system: &mut System, core: u8) {
    if !enabled(core) || THREADS[core as usize].get().is_some() {
        return;
    }
    let own = Own {
        cpu: system.cpu.clone(),
        current_thread: None,
        reschedule_pending: true,
        all_blocked: false,
        core,
        clock_floor: 0,
        next_preempt: system.cpu.cycles + crate::PREEMPT_INTERVAL,
    };
    *PARKED[core as usize].lock().unwrap() = Some(own);
    BASE[core as usize].store(system.cpu.cycles, Ordering::Relaxed);
    let _ = THREADS[0].set(std::thread::current());
    let first = !any_active();
    STARTED[core as usize].store(true, Ordering::Relaxed);
    ANY.store(true, Ordering::Relaxed);
    if first {
        acquire(system);
    }
    // a thread of that core's running on the first lets it go
    system.kernel.reschedule_pending = true;
    let name = ["", "second", "third"][core as usize];
    log::info!("the {name} core's threads run on a thread of their own from here");
    let shared = Shared(system);
    let handle = std::thread::Builder::new()
        .name(format!("{name} core"))
        .spawn(move || {
            let shared = shared;
            let _needed = crate::Needed;
            CORE.with(|me| me.set(core));
            core_thread(shared.0, core);
        })
        .expect("a thread for a core");
    let _ = THREADS[core as usize].set(handle.thread().clone());
    JOIN.lock().unwrap().push(handle);
}

/// logs how the cores got on.
pub fn report() {
    let ms = |stat: &AtomicU64| stat.load(Ordering::Relaxed) / 1_000_000;
    for (core, name) in [(1usize, "second"), (2, "third")] {
        if STARTED[core].load(Ordering::Relaxed) {
            log::info!(
                "{name} core: {} Mcycles run, {} windows on its thread in {} ms, the first core waited {} ms at frame ends, {} with nothing to run, {} ahead",
                ms(&CYCLES_RUN[core]),
                WINDOWS_RUN[core][0].load(Ordering::Relaxed),
                ms(&WINDOWS_RUN[core][1]),
                ms(&WAITS[core][FRAME_END]),
                ms(&WAITS[core][NOTHING_TO_RUN]),
                ms(&WAITS[core][AHEAD])
            );
        }
    }
}

/// stops the cores' threads, the first core letting the lock go for good.
pub fn finish(system: &mut System) {
    let handles = std::mem::take(&mut *JOIN.lock().unwrap());
    if handles.is_empty() {
        return;
    }
    report();
    STOP.store(true, Ordering::Relaxed);
    release(system);
    for handle in handles {
        handle.thread().unpark();
        let _ = handle.join();
    }
}

fn core_thread(system: *mut System, core: u8) {
    let index = core as usize;
    let mut spins = 0u32;
    loop {
        if STOP.load(Ordering::Relaxed) {
            return;
        }
        let Some(now) = WINDOWS[index].lock().unwrap().front().copied() else {
            spins += 1;
            if spins < spin_budget(512) {
                std::hint::spin_loop();
            } else {
                IDLE[index].store(true, Ordering::Relaxed);
                if WINDOWS[index].lock().unwrap().is_empty() {
                    std::thread::park_timeout(std::time::Duration::from_millis(1));
                }
                IDLE[index].store(false, Ordering::Relaxed);
                spins = 0;
            }
            continue;
        };
        spins = 0;
        // SAFETY: see Shared, the system reached under the lock
        let system = unsafe { &mut *system };
        acquire(system);
        if system.exited || system.broke {
            // the first core waits on no more windows
            STOP.store(true, Ordering::Relaxed);
            release(system);
            return;
        }
        let started = std::time::Instant::now();
        system.core_window(core, now);
        WINDOWS_RUN[index][0].fetch_add(1, Ordering::Relaxed);
        WINDOWS_RUN[index][1].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        release(system);
        WINDOWS[index].lock().unwrap().pop_front();
        PENDING[index].fetch_sub(1, Ordering::SeqCst);
        if WAITING.load(Ordering::SeqCst) {
            if let Some(first) = THREADS[0].get() {
                first.unpark();
            }
        }
    }
}
