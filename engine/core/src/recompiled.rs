//! running code that 3dsrecomp turned into a library ahead of time. the
//! library's functions work on a context holding the registers and reach
//! memory through the same page tables the interpreter uses, calling back
//! here for anything else. whatever the library has no code for stays with
//! the interpreter.

use std::cell::Cell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{PoisonError, RwLock};

use recomp_abi::{Code, Context, Host, EXIT_BUDGET, EXIT_SVC, EXIT_UNWIND, MOST_AT_ONCE};
use zakuro_cpu::{Bus, Cpu, Exit};

use crate::kernel::svc::SYSTEM_TICK_COST;
use crate::live::Taken;
use crate::memory::Memory;
use crate::System;

pub use recomp_abi::Linked;

/// the library 3dsrecomp build installed for a title, if there is one.
pub fn installed(program_id: u64) -> Option<std::path::PathBuf> {
    recomp_abi::installed(program_id)
}

/// recompiled code, and how much of its work it handed back. both cores
/// run it, each with a found of its own.
pub struct Library {
    code: recomp_abi::Library,
    /// instructions the code handed to the interpreter one at a time.
    fallbacks: AtomicU64,
    /// svcs the code ran in place and went on after.
    in_place: AtomicU64,
    /// the code found for addresses lately, each in a slot its address
    /// picks, a jump through a register looks its target up, which is a
    /// search through every function otherwise. one for each core.
    found: [Box<[Found]>; 3],
    /// modules placed so far, and as each core's found last knew it, which
    /// it starts over when that is behind.
    placings: AtomicU64,
    seen: [AtomicU64; 3],
    /// the functions the interpreter runs instead, whose code changed, and
    /// whether there are any.
    taken: RwLock<Taken>,
    any_taken: AtomicBool,
    closed: AtomicBool,
}

// SAFETY: each core reads and fills its own found only; the code's tables
// keep what modules are placed behind a lock
unsafe impl Sync for Library {}
unsafe impl Send for Library {}

/// a slot of Library::found, an address and the code found for it.
type Found = Cell<(u32, Option<Code>)>;

/// slots of Library::found, a power of two.
const FOUND: usize = 1 << 16;

/// the slot of Library::found an address goes in, the top bits of the
/// address times the golden ratio. ARM addresses step by four and Thumb ones
/// by two with bit 0 set, and taking low bits would leave half the slots to
/// one of them.
fn slot(address: u32) -> usize {
    (address.wrapping_mul(0x9E37_79B1) >> (32 - FOUND.trailing_zeros())) as usize
}

/// why a run of recompiled code ended.
pub enum Stop {
    /// an svc, the cpu is already past it.
    Svc(u32),
    /// the interpreter stopped on an instruction the code handed it.
    Exit(Exit),
    /// the budget ran out, or execution left for code the library does not
    /// have.
    Left,
    /// after an svc it ran in place, the code had no budget for the next
    /// block, which the step after the svc would have found too.
    Declined,
}

/// what the callbacks reach through the context.
struct Machine<'a> {
    /// the system the code runs in, which the library is out of meanwhile.
    system: *mut System,
    library: &'a Library,
    /// what the interpreter stopped with inside a callback.
    pending: Option<Exit>,
    /// the cycle count and the budget when the code started, or went on
    /// after an svc, and how many instructions it ran before.
    cycles: u64,
    budget: i32,
    ran: u64,
    /// the step's deadline, and the next event's tick, which the budget
    /// stops at.
    deadline: Option<u64>,
    event: Option<u64>,
    /// an svc the code ran had the step do more, which the code left for.
    left: bool,
    /// how many svcs the code ran and went on after, added to the
    /// library's count when the run is over.
    went_on: u64,
    /// the core's clock floor, the first tick the step has something to do
    /// at, and the gpu's finished work and other cores' wakes, which clock
    /// reads in the code go by.
    core: u8,
    floor: u64,
    due: u64,
    gpu_done: *const AtomicUsize,
    /// where those reads were, for the system's history.
    notes: [u32; crate::HISTORY_LENGTH],
    noted: usize,
    /// the core's last clock read and how many came that close in a row.
    spin: (u64, u32),
}

/// # Safety
///
/// ctx has to be a context run set up, whose user field points at a live
/// Machine.
unsafe fn machine<'a>(ctx: *mut Context) -> &'a mut Machine<'a> {
    unsafe { &mut *((*ctx).user as *mut Machine) }
}

/// a slow access, past the host's view: under the lock while other cores'
/// threads run, as they may change the memory's other parts meanwhile.
unsafe fn locked<T>(ctx: *mut Context, access: impl FnOnce(&mut Memory) -> T) -> T {
    unsafe {
        let system = &mut *machine(ctx).system;
        crate::dual::acquire(system);
        let value = access(&mut system.memory);
        crate::dual::release(system);
        value
    }
}

unsafe extern "C" fn read8(ctx: *mut Context, address: u32) -> u8 {
    unsafe { locked(ctx, |memory| memory.read8(address)) }
}

unsafe extern "C" fn read16(ctx: *mut Context, address: u32) -> u16 {
    unsafe { locked(ctx, |memory| memory.read16(address)) }
}

unsafe extern "C" fn read32(ctx: *mut Context, address: u32) -> u32 {
    unsafe { locked(ctx, |memory| memory.read32(address)) }
}

unsafe extern "C" fn write8(ctx: *mut Context, address: u32, value: u8) {
    unsafe { locked(ctx, |memory| memory.write8(address, value)) }
}

unsafe extern "C" fn write16(ctx: *mut Context, address: u32, value: u16) {
    unsafe { locked(ctx, |memory| memory.write16(address, value)) }
}

unsafe extern "C" fn write32(ctx: *mut Context, address: u32, value: u32) {
    unsafe { locked(ctx, |memory| memory.write32(address, value)) }
}

fn ctx_thumb(ctx: *mut Context) -> u32 {
    // SAFETY: the context the code handed over
    unsafe { ((*ctx).thumb != 0) as u32 }
}

/// sets the cpu's flush-to-zero and default NaN as fpscr has them, which the
/// code built for ARM64 leaves to it, handing back what it had.
fn float_mode(fpscr: u32) -> u64 {
    let (old, new) = (fpcr(), (fpscr & 0x0300_0000) as u64);
    if old != new {
        restore_float_mode(new);
    }
    old
}

#[cfg(target_arch = "aarch64")]
fn fpcr() -> u64 {
    let fpcr: u64;
    // SAFETY: reading it changes nothing
    unsafe { std::arch::asm!("mrs {fpcr}, fpcr", fpcr = out(reg) fpcr) };
    fpcr
}

#[cfg(target_arch = "aarch64")]
fn restore_float_mode(fpcr: u64) {
    // SAFETY: only the two bits change, which nothing but float results reads
    unsafe { std::arch::asm!("msr fpcr, {fpcr}", fpcr = in(reg) fpcr) };
}

#[cfg(not(target_arch = "aarch64"))]
fn fpcr() -> u64 {
    0
}

#[cfg(not(target_arch = "aarch64"))]
fn restore_float_mode(_fpcr: u64) {}

/// the host's float mode, back when this goes: the title's stays on between
/// the code's runs in a frame, setting it costs as much as a few calls.
pub struct HostFloatMode(u64);

impl HostFloatMode {
    pub fn keep() -> HostFloatMode {
        HostFloatMode(fpcr())
    }
}

impl Drop for HostFloatMode {
    fn drop(&mut self) {
        restore_float_mode(self.0);
    }
}

/// runs one instruction the code left to the interpreter.
unsafe extern "C" fn interpret(ctx: *mut Context, address: u32, _opcode: u32) {
    unsafe {
        let machine = machine(ctx);
        machine.library.fallbacks.fetch_add(1, Ordering::Relaxed);
        crate::interpreted_at(address | ctx_thumb(ctx));
        let ctx = &mut *ctx;
        let system = &mut *machine.system;
        crate::dual::acquire(system);
        load(ctx, &mut system.cpu);
        system.cpu.regs[15] = address;
        let fpscr = system.cpu.vfp.fpscr;
        let exit = system.cpu.step(&mut system.memory);
        if system.cpu.vfp.fpscr != fpscr {
            float_mode(system.cpu.vfp.fpscr);
        }
        store(&system.cpu, ctx);
        crate::dual::release(system);
        let step = if ctx.thumb != 0 { 2 } else { 4 };
        if exit.is_some() || ctx.r[15] != address.wrapping_add(step) {
            machine.pending = exit;
            ctx.exit = EXIT_UNWIND;
        }
    }
}

unsafe extern "C" fn lookup(ctx: *mut Context, address: u32) -> Option<Code> {
    unsafe { machine(ctx).library.lookup(address) }
}

/// whether svcs run in place, unless ZAKURO_SVC_IN_PLACE is 0, which has
/// the code stop at every one.
pub(crate) fn svcs_in_place() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = std::env::var("ZAKURO_SVC_IN_PLACE").map_or(true, |value| value != "0");
        if !enabled {
            log::info!("switch: every svc stops recompiled code, ZAKURO_SVC_IN_PLACE=0");
        }
        enabled
    })
}

#[inline(never)]
fn deep(ctx: &Context) -> bool {
    let here = std::hint::black_box(0u8);
    (ctx as *const Context as usize).saturating_sub(&raw const here as usize) > MOST_AT_ONCE as usize * 16
}

static INSIDE: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

fn inside(is: bool) {
    INSIDE[crate::dual::core() as usize].store(is, Ordering::SeqCst);
}

unsafe extern "C" fn svc(ctx: *mut Context, number: u32) {
    inside(false);
    unsafe {
        run_svc(ctx, number);
        inside(true);
        if machine(ctx).library.closed.load(Ordering::SeqCst) && (*ctx).exit == 0 {
            (*ctx).exit = EXIT_UNWIND;
        }
    }
}

/// runs an svc the code made and has the code go on after it, when the
/// next step would only run that code on, see System::svc_in_place. one
/// that can't run in place stops the code for the step to run it.
unsafe fn run_svc(ctx: *mut Context, number: u32) {
    unsafe {
        let machine = machine(ctx);
        let ctx = &mut *ctx;
        if !svcs_in_place() || !crate::kernel::svc::in_place(number) {
            ctx.svc = number;
            ctx.exit = EXIT_SVC;
            return;
        }
        // a clock read with nothing due that the step would see to first,
        // its time on the console taken off the budget
        if number == 0x28 && ctx.budget > SYSTEM_TICK_COST as i32 && log::max_level() < log::LevelFilter::Trace {
            let ran = machine.budget.saturating_sub(ctx.budget).max(0) as u64;
            let now = machine.cycles + ran;
            let mut spin = machine.spin;
            let cost = crate::kernel::svc::tick_cost(&mut spin, now);
            if now + cost < machine.due
                && ctx.budget > cost as i32
                && machine.gpu_done.as_ref().is_none_or(|done| done.load(Ordering::Acquire) == 0)
                && !crate::dual::kicked(machine.core)
            {
                let tick = now.max(machine.floor);
                ctx.r[0] = tick as u32;
                ctx.r[1] = (tick >> 32) as u32;
                machine.spin = spin;
                machine.ran += ran;
                machine.cycles = now + cost;
                ctx.budget -= cost as i32;
                machine.budget = ctx.budget;
                machine.went_on += 1;
                machine.notes[machine.noted % crate::HISTORY_LENGTH] = ctx.r[15] | ctx.thumb as u32;
                machine.noted += 1;
                return;
            }
        }
        let system = &mut *machine.system;
        crate::dual::acquire(system);
        noted(machine, system);
        // as far as the step goes, the code stopped at the svc
        let ran = machine.budget.saturating_sub(ctx.budget).max(0) as u64;
        machine.ran += ran;
        load(ctx, &mut system.cpu);
        system.cpu.cycles = machine.cycles + ran;
        let fpscr = system.cpu.vfp.fpscr;
        let next = system.svc_in_place(number, machine.event, machine.deadline, machine.library);
        if system.cpu.vfp.fpscr != fpscr {
            float_mode(system.cpu.vfp.fpscr);
        }
        store(&system.cpu, ctx);
        machine.cycles = system.cpu.cycles;
        match next {
            Some((budget, event)) => {
                ctx.budget = budget.min(machine.library.most()) as i32;
                machine.event = event;
                machine.went_on += 1;
            }
            None => {
                // the step does the rest, the event looked at already
                machine.event = None;
                machine.left = true;
                ctx.exit = EXIT_UNWIND;
            }
        }
        if ctx.exit == 0 && deep(ctx) {
            ctx.exit = EXIT_UNWIND;
        }
        machine.budget = ctx.budget;
        (machine.floor, machine.due, machine.spin) =
            (system.kernel.clock_floor, due(system, machine.event, machine.deadline), system.kernel.spins[machine.core as usize]);
        crate::dual::release(system);
    }
}

/// the first tick of a frame's end, an audio frame, the event, the deadline
/// or a preemption, none while the profiler samples every svc.
fn due(system: &System, event: Option<u64>, deadline: Option<u64>) -> u64 {
    if system.profile.is_some() {
        return 0;
    }
    let due = system.next_frame_boundary.min(system.next_audio_frame).min(system.next_preempt);
    due.min(event.unwrap_or(u64::MAX)).min(deadline.unwrap_or(u64::MAX))
}

/// puts the clock reads the code made into the system's history, and how
/// close in a row they came into its kernel.
fn noted(machine: &mut Machine, system: &mut System) {
    for i in machine.noted.saturating_sub(crate::HISTORY_LENGTH)..machine.noted {
        system.history[system.history_index] = machine.notes[i % crate::HISTORY_LENGTH];
        system.history_index = (system.history_index + 1) % crate::HISTORY_LENGTH;
    }
    machine.noted = 0;
    system.kernel.spins[machine.core as usize] = machine.spin;
}

static HOST: Host = Host { read8, read16, read32, write8, write16, write32, interpret, lookup, svc };

fn load(ctx: &Context, cpu: &mut Cpu) {
    cpu.regs = ctx.r;
    cpu.cpsr.n = ctx.n != 0;
    cpu.cpsr.z = ctx.z != 0;
    cpu.cpsr.c = ctx.c != 0;
    cpu.cpsr.v = ctx.v != 0;
    cpu.cpsr.q = ctx.q != 0;
    cpu.cpsr.ge = ctx.ge;
    cpu.cpsr.thumb = ctx.thumb != 0;
    cpu.exclusive_addr = (ctx.exclusive != 0).then_some(ctx.exclusive_address);
    cpu.exclusive_value = ctx.exclusive_value;
}

fn store(cpu: &Cpu, ctx: &mut Context) {
    ctx.r = cpu.regs;
    ctx.n = cpu.cpsr.n as u8;
    ctx.z = cpu.cpsr.z as u8;
    ctx.c = cpu.cpsr.c as u8;
    ctx.v = cpu.cpsr.v as u8;
    ctx.q = cpu.cpsr.q as u8;
    ctx.ge = cpu.cpsr.ge;
    ctx.thumb = cpu.cpsr.thumb as u8;
    ctx.exclusive = cpu.exclusive_addr.is_some() as u8;
    ctx.exclusive_address = cpu.exclusive_addr.unwrap_or(0);
    ctx.exclusive_value = cpu.exclusive_value;
    ctx.tls = cpu.cp15.thread_id_ro;
}

impl Library {
    /// a library 3dsrecomp built.
    pub fn open(path: &Path, most: u64) -> Result<Library, String> {
        let code = recomp_abi::Library::open_most(path, most)?;
        code.set_shared(crate::dual::enabled(1) || crate::dual::enabled(2));
        Ok(Library::new(code))
    }

    pub(crate) fn parts(&self) -> &[std::sync::Arc<recomp_abi::Library>] {
        self.code.parts()
    }

    pub(crate) fn join(parts: Vec<std::sync::Arc<recomp_abi::Library>>) -> Library {
        let code = recomp_abi::Library::join(parts);
        code.set_shared(crate::dual::enabled(1) || crate::dual::enabled(2));
        Library::new(code)
    }

    /// the code linked into the program.
    pub fn linked(linked: &Linked) -> Result<Library, String> {
        recomp_abi::Library::linked(linked).map(Library::new)
    }

    /// how much of it runs at once: pieces go deeper into the stack with
    /// every call.
    fn most(&self) -> u64 {
        if self.in_pieces() { MOST_AT_ONCE as u64 } else { i32::MAX as u64 }
    }

    pub fn in_pieces(&self) -> bool {
        self.code.in_pieces()
    }

    /// whether there is nothing left to translate of the game.
    pub(crate) fn is_whole(&self, path: &Path) -> bool {
        self.code.is_whole(path)
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for core in (0..INSIDE.len()).filter(|&core| core != crate::dual::core() as usize) {
            while INSIDE[core].load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
        }
    }

    pub(crate) fn title(&self) -> Option<u64> {
        self.code.title()
    }

    pub(crate) fn tell_trouble(&self) {
        if let Some(trouble) = self.code.trouble() {
            log::warn!("translated code: {trouble}");
        }
    }

    pub fn needs_low(&self) -> bool {
        self.code.needs_low()
    }

    pub fn fits(&self, fastmem: Option<*mut u8>) -> bool {
        if self.in_pieces() && !cfg!(target_arch = "aarch64") {
            return false;
        }
        match fastmem {
            Some(base) => base.is_null() == self.code.needs_low(),
            None => !self.code.needs_fastmem(),
        }
    }

    /// the stamp of the code mods it was built with and the patch of what
    /// they changed, none for a library built with none.
    pub fn code_mods(&self) -> Option<(u64, &[u8])> {
        self.code.code_mods()
    }

    /// whether the library lists the modules it was built from.
    pub fn knows_modules(&self) -> bool {
        self.code.knows_modules()
    }

    /// the hash of the module called name the library was built from.
    pub fn module_hash(&self, name: &str) -> Option<u64> {
        self.code.module_hash(name)
    }

    fn new(code: recomp_abi::Library) -> Library {
        Library {
            code,
            fallbacks: AtomicU64::new(0),
            in_place: AtomicU64::new(0),
            found: [Library::nothing_found(), Library::nothing_found(), Library::nothing_found()],
            placings: AtomicU64::new(0),
            seen: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
            taken: RwLock::default(),
            any_taken: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }

    /// whether the library says which code its functions came from.
    pub fn knows_code(&self) -> bool {
        self.code.knows_code()
    }

    /// leaves the functions with code in changed to the interpreter, also
    /// the ones it has already or them alone, and how many it has then.
    /// none of the library's code may be running.
    pub(crate) fn take_out(&self, changed: &[std::ops::Range<u32>], also: bool) -> Result<usize, String> {
        let mut taken = self.taken.write().unwrap_or_else(PoisonError::into_inner);
        let mut homes = self.code.homes(changed);
        if also {
            if homes.is_subset(taken.homes()) {
                return Ok(taken.homes().len());
            }
            homes.extend(taken.homes());
        }
        let (count, before) = (homes.len(), taken.homes().len());
        let done = taken.set(&self.code, homes);
        self.any_taken.store(!taken.codes.is_empty(), Ordering::Release);
        self.placings.fetch_add(1, Ordering::Release);
        if count != before {
            log::log!(if also { log::Level::Debug } else { log::Level::Info }, "{count} functions changed since the game was built, the interpreter runs them");
        }
        done.map(|()| count)
    }

    /// whether the library has code for address that is taken out.
    pub fn taken_out(&self, address: u32) -> bool {
        self.any_taken.load(Ordering::Acquire) && self.code.lookup(address).is_some_and(|code| self.is_taken(code))
    }

    fn is_taken(&self, code: Code) -> bool {
        self.taken.read().unwrap_or_else(PoisonError::into_inner).codes.contains(&(code as usize))
    }

    /// every slot of found empty, no code at address 0 in each. zeroes, so
    /// that a core's slots take no memory until it runs.
    fn nothing_found() -> Box<[Found]> {
        // SAFETY: all zeroes is an address and no code
        unsafe { Box::new_zeroed_slice(FOUND).assume_init() }
    }

    /// how many instructions the code has handed to the interpreter.
    pub fn fallbacks(&self) -> u64 {
        self.fallbacks.load(Ordering::Relaxed)
    }

    /// how many svcs the code ran in place, going on after them.
    pub fn in_place(&self) -> u64 {
        self.in_place.load(Ordering::Relaxed)
    }

    /// how many functions and modules there is code for.
    pub fn describe(&self) -> String {
        self.code.describe()
    }

    /// the code that can run from address, bit 0 set for Thumb, in the
    /// executable or in a module that is loaded.
    fn lookup(&self, address: u32) -> Option<Code> {
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let core = if crate::dual::any_active() { crate::dual::core() as usize } else { 0 };
        // what was found before a module was placed may have moved or gone
        let placings = self.placings.load(Ordering::Acquire);
        if self.seen[core].load(Ordering::Relaxed) != placings {
            for slot in self.found[core].iter() {
                slot.set((u32::MAX, None));
            }
            self.seen[core].store(placings, Ordering::Relaxed);
        }
        let slot = &self.found[core][slot(address)];
        match slot.get() {
            (seen, code) if seen == address => code,
            _ => {
                let mut code = self.code.lookup(address);
                if self.any_taken.load(Ordering::Acquire) {
                    code = code.filter(|&code| !self.is_taken(code));
                }
                slot.set((address, code));
                code
            }
        }
    }

    pub fn has_code(&self, address: u32) -> bool {
        self.lookup(address).is_some()
    }

    /// tells the code of the module called name where the title loaded it,
    /// zero when it unloads it.
    pub fn place(&self, name: &str, base: u32) {
        let Some(index) = self.code.module_index(name) else { return };
        self.code.place(index, base);
        self.placings.fetch_add(1, Ordering::Release);
        if base != 0 {
            log::info!("recompiled code for {name} runs at 0x{base:08X}");
        }
    }

    /// forgets the code found for addresses, for memory replaced whole.
    pub fn forget(&self) {
        self.placings.fetch_add(1, Ordering::Release);
    }

    /// runs recompiled code from the cpu's pc for about budget instructions,
    /// returning how many ran, why it stopped and the tick of the event its
    /// budget last stopped at. the library has to be out of the system.
    pub fn run(&self, system: &mut System, budget: u64, deadline: Option<u64>, event: Option<u64>) -> (u64, Stop, Option<u64>) {
        let budget = budget.min(self.most()) as i32;
        let cycles = system.cpu.cycles;
        let (read_pages, write_pages) = system.memory.page_tables();
        let fastmem = system.memory.fastmem().unwrap_or(std::ptr::null_mut());
        // the code works on the VFP registers where they are, so the
        // interpreter sees its changes without copying them around
        let vfp = system.cpu.vfp.regs.as_mut_ptr();
        let fpscr: *mut u32 = &mut system.cpu.vfp.fpscr;
        let mut ctx = Context {
            r: [0; 16],
            n: 0,
            z: 0,
            c: 0,
            v: 0,
            q: 0,
            thumb: 0,
            ge: 0,
            exclusive: 0,
            budget,
            exit: 0,
            svc: 0,
            depth: 0,
            exclusive_address: 0,
            tls: 0,
            read_pages,
            write_pages,
            vfp,
            fpscr,
            host: &HOST,
            user: std::ptr::null_mut(),
            fastmem,
            exclusive_value: 0,
        };
        store(&system.cpu, &mut ctx);
        float_mode(system.cpu.vfp.fpscr);
        // everything the code reaches of the system goes through this one
        // pointer from here, until the run is over
        let (floor, due, spin) = (system.kernel.clock_floor, due(system, event, deadline), system.kernel.spins[crate::dual::core() as usize]);
        let gpu_done = system.gpu_queue.as_ref().map_or(std::ptr::null(), |queue| &*queue.finished as *const AtomicUsize);
        let system: *mut System = system;
        let mut machine = Machine {
            system,
            library: self,
            pending: None,
            cycles,
            budget,
            ran: 0,
            deadline,
            event,
            left: false,
            went_on: 0,
            core: crate::dual::core(),
            floor,
            due,
            gpu_done,
            notes: [0; crate::HISTORY_LENGTH],
            noted: 0,
            spin,
        };
        ctx.user = &mut machine as *mut Machine as *mut c_void;

        // the other cores may have the system while the code runs, which
        // reaches it only through the callbacks, under the lock
        let lets_go = crate::dual::lets_go();
        if lets_go {
            // SAFETY: the system, out of the code's hands here
            unsafe { crate::dual::release(&mut *system) };
        }
        let stop = loop {
            if ctx.budget <= 0 {
                break Stop::Left;
            }
            inside(true);
            let Some(code) = self.lookup(ctx.r[15] | ctx.thumb as u32) else {
                inside(false);
                break Stop::Left;
            };
            ctx.exit = 0;
            ctx.depth = 0;
            // SAFETY: the code came from the library and ctx is set up the
            // way it expects, with user pointing at machine
            unsafe { code(&mut ctx) };
            inside(false);
            if let Some(exit) = machine.pending.take() {
                break Stop::Exit(exit);
            }
            // an svc ran, and the step does the rest
            if machine.left {
                break Stop::Left;
            }
            match ctx.exit {
                EXIT_SVC => break Stop::Svc(ctx.svc),
                EXIT_BUDGET if machine.went_on != 0 && ctx.budget == machine.budget => break Stop::Declined,
                EXIT_BUDGET => break Stop::Left,
                _ => {}
            }
        };
        if lets_go {
            // SAFETY: as above
            unsafe { crate::dual::acquire(&mut *system) };
        }
        if machine.went_on != 0 {
            self.in_place.fetch_add(machine.went_on, Ordering::Relaxed);
        }
        // SAFETY: as above
        noted(&mut machine, unsafe { &mut *system });

        // SAFETY: the code is done with the system
        let cpu = unsafe { &mut (*system).cpu };
        load(&ctx, cpu);
        // a compiled library's last few past its budget were never counted
        let left = if self.in_pieces() { ctx.budget } else { ctx.budget.max(0) };
        let ran = machine.budget.saturating_sub(left).max(0) as u64;
        // the interpreter counted the instructions it ran for the code, which
        // the budget already has
        cpu.cycles = machine.cycles + ran;
        (machine.ran + ran, stop, machine.event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_float_mode_flushes_on_arm64_and_goes_back() {
        let subnormal = || std::hint::black_box(f32::from_bits(1)) * std::hint::black_box(1.0);
        let host = float_mode(0x0300_0000);
        let flushed = std::hint::black_box(subnormal());
        restore_float_mode(host);
        assert_eq!(flushed.to_bits(), if cfg!(target_arch = "aarch64") { 0 } else { 1 });
        assert_eq!(subnormal().to_bits(), 1);
    }

    #[test]
    fn arm_and_thumb_code_use_every_slot() {
        let arm: std::collections::BTreeSet<usize> = (0..FOUND as u32).map(|i| slot(0x0010_0000 + 4 * i)).collect();
        let thumb: std::collections::BTreeSet<usize> = (0..FOUND as u32).map(|i| slot(0x0010_0001 + 2 * i)).collect();
        assert!(arm.len() > FOUND * 3 / 4, "{} of {FOUND}", arm.len());
        assert!(thumb.len() > FOUND * 3 / 4, "{} of {FOUND}", thumb.len());
    }
}
