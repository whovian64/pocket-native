//! ARM functions written as AArch64 assembly beside their C, for the
//! handhelds. a function's blocks, from one budget label to the next, are
//! translated one by one, and one with anything the translator doesn't take
//! hands over to the C at its label, which dispatches there and charges the
//! same budget, so a function runs the same however much of it translates.
//!
//! x19 holds the context, x20 the view of memory, w21 the budget, x24 the
//! VFP registers, x25 fpscr, w0-w14 the guest's r0-r14 and NZCV its flags,
//! w27 a module's base and w28 the call depth, written back with the rest.
//! w15-w17, w22-w23 and v16-v19 are scratch.
//!
//! a function has two ways in: a_ from the C and the host, which takes the
//! guest's state from the context and leaves it there, and b_ from another
//! translated function, which keeps it in registers. a b_ call returning
//! the plain way hands back x26 set and the address it returns to in w22,
//! registers live; any other way out writes everything back to the context
//! and hands back x26 clear. the frame says which way the function came in,
//! and keeps the C caller's x26.

use std::collections::{BTreeMap, BTreeSet};

use recomp_emit::emit;

pub mod direct;

use super::words::{prefix, reg, wide, Cond, Float, Label, Operand, Out, Reg, Second, M};
use crate::discover::{Function, Mode, Program};

/// what every assembly file starts with: writing the guest's state back to
/// the context and reading it again, and the frame.
/// what each file starts with, a module's restoring w27 as its code leaves.
pub fn prelude(relative: bool) -> String {
    format!("\t.set pn_module, {}\n{PRELUDE}", relative as u8)
}

const PRELUDE: &str = "\t.text
\t.arch armv8-a
.macro pn_flush_inline
\tstp w0, w1, [x19, #0]
\tstp w2, w3, [x19, #8]
\tstp w4, w5, [x19, #16]
\tstp w6, w7, [x19, #24]
\tstp w8, w9, [x19, #32]
\tstp w10, w11, [x19, #40]
\tstp w12, w13, [x19, #48]
\tstr w14, [x19, #56]
\tmrs x16, nzcv
\trbit w16, w16
\tmovz w17, #0x4081
\tmovk w17, #0x20, lsl #16
\tmul w16, w16, w17
\tand w16, w16, #0x01010101
\tstr w16, [x19, #64]
\tstr w21, [x19, #72]
\tstr w28, [x19, #84]
.endm
.macro pn_reload_inline
\tldp w0, w1, [x19, #0]
\tldp w2, w3, [x19, #8]
\tldp w4, w5, [x19, #16]
\tldp w6, w7, [x19, #24]
\tldp w8, w9, [x19, #32]
\tldp w10, w11, [x19, #40]
\tldp w12, w13, [x19, #48]
\tldr w14, [x19, #56]
\tldr w16, [x19, #64]
\tmovz w17, #0x2010
\tmovk w17, #0x8040, lsl #16
\tmul w16, w16, w17
\tand w16, w16, #0xf0000000
\tmsr nzcv, x16
\tldr w21, [x19, #72]
\tldr w28, [x19, #84]
.endm
.macro pn_enter
\tstp x29, x30, [sp, #-112]!
\tmov x29, sp
\tstp x19, x20, [sp, #16]
\tstp x21, x22, [sp, #32]
\tstp x23, x24, [sp, #48]
\tstp x25, x26, [sp, #64]
\tstp xzr, x27, [sp, #80]
\tstr x28, [sp, #96]
\tmov x19, x0
\tldr x20, [x19, #144]
\tldr x24, [x19, #112]
\tldr x25, [x19, #120]
.endm
// a translated caller's x19-x25 and x27 are this function's too, and what
// it keeps in x21-x23 and x28 it reads again: an inner frame holds only
// its way back
.macro pn_enter_inner
\tstp x29, x30, [sp, #-112]!
\tmov x29, sp
\tmov x16, #1
\tstr x16, [sp, #80]
.endm
.macro pn_leave
\tldr x16, [sp, #80]
\tcbnz x16, 1f
\tldp x19, x20, [sp, #16]
\tldp x21, x22, [sp, #32]
\tldp x23, x24, [sp, #48]
\tldp x25, x26, [sp, #64]
.if pn_module
\tldr x27, [sp, #88]
.endif
\tldr x28, [sp, #96]
\tb 2f
1:
\tmov x26, #0
2:
\tldp x29, x30, [sp], #112
.endm
.macro pn_flush
\tbl pn_flush_sub
.endm
.macro pn_reload
\tbl pn_reload_sub
.endm
// shared by the file's functions, each of which has saved x30 by then:
// writing back and reading again, the way out of the budget with the
// block's address in w22 and its count in w23, and leaving
\t.p2align 4
pn_flush_sub:
\tpn_flush_inline
\tret
pn_reload_sub:
\tpn_reload_inline
\tret
pn_budget_sub:
\tadd w21, w21, w23
\tpn_flush
\tstr w22, [x19, #60]
\tmov w16, #2
\tstr w16, [x19, #76]
pn_leave_sub:
\tpn_leave
\tret
";

// the context's fields the code touches, as recomp.h lays them out
const R15: u32 = 60;
const Q: u32 = 68;
const THUMB: u32 = 69;
const GE: u32 = 70;
const EXCLUSIVE: u32 = 71;
const EXCLUSIVE_ADDRESS: u32 = 88;
const EXCLUSIVE_VALUE: u32 = 152;
const TLS: u32 = 92;
const HOST: u32 = 128;
const VIEW: u32 = 144;
/// the host's lookup and svc, in its table of functions.
const LOOKUP: u32 = 56;
const SVC: u32 = 64;
const DMB: u32 = 0x0E07_0FBA;
const DSB: u32 = 0x0E07_0F9A;
const DMB_ISH: u32 = 0xD503_3BBF;
const DSB_ISH: u32 = 0xD503_3B9F;
const VMRS_FLAGS: u32 = 0xEEF1_FA10;
/// fpscr's short vector length.
const FPSCR_LEN: u32 = 7 << 16;
const EXIT: u32 = 76;
const DEPTH: u32 = 84;
const EXIT_UNWIND: u32 = 3;
const DEPTH_LIMIT: u32 = 2048;

/// where the host leads a translated function it took out, whose way in
/// from the others comes here with its address in w22: everything back to
/// the context, and out to the host for it to go on from there.
pub const TAKEN_OUT: &str = "\t.globl recomp_taken_out
\t.type recomp_taken_out, %function
\t.p2align 4
recomp_taken_out:
\tpn_flush_inline
\tstr w22, [x19, #60]
\tmov w16, #3
\tstr w16, [x19, #76]
\tmov x26, #0
\tret
\t.size recomp_taken_out, .-recomp_taken_out
";

/// all there is around the functions in a file of them, which each goes by.
pub fn around() -> String {
    format!("{PRELUDE}{TAKEN_OUT}")
}

/// whether name is of a function's assembly, not its C.
pub fn named(name: &str) -> bool {
    name.rsplit_once('_').is_some_and(|(kind, _)| kind == "a" || kind.ends_with("_a"))
}

/// the name of a function's assembly.
pub fn name(u: u32, entry: u32) -> String {
    Label::Name { u, at: entry }.to_string()
}

#[derive(Clone, Copy)]
pub enum Callees<'a> {
    Named(&'a BTreeMap<u32, String>),
    Pieces,
}

impl<'a> Callees<'a> {
    fn get(&self, target: u32) -> Option<&'a String> {
        match self {
            Callees::Named(names) => names.get(&target),
            Callees::Pieces => None,
        }
    }
}

/// a function being translated.
struct Writer<'a> {
    program: &'a Program,
    entry: u32,
    labels: &'a BTreeSet<u32>,
    /// what calls go to, by entry with bit 0 set for Thumb.
    functions: Callees<'a>,
    text: std::ops::Range<u32>,
    thumb: bool,
    /// the C that runs the function, which every fallback ends in.
    fallback: Label,
    unit: u32,
    /// what the unit's names start with, a module's not empty: its code
    /// moves, its addresses offsets from where the host loaded it.
    prefix: String,
    relative: bool,
    low: bool,
    /// the game's memory is from x26 on, not at its own addresses.
    far: bool,
    /// local labels made so far.
    made: std::cell::Cell<u32>,
    /// whether the block being written has VFP arithmetic a short vector
    /// would change, which runs only with fpscr's length 1.
    vector: std::cell::Cell<bool>,
    /// the singles the block keeps in host registers, by guest register, and
    /// what a first writing of it found: the singles it reads or writes,
    /// those it writes, and whether it works on doubles, which it then
    /// leaves in memory with everything else.
    cache: std::cell::RefCell<Option<BTreeMap<u32, u32>>>,
    used: std::cell::RefCell<BTreeMap<u32, usize>>,
    written: std::cell::RefCell<BTreeSet<u32>>,
    doubles: std::cell::Cell<bool>,
    /// what the first writing found the block does to a single first; the
    /// singles written so far, the others not yet spilled; and whether the
    /// instruction being written is conditional.
    seen: std::cell::RefCell<BTreeSet<u32>>,
    first_written: std::cell::RefCell<BTreeSet<u32>>,
    so_far: std::cell::RefCell<BTreeSet<u32>>,
    conditional: std::cell::Cell<bool>,
    /// after a call till the fill: the host registers hold whatever the
    /// callee left, and memory the singles, so nothing spills.
    stale: std::cell::Cell<bool>,
    steady: std::cell::Cell<bool>,
    at: std::cell::Cell<u32>,
    after: std::cell::Cell<u32>,
    /// the condition and end of the branch the last instruction went under,
    /// left open for more of the same condition, and the next instruction.
    under: std::cell::Cell<Option<(u32, Label)>>,
    follows: std::cell::Cell<u32>,
    taken: std::cell::Cell<bool>,
    unread: std::cell::Cell<bool>,
    /// whether the function hands over to the C at a label of its own,
    /// which it then needs written.
    needs_c: std::cell::Cell<bool>,
    /// what the code seldom runs, past the function's end, and the stubs
    /// shared there it used: leaving, the C's dispatch as the context is,
    /// and the way out over the depth limit.
    cold: std::cell::RefCell<Out>,
    shared: std::cell::Cell<[bool; 5]>,
}

impl<'a> Writer<'a> {
    /// whether a guest address is the host's too.
    fn at_home(&self) -> bool {
        self.low && !self.far
    }

    /// the register with where the guest's memory starts.
    fn view(&self) -> u32 {
        if self.low { 26 } else { 20 }
    }

    fn new(program: &'a Program, mode: Mode, entry: u32, labels: &'a BTreeSet<u32>, functions: Callees<'a>, fallback: Label, unit: u32, cold: Out) -> Self {
        Writer { program, entry: mode.named(entry), labels, functions, text: program.text.base..program.text.end(), thumb: mode == Mode::Thumb, fallback, unit, prefix: prefix(unit), relative: unit > 0, low: matches!(functions, Callees::Pieces), far: program.far, made: Default::default(), vector: Default::default(), cache: Default::default(), used: Default::default(), written: Default::default(), doubles: Default::default(), seen: Default::default(), first_written: Default::default(), so_far: Default::default(), conditional: Default::default(), stale: Default::default(), steady: Default::default(), at: Default::default(), after: Default::default(), under: Default::default(), follows: Default::default(), taken: Default::default(), unread: Default::default(), needs_c: Default::default(), cold: cold.into(), shared: Default::default() }
    }

    /// a stub shared past the end: 0 leaves, 1 hands over to the C as
    /// the context is, 2 leaves over the depth limit with w16 one past it,
    /// 3 leaves after call_inner's slow way back, 4 finds the block of the
    /// guest address in w16, into x15, 0 when none is translated.
    fn stub(&self, which: usize) -> Label {
        let mut shared = self.shared.get();
        shared[which] = true;
        self.shared.set(shared);
        Label::Stub(self.entry, which as u32)
    }

    fn number(&self) -> u32 {
        let made = self.made.get();
        self.made.set(made + 1);
        made
    }

    fn code(&self, address: u32) -> u32 {
        address | self.thumb as u32
    }

    fn local(&self) -> Label {
        Label::Local(self.entry, self.number())
    }

    fn block(&self, address: u32) -> Label {
        Label::Block(self.entry, address)
    }

    /// the host register a single is kept in in this block, if it is.
    fn cached(&self, single: u32, write: bool) -> Option<u32> {
        *self.used.borrow_mut().entry(single).or_default() += 1;
        if self.seen.borrow_mut().insert(single) && write && !self.conditional.get() {
            self.first_written.borrow_mut().insert(single);
        }
        if write {
            self.written.borrow_mut().insert(single);
            if self.cache.borrow().is_some() {
                self.so_far.borrow_mut().insert(single);
            }
        }
        self.cache.borrow().as_ref().and_then(|cache| cache.get(&single).copied())
    }

    fn keeps_singles(&self) -> bool {
        self.cache.borrow().is_some() && !self.written.borrow().is_empty()
    }

    /// the singles the block wrote, back to memory, before anything leaves
    /// the block or calls out of it.
    fn spill(&self, out: &mut Out) {
        if self.stale.get() {
            return;
        }
        if let Some(cache) = self.cache.borrow().as_ref() {
            let (first, so_far) = (self.first_written.borrow(), self.so_far.borrow());
            for single in self.written.borrow().iter() {
                if let Some(host) = cache.get(single).filter(|_| !first.contains(single) || so_far.contains(single)) {
                    emit!(out, "\tstr s{host}, [x24, #{}]", 4 * single);
                }
            }
        }
    }

    /// the cached singles read from memory again after a call, and at the
    /// block's start but for those it writes first.
    fn fill(&self, out: &mut Out) {
        self.fill_but(out, &BTreeSet::new());
    }

    fn fill_but(&self, out: &mut Out, left: &BTreeSet<u32>) {
        if let Some(cache) = self.cache.borrow().as_ref() {
            for (single, host) in cache.iter().filter(|(single, _)| !left.contains(single)) {
                emit!(out, "\tldr s{host}, [x24, #{}]", 4 * single);
            }
        }
        self.stale.set(false);
    }
}

/// the host registers singles are kept in, past v16-v19's scratch.
const CACHE: [u32; 20] = [20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 0, 1, 2, 3, 4, 5, 6, 7];

/// a guest single's bits into or out of a w register.
fn word_load(out: &mut Out, w: &Writer, single: u32, register: Reg) {
    match w.cached(single, false) {
        Some(host) => emit!(out, "\tfmov {register}, s{host}"),
        None => emit!(out, "\tldr {register}, [x24, #{}]", 4 * single),
    }
}

fn word_store(out: &mut Out, w: &Writer, single: u32, register: Reg) {
    match w.cached(single, true) {
        Some(host) => emit!(out, "\tfmov s{host}, {register}"),
        None => emit!(out, "\tstr {register}, [x24, #{}]", 4 * single),
    }
}

/// a guest address into a register: in a module, an offset from its base,
/// which w27 holds.
fn guest(out: &mut Out, w: &Writer, register: Reg, at: u32) {
    if !w.relative {
        constant(out, w, register, at);
    } else if at < 4096 {
        emit!(out, "\tadd {register}, w27, #{at}");
    } else {
        constant(out, w, register, at);
        emit!(out, "\tadd {register}, {register}, w27");
    }
}

fn has_offset(offset: i32, size: i32, pair: bool) -> bool {
    match pair {
        true => offset % size == 0 && (-64..64).contains(&(offset / size)),
        false => (-256..256).contains(&offset) || offset >= 0 && offset % size == 0 && offset / size < 4096,
    }
}

fn moved(out: &mut Out, base: Reg, offset: i32) -> Reg {
    match offset {
        0 => return base,
        1.. => emit!(out, "\tadd w17, {base}, #{offset}"),
        _ => emit!(out, "\tsub w17, {base}, #{}", -offset),
    }
    reg(17)
}

fn reach<T: Operand + std::fmt::Display + Copy>(out: &mut Out, w: &Writer, operation: M, data: T, base: Reg, offset: i32, size: i32) {
    if w.at_home() && has_offset(offset, size, false) {
        emit!(out, "\t{operation} {data}, [x{}, #{offset}]", base.n);
        return;
    }
    let at = moved(out, base, offset);
    if w.at_home() {
        emit!(out, "\t{operation} {data}, [x{}, #{}]", at.n, 0);
    } else {
        emit!(out, "\t{operation} {data}, [x{}, {at}, uxtw]", w.view());
    }
}

fn reach_moving(out: &mut Out, operation: M, data: Reg, base: Reg, offset: i32, before: bool) {
    if !(-256..256).contains(&offset) {
        if before {
            emit!(out, "\tadd {base}, {base}, #{offset}");
        }
        emit!(out, "\t{operation} {data}, [x{}, #{}]", base.n, 0);
        if !before {
            emit!(out, "\tadd {base}, {base}, #{offset}");
        }
    } else if before {
        emit!(out, "\t{operation} {data}, [x{}, #{offset}]!", base.n);
    } else {
        emit!(out, "\t{operation} {data}, [x{}], #{offset}", base.n);
    }
}

/// a 32-bit constant into a register.
fn constant(out: &mut Out, w: &Writer, register: Reg, value: u32) {
    if w.low {
        return short_constant(out, register, value);
    }
    halves(out, register, value);
}

fn halves(out: &mut Out, register: Reg, value: u32) {
    emit!(out, "\tmovz {register}, #0x{:X}", value & 0xFFFF);
    if value >> 16 != 0 {
        emit!(out, "\tmovk {register}, #0x{:X}, lsl #16", value >> 16);
    }
}

fn short_constant(out: &mut Out, register: Reg, value: u32) {
    if value >> 16 != 0 && (value & 0xFFFF == 0 || !value >> 16 == 0 || value & 0xFFFF == 0xFFFF || bitmask(value)) {
        emit!(out, "\tmov {register}, #0x{value:X}");
        return;
    }
    halves(out, register, value);
}

/// hands over to the C at address, everything written back.
fn fallback(out: &mut Out, w: &Writer, at: u32, to: Label) {
    w.needs_c.set(true);
    w.spill(out);
    emit!(out, "\tpn_flush");
    guest(out, w, reg(16), at);
    emit!(out, "\tstr w16, [x19, #{R15}]");
    emit!(out, "\tmov x0, x19");
    emit!(out, "\tpn_leave");
    emit!(out, "\tb {to}");
}

/// goes on at the ARM address in w22, as the C's dispatch does.
fn dispatch(out: &mut Out, w: &Writer) {
    jump_to(out, w, false);
}

/// a return to the address in w22, which may switch to Thumb: to a
/// translated caller with the registers live, to anything else through the
/// context.
fn return_to(out: &mut Out, w: &Writer) {
    if w.low {
        return direct::back(out, w, false);
    }
    w.spill(out);
    let outer = w.local();
    emit!(out, "\tldr x16, [sp, #80]");
    emit!(out, "\tcbz x16, {outer}");
    emit!(out, "\tldp x29, x30, [sp], #112");
    emit!(out, "\tmov x26, #1");
    emit!(out, "\tret");
    emit!(out, "{outer}:");
    emit!(out, "\tpn_flush");
    emit!(out, "\tand w16, w22, #1");
    emit!(out, "\tstrb w16, [x19, #{THUMB}]");
    emit!(out, "\ttst w22, #1");
    emit!(out, "\tand w17, w22, #0xfffffffe");
    emit!(out, "\tand w16, w22, #0xfffffffc");
    emit!(out, "\tcsel w16, w17, w16, ne");
    emit!(out, "\tstr w16, [x19, #{R15}]");
    emit!(out, "\tb pn_leave_sub");
}

fn other_mode(out: &mut Out, w: &Writer, label: Label) {
    if w.thumb {
        emit!(out, "{TEST_MARK}tbz w22, #0, {label}");
    } else {
        emit!(out, "{TEST_MARK}tbnz w22, #0, {label}");
    }
}

/// a jump to the address in w22, which may switch to Thumb, through the
/// C's dispatch, or the function there when cached, as for a jump through
/// a register or a load of pc.
fn jump_to(out: &mut Out, w: &Writer, cached: bool) {
    if w.low {
        return direct::go(out, w);
    }
    w.spill(out);
    let (c, flushed, found) = (w.local(), w.local(), w.local());
    other_mode(out, w, c);
    // to a translated block of this function straight, its flags kept, x15
    // none when there is no such block
    let local = |out: &mut Out| {
        emit!(out, "\tand w16, w22, #0x{:x}", if w.thumb { 0xFFFF_FFFEu32 } else { 0xFFFF_FFFC });
        if w.relative {
            emit!(out, "\tsub w16, w16, w27");
        }
        emit!(out, "\tmrs x23, nzcv");
        emit!(out, "\tbl {}", w.stub(4));
        emit!(out, "\tmsr nzcv, x23");
    };
    if w.relative || !cached {
        local(out);
        emit!(out, "\tcbz x15, {c}");
    } else {
        // a translated function of the executable, as a virtual call's tail
        // is, called the way jump calls a known one: its way in, or that
        // there is none, kept beside the jump once found
        let (missed, known, over, stale) = (w.local(), w.local(), w.local(), w.stale.get());
        let cache = Label::Cache(w.entry, w.number());
        emit!(out, "\tadrp x16, {cache}");
        emit!(out, "\tadd x16, x16, :lo12:{cache}");
        emit!(out, "\tldr w17, [x16]");
        emit!(out, "\tsub w17, w17, w22");
        emit!(out, "\tcbnz w17, {missed}");
        emit!(out, "\tldr x16, [x16, #8]");
        emit!(out, "\tcbz x16, {known}");
        emit!(out, "\tadd w28, w28, #1");
        emit!(out, "\tsub w17, w28, #{}", DEPTH_LIMIT + 1);
        emit!(out, "{TEST_MARK}tbz w17, #31, {over}");
        emit!(out, "\tblr x16");
        w.stale.set(true);
        emit!(out, "\tcbz x26, {}", w.stub(3));
        emit!(out, "\tsub w28, w28, #1");
        return_to(out, w);
        w.stale.set(stale);
        emit!(out, "{missed}:");
        local(out);
        emit!(out, "\tcbnz x15, {found}");
        emit!(out, "\tpn_flush");
        emit!(out, "\tadrp x0, {cache}");
        emit!(out, "\tadd x0, x0, :lo12:{cache}");
        emit!(out, "\tstr w22, [x0]");
        emit!(out, "\tstr xzr, [x0, #8]");
        emit!(out, "\tmov w1, w22");
        emit!(out, "\tbl recomp_a64_find");
        emit!(out, "\tb {flushed}");
        emit!(out, "{known}:");
        local(out);
        emit!(out, "\tcbz x15, {c}");
        let mut cold = w.cold.borrow_mut();
        // empty, an odd address no jump here goes to
        cold.cache(cache);
        emit!(cold, "{over}:");
        emit!(cold, "\tsub w28, w28, #1");
        emit!(cold, "\tpn_flush");
        emit!(cold, "\tstr w22, [x19, #{R15}]");
        emit!(cold, "\tmov w16, #{EXIT_UNWIND}");
        emit!(cold, "\tstr w16, [x19, #{EXIT}]");
        emit!(cold, "\tb pn_leave_sub");
    }
    emit!(out, "{found}:");
    emit!(out, "\tbr x15");
    emit!(out, "{c}:");
    emit!(out, "\tpn_flush");
    emit!(out, "{flushed}:");
    emit!(out, "\tand w16, w22, #1");
    emit!(out, "\tstrb w16, [x19, #{THUMB}]");
    emit!(out, "\ttst w22, #1");
    emit!(out, "\tand w17, w22, #0xfffffffe");
    emit!(out, "\tand w16, w22, #0xfffffffc");
    emit!(out, "\tcsel w16, w17, w16, ne");
    emit!(out, "\tstr w16, [x19, #{R15}]");
    emit!(out, "\tmov x0, x19");
    emit!(out, "\tpn_leave");
    emit!(out, "\tb {}", w.fallback);
}

/// what a call runs: a function by name, or whatever the host has for r15,
/// as recomp_call does.
enum Callee<'a> {
    Named(&'a str),
    Lookup,
}

/// a call, everything written back, r15 already in the context, counting
/// depth as CALL does.
fn call_out(out: &mut Out, w: &Writer, callee: Callee) {
    w.spill(out);
    emit!(out, "\tldr w16, [x19, #{DEPTH}]");
    emit!(out, "\tadd w16, w16, #1");
    emit!(out, "\tstr w16, [x19, #{DEPTH}]");
    emit!(out, "\tcmp w16, #{DEPTH_LIMIT}");
    emit!(out, "\tb.gt {}", w.stub(2));
    match callee {
        Callee::Named(name) => {
            emit!(out, "\tmov x0, x19");
            emit!(out, "\tbl {name}");
        }
        Callee::Lookup => {
            let (none, done) = (w.local(), w.local());
            emit!(out, "\tmov x0, x19");
            emit!(out, "\tldr x16, [x19, #{HOST}]");
            emit!(out, "\tldr x16, [x16, #{LOOKUP}]");
            emit!(out, "\tldr w1, [x19, #{R15}]");
            emit!(out, "\tldrb w17, [x19, #{THUMB}]");
            emit!(out, "\torr w1, w1, w17");
            emit!(out, "\tblr x16");
            emit!(out, "\tcbz x0, {none}");
            emit!(out, "\tmov x16, x0");
            emit!(out, "\tmov x0, x19");
            emit!(out, "\tblr x16");
            emit!(out, "\tb {done}");
            emit!(out, "{none}:");
            emit!(out, "\tmov w16, #{EXIT_UNWIND}");
            emit!(out, "\tstr w16, [x19, #{EXIT}]");
            emit!(out, "{done}:");
        }
    }
    w.stale.set(true);
    emit!(out, "\tldr w16, [x19, #{DEPTH}]");
    emit!(out, "\tsub w16, w16, #1");
    emit!(out, "\tstr w16, [x19, #{DEPTH}]");
}

/// the way into a translated function of the unit for another, or none.
fn inner(w: &Writer, target: u32) -> Option<Label> {
    let way = Label::Inner { u: w.unit, at: w.code(target) };
    w.functions.get(target).filter(|name| name.strip_prefix(w.prefix.as_str()).is_some_and(|rest| rest.starts_with("a_"))).map(|_| way)
}

/// a call into a translated function the registers live, counting depth
/// as CALL does without touching NZCV, then dec as it comes back. over the
/// limit everything goes back to the context with r15 at target.
fn call_inner(out: &mut Out, w: &Writer, target: u32, name: Label) {
    w.spill(out);
    let over = w.local();
    emit!(out, "\tadd w28, w28, #1");
    emit!(out, "\tsub w17, w28, #{}", DEPTH_LIMIT + 1);
    emit!(out, "{TEST_MARK}tbz w17, #31, {over}");
    {
        let mut cold = w.cold.borrow_mut();
        emit!(cold, "{over}:");
        emit!(cold, "\tsub w28, w28, #1");
        emit!(cold, "\tpn_flush");
        guest(&mut cold, w, reg(16), target);
        emit!(cold, "\tstr w16, [x19, #{R15}]");
        emit!(cold, "\tmov w16, #{EXIT_UNWIND}");
        emit!(cold, "\tstr w16, [x19, #{EXIT}]");
        emit!(cold, "\tb pn_leave_sub");
    }
    emit!(out, "\tbl {name}");
    w.stale.set(true);
}

/// after call_inner the slow way back, the callee gone through the
/// context, whose depth is one too many.
fn depth_back(out: &mut Out) {
    emit!(out, "\tldr w28, [x19, #{DEPTH}]");
    emit!(out, "\tsub w28, w28, #1");
    emit!(out, "\tstr w28, [x19, #{DEPTH}]");
}

/// a guest call with link the return address, as call in mod.rs writes it,
/// to Thumb code where thumb.
fn call(out: &mut Out, w: &Writer, link: u32, target: u32, thumb: bool) -> Option<bool> {
    if w.low {
        direct::call(out, w, link, Some((target, thumb)));
        return Some(true);
    }
    if let Some(name) = inner(w, target).filter(|_| thumb == w.thumb) {
        guest(out, w, reg(14), link);
        call_inner(out, w, target, name);
        let (slow, other, done) = (w.local(), w.local(), w.local());
        // back the plain way: on unless it isn't to the next instruction
        emit!(out, "\tcbz x26, {slow}");
        emit!(out, "\tsub w28, w28, #1");
        guest(out, w, reg(17), link);
        emit!(out, "\tsub w16, w22, w17");
        emit!(out, "\tcbnz w16, {other}");
        let mut cold = out.like();
        emit!(cold, "{slow}:");
        depth_back(&mut cold);
        returned(&mut cold, w, link);
        emit!(cold, "\tb {done}");
        emit!(cold, "{other}:");
        jump_to(&mut cold, w, false);
        w.cold.borrow_mut().append(&cold);
        emit!(out, "{done}:");
        w.fill(out);
        return Some(true);
    }
    guest(out, w, reg(14), link);
    emit!(out, "\tpn_flush");
    guest(out, w, reg(16), target);
    emit!(out, "\tstr w16, [x19, #{R15}]");
    if thumb != w.thumb {
        emit!(out, "\tmov w16, #{}", thumb as u32);
        emit!(out, "\tstrb w16, [x19, #{THUMB}]");
    }
    call_out(out, w, w.functions.get(target | thumb as u32).map_or(Callee::Lookup, |name| Callee::Named(name)));
    returned(out, w, link);
    w.fill(out);
    Some(true)
}

/// after a call: the caller leaves too when the host has to take over, and
/// anything but a plain return to link goes through the C's dispatch, the
/// context as it is.
fn returned(out: &mut Out, w: &Writer, link: u32) {
    // the host takes over, or anything but a plain return to the next
    // instruction goes through the C's dispatch, the context as it is
    emit!(out, "\tldr w16, [x19, #{EXIT}]");
    emit!(out, "\tcbnz w16, {}", w.stub(0));
    emit!(out, "\tldr w16, [x19, #{R15}]");
    guest(out, w, reg(17), link & !(w.thumb as u32));
    emit!(out, "\tcmp w16, w17");
    emit!(out, "\tldrb w16, [x19, #{THUMB}]");
    emit!(out, "\tccmp w16, #{}, #0, eq", w.thumb as u32);
    emit!(out, "\tb.ne {}", w.stub(1));
    emit!(out, "\tpn_reload");
}

/// a branch without link: to a label of this function, a known function as
/// a tail call, or the C's dispatch.
fn jump(out: &mut Out, w: &Writer, target: u32) -> Option<bool> {
    if w.low {
        direct::jump(out, w, target);
        return Some(false);
    }
    if w.labels.contains(&target) {
        w.spill(out);
        emit!(out, "\tb {}", w.block(target));
    } else if let Some(name) = inner(w, target) {
        // a tail call: its return is this function's
        call_inner(out, w, target, name);
        emit!(out, "\tcbz x26, {}", w.stub(3));
        emit!(out, "\tsub w28, w28, #1");
        return_to(out, w);
        // not taken, the registers are as they were
        w.stale.set(false);
    } else if let Some(name) = w.functions.get(target) {
        emit!(out, "\tpn_flush");
        guest(out, w, reg(16), target);
        emit!(out, "\tstr w16, [x19, #{R15}]");
        call_out(out, w, Callee::Named(name));
        emit!(out, "\tb pn_leave_sub");
        w.stale.set(false);
    } else {
        guest(out, w, reg(22), w.code(target));
        dispatch(out, w);
    }
    Some(false)
}

fn sign_extend_24(value: u32) -> u32 {
    (((value << 8) as i32) >> 8) as u32
}

/// the instruction at address as assembly, and whether execution carries
/// on to the next one, or None when the translator doesn't take it.
fn lower(out: &mut Out, w: &Writer, address: u32, op: u32) -> Option<bool> {
    let condition = op >> 28;
    let under = w.under.get().filter(|&(open, _)| open == condition && keeps_flags(op));
    if under.is_none() {
        close(out, w);
    }
    match condition {
        0xF => return unconditional(out, w, address, op),
        0xE => return instruction(out, w, address, op),
        _ => {}
    }
    if w.low && op & 0x0F00_0000 == 0x0A00_0000 && direct::branch(out, w, Cond(condition), (address + 8).wrapping_add(sign_extend_24(op & 0x00FF_FFFF) << 2)) {
        return Some(true);
    }
    if w.low && under.is_none() && select(out, op, w.follows.get()) {
        return Some(true);
    }
    let mut body = out.like();
    w.conditional.set(true);
    let continues = instruction(&mut body, w, address, op);
    w.conditional.set(false);
    continues?;
    if under.is_none() {
        let skip = w.local();
        emit!(out, "\tb.{} {skip}", Cond(condition ^ 1));
        w.under.set(Some((condition, skip)));
    }
    out.append(&body);
    if !w.low || !keeps_flags(op) {
        close(out, w);
    }
    Some(true)
}

/// the end of the branch left open.
fn close(out: &mut Out, w: &Writer) {
    if let Some((_, skip)) = w.under.take() {
        emit!(out, "{skip}:");
    }
}

/// whether an instruction leaves the flags as they are and goes on to the
/// next, so that one of the same condition can share its branch.
fn keeps_flags(op: u32) -> bool {
    let (rd, extra) = ((op >> 12) & 0xF, op & 0x90 == 0x90);
    match (op >> 25) & 7 {
        0 if extra => op & 0x60 != 0 && rd != 15,
        0 | 1 => op & (1 << 20) == 0 && !(8..=11).contains(&((op >> 21) & 0xF)) && rd != 15,
        3 if op & (1 << 4) != 0 => false,
        2 | 3 => rd != 15,
        4 => op & (1 << 15) == 0,
        6 => (op >> 9) & 7 == 5,
        7 => op & 0x0100_0010 == 0 && (op >> 9) & 7 == 5,
        _ => false,
    }
}

/// what comes after a block's last instruction, an unconditional mov r0, r0:
/// 0 would be an andeq.
const NOTHING: u32 = 0xE1A0_0000;

/// a conditional move or sum as a select, the small cores foretell short
/// branches badly: where that does alone, or one word makes the value and
/// nothing else of the condition comes next.
fn select(out: &mut Out, op: u32, follows: u32) -> bool {
    let (opcode, rn, rd) = ((op >> 21) & 0xF, (op >> 16) & 0xF, (op >> 12) & 0xF);
    let immediate = op & (1 << 25) != 0;
    if op & 0x0C10_0000 != 0 || !immediate && op & (1 << 4) != 0 || matches!(opcode, 3 | 5..=11) || rd == 15 {
        return false;
    }
    let (d, when, not) = (reg(rd), Cond(op >> 28), Cond(op >> 28 ^ 1));
    let (moves, invert, m) = (matches!(opcode, 13 | 15), opcode == 15, reg(op & 0xF));
    match op & 0xFFF {
        0 if moves && immediate && !invert => emit!(out, "\tcsel {d}, wzr, {d}, {when}"),
        0 if moves && immediate => emit!(out, "\tcsinv {d}, {d}, wzr, {not}"),
        0..=14 if moves && !immediate && !invert => emit!(out, "\tcsel {d}, {m}, {d}, {when}"),
        0..=14 if moves && !immediate => emit!(out, "\tcsinv {d}, {d}, {m}, {not}"),
        1 if opcode == 4 && immediate && rn == rd => emit!(out, "\tcsinc {d}, {d}, {d}, {not}"),
        _ if follows >> 28 == op >> 28 && keeps_flags(follows) => return false,
        _ if moves && immediate => {
            let value = (op & 0xFF).rotate_right(((op >> 8) & 0xF) * 2);
            short_constant(out, reg(16), if invert { !value } else { value });
            emit!(out, "\tcsel {d}, w16, {d}, {when}");
        }
        _ => {
            let (Some(b), false) = (direct_operand(op, opcode), moves || rn == 15) else { return false };
            let first = reg(rn);
            match opcode {
                0 => emit!(out, "\tand w16, {first}, {b}"),
                1 => emit!(out, "\teor w16, {first}, {b}"),
                2 => emit!(out, "\tsub w16, {first}, {b}"),
                4 => emit!(out, "\tadd w16, {first}, {b}"),
                12 => emit!(out, "\torr w16, {first}, {b}"),
                _ => emit!(out, "\tbic w16, {first}, {b}"),
            }
            emit!(out, "\tcsel {d}, w16, {d}, {when}");
        }
    }
    true
}

fn narrow(out: &mut Out, w: &Writer, program: &Program, address: u32) -> Option<(bool, u32)> {
    let half = |at: u32| program.text.read16(at).unwrap_or(0) as u32;
    let op = half(address);
    let next = address + 2;
    let (rd, rn, rm) = (op & 7, (op >> 3) & 7, (op >> 6) & 7);
    let (high, imm5, imm8) = ((op >> 8) & 7, (op >> 6) & 31, op & 0xFF);
    let pc = address + 4;
    const S: u32 = 1 << 20;
    let word = match op >> 11 {
        0b00000..=0b00010 => 0xE1A0_0000 | S | rd << 12 | imm5 << 7 | (op >> 11) << 5 | rn,
        0b00011 => (if op & (1 << 9) == 0 { 0xE080_0000 } else { 0xE040_0000 }) | S | (op & (1 << 10)) << 15 | rn << 16 | rd << 12 | rm,
        0b00100 => 0xE3A0_0000 | S | high << 12 | imm8,
        0b00101 => 0xE340_0000 | S | high << 16 | imm8,
        0b00110 => 0xE280_0000 | S | high << 16 | high << 12 | imm8,
        0b00111 => 0xE240_0000 | S | high << 16 | high << 12 | imm8,
        0b01000 if op & (1 << 10) == 0 => {
            let shift = |kind: u32| 0xE1A0_0010 | S | rd << 12 | rn << 8 | kind << 5 | rd;
            let two = |opcode: u32| 0xE000_0000 | opcode << 21 | S | rd << 16 | rd << 12 | rn;
            match (op >> 6) & 15 {
                0b0010 => shift(0),
                0b0011 => shift(1),
                0b0100 => shift(2),
                0b0111 => shift(3),
                0b1001 => 0xE260_0000 | S | rn << 16 | rd << 12,
                0b1101 => 0xE000_0090 | S | rd << 16 | rd << 8 | rn,
                compare @ (0b1000 | 0b1010 | 0b1011) => 0xE000_0000 | compare << 21 | S | rd << 16 | rn,
                0b1111 => 0xE1E0_0000 | S | rd << 12 | rn,
                opcode => two(opcode),
            }
        }
        0b01000 => {
            let (rd, rm) = (rd | (op >> 4) & 8, (op >> 3) & 15);
            let word = match (op >> 8) & 3 {
                0 => 0xE080_0000 | rd << 16 | rd << 12 | rm,
                1 => 0xE140_0000 | S | rd << 16 | rm,
                2 => 0xE1A0_0000 | rd << 12 | rm,
                _ => 0xE12F_FF10 | (op >> 2) & 0x20 | rm,
            };
            return instruction(out, w, pc - 8, word).map(|continues| (continues, next));
        }
        0b01001 => {
            let word = 0xE59F_0000 | high << 12 | imm8 << 2;
            return instruction(out, w, (pc & !3) - 8, word).map(|continues| (continues, next));
        }
        0b01010 | 0b01011 => [0xE780_0000, 0xE180_00B0, 0xE7C0_0000, 0xE190_00D0, 0xE790_0000, 0xE190_00B0, 0xE7D0_0000, 0xE190_00F0][(op >> 9) as usize & 7] | rn << 16 | rd << 12 | rm,
        0b01100 => 0xE580_0000 | rn << 16 | rd << 12 | imm5 << 2,
        0b01101 => 0xE590_0000 | rn << 16 | rd << 12 | imm5 << 2,
        0b01110 => 0xE5C0_0000 | rn << 16 | rd << 12 | imm5,
        0b01111 => 0xE5D0_0000 | rn << 16 | rd << 12 | imm5,
        0b10000 | 0b10001 => 0xE1C0_00B0 | (op & (1 << 11)) << 9 | rn << 16 | rd << 12 | (imm5 << 1 & 0xF0) << 4 | imm5 << 1 & 0xF,
        0b10010 | 0b10011 => 0xE58D_0000 | (op & (1 << 11)) << 9 | high << 12 | imm8 << 2,
        0b10100 => {
            guest(out, w, reg(high), (pc & !3) + (imm8 << 2));
            return Some((true, next));
        }
        0b10101 => 0xE28D_0F00 | high << 12 | imm8,
        0b10110 | 0b10111 => match (op >> 8) & 15 {
            0b0000 => (if op & 0x80 == 0 { 0xE28D_DF00 } else { 0xE24D_DF00 }) | op & 0x7F,
            0b0010 => [0xE6BF_0070, 0xE6AF_0070, 0xE6FF_0070, 0xE6EF_0070][(op >> 6) as usize & 3] | rd << 12 | rn,
            0b0100 | 0b0101 => 0xE92D_0000 | imm8 | (op & 0x100) << 6,
            0b1100 | 0b1101 => 0xE8BD_0000 | imm8 | (op & 0x100) << 7,
            0b1010 => match (op >> 6) & 3 {
                0 => 0xE6BF_0F30 | rd << 12 | rn,
                1 => 0xE6BF_0FB0 | rd << 12 | rn,
                3 => 0xE6FF_0FB0 | rd << 12 | rn,
                _ => return None,
            },
            _ => return None,
        },
        0b11000 if w.low && imm8 >> high & 1 != 0 && imm8 & ((1 << high) - 1) != 0 => return None,
        0b11000 => 0xE8A0_0000 | high << 16 | imm8,
        0b11001 => 0xE890_0000 | ((imm8 >> high & 1) ^ 1) << 21 | high << 16 | imm8,
        0b11010 | 0b11011 => {
            let condition = (op >> 8) & 15;
            if condition == 15 {
                return svc(out, w, address, imm8).map(|continues| (continues, next));
            }
            if condition == 14 {
                return None;
            }
            let target = pc.wrapping_add((imm8 as i8 as i32 as u32) << 1);
            if w.low && direct::branch(out, w, Cond(condition), target) {
                return Some((true, next));
            }
            let skip = w.local();
            emit!(out, "\tb.{} {skip}", Cond(condition ^ 1));
            w.conditional.set(true);
            let done = jump(out, w, target);
            w.conditional.set(false);
            done?;
            emit!(out, "{skip}:");
            return Some((true, next));
        }
        0b11100 => return jump(out, w, pc.wrapping_add((((op << 21) as i32) >> 20) as u32)).map(|continues| (continues, next)),
        0b11110 => {
            let second = half(next);
            let target = pc.wrapping_add((((op << 21) as i32) >> 9) as u32).wrapping_add((second & 0x7FF) << 1);
            let link = address + 4 | 1;
            return match second >> 11 {
                0b11111 => call(out, w, link, target, true),
                0b11101 => call(out, w, link, target & !3, false),
                _ => None,
            }.map(|continues| (continues, address + 4));
        }
        _ => return None,
    };
    instruction(out, w, address, word).map(|continues| (continues, next))
}

/// blx to Thumb, clrex, pld and the barriers.
fn unconditional(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    if op & 0xFE00_0000 == 0xFA00_0000 {
        let offset = (sign_extend_24(op & 0x00FF_FFFF) << 2) | (((op >> 24) & 1) << 1);
        return call(out, w, a + 4, (a + 8).wrapping_add(offset) & !1, true);
    }
    if op & 0xFFF0_00F0 == 0xF570_0010 {
        emit!(out, "\tstrb wzr, [x19, #{EXCLUSIVE}]");
        return Some(true);
    }
    (op & 0x0D70_F000 == 0x0550_F000 || !w.low && matches!((op >> 25) & 7, 0b010 | 0b011)).then_some(true)
}

fn instruction(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    match (op >> 25) & 7 {
        0b000 if op & 0x90 == 0x90 && (op >> 5) & 3 != 0 => extra_transfer(out, w, a, op),
        0b000 if op & 0x90 == 0x90 && op & (1 << 24) != 0 => (w.low && op & 0x0F80_00F0 == 0x0180_0090 && direct::exclusive(out, w, op)).then_some(true),
        0b000 if op & 0x90 == 0x90 => match (op >> 21) & 7 {
            0b000 | 0b001 => multiply(out, w, op),
            0b010 | 0b100..=0b111 => multiply_long(out, w, op),
            _ => None,
        },
        0b000 if (op >> 23) & 3 == 0b10 && op & (1 << 20) == 0 => match (op >> 4) & 0xF {
            0b0000 if op & (1 << 22) == 0 && op & (1 << 21) == 0 => mrs(out, op),
            0b0001 if (op >> 21) & 3 == 0b11 => clz(out, op),
            0b0001 | 0b0011 if !w.low || (op >> 21) & 3 == 0b01 => branch_exchange(out, w, a, op),
            0b0101 if w.low => saturating_add(out, w, op),
            0b1000 | 0b1010 | 0b1100 | 0b1110 => halfword_multiply(out, w, op),
            _ => None,
        },
        0b000 => data_processing(out, w, a, op),
        // nop and the other hints
        0b001 if (op >> 23) & 3 == 0b10 && op & (1 << 20) == 0 => (op & (1 << 21) != 0 && (op >> 16) & 0xF == 0).then_some(true),
        0b001 => data_processing(out, w, a, op),
        0b010 => single_transfer(out, w, a, op),
        0b011 if op & 0x10 == 0 => single_transfer(out, w, a, op),
        0b011 if (op >> 23) & 3 == 0b01 => pack_extend_reverse(out, w, op),
        0b011 if (op >> 23) & 3 == 0b00 => parallel(out, op),
        0b011 if w.low => dual_multiply(out, w, op),
        // the dual multiplies and usad8 are the C's: their rm sits where
        // vfp's coprocessor number does
        0b011 => None,
        0b100 => block_transfer(out, w, a, op),
        0b101 => {
            let target = (a + 8).wrapping_add(sign_extend_24(op & 0x00FF_FFFF) << 2);
            if op & (1 << 24) != 0 { call(out, w, a + 4, target, false) } else { jump(out, w, target) }
        }
        0b110 => vfp_load_store(out, w, a, op),
        0b111 if op & (1 << 24) != 0 => svc(out, w, a, op),
        0b111 if op & 0x10 != 0 && matches!((op >> 8) & 0xF, 10 | 11) => vfp_transfer(out, w, op),
        0b111 if op & 0x10 != 0 => {
            let rd = (op >> 12) & 0xF;
            let data_cache = op & 0x0FFF_0F10 == 0x0E07_0F10 && !matches!(op & 0xF, 5 | 7 | 13);
            if op & 0x0FFF_0FFF == 0x0E1D_0F70 && rd != 15 {
                emit!(out, "\tldr w{rd}, [x19, #{TLS}]");
                Some(true)
            } else {
                if w.low && matches!(op & 0x0FFF_0FFF, DMB | DSB) {
                    out.word(if op & 0x0FFF_0FFF == DMB { DMB_ISH } else { DSB_ISH });
                }
                data_cache.then_some(true)
            }
        }
        _ => vfp_data(out, w, op),
    }
}

/// the media instructions gcc and games use most: the extends with an add
/// or not, pkhbt and pkhtb, rev, rev16, rbit and revsh. saturating, sel and
/// the packed extends are the C's.
fn pack_extend_reverse(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let op1 = (op >> 20) & 0x1F;
    let op2 = (op >> 5) & 7;
    let (rd, rn, rm) = ((op >> 12) & 0xF, (op >> 16) & 0xF, op & 0xF);
    if rd == 15 || rm == 15 {
        return None;
    }
    let shift = (op >> 7) & 0x1F;
    match (op1, op2) {
        (0b01000, 0 | 2 | 4 | 6) => {
            if rn == 15 {
                return None;
            }
            if op & (1 << 6) != 0 {
                emit!(out, "\tasr w16, w{rm}, #{}", if shift == 0 { 31 } else { shift });
                emit!(out, "\tmov w17, w{rn}");
                emit!(out, "\tbfxil w17, w16, #0, #16");
            } else {
                emit!(out, "\tlsl w17, w{rm}, #{shift}");
                emit!(out, "\tbfxil w17, w{rn}, #0, #16");
            }
            emit!(out, "\tmov w{rd}, w17");
        }
        (0b01010 | 0b01011 | 0b01110 | 0b01111, 0b011) => {
            let rotate = ((op >> 10) & 3) * 8;
            if rotate == 0 {
                emit!(out, "\tmov w16, w{rm}");
            } else {
                emit!(out, "\tror w16, w{rm}, #{rotate}");
            }
            let extend = [M::Sxtb, M::Sxth, M::Uxtb, M::Uxth][(op1 >> 1 & 2 | op1 & 1) as usize];
            emit!(out, "\t{extend} w16, w16");
            if rn == 15 {
                emit!(out, "\tmov w{rd}, w16");
            } else {
                emit!(out, "\tadd w{rd}, w{rn}, w16");
            }
        }
        // sxtb16 and uxtb16, adding halves apart
        (0b01000 | 0b01100, 0b011) => {
            let rotate = ((op >> 10) & 3) * 8;
            if rotate == 0 {
                emit!(out, "\tmov w16, w{rm}");
            } else {
                emit!(out, "\tror w16, w{rm}, #{rotate}");
            }
            if op1 == 0b01100 {
                emit!(out, "\tand w16, w16, #0x00ff00ff");
            } else {
                emit!(out, "\tsxtb w17, w16");
                emit!(out, "\tand w17, w17, #0xffff");
                emit!(out, "\tlsr w15, w16, #16");
                emit!(out, "\tsxtb w15, w15");
                emit!(out, "\torr w16, w17, w15, lsl #16");
            }
            if rn == 15 {
                emit!(out, "\tmov w{rd}, w16");
            } else {
                emit!(out, "\tadd w17, w{rn}, w16");
                emit!(out, "\tlsr w15, w{rn}, #16");
                emit!(out, "\tadd w15, w15, w16, lsr #16");
                emit!(out, "\tbfi w17, w15, #16, #16");
                emit!(out, "\tmov w{rd}, w17");
            }
        }
        // sel, each byte from n where its ge bit is set and from m where not
        (0b01000, 0b101) => {
            if rn == 15 {
                return None;
            }
            emit!(out, "\tldrb w16, [x19, #{GE}]");
            for i in 0..4 {
                emit!(out, "\tubfx w15, w16, #{i}, #1");
                emit!(out, "\tneg w15, w15");
                emit!(out, "\tbfi w17, w15, #{}, #8", 8 * i);
            }
            emit!(out, "\tand w15, w{rn}, w17");
            emit!(out, "\tbic w16, w{rm}, w17");
            emit!(out, "\torr w{rd}, w15, w16");
        }
        (0b01010 | 0b01110, 0b001) if w.low => {
            let to = rn + (op1 == 0b01010) as u32;
            emit!(out, "\tsxth w16, w{rm}");
            saturate(out, w, op1 == 0b01110, to);
            emit!(out, "\tmov w23, w16");
            emit!(out, "\tasr w16, w{rm}, #16");
            saturate(out, w, op1 == 0b01110, to);
            emit!(out, "\tbfi w23, w16, #16, #16");
            emit!(out, "\tmov w{rd}, w23");
        }
        (0b01010 | 0b01011 | 0b01110 | 0b01111, 0 | 2 | 4 | 6) if w.low => {
            if op & (1 << 6) != 0 {
                emit!(out, "\tasr w16, w{rm}, #{}", if shift == 0 { 31 } else { shift });
            } else {
                emit!(out, "\tlsl w16, w{rm}, #{shift}");
            }
            let unsigned = op1 & 4 != 0;
            saturate(out, w, unsigned, ((op1 & 1) << 4 | rn) + !unsigned as u32);
            emit!(out, "\tmov w{rd}, w16");
        }
        (0b01011, 0b001) => emit!(out, "\trev w{rd}, w{rm}"),
        (0b01011, 0b101) => emit!(out, "\trev16 w{rd}, w{rm}"),
        (0b01111, 0b001) => emit!(out, "\trbit w{rd}, w{rm}"),
        (0b01111, 0b101) => {
            emit!(out, "\trev16 w16, w{rm}");
            emit!(out, "\tsxth w{rd}, w16");
        }
        _ => return None,
    }
    Some(true)
}

fn saturated(out: &mut Out) {
    emit!(out, "\tmov w17, #1");
    emit!(out, "\tstrb w17, [x19, #{Q}]");
}

fn saturate(out: &mut Out, w: &Writer, unsigned: bool, bits: u32) {
    if bits >= 32 {
        return;
    }
    let fits = w.local();
    if unsigned {
        emit!(out, "\tlsr w17, w16, #{bits}");
        emit!(out, "\tcbz w17, {fits}");
        emit!(out, "\tasr w17, w16, #31");
        constant(out, w, reg(22), (1 << bits) - 1);
        emit!(out, "\tbic w16, w22, w17");
    } else {
        emit!(out, "\teor w17, w16, w16, asr #31");
        emit!(out, "\tlsr w17, w17, #{}", bits - 1);
        emit!(out, "\tcbz w17, {fits}");
        emit!(out, "\tasr w17, w16, #31");
        constant(out, w, reg(22), (1 << (bits - 1)) - 1);
        emit!(out, "\teor w16, w17, w22");
    }
    saturated(out);
    emit!(out, "{fits}:");
}

fn accumulated(out: &mut Out, w: &Writer) {
    let fits = w.local();
    emit!(out, "\tsxtw x17, w16");
    emit!(out, "\tsub x17, x17, x16");
    emit!(out, "\tcbz x17, {fits}");
    saturated(out);
    emit!(out, "{fits}:");
}

fn saturating_add(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let (rn, rd, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, op & 0xF);
    if [rn, rd, rm].contains(&15) || op & (1 << 22) != 0 {
        return None;
    }
    let fits = w.local();
    emit!(out, "\tsxtw x16, w{rm}");
    emit!(out, "\tsxtw x17, w{rn}");
    emit!(out, "\t{} x16, x16, x17", if op & (1 << 21) == 0 { M::Add } else { M::Sub });
    emit!(out, "\tsxtw x17, w16");
    emit!(out, "\tsub x17, x17, x16");
    emit!(out, "\tcbz x17, {fits}");
    emit!(out, "\tasr x16, x16, #63");
    emit!(out, "\teor w16, w16, #0x7fffffff");
    saturated(out);
    emit!(out, "{fits}:");
    emit!(out, "\tmov w{rd}, w16");
    Some(true)
}

fn dual_multiply(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let (rd, ra, rs, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, (op >> 8) & 0xF, op & 0xF);
    if [rd, rs, rm].contains(&15) {
        return None;
    }
    let half = |out: &mut Out, to: Reg, from: u32, top: bool| {
        if top {
            emit!(out, "\tasr {to}, w{from}, #16");
        } else {
            emit!(out, "\tsxth {to}, w{from}");
        }
    };
    let (option, first) = ((op >> 5) & 7, op & (1 << 5) != 0);
    match ((op >> 20) & 0x1F, option) {
        (0b10000 | 0b10100, 0..=3) => {
            let long = op & (1 << 22) != 0;
            if long && (ra == 15 || ra == rd) {
                return None;
            }
            half(out, reg(16), rm, false);
            half(out, reg(17), rs, first);
            emit!(out, "\tsmull x23, w16, w17");
            half(out, reg(16), rm, true);
            half(out, reg(17), rs, !first);
            emit!(out, "\t{} x16, w16, w17, x23", if option & 2 == 0 { M::Smaddl } else { M::Smsubl });
            if long {
                emit!(out, "\torr x17, x{ra}, x{rd}, lsl #32");
                emit!(out, "\tadd x16, x16, x17");
                emit!(out, "\tmov w{ra}, w16");
                emit!(out, "\tlsr x{rd}, x16, #32");
                return Some(true);
            }
            if ra != 15 {
                emit!(out, "\tadd x16, x16, w{ra}, sxtw");
            }
            accumulated(out, w);
            emit!(out, "\tmov w{rd}, w16");
        }
        (0b10101, 0 | 1 | 6 | 7) => {
            let (round, minus) = (first, option & 4 != 0);
            if minus && ra == 15 {
                return None;
            }
            emit!(out, "\tsmull x16, w{rm}, w{rs}");
            if ra != 15 {
                emit!(out, "\tlsl x17, x{ra}, #32");
                emit!(out, "\t{} x16, x17, x16", if minus { M::Sub } else { M::Add });
            }
            if round {
                emit!(out, "\tmov w17, #0x80000000");
                emit!(out, "\tadd x16, x16, x17");
            }
            emit!(out, "\tlsr x{rd}, x16, #32");
        }
        _ => return None,
    }
    Some(true)
}

/// the parallel adds and subtracts, sadd16 to uhsub8, lane by lane as
/// media_lane does: each lane widened and added or subtracted at 32 bits,
/// halved or saturated, ge from the sum for the plain forms alone.
/// saturating narrows through v16, which leaves NZCV alone.
fn parallel(out: &mut Out, op: u32) -> Option<bool> {
    let op1 = (op >> 20) & 0x1F;
    let op2 = (op >> 5) & 7;
    let (rd, rn, rm) = ((op >> 12) & 0xF, (op >> 16) & 0xF, op & 0xF);
    if [rd, rn, rm].contains(&15) || op1 & 3 == 0 || matches!(op2, 5 | 6) {
        return None;
    }
    let signed = op1 & 4 == 0;
    let (saturating, halving) = (op1 & 3 == 2, op1 & 3 == 3);
    let plain = !saturating && !halving;
    // the saturating and halving forms set no ge: all the lanes in one NEON
    // instruction, a video decoder's every pixel
    if !plain && !matches!(op2, 1 | 2) {
        let subtract = matches!(op2, 3 | 7);
        let name = match (signed, saturating, subtract) {
            (true, true, false) => M::Sqadd,
            (true, true, true) => M::Sqsub,
            (true, false, false) => M::Shadd,
            (true, false, true) => M::Shsub,
            (false, true, false) => M::Uqadd,
            (false, true, true) => M::Uqsub,
            (false, false, false) => M::Uhadd,
            (false, false, true) => M::Uhsub,
        };
        let lanes = if op2 <= 3 { "4h" } else { "8b" };
        emit!(out, "\tfmov s16, w{rn}");
        emit!(out, "\tfmov s17, w{rm}");
        emit!(out, "\t{name} v16.{lanes}, v16.{lanes}, v17.{lanes}");
        emit!(out, "\tfmov w{rd}, s16");
        return Some(true);
    }
    // each lane: where in n, where in m, its width and whether it subtracts
    let lanes: Vec<(u32, u32, u32, bool)> = if op2 <= 3 {
        let cross = op2 == 1 || op2 == 2;
        vec![(0, if cross { 16 } else { 0 }, 16, op2 == 1 || op2 == 3), (16, if cross { 0 } else { 16 }, 16, op2 == 2 || op2 == 3)]
    } else {
        (0..4).map(|i| (8 * i, 8 * i, 8, op2 == 7)).collect()
    };
    let extract = if signed { M::Sbfx } else { M::Ubfx };
    if plain {
        emit!(out, "\tmov w23, #0");
    }
    for (index, &(at_n, at_m, width, subtract)) in lanes.iter().enumerate() {
        emit!(out, "\t{extract} w16, w{rn}, #{at_n}, #{width}");
        emit!(out, "\t{extract} w17, w{rm}, #{at_m}, #{width}");
        emit!(out, "\t{} w16, w16, w17", if subtract { M::Sub } else { M::Add });
        if plain {
            if signed || subtract {
                emit!(out, "\tlsr w15, w16, #31");
                emit!(out, "\teor w15, w15, #1");
            } else {
                emit!(out, "\tlsr w15, w16, #{width}");
            }
            let bits = if width == 16 { 2 } else { 1 };
            for bit in 0..bits {
                emit!(out, "\torr w23, w23, w15, lsl #{}", index as u32 * bits + bit);
            }
        } else if halving {
            emit!(out, "\tasr w16, w16, #1");
        } else {
            emit!(out, "\tfmov s16, w16");
            match (signed, width) {
                (true, 16) => emit!(out, "\tsqxtn h16, s16"),
                (true, _) => {
                    emit!(out, "\tsqxtn h16, s16");
                    emit!(out, "\tsqxtn b16, h16");
                }
                (false, 16) => emit!(out, "\tsqxtun h16, s16"),
                (false, _) => {
                    emit!(out, "\tsqxtun h16, s16");
                    emit!(out, "\tuqxtn b16, h16");
                }
            }
            emit!(out, "\tfmov w16, s16");
        }
        emit!(out, "\tbfi w22, w16, #{at_n}, #{width}");
    }
    emit!(out, "\tmov w{rd}, w22");
    if plain {
        emit!(out, "\tstrb w23, [x19, #{GE}]");
    }
    Some(true)
}

/// an svc the host runs in place, the code going on unless it says not to.
fn svc(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    if w.low {
        direct::svc(out, w, a + if w.thumb { 2 } else { 4 }, op & 0x00FF_FFFF);
        return Some(true);
    }
    w.spill(out);
    emit!(out, "\tpn_flush");
    guest(out, w, reg(16), a + if w.thumb { 2 } else { 4 });
    emit!(out, "\tstr w16, [x19, #{R15}]");
    emit!(out, "\tmov x0, x19");
    constant(out, w, reg(1), op & 0x00FF_FFFF);
    emit!(out, "\tldr x16, [x19, #{HOST}]");
    emit!(out, "\tldr x16, [x16, #{SVC}]");
    emit!(out, "\tblr x16");
    emit!(out, "\tldr w16, [x19, #{EXIT}]");
    emit!(out, "\tcbnz w16, {}", w.stub(0));
    emit!(out, "\tpn_reload");
    w.fill(out);
    Some(true)
}

fn sreg(vd: u32, extra: bool) -> u32 {
    ((vd << 1) | extra as u32) & 31
}

fn dreg(vd: u32, extra: bool) -> u32 {
    ((extra as u32) << 4) | vd
}

/// a VFP register of either size into or out of v, doubles taking the two
/// singles at 2N.
fn vfp_load(out: &mut Out, w: &Writer, double: bool, register: u32, v: u32) {
    if double {
        w.doubles.set(true);
        emit!(out, "\tldr d{v}, [x24, #{}]", 8 * (register & 15));
    } else if let Some(host) = w.cached(register, false) {
        emit!(out, "\tfmov s{v}, s{host}");
    } else {
        emit!(out, "\tldr s{v}, [x24, #{}]", 4 * register);
    }
}

fn vfp_store(out: &mut Out, w: &Writer, double: bool, register: u32, v: u32) {
    if double {
        w.doubles.set(true);
        emit!(out, "\tstr d{v}, [x24, #{}]", 8 * (register & 15));
    } else if let Some(host) = w.cached(register, true) {
        emit!(out, "\tfmov s{host}, s{v}");
    } else {
        emit!(out, "\tstr s{v}, [x24, #{}]", 4 * register);
    }
}

/// a VFP register to read: the host register a cached single is in, else
/// loaded into v.
fn vfp_operand(out: &mut Out, w: &Writer, double: bool, register: u32, v: u32) -> Float {
    if let Some(host) = w.cached(register, false).filter(|_| !double) {
        return Float { n: host, v: 's' };
    }
    vfp_load(out, w, double, register, v);
    Float { n: v, v: if double { 'd' } else { 's' } }
}

/// where a result goes: the host register of a cached single, else v19,
/// which vfp_store writes back after.
fn vfp_result(w: &Writer, double: bool, register: u32) -> Option<Float> {
    w.cached(register, true).filter(|_| !double).map(|host| Float { n: host, v: 's' })
}

/// notes a destination past the first bank, which a short vector would run
/// over: the block checks fpscr's length before it starts.
fn scalar(w: &Writer, double: bool, d: u32) {
    if d >= if double { 4 } else { 8 } {
        w.vector.set(true);
    }
}

/// the arithmetic, unary operations, comparisons and conversions, as gcc
/// writes vfp.rs's C: products rounded before they are added, never fused.
fn vfp_data(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let coprocessor = (op >> 8) & 0xF;
    if coprocessor != 10 && coprocessor != 11 {
        return None;
    }
    let double = coprocessor == 11;
    let (vd, vn, vm) = ((op >> 12) & 0xF, (op >> 16) & 0xF, op & 0xF);
    let (d_bit, n_bit, m_bit) = (op & (1 << 22) != 0, op & (1 << 7) != 0, op & (1 << 5) != 0);
    let (rd, rn, rm) = if double { (dreg(vd, d_bit), dreg(vn, n_bit), dreg(vm, m_bit)) } else { (sreg(vd, d_bit), sreg(vn, n_bit), sreg(vm, m_bit)) };
    let negate = op & (1 << 6) != 0;
    let v = if double { 'd' } else { 's' };
    let operation = match ((op >> 20) & 0b1011, negate) {
        (0b1011, true) => return vfp_extension(out, w, op, double, rd, rm),
        (0b0000..=0b0011, _) | (0b1000, false) => ((op >> 20) & 3) << 1 | negate as u32 | ((op >> 23) & 1) << 3,
        _ => return None,
    };
    scalar(w, double, rd);
    let a = vfp_operand(out, w, double, rn, 16);
    let b = vfp_operand(out, w, double, rm, 17);
    let acc = if operation <= 3 { vfp_operand(out, w, double, rd, 18) } else { a };
    let target = vfp_result(w, double, rd);
    let d = target.unwrap_or(Float { n: 19, v });
    if operation <= 3 {
        emit!(out, "\tfmul {v}19, {a}, {b}");
    }
    match operation {
        0 => emit!(out, "\tfadd {d}, {v}19, {acc}"),
        1 => emit!(out, "\tfsub {d}, {acc}, {v}19"),
        2 => emit!(out, "\tfsub {d}, {v}19, {acc}"),
        3 => {
            emit!(out, "\tfneg {v}18, {acc}");
            emit!(out, "\tfsub {d}, {v}18, {v}19");
        }
        4 => emit!(out, "\tfmul {d}, {a}, {b}"),
        5 => emit!(out, "\tfnmul {d}, {b}, {a}"),
        6 => emit!(out, "\tfadd {d}, {a}, {b}"),
        7 => emit!(out, "\tfsub {d}, {a}, {b}"),
        _ => emit!(out, "\tfdiv {d}, {a}, {b}"),
    }
    if target.is_none() {
        vfp_store(out, w, double, rd, 19);
    }
    Some(true)
}

fn vfp_extension(out: &mut Out, w: &Writer, op: u32, double: bool, rd: u32, rm: u32) -> Option<bool> {
    let top = op & (1 << 7) != 0;
    let v = if double { 'd' } else { 's' };
    match ((op >> 16) & 0xF, top) {
        // vmov, vabs, vneg and vsqrt: moves and sign changes leave the bits
        // as they are
        (0b0000 | 0b0001, _) => {
            scalar(w, double, rd);
            let second = (op >> 16) & 1 != 0;
            if second && top {
                let m = vfp_operand(out, w, double, rm, 16);
                match vfp_result(w, double, rd) {
                    Some(d) => emit!(out, "\tfsqrt {d}, {m}"),
                    None => {
                        emit!(out, "\tfsqrt {v}19, {m}");
                        vfp_store(out, w, double, rd, 19);
                    }
                }
                return Some(true);
            }
            // a single kept in a register on either side moves as a float,
            // the sign changes as bit operations all the same
            if !double && (w.cache.borrow().as_ref().is_some_and(|cache| cache.contains_key(&rm) || cache.contains_key(&rd))) {
                let m = vfp_operand(out, w, false, rm, 16);
                let operation = match (second, top) {
                    (false, true) => M::Fabs,
                    (true, false) => M::Fneg,
                    _ => M::Fmov,
                };
                match vfp_result(w, false, rd) {
                    Some(d) => emit!(out, "\t{operation} {d}, {m}"),
                    None => {
                        emit!(out, "\t{operation} s19, {m}");
                        vfp_store(out, w, false, rd, 19);
                    }
                }
                return Some(true);
            }
            let change = |out: &mut Out, register: Reg| match (second, top) {
                (false, true) => emit!(out, "\tand {register}, {register}, #0x7fffffff"),
                (true, false) => emit!(out, "\teor {register}, {register}, #0x80000000"),
                _ => {}
            };
            if double {
                w.doubles.set(true);
                let (d, m) = (2 * (rd & 15), 2 * (rm & 15));
                emit!(out, "\tldp w16, w17, [x24, #{}]", 4 * m);
                change(out, reg(17));
                emit!(out, "\tstp w16, w17, [x24, #{}]", 4 * d);
            } else {
                word_load(out, w, rm, reg(16));
                change(out, reg(16));
                word_store(out, w, rd, reg(16));
            }
        }
        // vcmp against a register or zero, the result in fpscr's top bits
        // the way fcmp sets NZCV, the guest's flags kept
        (0b0100 | 0b0101, _) => {
            let d = vfp_operand(out, w, double, rd, 16);
            let taken = w.low && w.after.get() == VMRS_FLAGS;
            if !taken {
                emit!(out, "\tmrs x23, nzcv");
            }
            if (op >> 16) & 1 == 0 {
                let m = vfp_operand(out, w, double, rm, 17);
                emit!(out, "\tfcmp {d}, {m}");
            } else {
                emit!(out, "\tfcmp {d}, #0.0");
            }
            emit!(out, "\tmrs x16, nzcv");
            if !taken {
                emit!(out, "\tmsr nzcv, x23");
            }
            if w.low {
                emit!(out, "\tlsr w16, w16, #28");
                emit!(out, "\tbfi w28, w16, #28, #4");
                w.taken.set(taken);
                return Some(true);
            }
            emit!(out, "\tldr w17, [x25]");
            emit!(out, "\tand w17, w17, #0x0fffffff");
            emit!(out, "\torr w17, w17, w16");
            emit!(out, "\tstr w17, [x25]");
        }
        // vcvt between single and double
        (0b0111, true) => {
            let (vd, vm) = ((op >> 12) & 0xF, op & 0xF);
            let (d_bit, m_bit) = (op & (1 << 22) != 0, op & (1 << 5) != 0);
            if double {
                vfp_load(out, w, true, rm, 16);
                emit!(out, "\tfcvt s19, d16");
                vfp_store(out, w, false, sreg(vd, d_bit), 19);
            } else {
                vfp_load(out, w, false, sreg(vm, m_bit), 16);
                emit!(out, "\tfcvt d19, s16");
                vfp_store(out, w, true, dreg(vd, d_bit), 19);
            }
        }
        // vcvt from an integer, bit 7 set for signed
        (0b1000, _) => {
            word_load(out, w, sreg(op & 0xF, op & (1 << 5) != 0), reg(16));
            emit!(out, "\t{} {v}19, w16", if top { M::Scvtf } else { M::Ucvtf });
            vfp_store(out, w, double, rd, 19);
        }
        // vcvt to an integer rounding toward zero, saturating, NaN to 0
        (0b1100 | 0b1101, true) => {
            vfp_load(out, w, double, rm, 16);
            emit!(out, "\t{} w16, {v}16", if (op >> 16) & 1 != 0 { M::Fcvtzs } else { M::Fcvtzu });
            word_store(out, w, sreg((op >> 12) & 0xF, op & (1 << 22) != 0), reg(16));
        }
        _ => return None,
    }
    Some(true)
}

/// vmrs, and the moves between a core register and a single. vmsr, which
/// changes how later VFP code runs, is the C's.
fn vfp_transfer(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let load = op & (1 << 20) != 0;
    let rt = (op >> 12) & 0xF;
    if w.low && op & 0x6F != 0 {
        return None;
    }
    match (op >> 21) & 7 {
        7 if (op >> 16) & 0xF == 1 && load => {
            if w.low && rt == 15 {
                if !w.taken.take() {
                    emit!(out, "\tand w16, w28, #0xf0000000");
                    emit!(out, "\tmsr nzcv, x16");
                }
            } else if w.low {
                emit!(out, "\tmov w{rt}, w28");
            } else if rt == 15 {
                emit!(out, "\tldr w16, [x25]");
                emit!(out, "\tand w16, w16, #0xf0000000");
                emit!(out, "\tmsr nzcv, x16");
            } else {
                emit!(out, "\tldr w{rt}, [x25]");
            }
            Some(true)
        }
        0 if rt != 15 && !(w.low && op & 0x180 == 0x180) => {
            let sn = sreg((op >> 16) & 0xF, op & (1 << 7) != 0);
            if load {
                word_load(out, w, sn, reg(rt));
            } else {
                word_store(out, w, sn, reg(rt));
            }
            Some(true)
        }
        _ => None,
    }
}

/// vldr, vstr, vldm and vstm, and the moves between two core registers and
/// a double or two singles, w17 walking up from the first address.
fn vfp_load_store(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let coprocessor = (op >> 8) & 0xF;
    if coprocessor != 10 && coprocessor != 11 {
        return None;
    }
    let double = coprocessor == 11;
    let load = op & (1 << 20) != 0;
    if (op >> 21) & 0x7F == 0b110_0010 {
        let (rt, rt2) = ((op >> 12) & 0xF, (op >> 16) & 0xF);
        if rt == 15 || rt2 == 15 || w.low && op & 0xD0 != 0x10 {
            return None;
        }
        let (vm, m_bit) = (op & 0xF, op & (1 << 5) != 0);
        let (low, high) = if double {
            let dm = dreg(vm, m_bit);
            ((dm * 2) & 31, (dm * 2 + 1) & 31)
        } else {
            let sm = sreg(vm, m_bit);
            (sm, (sm + 1) & 31)
        };
        for (single, core) in [(low, rt), (high, rt2)] {
            if load {
                word_load(out, w, single, reg(core));
            } else {
                word_store(out, w, single, reg(core));
            }
        }
        return Some(true);
    }
    let pre = op & (1 << 24) != 0;
    let up = op & (1 << 23) != 0;
    let writeback = op & (1 << 21) != 0;
    let rn = (op >> 16) & 0xF;
    if rn == 15 && (writeback || w.low && !load) || w.low && (!pre && !up || pre && up && writeback) {
        return None;
    }
    let offset = (op & 0xFF) * 4;
    let (vd, d_bit) = ((op >> 12) & 0xF, op & (1 << 22) != 0);
    let first = if double { dreg(vd, d_bit) } else { sreg(vd, d_bit) };
    let count = if pre && !writeback {
        1
    } else if double {
        (op & 0xFF) / 2
    } else {
        op & 0xFF
    };
    let base = if rn == 15 {
        guest(out, w, reg(15), a + 8);
        reg(15)
    } else {
        reg(rn)
    };
    // each address from the base, which the transfers leave as it is: a
    // double's two words as one, a cached single straight to its register
    let from = match (up, pre && !writeback) {
        (true, true) => offset as i32,
        (true, false) => 0,
        (false, _) => -(offset as i32),
    };
    let count = count.max(1);
    let mut i = 0;
    while i < count {
        let at = from + (i * if double { 8 } else { 4 }) as i32;
        let (near, off) = if w.at_home() { (base, at) } else { (moved(out, base, at), 0) };
        // as one unless the block keeps either single in a register
        let kept = |register: u32| if double { pair_singles(register).map(|single| w.cached(single, load)) } else { [None, None] };
        let pair = kept(first + i);
        if double && pair == [None, None] {
            let slot = 8 * ((first + i) & 15);
            if w.at_home() && i + 1 < count && (first + i) & 15 != 15 && has_offset(at, 8, true) && pair_singles(first + i + 1).iter().all(|&single| w.cached(single, load).is_none()) {
                if load {
                    emit!(out, "\tldp x16, x17, [x{}, #{at}]", base.n);
                    emit!(out, "\tstp x16, x17, [x24, #{slot}]");
                } else {
                    emit!(out, "\tldp x16, x17, [x24, #{slot}]");
                    emit!(out, "\tstp x16, x17, [x{}, #{at}]", base.n);
                }
                i += 2;
                continue;
            }
            if load {
                reach(out, w, M::Ldr, wide(16), near, off, 8);
                emit!(out, "\tstr x16, [x24, #{slot}]");
            } else {
                emit!(out, "\tldr x16, [x24, #{slot}]");
                reach(out, w, M::Str, wide(16), near, off, 8);
            }
            i += 1;
            continue;
        }
        let words = if double { vec![(pair[0], pair_singles(first + i)[0]), (pair[1], pair_singles(first + i)[1])] } else { vec![(w.cached((first + i) & 31, load), (first + i) & 31)] };
        for (j, (host, single)) in words.into_iter().enumerate() {
            let (near, off) = match j {
                0 => (near, off),
                _ if w.at_home() => (near, off + 4),
                _ => {
                    emit!(out, "\tadd w22, {near}, #4");
                    (reg(22), 0)
                }
            };
            match (load, host) {
                (true, Some(host)) => reach(out, w, M::Ldr, Float { n: host, v: 's' }, near, off, 4),
                (false, Some(host)) => reach(out, w, M::Str, Float { n: host, v: 's' }, near, off, 4),
                (true, None) => {
                    reach(out, w, M::Ldr, reg(16), near, off, 4);
                    emit!(out, "\tstr w16, [x24, #{}]", 4 * single);
                }
                (false, None) => {
                    emit!(out, "\tldr w16, [x24, #{}]", 4 * single);
                    reach(out, w, M::Str, reg(16), near, off, 4);
                }
            }
        }
        i += 1;
    }
    if writeback {
        emit!(out, "\t{} w{rn}, w{rn}, #{offset}", if up { M::Add } else { M::Sub });
    }
    Some(true)
}

/// the singles a double is made of.
fn pair_singles(double: u32) -> [u32; 2] {
    [(double * 2) & 31, (double * 2 + 1) & 31]
}

/// bx and blx through a register: bx lr returns, any other bx jumps, and
/// blx calls whatever the host has there.
fn branch_exchange(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let rm = op & 0xF;
    if w.low && rm == 14 && (op >> 4) & 0xF != 0b0011 {
        direct::back(out, w, true);
        return Some(false);
    }
    if rm == 15 {
        guest(out, w, reg(22), a + 8);
    } else {
        emit!(out, "\tmov w22, w{rm}");
    }
    let next = if w.thumb { a + 6 | 1 } else { a + 4 };
    if w.low && (op >> 4) & 0xF == 0b0011 {
        direct::call(out, w, next, None);
        return Some(true);
    }
    if (op >> 4) & 0xF == 0b0011 && !w.relative {
        return call_cached(out, w, next);
    }
    if (op >> 4) & 0xF == 0b0011 {
        guest(out, w, reg(14), next);
        emit!(out, "\tpn_flush");
        emit!(out, "\tand w16, w22, #1");
        emit!(out, "\tstrb w16, [x19, #{THUMB}]");
        emit!(out, "\ttst w22, #1");
        emit!(out, "\tand w17, w22, #0xfffffffe");
        emit!(out, "\tand w16, w22, #0xfffffffc");
        emit!(out, "\tcsel w16, w17, w16, ne");
        emit!(out, "\tstr w16, [x19, #{R15}]");
        call_out(out, w, Callee::Lookup);
        returned(out, w, next);
        w.fill(out);
        return Some(true);
    }
    if rm == 14 {
        return_to(out, w);
    } else {
        jump_to(out, w, true);
    }
    Some(false)
}

/// blx to the address in w22 in the executable, whose code stays where it
/// is: the translated function there, if there is one, called the way
/// another calls it, its way in kept beside the call once found, anything
/// else through the host.
fn call_cached(out: &mut Out, w: &Writer, next: u32) -> Option<bool> {
    let (slow, over, back, other, done) = (w.local(), w.local(), w.local(), w.local(), w.local());
    let cache = Label::CallCache(w.entry, w.made.get());
    w.spill(out);
    guest(out, w, reg(14), next);
    other_mode(out, w, slow);
    emit!(out, "\tadrp x16, {cache}");
    emit!(out, "\tadd x16, x16, :lo12:{cache}");
    emit!(out, "\tldr w17, [x16]");
    emit!(out, "\tsub w17, w17, w22");
    emit!(out, "\tcbnz w17, {slow}");
    emit!(out, "\tldr x16, [x16, #8]");
    emit!(out, "\tadd w28, w28, #1");
    emit!(out, "\tsub w17, w28, #{}", DEPTH_LIMIT + 1);
    emit!(out, "{TEST_MARK}tbz w17, #31, {over}");
    emit!(out, "\tblr x16");
    w.stale.set(true);
    emit!(out, "\tcbz x26, {back}");
    emit!(out, "\tsub w28, w28, #1");
    guest(out, w, reg(17), next);
    emit!(out, "\tsub w16, w22, w17");
    emit!(out, "\tcbnz w16, {other}");
    let mut cold = out.like();
    // empty, an odd address no call here goes to
    cold.cache(cache);
    emit!(cold, "{over}:");
    emit!(cold, "\tsub w28, w28, #1");
    emit!(cold, "\tpn_flush");
    emit!(cold, "\tstr w22, [x19, #{R15}]");
    emit!(cold, "\tmov w16, #{EXIT_UNWIND}");
    emit!(cold, "\tstr w16, [x19, #{EXIT}]");
    emit!(cold, "\tb pn_leave_sub");
    emit!(cold, "{back}:");
    depth_back(&mut cold);
    returned(&mut cold, w, next);
    emit!(cold, "\tb {done}");
    emit!(cold, "{other}:");
    jump_to(&mut cold, w, false);
    // the host's, the way in found for next time
    emit!(cold, "{slow}:");
    emit!(cold, "\tpn_flush");
    emit!(cold, "\tadrp x0, {cache}");
    emit!(cold, "\tadd x0, x0, :lo12:{cache}");
    emit!(cold, "\tmov w1, w22");
    emit!(cold, "\tbl recomp_a64_find");
    emit!(cold, "\tand w16, w22, #1");
    emit!(cold, "\tstrb w16, [x19, #{THUMB}]");
    emit!(cold, "\ttst w22, #1");
    emit!(cold, "\tand w17, w22, #0xfffffffe");
    emit!(cold, "\tand w16, w22, #0xfffffffc");
    emit!(cold, "\tcsel w16, w17, w16, ne");
    emit!(cold, "\tstr w16, [x19, #{R15}]");
    call_out(&mut cold, w, Callee::Lookup);
    returned(&mut cold, w, next);
    emit!(cold, "\tb {done}");
    w.cold.borrow_mut().append(&cold);
    emit!(out, "{done}:");
    w.fill(out);
    Some(true)
}

/// mrs of the cpsr: the flags, q and ge over system mode.
fn mrs(out: &mut Out, op: u32) -> Option<bool> {
    let rd = (op >> 12) & 0xF;
    if rd == 15 {
        return None;
    }
    emit!(out, "\tmrs x16, nzcv");
    emit!(out, "\tand w16, w16, #0xf0000000");
    emit!(out, "\tldrb w17, [x19, #{Q}]");
    emit!(out, "\torr w16, w16, w17, lsl #27");
    emit!(out, "\tldrb w17, [x19, #{GE}]");
    emit!(out, "\tand w17, w17, #0xf");
    emit!(out, "\torr w16, w16, w17, lsl #16");
    emit!(out, "\torr w{rd}, w16, #0x1f");
    Some(true)
}

fn clz(out: &mut Out, op: u32) -> Option<bool> {
    let (rd, rm) = ((op >> 12) & 0xF, op & 0xF);
    if rd == 15 || rm == 15 {
        return None;
    }
    emit!(out, "\tclz w{rd}, w{rm}");
    Some(true)
}

/// smulxy, smulwy and smlalxy, those that leave q alone: a half of a
/// register its bottom or top sixteen bits, sign extended.
fn halfword_multiply(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let (rd, rn, rs, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, (op >> 8) & 0xF, op & 0xF);
    let (x, y) = (op & (1 << 5) != 0, op & (1 << 6) != 0);
    let kind = (op >> 21) & 3;
    if [rd, rs, rm].contains(&15) || kind == 0b10 && (rn == 15 || rn == rd) {
        return None;
    }
    let half = |out: &mut Out, to: Reg, from: u32, top: bool| {
        if top {
            emit!(out, "	asr {to}, w{from}, #16");
        } else {
            emit!(out, "	sxth {to}, w{from}");
        }
    };
    match kind {
        0b00 if w.low && rn != 15 => {
            half(out, reg(16), rm, x);
            half(out, reg(17), rs, y);
            emit!(out, "	sxtw x23, w{rn}");
            emit!(out, "	smaddl x16, w16, w17, x23");
            accumulated(out, w);
            emit!(out, "	mov w{rd}, w16");
        }
        0b01 if w.low && !x && rn != 15 => {
            half(out, reg(17), rs, y);
            emit!(out, "	smull x16, w{rm}, w17");
            emit!(out, "	asr x16, x16, #16");
            emit!(out, "	add x16, x16, w{rn}, sxtw");
            accumulated(out, w);
            emit!(out, "	mov w{rd}, w16");
        }
        0b11 => {
            half(out, reg(16), rm, x);
            half(out, reg(17), rs, y);
            emit!(out, "	mul w{rd}, w16, w17");
        }
        0b01 if x => {
            half(out, reg(17), rs, y);
            emit!(out, "	smull x16, w{rm}, w17");
            emit!(out, "	lsr x16, x16, #16");
            emit!(out, "	mov w{rd}, w16");
        }
        0b10 => {
            half(out, reg(16), rm, x);
            half(out, reg(17), rs, y);
            emit!(out, "	smull x16, w16, w17");
            emit!(out, "	orr x17, x{rn}, x{rd}, lsl #32");
            emit!(out, "	add x16, x16, x17");
            emit!(out, "	mov w{rn}, w16");
            emit!(out, "	lsr x{rd}, x16, #32");
        }
        _ => return None,
    }
    Some(true)
}

/// mul and mla, which set N and Z alone.
fn multiply(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let (rd, rn, rs, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, (op >> 8) & 0xF, op & 0xF);
    let accumulate = op & (1 << 21) != 0;
    if [rd, rs, rm].contains(&15) || accumulate && rn == 15 {
        return None;
    }
    if accumulate {
        emit!(out, "\tmadd w{rd}, w{rm}, w{rs}, w{rn}");
    } else {
        emit!(out, "\tmul w{rd}, w{rm}, w{rs}");
    }
    if op & (1 << 20) != 0 {
        logical_flags(out, w, reg(rd), Carry::Kept);
    }
    Some(true)
}

/// umull, umlal, smull, smlal and umaal, hi written last.
fn multiply_long(out: &mut Out, w: &Writer, op: u32) -> Option<bool> {
    let (hi, lo, rs, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, (op >> 8) & 0xF, op & 0xF);
    if [hi, lo, rs, rm].contains(&15) {
        return None;
    }
    let kind = (op >> 21) & 7;
    // the guest's registers are w, their top halves always clear
    match kind {
        0b010 => {
            emit!(out, "\tumaddl x16, w{rm}, w{rs}, x{lo}");
            emit!(out, "\tadd x16, x16, x{hi}");
        }
        0b100 => emit!(out, "\tumull x16, w{rm}, w{rs}"),
        0b110 => emit!(out, "\tsmull x16, w{rm}, w{rs}"),
        _ => {
            emit!(out, "\torr x23, x{lo}, x{hi}, lsl #32");
            let op = if kind == 0b101 { M::Umaddl } else { M::Smaddl };
            emit!(out, "\t{op} x16, w{rm}, w{rs}, x23");
        }
    }
    emit!(out, "\tlsr x17, x16, #32");
    emit!(out, "\tmov w{lo}, w16");
    emit!(out, "\tmov w{hi}, w17");
    if kind != 0b010 && op & (1 << 20) != 0 {
        logical_flags(out, w, wide(16), Carry::Kept);
    }
    Some(true)
}

/// where the shifter's carry comes from, for the logical ops that set flags.
enum Carry {
    Kept,
    Constant(u32),
    /// in bit 0 of w17.
    Register,
}

/// the second operand into w16, and when carry the shifter's carry out.
fn shifter_operand(out: &mut Out, w: &Writer, a: u32, op: u32, carry: bool) -> Option<Carry> {
    if op & (1 << 25) != 0 {
        let rotate = ((op >> 8) & 0xF) * 2;
        let value = (op & 0xFF).rotate_right(rotate);
        constant(out, w, reg(16), value);
        return Some(if rotate == 0 { Carry::Kept } else { Carry::Constant(value >> 31) });
    }
    if op & (1 << 4) != 0 {
        return register_shift(out, w, op, carry);
    }
    let rm = op & 0xF;
    let kind = (op >> 5) & 3;
    let amount = (op >> 7) & 0x1F;
    if rm == 15 && w.relative {
        // in a module only as it is, the shift at run time not worth it
        if kind != 0 || amount != 0 {
            return None;
        }
        guest(out, w, reg(16), a + 8);
        return Some(Carry::Kept);
    }
    if rm == 15 {
        // the address the pipeline gives r15, shifted here
        let m = a + 8;
        let (value, carry_out) = match (kind, amount) {
            (0, 0) => (m, None),
            (0, n) => (m << n, Some((m >> (32 - n)) & 1)),
            (1, 0) => (0, Some(m >> 31)),
            (1, n) => (m >> n, Some((m >> (n - 1)) & 1)),
            (2, 0) => (((m as i32) >> 31) as u32, Some(m >> 31)),
            (2, n) => (((m as i32) >> n) as u32, Some((m >> (n - 1)) & 1)),
            (_, 0) => return None,
            (_, n) => (m.rotate_right(n), Some((m >> (n - 1)) & 1)),
        };
        constant(out, w, reg(16), value);
        return Some(match carry_out {
            None => Carry::Kept,
            Some(bit) => Carry::Constant(bit),
        });
    }
    let m = reg(rm);
    let bit = |out: &mut Out, at: u32| {
        if carry {
            emit!(out, "\tubfx w17, {m}, #{at}, #1");
        }
    };
    match (kind, amount) {
        (0, 0) => {
            emit!(out, "\tmov w16, {m}");
            return Some(Carry::Kept);
        }
        (0, n) => {
            bit(out, 32 - n);
            emit!(out, "\tlsl w16, {m}, #{n}");
        }
        (1, 0) => {
            bit(out, 31);
            emit!(out, "\tmov w16, wzr");
        }
        (1, n) => {
            bit(out, n - 1);
            emit!(out, "\tlsr w16, {m}, #{n}");
        }
        (2, 0) => {
            bit(out, 31);
            emit!(out, "\tasr w16, {m}, #31");
        }
        (2, n) => {
            bit(out, n - 1);
            emit!(out, "\tasr w16, {m}, #{n}");
        }
        // ror 0 is rrx, the carry in at the top
        (_, 0) => {
            bit(out, 0);
            emit!(out, "\tcset w16, hs");
            emit!(out, "\textr w16, w16, {m}, #1");
        }
        (_, n) => {
            bit(out, n - 1);
            emit!(out, "\tror w16, {m}, #{n}");
        }
    }
    Some(Carry::Register)
}

/// a shift by the bottom byte of a register, as shift_lsl and the others in
/// recomp.h: none keeps the value and the carry, 32 and past shift it all out,
/// ror goes round. picked by branches, which leave NZCV as it is.
fn register_shift(out: &mut Out, w: &Writer, op: u32, carry: bool) -> Option<Carry> {
    let (rm, rs, kind) = (op & 0xF, (op >> 8) & 0xF, (op >> 5) & 3);
    if rm == 15 || rs == 15 {
        return None;
    }
    let m = reg(rm);
    let (small, big, done) = (w.local(), w.local(), w.local());
    if carry {
        emit!(out, "\tcset w17, hs");
    }
    emit!(out, "\tand w15, w{rs}, #0xff");
    emit!(out, "\tmov w16, {m}");
    emit!(out, "\tcbz w15, {done}");
    if kind == 3 {
        emit!(out, "\tand w15, w15, #31");
        emit!(out, "\tcbnz w15, {small}");
        if carry {
            emit!(out, "\tlsr w17, {m}, #31");
        }
        emit!(out, "\tb {done}");
        emit!(out, "{small}:");
        emit!(out, "\tror w16, {m}, w15");
        if carry {
            emit!(out, "\tsub w22, w15, #1");
            emit!(out, "\tlsr w17, {m}, w22");
            emit!(out, "\tand w17, w17, #1");
        }
    } else {
        emit!(out, "\tsub w22, w15, #32");
        emit!(out, "\ttbz w22, #31, {big}");
        let shift = [M::Lsl, M::Lsr, M::Asr][kind as usize];
        emit!(out, "\t{shift} w16, {m}, w15");
        if carry {
            if kind == 0 {
                emit!(out, "\tmov w22, #32");
                emit!(out, "\tsub w22, w22, w15");
            } else {
                emit!(out, "\tsub w22, w15, #1");
            }
            emit!(out, "\tlsr w17, {m}, w22");
            emit!(out, "\tand w17, w17, #1");
        }
        emit!(out, "\tb {done}");
        // 32 and past, w22 how far past
        emit!(out, "{big}:");
        match kind {
            0 | 1 => {
                emit!(out, "\tmov w16, wzr");
                if carry {
                    if kind == 0 {
                        emit!(out, "\tand w17, {m}, #1");
                    } else {
                        emit!(out, "\tlsr w17, {m}, #31");
                    }
                    emit!(out, "\tcbz w22, {done}");
                    emit!(out, "\tmov w17, wzr");
                }
            }
            _ => {
                emit!(out, "\tasr w16, {m}, #31");
                if carry {
                    emit!(out, "\tlsr w17, {m}, #31");
                }
            }
        }
    }
    emit!(out, "{done}:");
    Some(Carry::Register)
}

/// N and Z from the result in register, C from carry and V as it was, as
/// the logical ops set them, the last two only when something reads them.
fn logical_flags(out: &mut Out, w: &Writer, register: Reg, carry: Carry) {
    if w.unread.get() {
        emit!(out, "\ttst {register}, {register}");
        return;
    }
    emit!(out, "\tmrs x23, nzcv");
    match carry {
        Carry::Kept => emit!(out, "\tand w23, w23, #0x30000000"),
        Carry::Constant(bit) => {
            emit!(out, "\tand w23, w23, #0x10000000");
            if bit != 0 {
                emit!(out, "\torr w23, w23, #0x20000000");
            }
        }
        Carry::Register => {
            emit!(out, "\tand w23, w23, #0x10000000");
            emit!(out, "\torr w23, w23, w17, lsl #29");
        }
    }
    emit!(out, "\ttst {register}, {register}");
    emit!(out, "\tmrs x16, nzcv");
    emit!(out, "\torr w23, w23, w16");
    emit!(out, "\tmsr nzcv, x23");
}

/// whether AArch64's logical instructions take value as an immediate: a
/// repeated element that is a rotated run of ones, neither all nor none.
fn bitmask(value: u32) -> bool {
    if value == 0 || value == u32::MAX {
        return false;
    }
    let mut size = 32;
    while size > 2 && (value & ((1 << (size / 2)) - 1)) == (value >> (size / 2)) & ((1 << (size / 2)) - 1) {
        size /= 2;
    }
    let mask = if size == 32 { u32::MAX } else { (1 << size) - 1 };
    let element = (value & mask) as u64;
    (0..size).any(|r| {
        let rotated = ((element >> r) | (element << (size - r))) & mask as u64;
        rotated & (rotated + 1) == 0
    })
}

/// the second operand as AArch64 takes it straight, an immediate or a
/// register shifted by a constant, when the operation has such a form.
fn direct_operand(op: u32, opcode: u32) -> Option<Second> {
    let arithmetic = matches!(opcode, 2 | 4 | 10 | 11);
    let logical = matches!(opcode, 0 | 1 | 8 | 9 | 12);
    if op & (1 << 25) != 0 {
        let value = (op & 0xFF).rotate_right(((op >> 8) & 0xF) * 2);
        return match () {
            _ if arithmetic && value <= 4095 => Some(Second::Value(value)),
            _ if arithmetic && value & 0xFFF == 0 && value >> 12 <= 4095 => Some(Second::High(value >> 12)),
            _ if logical && bitmask(value) => Some(Second::Mask(value)),
            _ => None,
        };
    }
    let rm = op & 0xF;
    if op & (1 << 4) != 0 || rm == 15 {
        return None;
    }
    let m = reg(rm);
    let shifted = arithmetic || logical || opcode == 14;
    match ((op >> 5) & 3, (op >> 7) & 0x1F) {
        (0, 0) => Some(Second::Register(m)),
        (0, n) if shifted => Some(Second::Shifted(m, M::Lsl, n)),
        (1, n) if shifted && n > 0 => Some(Second::Shifted(m, M::Lsr, n)),
        (2, n) if shifted && n > 0 => Some(Second::Shifted(m, M::Asr, n)),
        (3, n) if (logical || opcode == 14) && n > 0 => Some(Second::Shifted(m, M::Ror, n)),
        _ => None,
    }
}

/// the shifter's carry for an operand direct_operand takes, into w17 when
/// it comes from the register.
fn direct_carry(out: &mut Out, op: u32) -> Carry {
    if op & (1 << 25) != 0 {
        let rotate = ((op >> 8) & 0xF) * 2;
        return if rotate == 0 { Carry::Kept } else { Carry::Constant((op & 0xFF).rotate_right(rotate) >> 31) };
    }
    let (rm, kind, amount) = (op & 0xF, (op >> 5) & 3, (op >> 7) & 0x1F);
    if amount == 0 {
        return Carry::Kept;
    }
    let at = if kind == 0 { 32 - amount } else { amount - 1 };
    emit!(out, "\tubfx w17, w{rm}, #{at}, #1");
    Carry::Register
}

/// mov and mvn of an operand AArch64 takes straight, into d.
fn direct_move(out: &mut Out, w: &Writer, op: u32, d: Reg, invert: bool) -> bool {
    if op & (1 << 25) != 0 {
        let value = (op & 0xFF).rotate_right(((op >> 8) & 0xF) * 2);
        constant(out, w, d, if invert { !value } else { value });
        return true;
    }
    let rm = op & 0xF;
    if op & (1 << 4) != 0 || rm == 15 {
        return false;
    }
    let m = reg(rm);
    let shift = match ((op >> 5) & 3, (op >> 7) & 0x1F) {
        (0, 0) => None,
        (0, n) => Some((M::Lsl, n)),
        (1, n) if n > 0 => Some((M::Lsr, n)),
        (2, n) if n > 0 => Some((M::Asr, n)),
        (3, n) if n > 0 => Some((M::Ror, n)),
        _ => return false,
    };
    match (shift, invert) {
        (None, false) => emit!(out, "\tmov {d}, {m}"),
        (None, true) => emit!(out, "\tmvn {d}, {m}"),
        (Some((kind, n)), false) => emit!(out, "\t{kind} {d}, {m}, #{n}"),
        (Some((kind, n)), true) => emit!(out, "\tmvn {d}, {m}, {kind} #{n}"),
    }
    true
}

fn data_processing(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let opcode = (op >> 21) & 0xF;
    let set_flags = op & (1 << 20) != 0;
    let rn = (op >> 16) & 0xF;
    let rd = (op >> 12) & 0xF;
    let compare = (8..=11).contains(&opcode);
    if set_flags && rd == 15 && !compare {
        return None;
    }
    let logical = matches!(opcode, 0 | 1 | 8 | 9 | 12..=15);
    // a shift by a register reads r15 further on, which the C has
    if op & (1 << 25) == 0 && op & (1 << 4) != 0 && rn == 15 && !matches!(opcode, 13 | 15) {
        return None;
    }
    let d = if compare || rd == 15 { reg(22) } else { reg(rd) };
    let direct = if matches!(opcode, 13 | 15) { None } else { direct_operand(op, opcode) };
    let unread = w.unread.get();
    let at_once = set_flags && unread && (matches!(opcode, 0 | 8 | 14) || opcode == 13 && op & 0x0200_0FF0 == 0 && op & 0xF != 15);
    // the carry from the register before the result can overwrite it
    let mut carry = Carry::Kept;
    let moved = matches!(opcode, 13 | 15) && !at_once && {
        let mark = out.mark();
        if set_flags && !unread {
            carry = direct_carry(out, op);
        }
        let done = direct_move(out, w, op, d, opcode == 15);
        if !done {
            out.truncate(mark);
        }
        done
    };
    let b = match direct {
        Some(operand) => {
            if set_flags && logical && !unread {
                carry = direct_carry(out, op);
            }
            operand
        }
        None if moved => Second::Value(0),
        None if at_once && opcode == 13 => Second::Register(reg(op & 0xF)),
        None => {
            carry = shifter_operand(out, w, a, op, set_flags && logical && !unread)?;
            Second::Register(reg(16))
        }
    };
    let first = if rn == 15 && !matches!(opcode, 13 | 15) {
        guest(out, w, reg(15), a + 8);
        reg(15)
    } else {
        reg(rn)
    };
    let s = if set_flags { "s" } else { "" };
    match opcode {
        0 if at_once => emit!(out, "\tands {d}, {first}, {b}"),
        8 if at_once => emit!(out, "\ttst {first}, {b}"),
        13 if at_once => emit!(out, "\tands {d}, {b}, {b}"),
        14 if at_once => emit!(out, "\tbics {d}, {first}, {b}"),
        0 | 8 => emit!(out, "\tand {d}, {first}, {b}"),
        1 | 9 => emit!(out, "\teor {d}, {first}, {b}"),
        2 => emit!(out, "\tsub{s} {d}, {first}, {b}"),
        3 => emit!(out, "\tsub{s} {d}, {b}, {first}"),
        4 => emit!(out, "\tadd{s} {d}, {first}, {b}"),
        5 => emit!(out, "\tadc{s} {d}, {first}, {b}"),
        6 => emit!(out, "\tsbc{s} {d}, {first}, {b}"),
        7 => emit!(out, "\tsbc{s} {d}, {b}, {first}"),
        10 => emit!(out, "\tcmp {first}, {b}"),
        11 => emit!(out, "\tcmn {first}, {b}"),
        12 => emit!(out, "\torr {d}, {first}, {b}"),
        _ if moved => {}
        13 => emit!(out, "\tmov {d}, {b}"),
        14 => emit!(out, "\tbic {d}, {first}, {b}"),
        _ => emit!(out, "\tmvn {d}, {b}"),
    }
    if set_flags && logical && !at_once {
        logical_flags(out, w, d, carry);
    }
    if compare || rd != 15 {
        return Some(true);
    }
    // mov pc, lr returns, any other write to pc jumps
    if w.thumb {
        emit!(out, "\torr w22, w22, #1");
    } else {
        emit!(out, "\tand w22, w22, #0xfffffffc");
    }
    if opcode == 13 && op & 0x0200_0FFF == 14 {
        return_to(out, w);
    } else {
        dispatch(out, w);
    }
    Some(false)
}

/// ldr, str, ldrb and strb.
fn single_transfer(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let rn = (op >> 16) & 0xF;
    let rd = (op >> 12) & 0xF;
    let pre = op & (1 << 24) != 0;
    let up = op & (1 << 23) != 0;
    let byte = op & (1 << 22) != 0;
    let load = op & (1 << 20) != 0;
    let writeback = !pre || op & (1 << 21) != 0;
    let register_offset = op & (1 << 25) != 0;
    if writeback && rn == 15 || register_offset && op & 0xF == 15 || w.low && (byte && rd == 15 || rn == 15 && !load) {
        return None;
    }
    // ldr pc, [sp], 4 is a pop, any other load of pc a jump
    let pop = rn == 13 && !pre && up && !register_offset && op & 0xFFF == 4;
    let sign = if up { M::Add } else { M::Sub };
    // a literal's address is known
    let literal = rn == 15 && !register_offset && pre;
    let beside = if up { (a + 8).wrapping_add(op & 0xFFF) } else { (a + 8).wrapping_sub(op & 0xFFF) };
    if w.steady.get() && literal && !writeback && load && !byte && !w.relative && rd != 15 && beside & 3 == 0 {
        if let Some(value) = w.program.text.read32(beside) {
            constant(out, w, reg(rd), value);
            return Some(true);
        }
    }
    let base = if literal {
        guest(out, w, reg(17), beside);
        reg(17)
    } else if rn == 15 {
        guest(out, w, reg(15), a + 8);
        reg(15)
    } else {
        reg(rn)
    };
    let into = if rd == 15 { reg(22) } else { reg(rd) };
    if w.at_home() && !register_offset {
        let offset = if up { (op & 0xFFF) as i32 } else { -((op & 0xFFF) as i32) };
        let operation = [M::Str, M::Ldr, M::Strb, M::Ldrb][(byte as usize) << 1 | load as usize];
        let size = if byte { 1 } else { 4 };
        if !writeback && (load || rd != 15) {
            reach(out, w, operation, into, base, if literal { 0 } else { offset }, size);
            return Some(!load || rd != 15 || loaded_pc(out, w, pop));
        }
        if writeback && rn != rd && (load || rd != 15) {
            reach_moving(out, operation, into, base, offset, pre);
            return Some(!load || rd != 15 || loaded_pc(out, w, pop));
        }
    }
    if w.at_home() && register_offset && pre && up && !writeback && rn != 15 && (load || rd != 15) {
        let (shift, amount) = ((op >> 5) & 3, (op >> 7) & 0x1F);
        let operation = [M::Str, M::Ldr, M::Strb, M::Ldrb][(byte as usize) << 1 | load as usize];
        match (shift, amount) {
            (0, 0) => emit!(out, "\t{operation} {into}, [x{rn}, w{}, sxtw]", op & 0xF),
            (0, 2) if !byte => emit!(out, "\t{operation} {into}, [x{rn}, w{}, sxtw #2]", op & 0xF),
            _ => {
                match shift {
                    0 => emit!(out, "\tlsl w17, w{}, #{amount}", op & 0xF),
                    1 if amount != 0 => emit!(out, "\tlsr w17, w{}, #{amount}", op & 0xF),
                    2 => emit!(out, "\tasr w17, w{}, #{}", op & 0xF, if amount == 0 { 31 } else { amount }),
                    3 if amount != 0 => emit!(out, "\tror w17, w{}, #{amount}", op & 0xF),
                    1 => emit!(out, "\tmov w17, wzr"),
                    _ => {
                        emit!(out, "\tcset w17, hs");
                        emit!(out, "\textr w17, w17, w{}, #1", op & 0xF);
                    }
                }
                emit!(out, "\t{operation} {into}, [x{rn}, w17, sxtw]");
            }
        }
        return Some(!load || rd != 15 || loaded_pc(out, w, false));
    }
    // no offset and no writeback, the base itself
    let plain = !register_offset && op & 0xFFF == 0 && !writeback;
    if register_offset {
        let m = reg(op & 0xF);
        match ((op >> 5) & 3, (op >> 7) & 0x1F) {
            (0, n) => emit!(out, "\t{sign} w17, {base}, {m}, lsl #{n}"),
            (1, 0) => emit!(out, "\tmov w17, {base}"),
            (1, n) => emit!(out, "\t{sign} w17, {base}, {m}, lsr #{n}"),
            (2, 0) => emit!(out, "\t{sign} w17, {base}, {m}, asr #31"),
            (2, n) => emit!(out, "\t{sign} w17, {base}, {m}, asr #{n}"),
            (_, 0) => {
                emit!(out, "\tcset w16, hs");
                emit!(out, "\textr w16, w16, {m}, #1");
                emit!(out, "\t{sign} w17, {base}, w16");
            }
            (_, n) => {
                emit!(out, "\tror w16, {m}, #{n}");
                emit!(out, "\t{sign} w17, {base}, w16");
            }
        }
    } else if !literal && !plain {
        emit!(out, "\t{sign} w17, {base}, #{}", op & 0xFFF);
    }
    let address = if pre && !plain { reg(17) } else { base };
    let suffix = if byte { "b" } else { "" };
    if load {
        // straight into rd, which a writeback of the same register gives way to
        reach(out, w, M::Ldr.with(suffix), into, address, 0, 4);
        if writeback && rn != rd {
            emit!(out, "\tmov w{rn}, w17");
        }
        if rd == 15 {
            return Some(loaded_pc(out, w, pop));
        }
    } else {
        // storing r15 stores the address plus 12
        let value = if rd == 15 {
            guest(out, w, reg(16), a + 12);
            reg(16)
        } else {
            reg(rd)
        };
        reach(out, w, M::Str.with(suffix), value, address, 0, 4);
        if writeback {
            emit!(out, "\tmov w{rn}, w17");
        }
    }
    Some(true)
}

fn loaded_pc(out: &mut Out, w: &Writer, pop: bool) -> bool {
    if pop {
        return_to(out, w);
    } else {
        jump_to(out, w, true);
    }
    false
}

/// ldrh, strh, ldrsb, ldrsh, ldrd and strd.
fn extra_transfer(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let rn = (op >> 16) & 0xF;
    let rd = (op >> 12) & 0xF;
    let pre = op & (1 << 24) != 0;
    let load = op & (1 << 20) != 0;
    let writeback = !pre || op & (1 << 21) != 0;
    let kind = (op >> 5) & 3;
    let pair = kind >= 2 && !load;
    if (writeback && rn == 15) || (load && rd == 15) || (pair && (rd & 1 != 0 || rd == 14)) || w.low && rn == 15 && !load && kind != 2 {
        return None;
    }
    let immediate = ((op >> 4) & 0xF0) | (op & 0xF);
    // ldrd and strd at an offset added to the base, no writeback, as copy
    // loops have them: one ldp or stp from the base's host address
    if pair && op & (1 << 22) != 0 && pre && !writeback && op & (1 << 23) != 0 && immediate.is_multiple_of(4) && immediate <= 252 {
        let base = if rn == 15 {
            guest(out, w, reg(15), a + 8);
            reg(15)
        } else {
            reg(rn)
        };
        let operation = if kind == 2 { M::Ldp } else { M::Stp };
        if w.at_home() {
            emit!(out, "	{operation} w{rd}, w{}, [x{}, #{immediate}]", rd + 1, base.n);
            return Some(true);
        }
        emit!(out, "	add x22, x{}, {base}, uxtw", w.view());
        emit!(out, "	{operation} w{rd}, w{}, [x22, #{immediate}]", rd + 1);
        return Some(true);
    }
    if w.at_home() && !pair && op & (1 << 22) != 0 && rn != 15 && rd != 15 && !(writeback && rn == rd) {
        let offset = if op & (1 << 23) != 0 { immediate as i32 } else { -(immediate as i32) };
        let operation = if load { [M::Ldrh, M::Ldrsb, M::Ldrsh][kind as usize - 1] } else { M::Strh };
        if writeback {
            reach_moving(out, operation, reg(rd), reg(rn), offset, pre);
        } else {
            reach(out, w, operation, reg(rd), reg(rn), offset, if kind == 2 { 1 } else { 2 });
        }
        return Some(true);
    }
    if w.at_home() && !pair && op & (1 << 22) == 0 && pre && !writeback && op & (1 << 23) != 0 && rn != 15 && rd != 15 && op & 0xF != 15 {
        let operation = if load { [M::Ldrh, M::Ldrsb, M::Ldrsh][kind as usize - 1] } else { M::Strh };
        emit!(out, "\t{operation} w{rd}, [x{rn}, w{}, sxtw]", op & 0xF);
        return Some(true);
    }
    let offset = if op & (1 << 22) != 0 {
        Second::Value(immediate)
    } else if op & 0xF == 15 {
        guest(out, w, reg(16), a + 8);
        Second::Register(reg(16))
    } else {
        Second::Register(reg(op & 0xF))
    };
    let base = if rn == 15 {
        guest(out, w, reg(15), a + 8);
        reg(15)
    } else {
        reg(rn)
    };
    let sign = if op & (1 << 23) != 0 { M::Add } else { M::Sub };
    emit!(out, "\t{sign} w17, {base}, {offset}");
    let address = if pre { reg(17) } else { base };
    let back = |out: &mut Out| {
        if writeback {
            emit!(out, "\tmov w{rn}, w17");
        }
    };
    match (kind, load) {
        (1, true) | (2, true) | (3, true) => {
            let read = [M::Ldrh, M::Ldrsb, M::Ldrsh][kind as usize - 1];
            // the loaded value wins over a writeback of the same register
            if writeback && rn == rd {
                reach(out, w, read, reg(16), address, 0, 1);
                back(out);
                emit!(out, "\tmov w{rd}, w16");
            } else {
                reach(out, w, read, reg(rd), address, 0, 1);
                back(out);
            }
        }
        (1, false) => {
            // a halfword of r15 stores the address plus 8
            let value = if rd == 15 {
                guest(out, w, reg(16), a + 8);
                reg(16)
            } else {
                reg(rd)
            };
            reach(out, w, M::Strh, value, address, 0, 1);
            back(out);
        }
        (2, false) => {
            let host = if w.at_home() { address.n } else { 22 };
            if !w.at_home() {
                emit!(out, "\tadd x22, x{}, {address}, uxtw", w.view());
            }
            // the loaded words win over a writeback of either register
            if writeback && (rn == rd || rn == rd + 1) {
                emit!(out, "\tldp w16, w23, [x{host}]");
                back(out);
                emit!(out, "\tmov w{rd}, w16");
                emit!(out, "\tmov w{}, w23", rd + 1);
            } else {
                emit!(out, "\tldp w{rd}, w{}, [x{host}]", rd + 1);
                back(out);
            }
        }
        _ => {
            let host = if w.at_home() { address.n } else { 22 };
            if !w.at_home() {
                emit!(out, "\tadd x22, x{}, {address}, uxtw", w.view());
            }
            emit!(out, "\tstp w{rd}, w{}, [x{host}]", rd + 1);
            back(out);
        }
    }
    Some(true)
}

fn block_transfer_low(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let (rn, list) = ((op >> 16) & 0xF, op & 0xFFFF);
    let (pre, up) = (op & (1 << 24) != 0, op & (1 << 23) != 0);
    let (writeback, load) = (op & (1 << 21) != 0, op & (1 << 20) != 0);
    let (span, within) = (list.count_ones() as i32 * 4, list & (1 << rn) != 0);
    let moved_by = if up { span } else { -span };
    let lowest = if up { 0 } else { -span } + if up == pre { 4 } else { 0 };
    let mut host = rn;
    if within && load {
        emit!(out, "\tmov w17, w{rn}");
        host = 17;
    } else if within && writeback {
        emit!(out, "\tadd w23, w{rn}, #{moved_by}");
    }
    let values: Vec<Reg> = (0..16)
        .filter(|i| list & (1 << i) != 0)
        .map(|register| match register {
            15 if load => reg(22),
            15 => {
                guest(out, w, reg(16), a + 12);
                reg(16)
            }
            _ if register == rn && writeback && !load && list & ((1 << rn) - 1) != 0 => reg(23),
            _ => reg(register),
        })
        .collect();
    let moves = writeback && !within;
    let first_moves = moves && lowest == if up { 0 } else { -span };
    for (i, pair) in values.chunks(2).enumerate() {
        let at = lowest + 8 * i as i32 - if first_moves && i > 0 { moved_by } else { 0 };
        let (one, two) = if load { (M::Ldr, M::Ldp) } else { (M::Str, M::Stp) };
        match (pair, first_moves && i == 0) {
            ([a, b], false) => emit!(out, "\t{two} {a}, {b}, [x{host}, #{at}]"),
            ([a], false) => emit!(out, "\t{one} {a}, [x{host}, #{at}]"),
            ([a, b], true) if up => emit!(out, "\t{two} {a}, {b}, [x{host}], #{moved_by}"),
            ([a], true) if up => emit!(out, "\t{one} {a}, [x{host}], #{moved_by}"),
            ([a, b], true) => emit!(out, "\t{two} {a}, {b}, [x{host}, #{moved_by}]!"),
            ([a], true) => emit!(out, "\t{one} {a}, [x{host}, #{moved_by}]!"),
            _ => unreachable!(),
        }
    }
    if moves && !first_moves {
        emit!(out, "\tadd w{rn}, w{rn}, #{moved_by}");
    } else if within && writeback && !load {
        emit!(out, "\tmov w{rn}, w23");
    }
    if load && list & (1 << 15) != 0 {
        if rn == 13 {
            return_to(out, w);
        } else {
            jump_to(out, w, false);
        }
        return Some(false);
    }
    Some(true)
}

/// ldm and stm, w17 walking up from the lowest address, w23 the base after.
fn block_transfer(out: &mut Out, w: &Writer, a: u32, op: u32) -> Option<bool> {
    let rn = (op >> 16) & 0xF;
    let pre = op & (1 << 24) != 0;
    let up = op & (1 << 23) != 0;
    let writeback = op & (1 << 21) != 0;
    let load = op & (1 << 20) != 0;
    let list = op & 0xFFFF;
    if op & (1 << 22) != 0 || list == 0 || rn == 15 {
        return None;
    }
    if w.at_home() {
        return block_transfer_low(out, w, a, op);
    }
    let span = list.count_ones() * 4;
    let base = reg(rn);
    let sign = if up { M::Add } else { M::Sub };
    // the words in pairs from the lowest one's host address: the same but
    // for a list running past the top of the guest's memory, which no code
    // does. a base not in the list takes its new value first, which a push
    // starts from
    let early = writeback && list & (1 << rn) == 0;
    if writeback && !early && !load {
        emit!(out, "\t{sign} w23, {base}, #{span}");
    }
    let lowest = match (up, pre) {
        (true, false) => 0,
        (true, true) => 4,
        (false, false) => -(span as i32 - 4),
        (false, true) => -(span as i32),
    };
    if early && !up && pre {
        emit!(out, "\tsub {base}, {base}, #{span}");
        emit!(out, "\tadd x17, x{}, {base}, uxtw", w.view());
    } else {
        match lowest {
            0 => emit!(out, "\tadd x17, x{}, {base}, uxtw", w.view()),
            1.. => {
                emit!(out, "\tadd w17, {base}, #{lowest}");
                emit!(out, "\tadd x17, x{}, w17, uxtw", w.view());
            }
            _ => {
                emit!(out, "\tsub w17, {base}, #{}", -lowest);
                emit!(out, "\tadd x17, x{}, w17, uxtw", w.view());
            }
        }
        if early {
            emit!(out, "\t{sign} {base}, {base}, #{span}");
        }
    }
    let registers: Vec<u32> = (0..16).filter(|i| list & (1 << i) != 0).collect();
    if load {
        let loaded: Vec<u32> = registers.iter().copied().filter(|&register| register != 15).collect();
        for (i, pair) in loaded.chunks(2).enumerate() {
            match pair {
                [a, b] => emit!(out, "\tldp w{a}, w{b}, [x17, #{}]", 8 * i),
                [a] => emit!(out, "\tldr w{a}, [x17, #{}]", 8 * i),
                _ => unreachable!(),
            }
        }
        if list & (1 << 15) != 0 {
            emit!(out, "\tldr w22, [x17, #{}]", 4 * loaded.len());
            if rn == 13 {
                return_to(out, w);
            } else {
                jump_to(out, w, false);
            }
            return Some(false);
        }
    } else {
        let values: Vec<Reg> = registers
            .iter()
            .map(|&register| {
                if register == 15 {
                    guest(out, w, reg(16), a + 12);
                    reg(16)
                } else if register == rn && writeback && list & ((1 << rn) - 1) != 0 {
                    // the base when it is not the lowest register stores its new value
                    reg(23)
                } else {
                    reg(register)
                }
            })
            .collect();
        for (i, pair) in values.chunks(2).enumerate() {
            match pair {
                [a, b] => emit!(out, "\tstp {a}, {b}, [x17, #{}]", 8 * i),
                [a] => emit!(out, "\tstr {a}, [x17, #{}]", 8 * i),
                _ => unreachable!(),
            }
        }
        if writeback && !early {
            emit!(out, "\tmov w{rn}, w23");
        }
    }
    Some(true)
}

/// a function's blocks, each as its assembly or None for one the C runs,
/// with how many instructions it holds.
fn blocks(program: &Program, w: &Writer, function: &Function) -> Vec<(u32, usize, Option<Out>, bool)> {
    let instructions = &function.instructions;
    let mut blocks = Vec::new();
    let mut i = instructions.iter().position(|a| w.labels.contains(a)).unwrap_or(instructions.len());
    while i < instructions.len() {
        let start = instructions[i];
        let run = instructions[i + 1..].iter().take_while(|a| !w.labels.contains(a)).count() + 1;
        let text = block(program, w, &instructions[i..], run);
        blocks.push((start, run, text, w.vector.get()));
        i += run;
    }
    blocks
}

/// a block's assembly: written once to see which singles it uses, then
/// again with them kept in host registers when it works on no doubles and
/// they fit, read at its start and written back on every way out.
fn block(program: &Program, w: &Writer, instructions: &[u32], run: usize) -> Option<Out> {
    *w.cache.borrow_mut() = None;
    w.used.borrow_mut().clear();
    w.written.borrow_mut().clear();
    w.seen.borrow_mut().clear();
    w.first_written.borrow_mut().clear();
    w.so_far.borrow_mut().clear();
    w.doubles.set(false);
    // the cold code of a writing thrown away goes too
    let mark = w.cold.borrow().mark();
    let Some(plain) = block_text(program, w, instructions, run) else {
        w.cold.borrow_mut().truncate(mark);
        return None;
    };
    // the most used when they don't all fit, the rest left in memory, as
    // are those used once, reading and writing them back costing more
    let mut used: Vec<(u32, usize)> = w.used.borrow().iter().filter(|&(_, &uses)| uses > 1).map(|(&single, &uses)| (single, uses)).collect();
    if used.is_empty() || w.doubles.get() {
        return Some(plain);
    }
    used.sort_by_key(|&(single, uses)| (std::cmp::Reverse(uses), single));
    *w.cache.borrow_mut() = Some(used.iter().map(|&(single, _)| single).zip(CACHE).collect());
    w.cold.borrow_mut().truncate(mark);
    let cached = block_text(program, w, instructions, run);
    let mut text = plain.like();
    w.fill_but(&mut text, &w.first_written.borrow().clone());
    *w.cache.borrow_mut() = None;
    let Some(cached) = cached else {
        w.cold.borrow_mut().truncate(mark);
        return None;
    };
    text.append(&cached);
    Some(text)
}

fn block_text(program: &Program, w: &Writer, instructions: &[u32], run: usize) -> Option<Out> {
    let mut body = w.cold.borrow().like();
    w.vector.set(false);
    w.taken.set(false);
    let mut falls = false;
    w.under.set(None);
    for (j, &address) in instructions[..run].iter().enumerate() {
        w.at.set(address);
        let op = if w.thumb { 0 } else { program.text.read32(address).unwrap_or(0) };
        let (continues, next) = if w.thumb {
            narrow(&mut body, w, program, address)?
        } else {
            w.unread.set(w.low && sets_some_flags(op) && !reads_carry(program, address + 4));
            w.after.set(if j + 1 < run && op >> 28 == 14 { program.text.read32(address + 4).unwrap_or(0) } else { 0 });
            w.follows.set(if j + 1 < run { program.text.read32(address + 4).unwrap_or(NOTHING) } else { NOTHING });
            let continues = lower(&mut body, w, address, op)?;
            (continues, address + 4)
        };
        falls = continues && instructions.get(j + 1) == Some(&next);
        if !falls || j + 1 == run {
            close(&mut body, w);
        }
        if continues && !falls {
            if w.low {
                jump(&mut body, w, next);
            } else {
                guest(&mut body, w, reg(22), next);
                dispatch(&mut body, w);
            }
        }
    }
    // on into the next block, which reads its own
    if falls {
        w.spill(&mut body);
    }
    Some(body)
}

fn sets_some_flags(op: u32) -> bool {
    let multiply = op & 0x0F00_00F0 == 0x0000_0090;
    op & (1 << 20) != 0 && op >> 28 != 0xF && (multiply || op & 0x0C00_0000 == 0 && matches!(op >> 21 & 0xF, 0 | 1 | 8 | 9 | 12..=15))
}

fn reads_carry(program: &Program, address: u32) -> bool {
    const FAR: usize = 48;
    let (mut ways, mut seen) = (vec![address], Vec::new());
    while let Some(mut at) = ways.pop() {
        loop {
            if seen.contains(&at) {
                break;
            }
            let Some(op) = program.text.read32(at).filter(|_| seen.len() < FAR) else { return true };
            seen.push(at);
            let condition = op >> 28;
            if !matches!(condition, 0 | 1 | 4 | 5 | 14) {
                return true;
            }
            let always = condition == 14;
            match op >> 25 & 7 {
                0b101 => {
                    if !always {
                        ways.push(at + 4);
                    }
                    at = (at + 8).wrapping_add(sign_extend_24(op & 0x00FF_FFFF) << 2);
                    continue;
                }
                0b000 | 0b001 => {
                    let transfer = op >> 25 & 1 == 0 && op & 0x90 == 0x90;
                    let (opcode, sets) = (op >> 21 & 0xF, op & (1 << 20) != 0);
                    if !transfer {
                        if !sets && matches!(opcode, 8..=11) && op & 0x0FFF_0FF0 != 0x0320_0000 && op & 0x0FFF_0FF0 != 0x016F_0F10 && op & 0x0F90_0090 != 0x0100_0080 || op >> 12 & 0xF == 15 && !matches!(opcode, 8..=11) {
                            return true;
                        }
                        if matches!(opcode, 5..=7) || op & 0x0200_0FF0 == 0x60 {
                            return true;
                        }
                        if sets && always && matches!(opcode, 2..=4 | 10 | 11) {
                            break;
                        }
                    }
                }
                0b011 if op & 0xFF0 == 0x60 => return true,
                0b010 | 0b011 if op & (1 << 20) != 0 && op >> 12 & 0xF == 15 && (op >> 25 & 1 == 0 || op & 0x10 == 0) => return true,
                0b100 if op & (1 << 20) != 0 && op & (1 << 15) != 0 => return true,
                0b111 if op & (1 << 24) != 0 => return true,
                0b111 if op & 0x0FFF_FFFF == 0x0EF1_FA10 && always => break,
                _ => {}
            }
            at += 4;
        }
    }
    false
}

/// how many of the function's instructions are in blocks the translator
/// takes, none when its entry's block isn't one.
pub fn coverage(program: &Program, entry: u32, function: &Function, labels: &BTreeSet<u32>, functions: &BTreeMap<u32, String>, unit: u32) -> usize {
    if function.mode != Mode::Arm {
        return 0;
    }
    let w = Writer::new(program, function.mode, entry, labels, Callees::Named(functions), Label::Out, unit, Out::text());
    let blocks = blocks(program, &w, function);
    if !blocks.iter().any(|(start, _, text, _)| *start == entry && text.is_some()) {
        return 0;
    }
    blocks.iter().filter(|(_, _, text, _)| text.is_some()).map(|(_, run, ..)| run).sum()
}

/// what keeps the translator off each block it doesn't take: the kind of
/// its first instruction it can't, with how many instructions the block holds.
pub fn refusals(program: &Program, entry: u32, function: &Function, labels: &BTreeSet<u32>, functions: &BTreeMap<u32, String>, unit: u32) -> Vec<(&'static str, usize)> {
    if function.mode != Mode::Arm {
        return vec![("thumb", function.instructions.len())];
    }
    let w = Writer::new(program, function.mode, entry, labels, Callees::Named(functions), Label::Out, unit, Out::text());
    let instructions = &function.instructions;
    blocks(program, &w, function)
        .into_iter()
        .filter(|(_, _, text, _)| text.is_none())
        .map(|(start, run, ..)| {
            let at = instructions.iter().position(|&a| a == start).unwrap_or(0);
            let refused = instructions[at..at + run].iter().map(|&a| program.text.read32(a).unwrap_or(0)).find(|&op| lower(&mut Out::text(), &w, start, op).is_none());
            (refused.map_or("other", kind), run)
        })
        .collect()
}

/// the kind of an instruction, for saying what the translator lacks.
fn kind(op: u32) -> &'static str {
    if op >> 28 == 0xF {
        return "unconditional space";
    }
    match (op >> 25) & 7 {
        0b000 if op & 0x90 == 0x90 && (op >> 5) & 3 != 0 => "halfword, signed and double transfers",
        0b000 if op & 0x90 == 0x90 && op & (1 << 24) != 0 => "swap and exclusive",
        0b000 if op & 0x90 == 0x90 => "multiplies",
        0b000 if (op >> 23) & 3 == 0b10 && op & (1 << 20) == 0 => "status, bx, clz and the rest",
        0b000 if op & 0x10 != 0 => "shifts by a register",
        0b001 if (op >> 23) & 3 == 0b10 && op & (1 << 20) == 0 => "msr",
        0b000 | 0b001 => "data processing writing pc",
        0b010 | 0b011 if op & (1 << 25) != 0 && op & 0x10 != 0 => match ((op >> 23) & 3, (op >> 20) & 7, (op >> 5) & 7) {
            (0b00, ..) => "media: parallel adds and subtracts",
            (0b01, 0b000, 0b011) | (0b01, 0b100, 0b011) => "media: packed extends",
            (0b01, 0b000, 0b101) => "media: sel",
            (0b01, ..) => "media: saturating",
            (0b10, ..) => "media: dual multiplies",
            _ => "media: usad8 and the rest",
        },
        0b010 | 0b011 => "loads of pc and literal writebacks",
        0b100 => "ldm and stm",
        0b101 => "calls to unknown targets",
        0b110 => "vfp transfers",
        0b111 if op & (1 << 24) != 0 => "svc",
        _ => "vfp and coprocessor",
    }
}

/// whether the function is worth translating: ARM code whose entry the
/// translator takes, with half its instructions or more.
pub fn worth(program: &Program, entry: u32, function: &Function, labels: &BTreeSet<u32>, functions: &BTreeMap<u32, String>, unit: u32) -> bool {
    let translated = coverage(program, entry, function, labels, functions, unit);
    // short of the 1 MiB conditional branches reach to the stubs past the end
    translated > 0 && translated * 2 >= function.instructions.len() && function.instructions.len() <= 8_000
}

/// the function's assembly, entered at its entry as the C is, the C named
/// c_name running it from anywhere it doesn't take: the blocks it does take, by
/// their start, and whether it hands over to the C at a label of its own.
pub fn write(out: &mut Out, program: &Program, entry: u32, function: &Function, labels: &BTreeSet<u32>, functions: Callees, c_name: Label, unit: u32) -> (Vec<u32>, bool) {
    let w = Writer::new(program, function.mode, entry, labels, functions, c_name, unit, out.like());
    let name = Label::Name { u: unit, at: w.code(entry) };
    let begun = out.mark();
    let elsewhere = w.local();
    emit!(out, "\t.globl {name}");
    emit!(out, "\t.hidden {name}");
    emit!(out, "\t.type {name}, %function");
    emit!(out, "\t.p2align 4");
    let inner = Label::Inner { u: unit, at: w.code(entry) };
    if !w.relative {
        // the function's other ways in, for the host to take it out by, see
        // live.rs
        emit!(out, "\t.long {c_name} - .");
        emit!(out, "\t.long {inner} - .");
    }
    emit!(out, "{name}:");
    // in at the entry, anywhere else translated through the blocks' tree,
    // the rest the C's. a module's base, in w1 till then, goes in w27 once
    // the caller's is saved, the guest's registers free till then, w16 the
    // offset into it
    emit!(out, "\tldr w16, [x0, #{R15}]");
    emit!(out, "\tldrb w17, [x0, #{THUMB}]");
    if w.relative {
        let base = Label::Base(unit);
        emit!(out, "\tadrp x1, {base}");
        emit!(out, "\tldr w1, [x1, :lo12:{base}]");
        emit!(out, "\tsub w16, w16, w1");
    }
    constant(out, &w, reg(15), entry);
    emit!(out, "\tcmp w16, w15");
    emit!(out, "\tccmp w17, #{}, #0, eq", w.thumb as u32);
    emit!(out, "\tb.ne {elsewhere}");
    emit!(out, "\tpn_enter");
    if w.relative {
        emit!(out, "\tmov w27, w1");
    }
    emit!(out, "\tpn_reload");
    emit!(out, "\tb {}", w.block(entry));
    emit!(out, "\t.globl {inner}");
    emit!(out, "\t.hidden {inner}");
    emit!(out, "\t.type {inner}, %function");
    emit!(out, "{inner}:");
    emit!(out, "\tpn_enter_inner");
    emit!(out, "\tb {}", w.block(entry));
    // the way the code runs on falls through, what it seldom does in stubs
    // past the end
    let (mut body, mut stubs) = (out.like(), out.like());
    let mut translated = Vec::new();
    for (start, run, text, vector) in blocks(program, &w, function) {
        emit!(body, "{}:", w.block(start));
        match text {
            Some(text) => {
                translated.push(start);
                let out_of_budget = w.local();
                // a short vector is the C's
                if vector {
                    let short = w.local();
                    emit!(body, "\tldr w16, [x25]");
                    emit!(body, "\tand w16, w16, #0x{FPSCR_LEN:x}");
                    emit!(body, "\tcbnz w16, {short}");
                    emit!(stubs, "{short}:");
                    fallback(&mut stubs, &w, start, c_name);
                }
                if run < 4096 {
                    emit!(body, "\tsub w21, w21, #{run}");
                } else {
                    constant(&mut body, &w, reg(16), run as u32);
                    emit!(body, "\tsub w21, w21, w16");
                }
                emit!(body, "{TEST_MARK}tbnz w21, #31, {out_of_budget}");
                body.append(&text);
                emit!(stubs, "{out_of_budget}:");
                guest(&mut stubs, &w, reg(22), start);
                constant(&mut stubs, &w, reg(23), run as u32);
                emit!(stubs, "\tb pn_budget_sub");
            }
            None => fallback(&mut body, &w, start, c_name),
        }
    }
    // past the last instruction is wherever it goes on to, then what the
    // code seldom does
    let mut tail = stubs;
    tail.append(&w.cold.borrow());
    emit!(tail, "{elsewhere}:");
    let c = w.local();
    if translated.iter().any(|&start| start != entry) {
        let back = w.local();
        thumb_or_not(&mut tail, &w, c);
        emit!(tail, "\tpn_enter");
        if w.relative {
            emit!(tail, "\tmov w27, w1");
        }
        emit!(tail, "\tbl {}", w.stub(4));
        emit!(tail, "\tcbz x15, {back}");
        emit!(tail, "\tpn_reload");
        emit!(tail, "\tbr x15");
        emit!(tail, "{back}:");
        emit!(tail, "\tmov x0, x19");
        emit!(tail, "\tpn_leave");
    }
    emit!(tail, "{c}:");
    emit!(tail, "\tb {c_name}");
    let shared = w.shared.get();
    if shared[0] {
        emit!(tail, "{}:", w.stub(0));
        emit!(tail, "\tb pn_leave_sub");
    }
    if shared[1] {
        // on at r15 as the context has it: in a block of this function
        // straight, the registers read again
        let c = w.local();
        emit!(tail, "{}:", w.stub(1));
        emit!(tail, "\tldrb w17, [x19, #{THUMB}]");
        thumb_or_not(&mut tail, &w, c);
        emit!(tail, "\tldr w16, [x19, #{R15}]");
        if w.relative {
            emit!(tail, "\tsub w16, w16, w27");
        }
        emit!(tail, "\tbl {}", w.stub(4));
        emit!(tail, "\tcbz x15, {c}");
        emit!(tail, "\tpn_reload");
        emit!(tail, "\tbr x15");
        emit!(tail, "{c}:");
        emit!(tail, "\tmov x0, x19");
        emit!(tail, "\tpn_leave");
        emit!(tail, "\tb {c_name}");
    }
    if shared[2] {
        emit!(tail, "{}:", w.stub(2));
        emit!(tail, "\tsub w16, w16, #1");
        emit!(tail, "\tstr w16, [x19, #{DEPTH}]");
        emit!(tail, "\tmov w16, #{EXIT_UNWIND}");
        emit!(tail, "\tstr w16, [x19, #{EXIT}]");
        emit!(tail, "\tb pn_leave_sub");
    }
    if shared[3] {
        emit!(tail, "{}:", w.stub(3));
        depth_back(&mut tail);
        emit!(tail, "\tb pn_leave_sub");
    }
    // the others may have used it
    if w.shared.get()[4] {
        emit!(tail, "{}:", w.stub(4));
        tree(&mut tail, &w, &translated);
        for &start in &translated {
            emit!(tail, "{}:", Label::Hit(w.entry, start));
            emit!(tail, "\tadr x15, {}", w.block(start));
            emit!(tail, "\tret");
        }
    }
    // tbz and tbnz reach 32 KiB: past that, round a b
    let near = body.weight() + tail.weight() < NEAR;
    let (body, tail) = match (body, tail) {
        (Out::Text(body), Out::Text(tail)) => (body, tail),
        (body, tail) => {
            out.append(&body);
            out.append(&tail);
            out.settle(begun, near);
            return (translated, w.needs_c.get());
        }
    };
    tests_led(out, &w, body.lines().chain(tail.lines()), near);
    out.line(format_args!("\t.size {name}, .-{name}\n"));
    (translated, w.needs_c.get())
}

fn tests_led<'a>(out: &mut Out, w: &Writer, lines: impl Iterator<Item = &'a str>, near: bool) {
    for line in lines {
        match line.strip_prefix(TEST_MARK) {
            Some(test) if near => out.line(format_args!("\t{test}")),
            Some(test) => {
                let (op, rest) = test.split_once(' ').expect("a test and its operands");
                let (operands, label) = rest.rsplit_once(", ").expect("a label");
                let on = w.local();
                out.line(format_args!("\t{} {operands}, {on}\n\tb {label}\n{on}:", if op == "tbz" { "tbnz" } else { "tbz" }));
            }
            None => out.line(format_args!("{line}")),
        }
    }
}

fn thumb_or_not(out: &mut Out, w: &Writer, label: Label) {
    if w.thumb {
        emit!(out, "\tcbz w17, {label}");
    } else {
        emit!(out, "\tcbnz w17, {label}");
    }
}

/// a search for the block at the guest address in w16 among starts, in
/// order, w17 scratch, the block's address in x15 or 0 as it returns.
fn tree(out: &mut Out, w: &Writer, starts: &[u32]) {
    let hit = |start: u32| Label::Hit(w.entry, start);
    if starts.len() <= 3 {
        for &start in starts {
            constant(out, w, reg(17), start);
            emit!(out, "\tcmp w16, w17");
            emit!(out, "\tb.eq {}", hit(start));
        }
        emit!(out, "\tmov x15, #0");
        emit!(out, "\tret");
        return;
    }
    let middle = starts.len() / 2;
    let higher = w.local();
    constant(out, w, reg(17), starts[middle]);
    emit!(out, "\tcmp w16, w17");
    emit!(out, "\tb.eq {}", hit(starts[middle]));
    emit!(out, "\tb.hi {higher}");
    tree(out, w, &starts[..middle]);
    emit!(out, "{higher}:");
    tree(out, w, &starts[middle + 1..]);
}

/// what write marks a tbz or tbnz with, for a branch it picks once it knows
/// how far its label is.
const TEST_MARK: &str = "#test ";
/// instructions tbz reaches past, with room to spare.
const NEAR: usize = 7000;
/// about how many instructions assembly holds, the macros counted as their
/// longest.
pub(super) fn instructions(text: &str) -> usize {
    text.lines()
        .filter(|line| (line.starts_with('\t') && !line.starts_with("\t.")) || line.starts_with(TEST_MARK))
        .map(|line| if line.starts_with("\tpn_") { 10 } else { 1 })
        .sum()
}

#[cfg(test)]
#[cfg_attr(not(all(feature = "verify", target_os = "linux", target_arch = "aarch64")), allow(dead_code))]
pub(crate) mod tests {
    use super::*;
    use crate::codegen::{generate_with, Unit};
    use crate::discover::{self, Source};
    use crate::image::Segment;
    use std::process::Command;

    const BASE: u32 = 0x0010_0000;
    const CALLEE: u32 = BASE + 0x800;
    /// a Thumb function: adds r0, 1, then bx lr.
    const THUMB_CALLEE: u32 = BASE + 0xC00;
    /// where the harness loads a module, and where a module's copy of a
    /// program starts in it.
    const MODULE_BASE: u32 = 0x0DA5_C000;
    const MODULE_OFFSET: u32 = 0xFA0;

    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }

        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }

        fn condition(&mut self) -> u32 {
            if self.below(4) == 0 { self.below(14) } else { 14 }
        }

    }

    fn data_processing(r: &mut Random) -> u32 {
        let opcode = r.below(16);
        // the compares without s are other instructions
        let s = if (8..=11).contains(&opcode) { 1 } else { r.below(2) };
        let rn = if r.below(16) == 0 { 15 } else { r.below(15) };
        let rd = r.below(11);
        let operand = match r.below(32) {
            0..=15 => 1 << 25 | r.below(16) << 8 | r.below(256),
            16..=27 => {
                let rm = if r.below(16) == 0 { 15 } else { r.below(15) };
                r.below(32) << 7 | r.below(4) << 5 | rm
            }
            // shifts by a register
            _ => r.below(15) << 8 | r.below(4) << 5 | 1 << 4 | r.below(15),
        };
        r.condition() << 28 | opcode << 21 | s << 20 | rn << 16 | rd << 12 | operand
    }

    /// data processing shifting by a register whose value is small, an odd
    /// one the harness starts near 32, setting the flags most of the time.
    fn register_shifted(r: &mut Random) -> u32 {
        let opcode = [0, 1, 8, 9, 12, 13, 14, 15, 2, 4][r.below(10) as usize];
        let s = if (8..=11).contains(&opcode) || r.below(4) != 0 { 1 } else { 0 };
        let rs = 1 + 2 * r.below(5);
        r.condition() << 28 | opcode << 21 | s << 20 | r.below(11) << 16 | r.below(11) << 12 | rs << 8 | r.below(4) << 5 | 1 << 4 | r.below(11)
    }

    fn transfer(r: &mut Random) -> u32 {
        let pre = r.below(2);
        let writeback = if pre == 1 { r.below(2) } else { 0 };
        let rn = 12 + r.below(2);
        let offset = if r.below(2) == 0 { r.below(64) } else { 1 << 25 | r.below(4) << 7 | r.below(4) << 5 | 11 };
        r.condition() << 28 | 1 << 26 | pre << 24 | r.below(2) << 23 | r.below(2) << 22 | writeback << 21 | r.below(2) << 20 | rn << 16 | r.below(11) << 12 | offset
    }

    fn extra(r: &mut Random) -> u32 {
        let pre = r.below(2);
        let writeback = if pre == 1 { r.below(2) } else { 0 };
        let load = r.below(2);
        let kind = 1 + r.below(3);
        // ldrd and strd want an even register below r14
        let rd = if kind >= 2 && load == 0 { 2 * r.below(5) } else { r.below(11) };
        let offset = if r.below(2) == 0 { 1 << 22 | (r.below(16) << 8) | r.below(16) } else { 11 };
        r.condition() << 28 | pre << 24 | r.below(2) << 23 | writeback << 21 | load << 20 | (12 + r.below(2)) << 16 | rd << 12 | 1 << 7 | kind << 5 | 1 << 4 | offset
    }

    fn multiple(r: &mut Random) -> u32 {
        let load = r.below(2);
        let rn = 12 + r.below(2);
        // loads stay off the bases, so that the addresses stay near
        let mut list = r.below(0x800) | if r.below(4) == 0 { 1 << 14 } else { 0 };
        if load == 0 && r.below(3) == 0 {
            list |= 1 << rn;
        }
        if list == 0 {
            list = 1;
        }
        r.condition() << 28 | 0b100 << 25 | r.below(2) << 24 | r.below(2) << 23 | r.below(2) << 21 | load << 20 | rn << 16 | list
    }

    /// the media instructions the translator takes, and some it doesn't.
    fn media(r: &mut Random) -> u32 {
        let (rd, rm) = (r.below(11) << 12, r.below(11));
        let rn = if r.below(3) == 0 { 15 } else { r.below(11) };
        let cond = r.condition() << 28;
        let form = |op1: u32, op2: u32, middle: u32| cond | 0b011 << 25 | op1 << 20 | rn << 16 | rd | middle << 7 | op2 << 5 | 1 << 4 | rm;
        // rm r10 or r11 in the dual multiplies and usad8, where vfp's
        // coprocessor number would be
        let rm_ten = (10 + r.below(2)) << 1;
        match r.below(15) {
            12 => form([0b10000, 0b10100][r.below(2) as usize], r.below(4), rm_ten),
            13 => form(0b10101, [0, 1, 6, 7][r.below(4) as usize], rm_ten),
            14 => form(0b11000, 0, rm_ten),
            0..=2 => {
                let op1 = [0b01010, 0b01011, 0b01110, 0b01111][r.below(4) as usize];
                form(op1, 0b011, r.below(4) << 3)
            }
            8..=10 => {
                let op1 = [1, 2, 3, 5, 6, 7][r.below(6) as usize];
                form(op1, [0, 1, 2, 3, 4, 7][r.below(6) as usize], 0x1E)
            }
            11 => form(0b01000, 0b101, 0x1E),
            3 => form(0b01000, 2 * r.below(4), r.below(32)),
            4 => form([0b01011, 0b01111][r.below(2) as usize], [0b001, 0b101][r.below(2) as usize], 0x1E),
            5 => form([0b01000, 0b01100][r.below(2) as usize], 0b011, r.below(4) << 3),
            6 => form(0b01010, 2 * r.below(4), r.below(32)),
            _ => {
                if r.below(4) == 0 {
                    form(0b01000, 0b101, 0x1E)
                } else {
                    let op1 = [1, 2, 3, 5, 6, 7][r.below(6) as usize];
                    form(op1, [0, 1, 2, 3, 4, 7][r.below(6) as usize], 0x1E)
                }
            }
        }
    }

    /// VFP instructions of every kind the translator takes, and vmsr, which
    /// it doesn't and which can turn short vectors on.
    /// doubles in quarters: how often it works on doubles, none in some
    /// programs so that their blocks keep singles in registers.
    fn vfp(r: &mut Random, doubles: u32) -> u32 {
        let coprocessor = 10 + (r.below(4) < doubles) as u32;
        let cond = r.condition() << 28;
        let (d, n, m) = (r.below(2) << 22, r.below(2) << 7, r.below(2) << 5);
        let (vd, vn, vm) = (r.below(16) << 12, r.below(16) << 16, r.below(16));
        let core = r.below(11) << 12;
        match r.below(12) {
            0..=4 => {
                let operation = r.below(9);
                let (p, qr, negate) = if operation == 8 { (1, 0, 0) } else { (0, operation >> 1, operation & 1) };
                cond | 0b1110 << 24 | p << 23 | d | qr << 20 | vn | vd | coprocessor << 8 | n | negate << 6 | m | vm
            }
            5 | 6 => {
                let (kind, top) = [(0b0000, 2), (0b0001, 2), (0b0100, 2), (0b0101, 2), (0b0111, 1), (0b1000, 2), (0b1100, 1), (0b1101, 1)][r.below(8) as usize];
                let top = if top == 1 { 1 << 7 } else { r.below(2) << 7 };
                cond | 0b1110_1011 << 20 | d | kind << 16 | vd | coprocessor << 8 | top | 1 << 6 | m | vm
            }
            7 => cond | 0b1101 << 24 | r.below(2) << 23 | d | r.below(2) << 20 | (12 + r.below(2)) << 16 | vd | coprocessor << 8 | r.below(8),
            8 => {
                let (pre, up, writeback) = if r.below(2) == 0 { (0, 1, r.below(2)) } else { (1, 0, 1) };
                let count = if coprocessor == 11 { 2 * (1 + r.below(3)) } else { 1 + r.below(6) };
                cond | 0b110 << 25 | pre << 24 | up << 23 | d | writeback << 21 | r.below(2) << 20 | (12 + r.below(2)) << 16 | vd | coprocessor << 8 | count
            }
            9 => cond | 0x0E00_0A10 | r.below(2) << 20 | vn | core | n,
            10 => match r.below(4) {
                0 => cond | 0x0EF1_FA10,
                1 => cond | 0x0EF1_0A10 | core,
                2 => cond | 0x0C40_0A10 | (coprocessor - 10) << 8 | r.below(2) << 20 | r.below(11) << 16 | core | m | vm,
                _ => cond | 0x0EE1_0A10 | 10 << 12,
            },
            _ => cond | 0x0E1D_0F70 | core,
        }
    }

    /// a function of random instructions at BASE calling one at CALLEE and
    /// a Thumb one at THUMB_CALLEE.
    pub(crate) fn program(seed: u64) -> Vec<u32> {
        let mut r = Random(seed * 0x9E37_79B9 + 1);
        let count = 8 + r.below(40) as usize;
        let doubles = r.below(3);
        let mut main: Vec<u32> = Vec::with_capacity(count + 4);
        // r10 at the callee, plus one for Thumb
        let at_callee = [0xE3A0_A601, 0xE28A_AB02];
        let at_thumb = [0xE3A0_A601, 0xE28A_AB03, 0xE38A_A001];
        // a third of the program from one kind, so that the rare ones get
        // dense somewhere: data processing, transfers, extra transfers,
        // ldm and stm, multiplies, calls, clz and mrs, branches
        let focus = r.below(11) as usize;
        let (from, span) = [(0, 25), (40, 13), (53, 6), (59, 6), (80, 4), (86, 4), (84, 2), (65, 6), (30, 10), (25, 5), (100, 1)][focus];
        while main.len() < count {
            let i = main.len();
            let a = BASE + 4 * i as u32;
            let branch = |r: &mut Random, to: usize, link: bool| {
                let target = BASE + 4 * to as u32;
                let offset = (target.wrapping_sub(a + 8) >> 2) & 0x00FF_FFFF;
                r.condition() << 28 | 0b101 << 25 | (link as u32) << 24 | offset
            };
            let offset_to = |target: u32| (target.wrapping_sub(a + 8) >> 2) & 0x00FF_FFFF;
            // mostly what the translator takes, now and then what the C
            // runs, an svc, swp
            let roll = if r.below(10) < 3 { from + r.below(span) } else { r.below(100) };
            match roll {
                0..=24 | 93..=99 => main.push(data_processing(&mut r)),
                100 => main.push(register_shifted(&mut r)),
                25..=29 => main.push(media(&mut r)),
                30..=39 => main.push(vfp(&mut r, doubles)),
                40..=52 => main.push(transfer(&mut r)),
                53..=58 => main.push(extra(&mut r)),
                59..=64 => main.push(multiple(&mut r)),
                65..=70 => {
                    let to = i + 1 + r.below((count - i) as u32) as usize;
                    main.push(branch(&mut r, to, false));
                }
                71 | 72 => {
                    let to = r.below(i as u32 + 1) as usize;
                    main.push(branch(&mut r, to, false));
                }
                73..=75 => main.push(r.condition() << 28 | 0x0B00_0000 | offset_to(CALLEE)),
                // a tail call
                76 => main.push(r.condition() << 28 | 0x0A00_0000 | offset_to(CALLEE)),
                77 | 78 => main.push(r.condition() << 28 | 0x012F_FF1E),
                79 => main.push(0xE1A0_F00E),
                80 | 81 => main.push(r.condition() << 28 | r.below(2) << 21 | r.below(2) << 20 | r.below(11) << 16 | r.below(11) << 12 | r.below(11) << 8 | 0x90 | r.below(11)),
                82 | 83 => {
                    let kind = [0b010, 0b100, 0b101, 0b110, 0b111][r.below(5) as usize];
                    let s = if kind == 0b010 { 0 } else { r.below(2) };
                    main.push(r.condition() << 28 | kind << 21 | s << 20 | r.below(11) << 16 | r.below(11) << 12 | r.below(11) << 8 | 0x90 | r.below(11));
                }
                84 => main.push(r.condition() << 28 | 0x016F_0F10 | r.below(11) << 12 | r.below(11)),
                85 => main.push(r.condition() << 28 | 0x010F_0000 | r.below(11) << 12),
                86 => {
                    main.extend(at_callee);
                    main.push(r.condition() << 28 | 0x012F_FF3A);
                }
                87 => {
                    main.extend(at_thumb);
                    main.push(r.condition() << 28 | 0x012F_FF1A);
                }
                88 => main.push(0xFA00_0000 | offset_to(THUMB_CALLEE)),
                89 => main.push(0xEB00_0000 | offset_to(0x0020_0000)),
                90 => main.push(0xEF00_0000 | r.below(0x100)),
                91 => main.push(0xE100_0090 | r.below(11) << 16 | r.below(11) << 12 | r.below(11)),
                _ => main.push(0xF57F_F05F),
            }
        }
        main.push(0xE12F_FF1E);
        let mut words = main;
        words.resize(((CALLEE - BASE) / 4) as usize, 0xE1A0_0000);
        // its VFP clobbering what a caller keeps in host registers
        for _ in 0..1 + r.below(6) {
            words.push(if r.below(3) == 0 { vfp(&mut r, doubles) } else { data_processing(&mut r) & !(0xF << 12) | r.below(4) << 12 });
        }
        // now and then back to the instruction after the next, not the next
        if r.below(4) == 0 {
            words.push(0xE28E_E004);
        }
        words.push(0xE12F_FF1E);
        words.resize(((THUMB_CALLEE - BASE) / 4) as usize, 0xE1A0_0000);
        words.push(0x4770_3001);
        words
    }

    pub(crate) fn takes(op: u32) -> bool {
        let program = Program { text: Segment { base: BASE, bytes: [op, 0xE12F_FF1E].iter().flat_map(|word| word.to_le_bytes()).collect() }, seeds: Vec::new(), slots: None , far: false};
        let labels = BTreeSet::from([BASE]);
        let w = Writer::new(&program, Mode::Arm, BASE, &labels, Callees::Pieces, Label::Out, 0, Out::code_of(false));
        lower(&mut Out::code_of(false), &w, BASE, op).is_some()
    }

    pub(crate) fn takes_narrow(op: u16) -> bool {
        let program = Program { text: Segment { base: BASE, bytes: [op, 0x4770].iter().flat_map(|half| half.to_le_bytes()).collect() }, seeds: Vec::new(), slots: None , far: false};
        let labels = BTreeSet::from([BASE]);
        let w = Writer::new(&program, Mode::Thumb, BASE, &labels, Callees::Pieces, Label::Out, 0, Out::code_of(false));
        narrow(&mut Out::code_of(false), &w, &program, BASE).is_some()
    }

    pub(crate) fn form_narrow(op: u16) -> u16 {
        op & match op >> 11 {
            0b00011 | 0b01010 | 0b01011 => 0xFE00,
            0b01000 if op & 0x400 == 0 => 0xFFC0,
            0b01000 => 0xFF80,
            0b10110 | 0b10111 if op & 0xF00 == 0 => 0xFF80,
            0b10110 | 0b10111 if op & 0x600 == 0x400 => 0xFF00,
            0b10110 | 0b10111 => 0xFFC0,
            0b11010 | 0b11011 => 0xFF00,
            _ => 0xF800,
        }
    }

    pub(crate) fn form(op: u32) -> (u32, u32) {
        if op >> 28 == 15 {
            return (0xF000 | if op >> 25 & 7 == 5 { 0xA0 } else { op >> 20 & 0xFF }, 0);
        }
        let row = (op >> 16 & 0xFF0) | (op >> 4 & 15);
        let field = |at: u32| op >> at & 15;
        let is = |yes: bool, bit: u32| (yes as u32) << bit;
        let (unshifted, pc_base, pc_there) = (is(op >> 7 & 31 == 0, 0), is(field(16) == 15, 1), is(field(12) == 15, 2));
        let shifted_by_constant = op & 0x10 == 0;
        match op >> 25 & 7 {
            0 if op & 0x90 == 0x90 => (row, if op & 0x60 != 0 { pc_base } else { 0 }),
            0 if op >> 23 & 3 == 2 && op & 1 << 20 == 0 => (row, 0),
            0 | 1 if pc_there != 0 && !(8..12).contains(&(op >> 21 & 15)) => (row & 0xFE0 | if op & 1 << 25 != 0 { 0 } else { row & 1 }, 4),
            0 if shifted_by_constant && pc_base != 0 => (row & 0xFE0, 2),
            0 if shifted_by_constant => (row, unshifted),
            0 => (row, 0),
            1 => (row & if pc_base != 0 { 0xFE0 } else { 0xFF0 }, pc_base),
            2 | 3 if op & 0x0200_0010 != 0x0200_0010 && pc_there != 0 && op & 1 << 20 != 0 => (row & if op & 1 << 24 != 0 { 0xFA0 } else { 0xF80 }, 4 | pc_base),
            2 => (row & 0xFF0, pc_base | pc_there),
            3 if shifted_by_constant && pc_there | pc_base != 0 => (row & 0xFF0, pc_there | pc_base),
            3 if shifted_by_constant => (row, unshifted),
            3 => match op >> 20 & 0x1F {
                0b01010 | 0b01011 | 0b01110 | 0b01111 if op & 0x20 == 0 => (row & 0xFF7, op >> 16 & 15 | unshifted << 4),
                0b01010 | 0b01110 if op & 0xF0 == 0x30 => (row, field(16)),
                0b10000..=0b11111 => (row, pc_there),
                _ => (row, pc_base),
            },
            4 => {
                let list = op & 0xFFFF;
                let own = list >> field(16) & 1 != 0;
                (row & 0xFF0, is(list >> 15 != 0, 0) | is(own, 1) | is(own && op & 1 << 20 == 0 && list & ((1 << field(16)) - 1) == 0, 2) | is(list.count_ones() == 1, 3) | is(field(16) == 13, 4))
            }
            6 if op >> 21 & 0x7F == 0b110_0010 => (row & 0xFF0, field(8) << 4),
            6 if op & 1 << 24 != 0 && op & 1 << 21 == 0 => (row & 0xFF0, field(8) << 4 | pc_base),
            6 => (row & 0xFF0, field(8) << 4 | pc_base | is(op & 0xFF > 2, 2)),
            7 if op & 1 << 24 != 0 => (0xF00, 0),
            7 if op & 0x10 == 0 => (row, field(8) << 4 | if op >> 20 & 0b1011 == 0b1011 { field(16) } else { 0 }),
            7 if field(8) == 15 => (row, field(16) << 4 | field(0) | 0x100),
            7 => (row, field(8) << 4 | pc_there),
            _ => (row & 0xF00, 0),
        }
    }

    pub(crate) fn forms_taken() -> BTreeMap<(u32, u32), u32> {
        let mut r = Random(0x2545_F491_4F6C_DD1D);
        let mut taken = BTreeMap::new();
        let mut look = |op: u32| {
            let form = form(op);
            if !taken.contains_key(&form) && takes(op) {
                taken.insert(form, op);
            }
        };
        for row in 0..0x1000u32 {
            for turn in 0..if row >> 9 == 3 { 1500 } else { 300 } {
                let mut op = 14 << 28 | (row & 0xFF0) << 16 | (row & 15) << 4 | r.next() & 0xF_FF0F;
                op |= [0, 0xF_0000, 0xF000, 0][turn % 4];
                op = if turn % 5 == 0 { op & !0xF80 } else { op };
                look(op);
            }
        }
        for field in 0..1u32 << 15 {
            look(0xEE00_0F10 | (field & 15) << 20 | (field >> 4 & 15) << 16 | field >> 8 & 15 | (field >> 12) << 5);
        }
        for op in 0..1u32 << 16 {
            look(0xF << 28 | (op >> 4) << 16 | 0xF000 | (op & 15) << 4 | 15);
        }
        taken
    }

    const NEAR_BY: [u32; 4] = [0xE3A0_C302, 0xE38C_C902, 0xE3A0_B040, 0xE24D_DC01];

    fn swept(pass: u64) -> Vec<(u32, Vec<u32>)> {
        let mut r = Random((pass + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut made = Vec::new();
        for row in 0..0x1000u32 {
            let turns = match row >> 9 {
                3 if row & 1 != 0 => 4,
                4 => 4,
                7 if row & 0x1B5 == 0x0B4 => 16,
                _ => 1,
            };
            made.extend((0..turns).filter_map(|turn| of_row(&mut r, row, (turns * pass + turn) as u32)));
        }
        made.extend([0xF57F_F01F, 0xF5DC_F008, 0xF7DC_F00B, 0xF55C_F010, 0xF75C_F00B]);
        made.extend((0..0x80).map(|way| 0xEE07_0F10 | (way & 7) << 5 | way >> 3));
        made.into_iter().filter(|&op| takes(op)).map(|op| {
            let exclusive = op & 0x0F90_00F0 == 0x0180_0090;
            let load = exclusive.then_some(op & 0xFFFF_0000 | 1 << 20 | 0xF9F | if op >> 21 & 3 == 1 { 0x8000 } else { 0x9000 });
            let words = NEAR_BY.into_iter().chain(load.filter(|_| r.below(3) != 0)).chain([op]).collect();
            (op, words)
        }).collect()
    }

    fn behind_flags(at: usize, op: u32) -> Vec<u32> {
        let op = if op >> 28 == 14 { op & 0x0FFF_FFFF | (at as u32 % 15) << 28 } else { op };
        NEAR_BY.into_iter().chain([0xE3A0_2102, 0xE172_0002, 0xE013_3004, op]).collect()
    }

    pub(crate) fn tried() -> Vec<(u32, Vec<u32>)> {
        const PASSES: u64 = 8;
        let mut tried: Vec<_> = (0..PASSES).flat_map(swept).collect();
        let flags: Vec<_> = tried.iter().enumerate().map(|(at, &(op, _))| (op, behind_flags(at, op))).collect();
        let pairs: Vec<_> = tried.iter().filter(|(op, _)| op & 0x0FBE_0E50 == 0x0EB4_0A40).map(|&(op, _)| (op, NEAR_BY.into_iter().chain([op, 0xEEF1_FA10, op, 0xEEF1_FA10]).collect())).collect();
        assert!(pairs.len() > 20);
        tried.extend(flags);
        tried.extend(pairs);
        tried.extend([
            (0xEA00_0000, vec![0xEA00_0000, 0xE280_0001]),
            (0xEB00_0000, vec![0xE1A0_400E, 0xEB00_0000, 0xE12F_FF14, 0xE280_0001]),
            (0xE12F_FF35, vec![0xE1A0_400E, 0xE28F_5004, 0xE12F_FF35, 0xE12F_FF14, 0xE280_0001]),
            (0xFA00_0000, vec![0xE1A0_400E, 0xFA00_0000, 0xE12F_FF14, 0x4770_3001]),
            (0xE12F_FF14, vec![0xE1A0_400E, 0xE12F_FF14]),
        ]);
        tried
    }

    fn of_row(r: &mut Random, row: u32, turn: u32) -> Option<u32> {
        let op = 14 << 28 | (row & 0xFF0) << 16 | (row & 15) << 4;
        let (low, base) = (|r: &mut Random| r.below(11), 12 + r.below(2));
        let (d, n, s, m) = (low(r), low(r), low(r), low(r));
        let shift = if turn % 2 == 0 { 0 } else { (1 + r.below(15)) << 8 | r.below(2) << 7 };
        let from_pc = turn % 4 == 3;
        let own_shift = |op: u32| if op & 0x10 == 0 { op | shift & 0xF00 | op & 0x80 } else { op | s << 8 };
        let load = op & 1 << 20 != 0;
        Some(match op >> 25 & 7 {
            0 if op & 0x90 == 0x90 && op & 0x60 != 0 => {
                let pair = op & 0x40 != 0 && !load;
                let back = op & 1 << 24 == 0 || op & 1 << 21 != 0;
                let base = if !back && from_pc && (load || row & 15 == 13) { 15 } else { base };
                op | base << 16 | if pair { d / 2 * 2 % 10 } else { d } << 12 | if op & 1 << 22 != 0 { r.below(4) << 8 | r.below(16) } else { 11 }
            }
            0 if op & 0x0F80_00F0 == 0x0180_0090 => {
                let two = op >> 21 & 3 == 1;
                if load { op | base << 16 | if two { d / 2 * 2 % 10 } else { d } << 12 | 0xF9F } else { op | base << 16 | (d % 5) << 12 | 0xF90 | (5 + m % 5) & if two { !1 } else { !0 } | if two { 6 } else { 0 } }
            }
            0 if op & 0x90 == 0x90 => op | d << 16 | if n == d { (n + 1) % 11 } else { n } << 12 | s << 8 | m,
            0 if op >> 23 & 3 == 2 && !load => match row & 15 {
                0 if op & 1 << 21 == 0 => op | 0xF_0000 | d << 12,
                1 if op >> 21 & 3 == 3 => op | 0xF_0F00 | d << 12 | m,
                5 | 8 | 10 | 12 | 14 => op | d << 16 | if n == d { (n + 1) % 11 } else { n } << 12 | s << 8 | m,
                _ => return None,
            },
            0 => own_shift(op | if from_pc && op & 0x10 == 0 { 15 } else { n } << 16 | d << 12 | m),
            1 if op >> 23 & 3 == 2 && !load => op & 0xFFF0_0000 | 0xF000,
            1 => op | if from_pc { 15 } else { n } << 16 | d << 12 | r.below(16) << 8 | m,
            2 => {
                let still = op & 1 << 24 != 0 && op & 1 << 21 == 0;
                op & 0xFFF0_0000 | if still && from_pc && load { 15 } else { base } << 16 | if !load && from_pc && op & 1 << 22 == 0 { 15 } else { d } << 12 | r.below(128)
            }
            3 if op & 0x10 == 0 => {
                let still = op & 1 << 24 != 0 && op & 1 << 21 == 0;
                op | if still && from_pc && load { 15 } else { base } << 16 | if !load && from_pc { 15 } else { d } << 12 | shift & 0xF00 | op & 0x80 | 11
            }
            3 => {
                let kind = op >> 20 & 0x1F;
                let wide = matches!(kind, 0b01010 | 0b01011 | 0b01110 | 0b01111) && op & 0x20 == 0 || matches!(kind, 0b01010 | 0b01110) && op & 0xF0 == 0x30;
                let first = if wide { turn % 16 } else if turn % 2 == 1 { 15 } else { n };
                let second = if kind & 0x10 != 0 && turn % 2 == 1 { 15 } else { d };
                let filled = if kind & 0x10 != 0 { s << 8 } else if wide && op & 0x20 == 0 { if turn / 16 % 2 == 0 { 0 } else { (1 + r.below(15)) << 8 } } else { r.below(4) << 10 | shift & 0x300 };
                let halves = kind == 0b10100;
                let second = if halves { d } else { second };
                let own = if halves && n == d { (d + 1) % 11 } else if halves || d != second { n } else { d };
                op | if kind & 0x10 != 0 { own } else { first } << 16 | second << 12 | filled | m
            }
            4 => {
                let any = r.below(0x800) | 1 << r.below(11);
                let base = 12 + turn / 8 % 2;
                let own = 1 << base;
                let list = match turn % 8 {
                    0 => 1 << r.below(11),
                    1 => any | own,
                    2 if load => own,
                    2 => own | [0, 0x4000][turn as usize / 16 % 2],
                    3 if !load => any | 0x8000,
                    4 if !load => any | own | 0x8000,
                    5 if !load => own | 0x8000,
                    6 if !load => 0x8000,
                    _ => any | 1 << r.below(11) | 1,
                };
                op & 0xFFF0_0000 | base << 16 | list
            }
            6 if op >> 21 & 0x7F == 0b110_0010 => op & 0xFFF0_0000 | n << 16 | if d == n { (d + 1) % 11 } else { d } << 12 | (10 + r.below(2)) << 8 | 0x10 | r.below(2) << 5 | r.below(15),
            6 => {
                let still = op & 1 << 21 == 0;
                let double = turn % 2;
                let count = (1 + r.below(2) + turn / 2 % 2 * 2).min(3) << double;
                op & 0xFFF0_0000 | if still && load && turn / 4 % 2 == 1 { 15 } else { base } << 16 | r.below(8) << 12 | (10 + double) << 8 | count
            }
            7 if op & 1 << 24 != 0 => return None,
            7 if row & 0x1B5 == 0x0B4 => op | turn % 16 << 16 | r.below(16) << 12 | (10 + turn / 16 % 2) << 8 | r.below(16),
            7 if op & 0x10 == 0 => op | r.below(16) << 16 | r.below(16) << 12 | (10 + r.below(2)) << 8 | r.below(16),
            7 => match if op & 1 << 23 == 0 { 3 } else { r.below(3) } {
                0 => [0xEE1D_0F70 | d << 12, 0xEE07_0FBA | d << 12, 0xEE07_0F9A | d << 12][r.below(3) as usize],
                1 => 0xEE07_0F10 | d << 12 | r.below(8) << 5 | r.below(16),
                2 => [0xEEF1_FA10, 0xEEF1_0A10 | d << 12][r.below(2) as usize],
                _ if turn % 2 == 0 => op & 0xFFF0_0000 | r.below(16) << 16 | d << 12 | 0xA10 | op & 0x80,
                _ => op & 0xFFF0_0000 | r.below(16) << 16 | d << 12 | 0xB10,
            },
            _ => return None,
        })
    }

    pub(crate) fn landings() -> Vec<(u32, Vec<u32>)> {
        let mut made = Vec::new();
        let data = [(0, 9, 7), (1, 9, 8), (2, 9, 8), (3, 8, 9), (4, 9, 8), (5, 9, 8), (6, 9, 8), (7, 8, 9), (12, 9, 8), (13, 0, 9), (14, 9, 8), (15, 0, 6)];
        for (opcode, n, m) in data {
            made.extend([m, m | 8 << 8 | 1 << 4].map(|operand| 0xE000_F000 | opcode << 21 | n << 16 | operand));
        }
        for (opcode, n) in [(0, 7), (1, 8), (3, 8), (4, 8), (5, 8), (7, 8), (12, 8), (13, 0)] {
            made.push(0xE200_F941 | opcode << 21 | n << 16);
        }
        made.extend([2, 6, 14].map(|opcode| 0xE200_F000 | opcode << 21 | 9 << 16));
        made.push(0xE3E0_F00F);
        for way in 0..16u32 {
            let (pre, up, back) = (way >> 3, way >> 2 & 1, way >> 1 & 1);
            let bits = pre << 24 | up << 23;
            for base in [12u32, 13] {
                let own = base << 16;
                made.extend([0xE410_F004 | bits | (back & pre) << 21 | own, 0xE610_F008 | bits | (back & pre) << 21 | own]);
                made.extend([0x8001, 0x8000, 0x8001 | 1 << base, 0x8000 | 1 << base].map(|list| 0xE810_0000 | bits | back << 21 | own | list));
            }
        }
        made.extend([0xE51F_F004, 0xE59F_F000, 0xE71F_F108, 0xE79F_F108]);
        let lands = |op: u32| {
            let carry = if op >> 26 & 3 == 0 && matches!(op >> 21 & 15, 6 | 7) { 0xE158_0008 } else { 0xE178_0008 };
            let mut words = vec![0xE3A0_9941, 0xE3A0_8000, 0xE3E0_7000, 0xE1E0_6009, 0xE3A0_C302, 0xE38C_C902, 0xE24D_DC01];
            words.extend([0xE58C_9000, 0xE58C_9004, 0xE58C_9008, 0xE58C_900C, 0xE50C_9004, 0xE50C_9008, 0xE58D_9000, 0xE58D_9004, 0xE58D_9008, 0xE58D_900C, 0xE50D_9004, 0xE50D_9008]);
            words.extend([carry, op]);
            words.extend(if op >> 16 & 15 == 15 && op >> 26 & 3 == 1 { [0x10_4000, 0x10_4000] } else { [0xE3A0_00BA, 0xE12F_FF1E] });
            words.resize(0x1000, 0xE1A0_0000);
            words.extend([0xE280_0002, 0xE12F_FF1E]);
            words
        };
        made.into_iter().filter(|&op| takes(op)).map(|op| (op, lands(op))).collect()
    }

    fn tool(name: &str) -> bool {
        Command::new(name).arg("--version").output().is_ok_and(|output| output.status.success())
    }

    /// the files built with the harness for qemu, its digests per trial.
    fn run(dir: &std::path::Path, files: &[(String, String)], trials: u32, entry: u32) -> String {
        std::fs::create_dir_all(dir).unwrap();
        let mut sources = vec![dir.join("harness.c")];
        std::fs::write(&sources[0], include_str!("a64_harness.c")).unwrap();
        for (name, contents) in files {
            std::fs::write(dir.join(name), contents).unwrap();
            if name.ends_with(".c") || name.ends_with(".S") {
                sources.push(dir.join(name));
            }
        }
        let binary = dir.join("run");
        let built = Command::new("aarch64-linux-gnu-gcc")
            .args(["-O2", "-ffp-contract=off", "-fno-math-errno", "-w", "-fno-stack-protector", "-DRECOMP_FASTMEM", "-static", "-I"])
            .arg(dir)
            .args(&sources)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let ran = Command::new("qemu-aarch64-static").arg(&binary).arg(trials.to_string()).arg(format!("{entry:x}")).output().unwrap();
        assert!(ran.status.success(), "{}: {}", dir.display(), String::from_utf8_lossy(&ran.stderr));
        String::from_utf8(ran.stdout).unwrap()
    }

    /// mov rd, #value, value one an ARM immediate can hold.
    fn move_immediate(rd: u32, value: u32) -> u32 {
        let rotate = (0..16).find(|&rotate| value.rotate_left(2 * rotate) < 256).expect("an immediate");
        0xE3A0_0000 | rd << 12 | rotate << 8 | value.rotate_left(2 * rotate)
    }

    fn alike(seed: u64, words: &[u32]) {
        let program = Program {
            text: Segment { base: BASE, bytes: words.iter().flat_map(|w| w.to_le_bytes()).collect() },
            seeds: vec![(BASE, Source::Entry)],
            slots: None, far: false,
        };
        let analysis = discover::analyze(&program);
        let units = [Unit { module: None, program: &program, analysis: &analysis }];
        // tests at once with the same seed each a folder of their own
        static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let run_number = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("a64-fixed-{}-{seed}-{run_number}", std::process::id()));
        let hybrid = generate_with(&units, &[], true);
        assert!(hybrid.iter().any(|(name, text)| name.ends_with(".S") && text.contains("a_00100000:")), "the program isn't translated");
        let expected = run(&root.join("c"), &generate_with(&units, &[], false), 60, BASE);
        let got = run(&root.join("a64"), &hybrid, 60, BASE);
        assert_eq!(expected, got, "files in {}", root.display());
        if std::env::var_os("A64_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// the dual multiplies and usad8 with rm r10 or r11, where vfp would
    /// read its coprocessor number, in a block of their own between two the
    /// translator takes
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn dual_multiplies_with_rm_r10_or_r11_are_not_taken_for_vfp() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(7, &[
            // mov r3, #1; mov r4, #2; mov r5, #3; mov r6, #4; mov r10, #5; mov r11, #7; b next
            0xE3A0_3001, 0xE3A0_4002, 0xE3A0_5003, 0xE3A0_6004, 0xE3A0_A005, 0xE3A0_B007, 0xEAFF_FFFF,
            // smmul r0, r1, r10; smlad r0, r1, r10, r2; usad8 r0, r1, r11; b next
            0xE750_FA11, 0xE700_2A11, 0xE780_FB11, 0xEAFF_FFFF,
            // add r7, r3, r4; bx lr
            0xE083_7004, 0xE12F_FF1E,
        ]);
    }

    /// every shift by a register through the amounts where they change how
    /// they go, the value, flags and carry stored for each.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn shifts_by_a_register_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        let mut words = Vec::new();
        for kind in 0..4 {
            for amount in [0, 1, 7, 31, 32, 33, 63, 64, 255, 256, 288] {
                words.push(move_immediate(1, amount));
                // movs r2, r0, kind r1; mrs r4, cpsr; add r5, r3, r0, kind r1
                words.extend([0xE1B0_2110 | kind << 5, 0xE10F_4000, 0xE083_5110 | kind << 5]);
                // str r2, [r12], 4; str r4, [r12], 4; str r5, [r12], 4
                words.extend([0xE48C_2004, 0xE48C_4004, 0xE48C_5004]);
            }
        }
        words.push(0xE12F_FF1E);
        alike(0, &words);
    }

    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn tail_jumps_through_a_register_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        // main calls jumper with r3 at one function or another, which adds
        // one and jumps through r3, and local, which jumps through r3 to a
        // label of its own; b and c add and return, called straight once
        // so the analysis knows them
        enum Word {
            Plain(u32),
            Call(&'static str),
            Address(&'static str),
        }
        use Word::*;
        let mut main = vec![Plain(0xE92D_4010), Plain(0xE3A0_0000), Call("b"), Call("c")];
        for target in ["b", "c", "local", "b", "b", "c", "local", "c", "b", "c"] {
            if target == "local" {
                main.push(Call("local"));
            } else {
                main.extend([Address(target), Call("jumper")]);
            }
            main.push(Plain(0xE48C_0004));
        }
        main.push(Plain(0xE8BD_8010));
        let functions: [(&str, Vec<Word>); 5] = [
            ("main", main),
            ("jumper", vec![Plain(0xE280_0001), Plain(0xE12F_FF13)]),
            ("b", vec![Plain(0xE280_000A), Plain(0xE12F_FF1E)]),
            ("c", vec![Plain(0xE280_0064), Plain(0xE12F_FF1E)]),
            // add r3, pc, #4; bx r3; add r0, r0, #7, skipped; add r0, r0, #3; bx lr
            ("local", vec![Plain(0xE28F_3004), Plain(0xE12F_FF13), Plain(0xE280_0007), Plain(0xE280_0003), Plain(0xE12F_FF1E)]),
        ];
        let mut at = BTreeMap::new();
        let mut next = 0u32;
        for (name, body) in &functions {
            at.insert(*name, next);
            next += body.len() as u32;
        }
        let mut words = Vec::new();
        for (_, body) in &functions {
            for word in body {
                let here = words.len() as u32;
                words.push(match word {
                    Plain(op) => *op,
                    Call(name) => 0xEB00_0000 | (at[name].wrapping_sub(here + 2) & 0x00FF_FFFF),
                    // add r3, pc, #bytes
                    Address(name) => {
                        let bytes = (at[name] - here - 2) * 4;
                        assert!(bytes < 256);
                        0xE28F_3000 | bytes
                    }
                });
            }
        }
        alike(0, &words);
    }

    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn halfword_multiplies_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        // a register set a byte at a time, mov then three orrs
        let load = |rd: u32, value: u32| (0..4u32).map(move |k| (if k == 0 { 0xE3A0_0000 } else { 0xE380_0000 | rd << 16 }) | rd << 12 | ((16 - 4 * k) % 16) << 8 | (value >> (8 * k)) & 0xFF);
        let mut words = Vec::new();
        for (a, b, lo, hi) in [(0x7FFF_8000u32, 0x8000_7FFFu32, 0xFFFF_FFF0u32, 0x7FFF_FFFFu32), (0xFFFF_FFFF, 0x0001_0001, 0, 0), (0x1234_5678, 0x9ABC_DEF0, 0x8000_0000, 0xFFFF_FFFF), (0, 0x8000_8000, 5, 1)] {
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                words.extend(load(0, a).chain(load(1, b)).chain(load(2, lo)).chain(load(3, hi)));
                // smulxy r4, r0, r1; smulwy r5, r0, r1; smlalxy r2, r3, r0, r1
                words.extend([0xE164_0180 | y << 6 | x << 5, 0xE125_01A0 | y << 6, 0xE143_2180 | y << 6 | x << 5]);
                // str r4, r5, r2 and r3 at r12, 4 apiece
                words.extend([0xE48C_4004, 0xE48C_5004, 0xE48C_2004, 0xE48C_3004]);
            }
        }
        words.push(0xE12F_FF1E);
        alike(0, &words);
    }

    /// VFP loads and stores of every shape, doubles and singles, up and
    /// down, with and without writeback.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn vfp_transfers_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(2, &[
            0xED2D_8B06, // vpush {d8-d10}
            0xED9C_0B02, // vldr d0, [r12, #8]
            0xED1C_1B04, // vldr d1, [r12, #-16]
            0xECAC_0B04, // vstmia r12!, {d0-d1}
            0xEC9D_0A04, // vldmia r13, {s0-s3}
            0xED4C_0A01, // vstr s1, [r12, #-4]
            0xEE30_2B01, // vadd.f64 d2, d0, d1, so the block keeps nothing in registers
            0xED8C_2B03, // vstr d2, [r12, #12]
            0xECBD_8B06, // vpop {d8-d10}
            0xE12F_FF1E,
        ]);
    }

    /// a block on singles alone, all kept in host registers: moves, sign
    /// changes, square roots, the multiply-accumulates and a comparison.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn cached_singles_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(3, &[
            // from the registers, whose values change from trial to trial
            0xEE00_0A10, // vmov s0, r0
            0xEE00_2A90, // vmov s1, r2
            0xEE01_4A10, // vmov s2, r4
            0xEE01_6A90, // vmov s3, r6
            0xEEB0_2AC0, // vabs.f32 s4, s0
            0xEEF1_2A60, // vneg.f32 s5, s1
            0xEEB0_3A41, // vmov.f32 s6, s2
            0xEEF1_3AE1, // vsqrt.f32 s7, s3
            0xEE00_4A20, // vmla.f32 s8, s0, s1
            0xEE51_4A21, // vnmls.f32 s9, s2, s3
            0xEE10_5A41, // vnmla.f32 s10, s0, s2
            0xEEB4_2A62, // vcmp.f32 s4, s5
            0xEEF1_FA10, // vmrs APSR_nzcv, fpscr
            0xC3A0_0001, // movgt r0, #1
            0xEC8C_2A07, // vstmia r12, {s4-s10}
            0xE58C_0040, // str r0, [r12, #64]
            0xE12F_FF1E,
        ]);
    }

    /// a single written before anything reads it, which the block doesn't
    /// read at its start, and a way out before it is: what leaves there
    /// writes back only what it has.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn singles_written_first_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(6, &[
            0xEE00_2A90, // vmov s1, r2
            0xE351_0014, // cmp r1, #20
            0xCA00_0002, // bgt 1f
            0xEE00_0A10, // vmov s0, r0
            0xEE30_0A20, // vadd.f32 s0, s0, s1
            0xED8C_0A00, // vstr s0, [r12]
            0xEC8C_0A02, // 1: vstmia r12, {s0-s1}
            0xE12F_FF1E,
        ]);
    }

    /// loads from pc, after it and before.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn literals_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(7, &[
            0xE59F_0004, // ldr r0, [pc, #4]
            0xE51F_1008, // ldr r1, [pc, #-8]
            0xE5DF_2003, // ldrb r2, [pc, #3]
            0xED9F_0A02, // vldr s0, [pc, #8]
            0xED5F_0A01, // vldr s1, [pc, #-4]
            0xE88C_0007, // stm r12, {r0-r2}
            0xED8C_0A04, // vstr s0, [r12, #16]
            0xEDCC_0A05, // vstr s1, [r12, #20]
            0xE12F_FF1E,
        ]);
    }

    /// a call to the C coming back past the next instruction, to a label of
    /// the caller.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn returns_elsewhere_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        let mut words = vec![
            0xE352_0000, // cmp r2, #0
            0x0A00_0001, // beq 1f
            0xEB00_0000 | ((CALLEE.wrapping_sub(BASE + 8 + 8) >> 2) & 0x00FF_FFFF),
            0xE280_0001, // add r0, r0, #1, which the return passes over
            0xE281_1001, // 1: add r1, r1, #1
            0xE12F_FF1E,
        ];
        words.resize(((CALLEE - BASE) / 4) as usize, 0xE1A0_0000);
        // swp r3, r4, [r12], which keeps it C; add lr, lr, #4; bx lr
        words.extend([0xE10C_3094, 0xE28E_E004, 0xE12F_FF1E]);
        alike(8, &words);
    }

    /// a switch through a table of addresses, into each of its cases.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn jump_tables_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        // the table where the code reads it, which the harness's memory
        // doesn't hold, then the same in the text for the analysis
        let case = |i: u32| BASE + 0x40 + 8 * i;
        let end = BASE + 0x60;
        let mut words = vec![
            0xE200_0003, // and r0, r0, #3
            0xE28F_2024, // add r2, pc, #0x24: the table
            0xE28F_3030, // add r3, pc, #0x30: the first case
            0xE582_3000, // str r3, [r2]
            0xE283_3008, // add r3, r3, #8
            0xE582_3004, // str r3, [r2, #4]
            0xE283_3008,
            0xE582_3008, // str r3, [r2, #8]
            0xE283_3008,
            0xE582_300C, // str r3, [r2, #12]
            0xE79F_F100, // ldr pc, [pc, r0, lsl #2]
            0xE1A0_0000, // nop
            case(0), case(1), case(2), case(3),
        ];
        for i in 0..4 {
            // add r1, r1, #i + 1; b end
            words.push(0xE281_1001 + i);
            words.push(0xEA00_0000 | ((end.wrapping_sub(case(i) + 4 + 8) >> 2) & 0x00FF_FFFF));
        }
        words.push(0xE12F_FF1E);
        alike(5, &words);
    }

    /// more singles than host registers: the most used kept, the rest in
    /// memory.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn some_singles_kept_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        alike(4, &[
            0xEC9D_0A18, // vldmia r13, {s0-s23}
            0xEE00_2A90, // vmov s1, r2
            0xEE3B_0A2B, // vadd.f32 s0, s22, s23
            0xEE70_BA20, // vadd.f32 s23, s0, s1
            0xEC8C_0A18, // vstmia r12, {s0-s23}
            0xE12F_FF1E,
        ]);
    }

    /// singles a block keeps in host registers, then a call and a tail call
    /// to a function using the same host registers for its own: what the
    /// callee leaves in memory stays.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn singles_kept_across_calls_run_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            return;
        }
        let b = |at: u32, link: bool| 0xEA00_0000 | (link as u32) << 24 | ((CALLEE.wrapping_sub(BASE + 4 * at + 8) >> 2) & 0x00FF_FFFF);
        // vadd.f32 s0, s1, s2; bl CALLEE; vadd.f32 s0, s0, s1; b CALLEE
        let mut words = vec![0xEE30_0A81, b(1, true), 0xEE30_0A20, b(3, false)];
        words.resize(((CALLEE - BASE) / 4) as usize, 0xE1A0_0000);
        // vadd.f32 s7, s5, s6; bx lr: s5 where the caller keeps s0
        words.extend([0xEE72_3A83, 0xE12F_FF1E]);
        alike(1, &words);
    }

    /// random programs, each built as C alone and as C with assembly, run
    /// from the same random contexts: everything they leave the same.
    /// A64_FUZZ=programs sets how many.
    #[test]
    #[ignore = "needs aarch64-linux-gnu-gcc and qemu-aarch64-static, run with --ignored"]
    fn the_assembly_runs_as_the_c_does() {
        if !tool("aarch64-linux-gnu-gcc") || !tool("qemu-aarch64-static") {
            eprintln!("no aarch64 compiler or qemu, skipped");
            return;
        }
        let programs: u64 = std::env::var("A64_FUZZ").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
        let root = std::env::temp_dir().join(format!("a64-fuzz-{}", std::process::id()));
        let (mut translated, mut moved_translated, mut covered, mut total) = (0, 0, 0, 0);
        for seed in 0..programs {
            let words = program(seed);
            let at = |base: u32| Program {
                text: Segment { base, bytes: words.iter().flat_map(|w| w.to_le_bytes()).collect() },
                seeds: vec![(base, Source::Entry)],
                slots: None, far: false,
            };
            let program = at(BASE);
            let analysis = discover::analyze(&program);
            // every third one a module too, run from there: its code moves,
            // at offsets on both sides of 4096 apart from where it's loaded,
            // and jumps through r10 go to the executable's copy
            let moved = at(MODULE_OFFSET);
            let moved_analysis = discover::analyze(&moved);
            let module = seed % 3 == 2;
            let units = [Unit { module: None, program: &program, analysis: &analysis }, Unit { module: Some("test.cro"), program: &moved, analysis: &moved_analysis }];
            let units = if module { &units[..] } else { &units[..1] };
            let entry = if module { MODULE_BASE + MODULE_OFFSET } else { BASE };
            let plain = generate_with(units, &[], false);
            let hybrid = generate_with(units, &[], true);
            translated += hybrid.iter().filter(|(name, _)| name.ends_with(".S")).map(|(_, text)| text.matches("%function").count()).sum::<usize>();
            moved_translated += hybrid.iter().filter(|(name, _)| name.ends_with(".S")).map(|(_, text)| text.matches("pn_module, 1").count()).sum::<usize>();
            for (&entry, function) in &analysis.functions {
                let names: BTreeMap<u32, String> = analysis.functions.keys().map(|&e| (e, format!("f_{e:08X}"))).collect();
                covered += coverage(&program, entry, function, &function.labels, &names, 0);
                total += function.instructions.len();
            }
            let expected = run(&root.join(format!("{seed}-c")), &plain, 60, entry);
            let got = run(&root.join(format!("{seed}-a64")), &hybrid, 60, entry);
            if expected != got {
                let line = expected.lines().zip(got.lines()).find(|(a, b)| a != b);
                panic!("program {seed} differs, first at {line:?}, files in {}", root.display());
            }
        }
        eprintln!("{programs} programs alike, {translated} functions as assembly, {moved_translated} files of a module's, {covered} of {total} instructions in blocks it takes");
        let _ = std::fs::remove_dir_all(&root);
    }
}
