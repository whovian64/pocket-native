//! a New 3DS title's third core on a thread of its own, ZAKURO_THIRD_CORE=1,
//! started once the title makes a thread there: its threads' recompiled code
//! runs beside the first core's, and all else one core at a time under one
//! lock. whichever core holds it has its registers and its scheduling in the
//! system, the other's kept here. the console's second core, which titles
//! get a share of, stays in turns with the first: what runs there is mostly
//! what the first waits for.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use zakuro_cpu::Cpu;

use crate::kernel::thread::ThreadId;
use crate::System;

/// whether the third core gets a thread of its own once used.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("ZAKURO_THIRD_CORE").is_ok_and(|value| value == "1");
        if on {
            log::info!("a New 3DS title's third core gets a thread of its own once used (ZAKURO_THIRD_CORE)");
        }
        on
    })
}

static LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    /// how many times over this thread holds the lock.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static CORE: Cell<u8> = const { Cell::new(0) };
}

/// a core waiting for the lock, which the other lets go of at the next
/// chance: the first core holds it but while its code runs then.
static WANT: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// whether the third core's thread is running.
pub fn active() -> bool {
    STARTED.load(Ordering::Relaxed)
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// the core this thread runs, 1 the third core's.
pub fn core() -> u8 {
    CORE.with(Cell::get)
}

/// a core's own part of the system.
pub(crate) struct Own {
    pub cpu: Box<Cpu>,
    pub current_thread: Option<ThreadId>,
    pub reschedule_pending: bool,
    pub all_blocked: bool,
    pub core: u8,
    pub clock_floor: u64,
    pub next_preempt: u64,
}

/// whose part the system has.
static OWNER: AtomicU8 = AtomicU8::new(0);
/// the other core's part, while it isn't in the system.
static PARKED: [Mutex<Option<Own>>; 2] = [Mutex::new(None), Mutex::new(None)];
/// a core the other may have woken threads for, which schedules first.
static KICK: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// the first core's time the third has caught up to.
pub static BASE: AtomicU64 = AtomicU64::new(0);
/// the windows the first core handed the third, the first core's time at
/// each, oldest first, and how many are not done yet.
static WINDOWS: Mutex<std::collections::VecDeque<u64>> = Mutex::new(std::collections::VecDeque::new());
pub static PENDING: AtomicU64 = AtomicU64::new(0);
/// windows the third core may fall behind before the first waits for it.
pub const LAG: u64 = 8;
/// the third core waits for something to do.
static IDLE: AtomicBool = AtomicBool::new(false);
/// the first core waits for the third to catch up.
static WAITING: AtomicBool = AtomicBool::new(false);
/// this core did something the other's threads may wait on since it took
/// the lock.
static TOUCHED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
static THIRD: OnceLock<std::thread::Thread> = OnceLock::new();
static FIRST: OnceLock<std::thread::Thread> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static JOIN: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
/// for the log: cycles the third core ran, windows on its thread and the
/// nanoseconds in them, and the first core's waits for it by why: the
/// frame's end, nothing to run, too far ahead.
pub static CYCLES_RUN: AtomicU64 = AtomicU64::new(0);
static WINDOWS_RUN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static WAITS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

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
    if !active() {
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
            WANT[me as usize].store(true, Ordering::Relaxed);
            let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            WANT[me as usize].store(false, Ordering::Relaxed);
            guard
        }
    };
    HELD.with(|held| *held.borrow_mut() = Some(guard));
    put_in(system, me);
    if KICK[me as usize].swap(false, Ordering::Relaxed) {
        system.kernel.reschedule_pending = true;
    }
}

/// the part of core me in the system, the other's parked.
fn put_in(system: &mut System, me: u8) {
    let owner = OWNER.load(Ordering::Relaxed);
    if owner != me {
        let mut own = PARKED[me as usize].lock().unwrap().take().expect("the core's own part, parked");
        swap(system, &mut own);
        *PARKED[owner as usize].lock().unwrap() = Some(own);
        OWNER.store(me, Ordering::Relaxed);
    }
}

/// the first core runs as the third, holding the lock, while the third's
/// thread has nothing to do.
pub fn as_third(system: &mut System, run: impl FnOnce(&mut System)) {
    CORE.with(|core| core.set(1));
    put_in(system, 1);
    run(system);
    put_in(system, 0);
    CORE.with(|core| core.set(0));
}

/// lets the lock go, the other core told to look at its threads again.
pub fn release(_system: &mut System) {
    if !active() {
        return;
    }
    let depth = DEPTH.with(|depth| depth.replace(depth.get() - 1));
    if depth > 1 {
        return;
    }
    let me = core();
    let touched = TOUCHED[me as usize].swap(false, Ordering::Relaxed);
    if touched {
        KICK[1 - me as usize].store(true, Ordering::Relaxed);
    }
    HELD.with(|held| held.borrow_mut().take());
    if touched && me == 0 {
        wake_third();
    }
}

/// whether this core lets the lock go while its code runs: the third
/// always, the first when the third waits for it.
pub fn lets_go() -> bool {
    active() && (core() == 1 || WANT[1].load(Ordering::Relaxed))
}

/// the first core looks at what the third did, and hands the lock over if
/// the third waits for it.
pub fn first_step(system: &mut System) {
    if KICK[0].swap(false, Ordering::Relaxed) {
        system.kernel.reschedule_pending = true;
    }
    if WANT[1].load(Ordering::Relaxed) {
        release(system);
        while WANT[1].load(Ordering::Relaxed) && !STOP.load(Ordering::Relaxed) {
            std::hint::spin_loop();
        }
        acquire(system);
    }
}

/// notes that this core ran an svc or raised an interrupt, which may have
/// woken the other's threads.
pub fn touched() {
    if active() {
        let me = core();
        TOUCHED[me as usize].store(true, Ordering::Relaxed);
        // the third core told at once, the first holds the lock on
        if me == 0 {
            KICK[1].store(true, Ordering::Relaxed);
        }
    }
}

/// hands the third core a window, up to the first core's time now.
pub fn request(now: u64) {
    WINDOWS.lock().unwrap().push_back(now);
    PENDING.fetch_add(1, Ordering::Release);
    wake_third();
}

/// wakes the third core if it waits for work.
fn wake_third() {
    if IDLE.load(Ordering::Relaxed) {
        if let Some(thread) = THIRD.get() {
            thread.unpark();
        }
    }
}

/// the first core lets the lock go until done says, for the third to catch
/// up, why for the log.
pub fn wait_for_third(system: &mut System, why: usize, done: impl Fn() -> bool) {
    TOUCHED[0].store(true, Ordering::Relaxed);
    WAITING.store(true, Ordering::Relaxed);
    let started = std::time::Instant::now();
    release(system);
    wake_third();
    let mut spins = 0u32;
    while !done() && !STOP.load(Ordering::Relaxed) {
        spins += 1;
        if spins < 256 {
            std::hint::spin_loop();
        } else {
            std::thread::park_timeout(std::time::Duration::from_micros(100));
        }
    }
    WAITING.store(false, Ordering::Relaxed);
    WAITS[why].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    acquire(system);
}

struct Shared(*mut System);
// SAFETY: the system is only reached under the lock, but for what the
// recompiled code does to memory
unsafe impl Send for Shared {}

/// starts the third core's thread, once, with the first core holding the
/// lock from here. the system must stay where it is until finish.
pub fn start(system: &mut System) {
    if !enabled() || THIRD.get().is_some() {
        return;
    }
    let own = Own {
        cpu: system.cpu.clone(),
        current_thread: None,
        reschedule_pending: true,
        all_blocked: false,
        core: 2,
        clock_floor: 0,
        next_preempt: system.cpu.cycles + crate::PREEMPT_INTERVAL,
    };
    *PARKED[1].lock().unwrap() = Some(own);
    BASE.store(system.cpu.cycles, Ordering::Relaxed);
    system.core2_cycles = system.cpu.cycles;
    let _ = FIRST.set(std::thread::current());
    STARTED.store(true, Ordering::Relaxed);
    acquire(system);
    // a third core's thread running on the first lets it go
    system.kernel.reschedule_pending = true;
    log::info!("the third core's threads run on a thread of their own from here");
    let shared = Shared(system);
    let handle = std::thread::Builder::new()
        .name("third core".into())
        .spawn(move || {
            let shared = shared;
            CORE.with(|core| core.set(1));
            third_core(shared.0);
        })
        .expect("a thread for the third core");
    let _ = THIRD.set(handle.thread().clone());
    *JOIN.lock().unwrap() = Some(handle);
}

/// logs how the cores got on.
pub fn report() {
    if !enabled() {
        return;
    }
    let ms = |stat: &AtomicU64| stat.load(Ordering::Relaxed) / 1_000_000;
    log::info!(
        "third core: {} Mcycles run, {} windows on its thread in {} ms, the first core waited {} ms at frame ends, {} with nothing to run, {} ahead",
        ms(&CYCLES_RUN),
        WINDOWS_RUN[0].load(Ordering::Relaxed),
        ms(&WINDOWS_RUN[1]),
        ms(&WAITS[0]),
        ms(&WAITS[1]),
        ms(&WAITS[2])
    );
}

/// stops the third core's thread, the first core letting the lock go for
/// good.
pub fn finish(system: &mut System) {
    let Some(handle) = JOIN.lock().unwrap().take() else { return };
    report();
    STOP.store(true, Ordering::Relaxed);
    release(system);
    handle.thread().unpark();
    let _ = handle.join();
}

fn third_core(system: *mut System) {
    let mut spins = 0u32;
    loop {
        if STOP.load(Ordering::Relaxed) {
            return;
        }
        let Some(now) = WINDOWS.lock().unwrap().front().copied() else {
            spins += 1;
            if spins < 512 {
                std::hint::spin_loop();
            } else {
                IDLE.store(true, Ordering::Relaxed);
                if WINDOWS.lock().unwrap().is_empty() {
                    std::thread::park_timeout(std::time::Duration::from_millis(1));
                }
                IDLE.store(false, Ordering::Relaxed);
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
        system.third_core_window(now);
        WINDOWS_RUN[0].fetch_add(1, Ordering::Relaxed);
        WINDOWS_RUN[1].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        release(system);
        WINDOWS.lock().unwrap().pop_front();
        PENDING.fetch_sub(1, Ordering::Release);
        if WAITING.load(Ordering::Relaxed) {
            if let Some(first) = FIRST.get() {
                first.unpark();
            }
        }
    }
}
