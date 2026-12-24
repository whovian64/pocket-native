use super::*;
use crate::codegen::words::Sub;
use recomp_abi::pieces::{span, table_bits, BASE_FROM_TABLE, LATEST};

const NOWHERE: u32 = 1;

pub type Left = BTreeMap<&'static str, usize>;

fn sub(w: &Writer, which: Sub) -> Label {
    Label::Shared(w.unit, which)
}

pub fn shared(out: &mut Out, unit: u32, program: &Program) {
    let of = |which: Sub| Label::Shared(unit, which);
    let label = |out: &mut Out, which: Sub| emit!(out, "{}:", of(which));
    let (base_at, size) = span(program.text.base, program.text.bytes.len(), unit as usize);
    let bits = table_bits(size);

    label(out, Sub::Enter);
    emit!(out, "\tpn_enter");
    let table = Label::Table(unit);
    emit!(out, "\tadrp x16, {table}");
    emit!(out, "\tldr x20, [x16, :lo12:{table}]");
    if program.far {
        emit!(out, "\tldr x26, [x19, #{VIEW}]");
    }
    if unit > 0 {
        emit!(out, "\tldr w27, [x20, #{BASE_FROM_TABLE}]");
    }
    read_again(out);
    emit!(out, "\tldr w22, [x19, #{R15}]");
    emit!(out, "\tldrb w16, [x19, #{THUMB}]");
    emit!(out, "\torr w22, w22, w16");
    emit!(out, "\tb {}", of(Sub::Back));

    label(out, Sub::BackToLink);
    emit!(out, "\tmov w22, w14");
    label(out, Sub::Back);
    emit!(out, "\tmovz x17, #{NOWHERE}, lsl #32");
    emit!(out, "\tstp x30, x17, [sp, #-16]!");
    label(out, Sub::Go);
    go_on(out, unit, base_at, of(Sub::NewWay));
    label(out, Sub::Call);
    emit!(out, "\tstp x30, x14, [sp, #-16]!");
    go_on(out, unit, base_at, of(Sub::NewWay));
    label(out, Sub::NewWay);
    through_table(out, unit, bits);

    label(out, Sub::Svc);
    emit!(out, "\tmov x23, x30");
    written_back(out);
    emit!(out, "\tand w16, w22, #1");
    emit!(out, "\tstrb w16, [x19, #{THUMB}]");
    emit!(out, "\tand w16, w22, #0xfffffffe");
    emit!(out, "\tstr w16, [x19, #{R15}]");
    emit!(out, "\tmov x0, x19");
    emit!(out, "\tmov w1, w15");
    emit!(out, "\tldr x16, [x19, #{HOST}]");
    emit!(out, "\tldr x16, [x16, #{SVC}]");
    emit!(out, "\tblr x16");
    emit!(out, "\tldr w16, [x19, #{EXIT}]");
    emit!(out, "\tcbnz w16, {}", of(Sub::Leave));
    read_again(out);
    emit!(out, "\tbr x23");

    label(out, Sub::Over);
    emit!(out, "\tldr w22, [x30]");
    if unit > 0 {
        emit!(out, "\tadd w22, w22, w27");
    }
    label(out, Sub::OverThere);
    written_back(out);
    emit!(out, "\tmov w16, #2");
    emit!(out, "\tstr w16, [x19, #{EXIT}]");
    emit!(out, "\tb {}", of(Sub::Written));

    label(out, Sub::Away);
    written_back(out);
    label(out, Sub::Written);
    emit!(out, "\tand w16, w22, #1");
    emit!(out, "\tstrb w16, [x19, #{THUMB}]");
    emit!(out, "\ttst w22, #1");
    emit!(out, "\tand w17, w22, #0xfffffffe");
    emit!(out, "\tand w16, w22, #0xfffffffc");
    emit!(out, "\tcsel w16, w17, w16, ne");
    emit!(out, "\tstr w16, [x19, #{R15}]");
    label(out, Sub::Leave);
    emit!(out, "\tmov sp, x29");
    emit!(out, "\tpn_leave");
    emit!(out, "\tret");
    (0..4).for_each(|size| store_exclusive(out, unit, size, program.far));
}

fn store_exclusive(out: &mut Out, unit: u32, size: u32, far: bool) {
    let label = |n: u32| Label::Local(unit, 1000 + 4 * size + n);
    let (again, not, done, plain) = (label(0), label(1), label(2), label(3));
    let data = if size == 1 { wide } else { reg };
    let (load, store) = [(M::Ldaxr, M::Stlxr), (M::Ldaxr, M::Stlxr), (M::Ldaxrb, M::Stlxrb), (M::Ldaxrh, M::Stlxrh)][size as usize];
    emit!(out, "{}:", Label::Shared(unit, Sub::Store(size)));
    emit!(out, "\tldrb w16, [x19, #{EXCLUSIVE}]");
    emit!(out, "\tstrb wzr, [x19, #{EXCLUSIVE}]");
    emit!(out, "\tcbz w16, {not}");
    emit!(out, "\tldr w16, [x19, #{EXCLUSIVE_ADDRESS}]");
    emit!(out, "\tsub w16, w16, w22");
    emit!(out, "\tcbnz w16, {not}");
    emit!(out, "\tadd w16, w22, #16, lsl #12");
    emit!(out, "\tlsr w16, w16, #17");
    emit!(out, "\tcbz w16, {done}");
    emit!(out, "\tldr x17, [x19, #{EXCLUSIVE_VALUE}]");
    if far {
        emit!(out, "\tadd x22, x26, w22, uxtw");
    }
    let within = [3, 7, 0, 1][size as usize];
    if within != 0 {
        emit!(out, "\tand w16, w22, #{within}");
        emit!(out, "\tcbnz w16, {plain}");
    }
    emit!(out, "{again}:");
    emit!(out, "\t{load} {}, [x22]", data(16));
    emit!(out, "\tsub x16, x16, x17");
    emit!(out, "\tcbnz x16, {not}");
    emit!(out, "\t{store} w16, {}, [x22]", data(23));
    emit!(out, "\tcbnz w16, {again}");
    emit!(out, "{done}:");
    emit!(out, "\tret");
    if within != 0 {
        emit!(out, "{plain}:");
        match size {
            0 => emit!(out, "\tldr w16, [x22]"),
            1 => emit!(out, "\tldr x16, [x22]"),
            _ => emit!(out, "\tldrh w16, [x22]"),
        }
        emit!(out, "\tsub x16, x16, x17");
        emit!(out, "\tcbnz x16, {not}");
        match size {
            0 => emit!(out, "\tstr w23, [x22]"),
            1 => emit!(out, "\tstr x23, [x22]"),
            _ => emit!(out, "\tstrh w23, [x22]"),
        }
        emit!(out, "\tret");
    }
    emit!(out, "{not}:");
    emit!(out, "\tmov w16, #1");
    emit!(out, "\tret");
}

pub(super) fn exclusive(out: &mut Out, w: &Writer, op: u32) -> bool {
    let (load, size) = (op & (1 << 20) != 0, (op >> 21) & 3);
    let (rn, rd, rm) = ((op >> 16) & 0xF, (op >> 12) & 0xF, op & 0xF);
    let data = if load { rd } else { rm };
    if [rn, rd].contains(&15) || !load && rm == 15 || size == 1 && data >= 14 {
        return false;
    }
    if !load {
        emit!(out, "\tmov w22, w{rn}");
        match size {
            0 => emit!(out, "\tmov w23, w{rm}"),
            1 => emit!(out, "\torr x23, x{rm}, x{}, lsl #32", rm + 1),
            2 => emit!(out, "\tuxtb w23, w{rm}"),
            _ => emit!(out, "\tuxth w23, w{rm}"),
        }
        emit!(out, "\tbl {}", sub(w, Sub::Store(size)));
        emit!(out, "\tmov w{rd}, w16");
        return true;
    }
    emit!(out, "\tstr w{rn}, [x19, #{EXCLUSIVE_ADDRESS}]");
    let at = if w.at_home() { rn } else { 22 };
    if !w.at_home() {
        emit!(out, "\tadd x22, x{}, w{rn}, uxtw", w.view());
    }
    match size {
        0 => emit!(out, "\tldr w16, [x{at}]"),
        1 => emit!(out, "\tldr x16, [x{at}]"),
        2 => emit!(out, "\tldrb w16, [x{at}]"),
        _ => emit!(out, "\tldrh w16, [x{at}]"),
    }
    emit!(out, "\tmov w17, #1");
    emit!(out, "\tstrb w17, [x19, #{EXCLUSIVE}]");
    emit!(out, "\tstr x16, [x19, #{EXCLUSIVE_VALUE}]");
    emit!(out, "\tmov w{rd}, w16");
    if size == 1 {
        emit!(out, "\tlsr x{}, x16, #32", rd + 1);
    }
    true
}

fn written_back(out: &mut Out) {
    emit!(out, "\tpn_flush_inline");
    emit!(out, "\tstr w28, [x25]");
}

fn read_again(out: &mut Out) {
    emit!(out, "\tpn_reload_inline");
    emit!(out, "\tldr w28, [x25]");
}

fn from_base(out: &mut Out, unit: u32, base: u32) {
    if unit > 0 {
        emit!(out, "\tsub w16, w22, w27");
    } else if base & 0xFFF == 0 && base >> 24 == 0 {
        emit!(out, "\tsub w16, w22, #{}, lsl #12", base >> 12);
    } else {
        short_constant(out, reg(16), base);
        emit!(out, "\tsub w16, w22, w16");
    }
}

/// w17 the slot of the latest ways for the offset in the register.
fn slot(out: &mut Out, of: u32) {
    emit!(out, "\tubfx w17, w{of}, #2, #{}", LATEST.trailing_zeros());
    emit!(out, "\torr w17, w17, #0x{:x}", (LATEST * 2).wrapping_neg());
}

/// on to the code for w22 by one of the latest ways taken, kept close
/// together where the table's are a cache line and often a page each.
fn go_on(out: &mut Out, unit: u32, base: u32, other: Label) {
    emit!(out, "\ttbnz w21, #31, {}", Label::Shared(unit, Sub::OverThere));
    from_base(out, unit, base);
    slot(out, 16);
    emit!(out, "\tldr x17, [x20, w17, sxtw #3]");
    emit!(out, "\teor x17, x17, x16");
    emit!(out, "\tcbnz w17, {other}");
    emit!(out, "\tadd x16, x20, x17, asr #32");
    emit!(out, "\tbr x16");
}

fn through_table(out: &mut Out, unit: u32, bits: u32) {
    let of = |which: Sub| Label::Shared(unit, which);
    let n = out.mark_number();
    let (thumb, found) = (Label::Local(unit, 2 * n), Label::Local(unit, 2 * n + 1));
    emit!(out, "\tmov w15, w16");
    emit!(out, "\ttbnz w22, #0, {thumb}");
    emit!(out, "\tror w16, w16, #2");
    emit!(out, "\tlsr w17, w16, #{bits}");
    emit!(out, "\tcbnz w17, {}", of(Sub::Away));
    emit!(out, "{found}:");
    emit!(out, "\tldr w16, [x20, w16, uxtw #2]");
    emit!(out, "\tcbz w16, {}", of(Sub::Away));
    slot(out, 15);
    emit!(out, "\torr x15, x15, x16, lsl #32");
    emit!(out, "\tstr x15, [x20, w17, sxtw #3]");
    emit!(out, "\tadd x16, x20, w16, sxtw");
    emit!(out, "\tbr x16");
    emit!(out, "{thumb}:");
    emit!(out, "\tlsr w16, w16, #1");
    emit!(out, "\tlsr w17, w16, #{}", bits + 1);
    emit!(out, "\tcbnz w17, {}", of(Sub::Away));
    short_constant(out, reg(17), 1 << bits);
    emit!(out, "\tadd w16, w16, w17");
    emit!(out, "\tb {found}");
}

fn look(out: &mut Out, w: &Writer, target: u32) {
    if target <= w.at.get() {
        let over = w.local();
        emit!(out, "{TEST_MARK}tbnz w21, #31, {over}");
        out_of_budget(w, over, target);
    }
}

fn out_of_budget(w: &Writer, over: Label, target: u32) {
    let mut cold = w.cold.borrow_mut();
    emit!(cold, "{over}:");
    emit!(cold, "\tbl {}", sub(w, Sub::Over));
    cold.word(w.code(target));
}

pub(super) fn jump(out: &mut Out, w: &Writer, target: u32) {
    w.spill(out);
    if !w.text.contains(&target) {
        guest(out, w, reg(22), w.code(target));
        emit!(out, "\tb {}", sub(w, Sub::Go));
        return;
    }
    look(out, w, target);
    if w.labels.contains(&target) {
        emit!(out, "\tb {}", w.block(target));
    } else {
        emit!(out, "\tb {}", Label::Way { u: w.unit, at: w.code(target) });
    }
}

pub(super) fn branch(out: &mut Out, w: &Writer, condition: Cond, target: u32) -> bool {
    if !w.labels.contains(&target) || w.keeps_singles() {
        return false;
    }
    if target <= w.at.get() {
        let (over, on) = (w.local(), w.local());
        emit!(out, "{TEST_MARK}tbnz w21, #31, {over}");
        emit!(out, "\tb.{condition} {}", w.block(target));
        emit!(out, "{on}:");
        let mut cold = w.cold.borrow_mut();
        emit!(cold, "{over}:");
        emit!(cold, "\tb.{} {on}", Cond(condition.0 ^ 1));
        emit!(cold, "\tbl {}", sub(w, Sub::Over));
        cold.word(w.code(target));
    } else {
        emit!(out, "\tb.{condition} {}", w.block(target));
    }
    true
}

pub(super) fn go(out: &mut Out, w: &Writer) {
    w.spill(out);
    emit!(out, "\tb {}", sub(w, Sub::Go));
}

pub(super) fn back(out: &mut Out, w: &Writer, to_link: bool) {
    w.spill(out);
    emit!(out, "\tldp x30, x17, [sp], #16");
    emit!(out, "\tsub x17, x17, x{}", if to_link { 14 } else { 22 });
    emit!(out, "\tcbnz x17, {}", w.stub(to_link as usize));
    emit!(out, "\tret");
}

pub(super) fn call(out: &mut Out, w: &Writer, link: u32, target: Option<(u32, bool)>) {
    guest(out, w, reg(14), link);
    w.spill(out);
    match target {
        Some((target, thumb)) if thumb == w.thumb && w.text.contains(&target) => {
            look(out, w, target);
            emit!(out, "\tbl {}", Label::Inner { u: w.unit, at: w.code(target) });
        }
        _ => {
            if let Some((target, thumb)) = target {
                guest(out, w, reg(22), target | thumb as u32);
            }
            emit!(out, "\tbl {}", sub(w, Sub::Call));
        }
    }
    w.fill(out);
}

pub(super) fn svc(out: &mut Out, w: &Writer, next: u32, number: u32) {
    w.spill(out);
    guest(out, w, reg(22), w.code(next));
    short_constant(out, reg(15), number);
    emit!(out, "\tbl {}", sub(w, Sub::Svc));
    w.fill(out);
}

pub fn function(out: &mut Out, program: &Program, entry: u32, function: &Function, labels: &BTreeSet<u32>, unit: u32, steady: bool, left: &mut Left) -> Vec<u32> {
    let w = Writer::new(program, function.mode, entry, labels, Callees::Pieces, Label::Out, unit, out.like());
    w.steady.set(steady);
    let begun = if out.is_text() { Default::default() } else { out.mark() };
    let (mut body, mut translated) = (out.like(), Vec::new());
    let inner = Label::Inner { u: unit, at: w.code(entry) };
    emit!(body, "\t.globl {inner}");
    emit!(body, "{inner}:");
    emit!(body, "\tstp x30, x14, [sp, #-16]!");
    if labels.first() != Some(&entry) {
        emit!(body, "\tb {}", w.block(entry));
    }
    for (start, run, text, vector) in blocks(program, &w, function) {
        emit!(body, "{}:", w.block(start));
        let Some(text) = text else {
            guest(&mut body, &w, reg(22), w.code(start));
            emit!(body, "\tb {}", sub(&w, Sub::Away));
            let mark = w.cold.borrow().mark();
            let refused = function.instructions.iter().skip_while(|&&at| at != start).take(run).map(|&at| program.text.read32(at).unwrap_or(0));
            let first = refused.into_iter().find(|&op| w.thumb || lower(&mut out.like(), &w, start, op).is_none());
            w.cold.borrow_mut().truncate(mark);
            *left.entry(if w.thumb { "thumb" } else { first.map_or("other", kind) }).or_default() += run;
            continue;
        };
        translated.push(start);
        let way = Label::Way { u: unit, at: w.code(start) };
        emit!(body, "\t.globl {way}");
        emit!(body, "{way}:");
        if vector {
            let short = w.local();
            emit!(body, "\tand w16, w28, #0x{FPSCR_LEN:x}");
            emit!(body, "\tcbnz w16, {short}");
            out_of_budget(&w, short, start);
        }
        if run < 4096 {
            emit!(body, "\tsub w21, w21, #{run}");
        } else {
            short_constant(&mut body, reg(16), run as u32);
            emit!(body, "\tsub w21, w21, w16");
        }
        body.append(&text);
    }
    body.append(&w.cold.borrow());
    let shared = w.shared.get();
    for (which, to) in [(0, Sub::Back), (1, Sub::BackToLink)] {
        if shared[which] {
            emit!(body, "{}:", w.stub(which));
            emit!(body, "\tb {}", sub(&w, to));
        }
    }
    let near = body.weight() < NEAR;
    if let Out::Text(body) = &body {
        tests_led(out, &w, body.lines(), near);
        return translated;
    }
    out.append(&body);
    out.settle(begun, near);
    translated
}
