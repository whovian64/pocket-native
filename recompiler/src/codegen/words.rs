use std::fmt;
use std::sync::OnceLock;

use recomp_emit::emit;

macro_rules! mnemonics {
    ($($name:ident)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum M {
            $($name,)*
            BCond(Cond),
        }

        impl fmt::Display for M {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                match self {
                    $(M::$name => f.write_str(&stringify!($name).to_ascii_lowercase()),)*
                    M::BCond(condition) => write!(f, "b.{condition}"),
                }
            }
        }

        #[cfg(test)]
        const EVERY: &[M] = &[$(M::$name,)*];
    };
}

mnemonics! {
    Adc Adcs Add Adds Adr Adrp And Ands Asr B Bfi Bfm Bfxil Bic Bics Bl Blr Br Cbnz Cbz Ccmn Ccmp Clz Cmn Cmp Csel Cset
    Csetm Csinc Csinv Csneg Eon Eor Extr Fabs Fadd Fcmp Fcmpe Fcsel Fcvt Fcvtns Fcvtnu Fcvtzs Fcvtzu Fdiv Fmadd Fmax
    Fmaxnm Fmin Fminnm Fmov Fmsub Fmul Fneg Fnmadd Fnmsub Fnmul Fsqrt Fsub Ldaxr Ldaxrb Ldaxrh Ldp Ldr Ldrb Ldrh Ldrsb Ldrsh Ldrsw Lsl Lsr
    Madd Mneg Mov Movk Movz Mrs Msr Msub Mul Mvn Neg Orn Orr Rbit Ret Rev Rev16 Ror Sbc Sbcs Sbfm Sbfiz Sbfx Scvtf Sdiv
    Shadd Shsub Smaddl Smsubl Smull Sqadd Sqsub Sqxtn Sqxtun Stlxr Stlxrb Stlxrh Stp Str Strb Strh Sub Subs Sxtb Sxth Sxtw Tbnz Tbz Tst Ubfm
    Ubfiz Ubfx Ucvtf Udiv Uhadd Uhsub Umaddl Umsubl Umull Uqadd Uqsub Uqxtn Uxtb Uxth
}

impl M {
    pub fn with(self, suffix: &str) -> M {
        match (self, suffix) {
            (M::Add, "s") => M::Adds,
            (M::Sub, "s") => M::Subs,
            (M::Adc, "s") => M::Adcs,
            (M::Sbc, "s") => M::Sbcs,
            (M::Ldr, "b") => M::Ldrb,
            (M::Str, "b") => M::Strb,
            _ => self,
        }
    }
}

/// A32 condition codes as A64 writes them, in the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cond(pub u32);

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(["eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "al", "nv"][self.0 as usize])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    pub n: u32,
    pub x: bool,
}

pub const fn reg(n: u32) -> Reg {
    Reg { n, x: false }
}

pub const fn wide(n: u32) -> Reg {
    Reg { n, x: true }
}

impl fmt::Display for Reg {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}{}", if self.x { 'x' } else { 'w' }, self.n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Float {
    pub n: u32,
    pub v: char,
}

impl fmt::Display for Float {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}{}", self.v, self.n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Second {
    Value(u32),
    Mask(u32),
    High(u32),
    Shifted(Reg, M, u32),
    Register(Reg),
}

impl fmt::Display for Second {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Second::Value(value) => write!(f, "#{value}"),
            Second::Mask(value) => write!(f, "#0x{value:x}"),
            Second::High(value) => write!(f, "#{value}, lsl #12"),
            Second::Shifted(register, shift, amount) => write!(f, "{register}, {shift} #{amount}"),
            Second::Register(register) => write!(f, "{register}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Label {
    Local(u32, u32),
    Block(u32, u32),
    Hit(u32, u32),
    Stub(u32, u32),
    Cache(u32, u32),
    CallCache(u32, u32),
    Name { u: u32, at: u32 },
    Inner { u: u32, at: u32 },
    C { u: u32, at: u32 },
    Way { u: u32, at: u32 },
    Base(u32),
    FlushSub,
    ReloadSub,
    BudgetSub,
    LeaveSub,
    Out,
    Short,
    A64Find,
    Shared(u32, Sub),
    Table(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sub {
    Enter,
    Back,
    BackToLink,
    Go,
    Call,
    Svc,
    Over,
    OverThere,
    NewWay,
    Away,
    Written,
    Leave,
    Store(u32),
}

pub fn prefix(u: u32) -> String {
    if u == 0 { String::new() } else { format!("m{u:03}_") }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match *self {
            Label::Local(entry, n) => write!(f, ".La{entry:08X}_{n}"),
            Label::Block(entry, at) => write!(f, ".Lb{entry:08X}_{at:08X}"),
            Label::Hit(entry, at) => write!(f, ".Lh{entry:08X}_{at:08X}"),
            Label::Stub(entry, which) => write!(f, ".L{}{entry:08X}", ["l", "r", "u", "d", "t"][which as usize]),
            Label::Cache(entry, n) => write!(f, ".La{entry:08X}_{n}k"),
            Label::CallCache(entry, n) => write!(f, ".Lk{entry:08X}_{n}"),
            Label::Name { u, at } => write!(f, "{}a_{at:08X}", prefix(u)),
            Label::Inner { u, at } => write!(f, "{}b_{at:08X}", prefix(u)),
            Label::C { u, at } => write!(f, "{}f_{at:08X}", prefix(u)),
            Label::Base(u) => write!(f, "{}base", prefix(u)),
            Label::FlushSub => f.write_str("pn_flush_sub"),
            Label::ReloadSub => f.write_str("pn_reload_sub"),
            Label::BudgetSub => f.write_str("pn_budget_sub"),
            Label::LeaveSub => f.write_str("pn_leave_sub"),
            Label::Out => f.write_str("recomp_out"),
            Label::Short => f.write_str("recomp_short"),
            Label::A64Find => f.write_str("recomp_a64_find"),
            Label::Way { u, at } => write!(f, "{}c_{at:08X}", prefix(u)),
            Label::Shared(u, Sub::Store(size)) => write!(f, "{}Store{size}", prefix(u)),
            Label::Shared(u, which) => write!(f, "{}{which:?}", prefix(u)),
            Label::Table(u) => write!(f, "{}table", prefix(u)),
        }
    }
}

pub trait Number {
    fn number(&self) -> i64;
}

macro_rules! numbers {
    ($($kind:ty)*) => {
        $(impl Number for $kind {
            fn number(&self) -> i64 {
                *self as i64
            }
        })*
    };
}

numbers!(u32 i32 usize i64);

impl<T: Number> Number for &T {
    fn number(&self) -> i64 {
        (*self).number()
    }
}

pub trait Operand {
    fn op(&self) -> Op;

    fn ops(&self) -> [Op; 2] {
        [self.op(), Op::Nil]
    }
}

impl<T: Operand> Operand for &T {
    fn op(&self) -> Op {
        (*self).op()
    }

    fn ops(&self) -> [Op; 2] {
        (*self).ops()
    }
}

impl Operand for Reg {
    fn op(&self) -> Op {
        Op::R { n: self.n, x: self.x, sp: false }
    }
}

impl Operand for Float {
    fn op(&self) -> Op {
        Op::float(self.v, self.n as i64)
    }
}

impl Operand for Label {
    fn op(&self) -> Op {
        Op::To(*self)
    }
}

impl Operand for str {
    fn op(&self) -> Op {
        Op::Nil
    }
}

impl Operand for Cond {
    fn op(&self) -> Op {
        Op::When(*self)
    }
}

impl Operand for &str {
    fn op(&self) -> Op {
        Op::Nil
    }
}

impl Operand for Second {
    fn op(&self) -> Op {
        self.ops()[0]
    }

    fn ops(&self) -> [Op; 2] {
        match *self {
            Second::Value(value) | Second::Mask(value) => [Op::Imm(value as i64), Op::Nil],
            Second::High(value) => [Op::Imm(value as i64), Op::Shift { kind: 0, amount: 12 }],
            Second::Shifted(register, kind, amount) => [register.op(), Op::shift(kind, amount as i64)],
            Second::Register(register) => [register.op(), Op::Nil],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Nil,
    R { n: u32, x: bool, sp: bool },
    F { n: u32, size: u32 },
    V { n: u32, q: bool, size: u32 },
    Imm(i64),
    Zero,
    Mem { base: u32, offset: i64, mode: u32 },
    Index { base: u32, index: u32, option: u32 },
    Shift { kind: u32, amount: u32 },
    Extend { option: u32, amount: u32 },
    When(Cond),
    Nzcv,
    To(Label),
    Low(Label),
    LowAt(u32, Label),
}

impl Op {
    pub fn general(n: i64, x: bool, sp: bool) -> Op {
        Op::R { n: n as u32, x, sp }
    }

    pub fn float(v: char, n: i64) -> Op {
        let size = match v {
            'b' => 0,
            'h' => 1,
            's' => 2,
            'd' => 3,
            _ => 4,
        };
        Op::F { n: n as u32, size }
    }

    pub fn vector(n: i64, lanes: &str) -> Op {
        let (q, size) = match lanes {
            "8b" => (false, 0),
            "16b" => (true, 0),
            "4h" => (false, 1),
            _ => (true, 1),
        };
        Op::V { n: n as u32, q, size }
    }

    pub fn shift(kind: M, amount: i64) -> Op {
        let kind = match kind {
            M::Lsl => 0,
            M::Lsr => 1,
            M::Asr => 2,
            _ => 3,
        };
        Op::Shift { kind, amount: amount as u32 }
    }

    pub fn at(base: i64, offset: i64, mode: u32) -> Op {
        Op::Mem { base: base as u32, offset, mode }
    }

    pub fn low_at(base: i64, label: Label) -> Op {
        Op::LowAt(base as u32, label)
    }

    pub fn index(base: i64, index: Op, option: u32) -> Op {
        match index {
            Op::R { n, .. } => Op::Index { base: base as u32, index: n, option },
            _ => Op::Nil,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Branch26,
    Branch19,
    Branch14,
    Adr,
    Page,
    Low12(u32),
    Word,
}

pub fn led(word: u32, reach: Reach, words: i64) -> Option<u32> {
    let field = |bits: u32| (-(1 << (bits - 1))..1 << (bits - 1)).contains(&words).then_some(words as u32 & ((1 << bits) - 1));
    Some(word | match reach {
        Reach::Branch26 => field(26)?,
        Reach::Branch19 | Reach::Adr => field(19)? << 5,
        Reach::Branch14 => field(14)? << 5,
        Reach::Word => (words * 4) as u32,
        Reach::Page | Reach::Low12(_) => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Macro {
    Flush,
    Reload,
    FlushInline,
    ReloadInline,
    Enter,
    EnterInner,
    Leave,
}

#[derive(Default)]
pub struct Code {
    pub words: Vec<u32>,
    pub labels: Vec<(Label, u32)>,
    pub refs: Vec<(u32, Reach, Label)>,
    tests: Vec<u32>,
    weight: usize,
    pub module: bool,
    pub failed: Option<M>,
}

#[derive(Clone, Copy, Default)]
pub struct Mark {
    text: usize,
    words: usize,
    labels: usize,
    refs: usize,
    tests: usize,
    weight: usize,
}

pub enum Out {
    Text(String),
    Code(Code),
}

impl Out {
    pub fn text() -> Out {
        Out::Text(String::new())
    }

    pub fn code_of(module: bool) -> Out {
        Out::Code(Code { module, ..Code::default() })
    }

    pub fn word(&mut self, value: u32) {
        match self {
            Out::Text(_) => self.line(format_args!("\t.long {value}")),
            Out::Code(code) => code.words.push(value),
        }
    }

    pub fn mark_number(&self) -> u32 {
        match self {
            Out::Text(text) => text.len() as u32,
            Out::Code(code) => code.words.len() as u32,
        }
    }

    pub fn like(&self) -> Out {
        match self {
            Out::Text(_) => Out::text(),
            Out::Code(code) => Out::Code(Code { module: code.module, ..Code::default() }),
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self, Out::Text(_))
    }

    pub fn into_text(self) -> String {
        match self {
            Out::Text(text) => text,
            Out::Code(_) => String::new(),
        }
    }

    pub fn into_code(self) -> Code {
        match self {
            Out::Text(_) => Code::default(),
            Out::Code(code) => code,
        }
    }

    pub fn line(&mut self, line: fmt::Arguments) {
        if let Out::Text(text) = self {
            fmt::Write::write_fmt(text, line).expect("a string takes everything");
            text.push('\n');
        }
    }

    pub fn mark(&self) -> Mark {
        match self {
            Out::Text(text) => Mark { text: text.len(), ..Mark::default() },
            Out::Code(code) => Mark { text: 0, words: code.words.len(), labels: code.labels.len(), refs: code.refs.len(), tests: code.tests.len(), weight: code.weight },
        }
    }

    pub fn truncate(&mut self, mark: Mark) {
        match self {
            Out::Text(text) => text.truncate(mark.text),
            Out::Code(code) => {
                code.words.truncate(mark.words);
                code.labels.truncate(mark.labels);
                code.refs.truncate(mark.refs);
                code.tests.truncate(mark.tests);
                code.weight = mark.weight;
            }
        }
    }

    pub fn append(&mut self, other: &Out) {
        match (self, other) {
            (Out::Text(text), Out::Text(other)) => text.push_str(other),
            (Out::Code(code), Out::Code(other)) => {
                let from = code.words.len() as u32;
                code.words.extend_from_slice(&other.words);
                code.labels.extend(other.labels.iter().map(|&(label, at)| (label, from + at)));
                code.refs.extend(other.refs.iter().map(|&(at, reach, label)| (from + at, reach, label)));
                code.tests.extend(other.tests.iter().map(|at| from + at));
                code.weight += other.weight;
                code.failed = code.failed.or(other.failed);
            }
            _ => unreachable!("text and code never meet"),
        }
    }

    fn code(&mut self) -> &mut Code {
        match self {
            Out::Code(code) => code,
            Out::Text(_) => unreachable!("emit! asked"),
        }
    }

    pub fn weight(&self) -> usize {
        match self {
            Out::Text(text) => super::a64::instructions(text),
            Out::Code(code) => code.weight,
        }
    }

    pub fn nothing(&mut self) {}

    pub fn label(&mut self, label: Label) {
        let code = self.code();
        code.labels.push((label, code.words.len() as u32));
    }

    pub fn align(&mut self) {
        let words = &mut self.code().words;
        words.resize(words.len().next_multiple_of(4), 0xD503_201F);
    }

    pub fn way_to(&mut self, label: Label) {
        let code = self.code();
        if label != Label::Out {
            code.refs.push((code.words.len() as u32, Reach::Word, label));
        }
        code.words.push(0);
    }

    pub fn test(&mut self) -> &mut Out {
        let code = self.code();
        code.tests.push(code.words.len() as u32);
        self
    }

    pub fn cache(&mut self, label: Label) {
        match self {
            Out::Text(_) => self.line(format_args!("\t.pushsection .data\n\t.p2align 3\n{label}:\n\t.word 1, 0\n\t.quad 0\n\t.popsection")),
            Out::Code(_) => unreachable!("a piece's jumps go through its table"),
        }
    }

    pub fn expand(&mut self, name: Macro) {
        let code = self.code();
        code.weight += 10;
        let to = match name {
            Macro::Flush => Label::FlushSub,
            Macro::Reload => Label::ReloadSub,
            _ => {
                static EXPANDED: [OnceLock<Vec<u32>>; 2 * 8] = [const { OnceLock::new() }; 2 * 8];
                let module = code.module;
                code.words.extend_from_slice(EXPANDED[name as usize * 2 + module as usize].get_or_init(|| expanded(name, module)));
                return;
            }
        };
        code.refs.push((code.words.len() as u32, Reach::Branch26, to));
        code.words.push(0x9400_0000);
    }

    pub fn ins(&mut self, mnemonic: M, ops: [Op; 5]) {
        let code = self.code();
        let at = code.words.len() as u32;
        for op in &ops {
            let (reach, label) = match *op {
                Op::To(label) => (
                    match mnemonic {
                        M::B | M::Bl => Reach::Branch26,
                        M::Tbz | M::Tbnz => Reach::Branch14,
                        M::Adr => Reach::Adr,
                        M::Adrp => Reach::Page,
                        _ => Reach::Branch19,
                    },
                    label,
                ),
                Op::Low(label) => (Reach::Low12(0), label),
                Op::LowAt(_, label) => (Reach::Low12(if matches!(ops[0], Op::R { x: true, .. }) { 3 } else { 2 }), label),
                Op::Nil => break,
                _ => continue,
            };
            code.refs.push((at, reach, label));
        }
        let word = encode(mnemonic, &ops).unwrap_or_else(|| {
            code.failed.get_or_insert(mnemonic);
            0
        });
        code.words.push(word);
        code.weight += 1;
    }

    pub fn ins_with(&mut self, mnemonic: M, mut ops: [Op; 5], last: &impl Operand) {
        let count = ops.iter().position(|op| *op == Op::Nil).unwrap_or(4);
        let [op, shift] = last.ops();
        ops[count] = op;
        if shift != Op::Nil {
            ops[count + 1] = shift;
        }
        self.ins(mnemonic, ops);
    }

    pub fn settle(&mut self, mark: Mark, near: bool) {
        let code = self.code();
        let mut tests = code.tests.split_off(mark.tests);
        if !near && !tests.is_empty() {
            tests.sort_unstable();
            code.spread(mark, &tests);
        }
        let find = Names::new(&code.labels[mark.labels..]);
        let mut kept = mark.refs;
        for i in mark.refs..code.refs.len() {
            let (at, reach, label) = code.refs[i];
            match find.at(label) {
                Some(to) if reach == Reach::Word || !matches!(label, Label::Inner { .. } | Label::Way { .. }) => match led(code.words[at as usize], reach, to as i64 - at as i64) {
                    Some(word) => code.words[at as usize] = word,
                    None => code.failed = code.failed.or(Some(M::B)),
                },
                _ => {
                    code.refs[kept] = (at, reach, label);
                    kept += 1;
                }
            }
        }
        code.refs.truncate(kept);
        let mut kept = mark.labels;
        for i in mark.labels..code.labels.len() {
            if !matches!(code.labels[i].0, Label::Local(..) | Label::Hit(..) | Label::Stub(..)) {
                code.labels[kept] = code.labels[i];
                kept += 1;
            }
        }
        code.labels.truncate(kept);
    }
}

impl Code {
    fn spread(&mut self, mark: Mark, tests: &[u32]) {
        let moved = |at: u32| at + tests.partition_point(|&test| test < at) as u32;
        let from = tests[0] as usize;
        let old = self.words.split_off(from);
        for (i, word) in old.into_iter().enumerate() {
            let at = (from + i) as u32;
            if tests.binary_search(&at).is_ok() {
                self.words.extend([word ^ 1 << 24 | 2 << 5, 0x1400_0000]);
            } else {
                self.words.push(word);
            }
        }
        for label in &mut self.labels[mark.labels..] {
            label.1 = moved(label.1);
        }
        for (at, reach, _) in &mut self.refs[mark.refs..] {
            let test = tests.binary_search(at).is_ok();
            *at = moved(*at);
            if test {
                (*at, *reach) = (*at + 1, Reach::Branch26);
            }
        }
    }
}

struct Names {
    locals: Vec<u32>,
    stubs: [u32; 5],
    others: Vec<(Label, u32)>,
}

impl Names {
    fn new(labels: &[(Label, u32)]) -> Names {
        let mut names = Names { locals: Vec::new(), stubs: [u32::MAX; 5], others: Vec::with_capacity(labels.len()) };
        for (label, at) in labels.iter().copied() {
            match label {
                Label::Local(_, n) => {
                    if names.locals.len() <= n as usize {
                        names.locals.resize(n as usize + 1, u32::MAX);
                    }
                    names.locals[n as usize] = at;
                }
                Label::Stub(_, which) => names.stubs[which as usize] = at,
                _ => names.others.push((label, at)),
            }
        }
        names.others.sort_unstable();
        names
    }

    fn at(&self, label: Label) -> Option<u32> {
        let at = match label {
            Label::Local(_, n) => self.locals.get(n as usize).copied()?,
            Label::Stub(_, which) => self.stubs[which as usize],
            _ => self.others[self.others.binary_search_by_key(&label, |&(label, _)| label).ok()?].1,
        };
        (at != u32::MAX).then_some(at)
    }
}

fn expanded(name: Macro, module: bool) -> Vec<u32> {
    let mut out = Out::Code(Code { module, ..Code::default() });
    let (inner, done) = (Label::Local(0, 0), Label::Local(0, 1));
    match name {
        Macro::Flush | Macro::Reload => {}
        Macro::FlushInline => {
            for pair in 0..7 {
                emit!(out, "\tstp w{}, w{}, [x19, #{}]", 2 * pair, 2 * pair + 1, 8 * pair);
            }
            emit!(out, "\tstr w14, [x19, #56]");
            emit!(out, "\tmrs x16, nzcv");
            emit!(out, "\trbit w16, w16");
            emit!(out, "\tmovz w17, #0x4081");
            emit!(out, "\tmovk w17, #0x20, lsl #16");
            emit!(out, "\tmul w16, w16, w17");
            emit!(out, "\tand w16, w16, #0x01010101");
            emit!(out, "\tstr w16, [x19, #64]");
            emit!(out, "\tstr w21, [x19, #72]");
            emit!(out, "\tstr w28, [x19, #84]");
        }
        Macro::ReloadInline => {
            for pair in 0..7 {
                emit!(out, "\tldp w{}, w{}, [x19, #{}]", 2 * pair, 2 * pair + 1, 8 * pair);
            }
            emit!(out, "\tldr w14, [x19, #56]");
            emit!(out, "\tldr w16, [x19, #64]");
            emit!(out, "\tmovz w17, #0x2010");
            emit!(out, "\tmovk w17, #0x8040, lsl #16");
            emit!(out, "\tmul w16, w16, w17");
            emit!(out, "\tand w16, w16, #0xf0000000");
            emit!(out, "\tmsr nzcv, x16");
            emit!(out, "\tldr w21, [x19, #72]");
            emit!(out, "\tldr w28, [x19, #84]");
        }
        Macro::Enter => {
            emit!(out, "\tstp x29, x30, [sp, #-112]!");
            emit!(out, "\tmov x29, sp");
            emit!(out, "\tstp x19, x20, [sp, #16]");
            emit!(out, "\tstp x21, x22, [sp, #32]");
            emit!(out, "\tstp x23, x24, [sp, #48]");
            emit!(out, "\tstp x25, x26, [sp, #64]");
            emit!(out, "\tstp xzr, x27, [sp, #80]");
            emit!(out, "\tstr x28, [sp, #96]");
            emit!(out, "\tmov x19, x0");
            emit!(out, "\tldr x20, [x19, #144]");
            emit!(out, "\tldr x24, [x19, #112]");
            emit!(out, "\tldr x25, [x19, #120]");
        }
        Macro::EnterInner => {
            emit!(out, "\tstp x29, x30, [sp, #-112]!");
            emit!(out, "\tmov x29, sp");
            emit!(out, "\tmov x16, #1");
            emit!(out, "\tstr x16, [sp, #80]");
        }
        Macro::Leave => {
            emit!(out, "\tldr x16, [sp, #80]");
            emit!(out, "\tcbnz x16, {inner}");
            for (at, first) in [(16, 19), (32, 21), (48, 23), (64, 25)] {
                emit!(out, "\tldp x{first}, x{}, [sp, #{at}]", first + 1);
            }
            if module {
                emit!(out, "\tldr x27, [sp, #88]");
            }
            emit!(out, "\tldr x28, [sp, #96]");
            emit!(out, "\tb {done}");
            emit!(out, "{inner}:");
            emit!(out, "\tmov x26, #0");
            emit!(out, "{done}:");
            emit!(out, "\tldp x29, x30, [sp], #112");
        }
    }
    out.settle(Mark::default(), true);
    out.into_code().words
}

fn bitmask(value: u64, x: bool) -> Option<u32> {
    let value = if x { value } else { (value & 0xFFFF_FFFF) | value << 32 };
    if value == 0 || value == u64::MAX {
        return None;
    }
    let mut size = 64;
    while size > 2 {
        let half = size / 2;
        let mask = (1u64 << half) - 1;
        if value & mask != value >> half & mask {
            break;
        }
        size = half;
    }
    let mask = u64::MAX >> (64 - size);
    let element = value & mask;
    let ones = element.count_ones();
    let run = |bits: u64| bits != 0 && (bits >> bits.trailing_zeros()) & ((bits >> bits.trailing_zeros()) + 1) == 0;
    let zeros = !element & mask;
    let start = if run(element) {
        element.trailing_zeros()
    } else if run(zeros) {
        zeros.trailing_zeros() + zeros.count_ones()
    } else {
        return None;
    };
    let imms = (!(size * 2 - 1) & 0x3F) | (ones - 1);
    Some(((size == 64) as u32) << 12 | ((size - start) % size) << 6 | imms)
}

fn shifted(by: Op) -> Option<u32> {
    match by {
        Op::Nil => Some(0),
        Op::Shift { kind, amount } => Some(kind << 22 | amount << 10),
        _ => None,
    }
}

fn encode(mnemonic: M, ops: &[Op; 5]) -> Option<u32> {
    use Op::*;
    use M::*;
    let sf = |x: bool| (x as u32) << 31;
    let is = |other: M| (mnemonic == other) as u32;
    let among = |others: &[M]| others.iter().position(|&other| other == mnemonic).map(|at| at as u32);
    Some(match (mnemonic, *ops) {
        (M::BCond(Cond(condition)), [To(_), ..]) => 0x5400_0000 | condition,
        (B, [To(_), ..]) => 0x1400_0000,
        (Bl, [To(_), ..]) => 0x9400_0000,
        (Cbz | Cbnz, [R { n, x, .. }, To(_), ..]) => 0x3400_0000 | sf(x) | is(Cbnz) << 24 | n,
        (Tbz | Tbnz, [R { n, .. }, Imm(bit), To(_), ..]) => 0x3600_0000 | (bit as u32 >> 5) << 31 | is(Tbnz) << 24 | (bit as u32 & 31) << 19 | n,
        (Adr, [R { n, .. }, To(_), ..]) => 0x1000_0000 | n,
        (Adrp, [R { n, .. }, To(_), ..]) => 0x9000_0000 | n,
        (Add, [R { n: d, .. }, R { n, .. }, Low(_), ..]) => 0x9100_0000 | n << 5 | d,
        (Ldr, [R { n, x, .. }, LowAt(base, _), ..]) => 0xB940_0000 | (x as u32) << 30 | base << 5 | n,
        (Br, [R { n, .. }, ..]) => 0xD61F_0000 | n << 5,
        (Blr, [R { n, .. }, ..]) => 0xD63F_0000 | n << 5,
        (Ret, [Nil, ..]) => 0xD65F_03C0,
        (Mrs, [R { n, .. }, Nzcv, ..]) => 0xD53B_4200 | n,
        (Msr, [Nzcv, R { n, .. }, ..]) => 0xD51B_4200 | n,
        (Movz | Movk, [R { n, x, .. }, Imm(value @ 0..=0xFFFF), by, ..]) => {
            let by = match by {
                Shift { kind: 0, amount } => amount / 16,
                _ => 0,
            };
            (if mnemonic == Movz { 0x5280_0000 } else { 0x7280_0000 }) | sf(x) | by << 21 | (value as u32) << 5 | n
        }
        (Mov, [R { n: d, x, sp }, R { n: m, sp: from, .. }, ..]) => {
            if sp || from { 0x1100_0000 | sf(x) | m << 5 | d } else { 0x2A00_03E0 | sf(x) | m << 16 | d }
        }
        (Mov, [R { n: d, x, .. }, Imm(value), ..]) => {
            let value = if x { value as u64 } else { value as u32 as u64 };
            let halves = if x { 4 } else { 2 };
            let all = if x { u64::MAX } else { 0xFFFF_FFFF };
            let one = |value: u64| (0..halves).find(|half| value & !(0xFFFF << (16 * half)) == 0).map(|half| half << 21 | ((value >> (16 * half)) as u32 & 0xFFFF) << 5);
            if let Some(field) = one(value) {
                0x5280_0000 | sf(x) | field | d
            } else if let Some(field) = one(!value & all) {
                0x1280_0000 | sf(x) | field | d
            } else {
                0x3200_03E0 | sf(x) | bitmask(value, x)? << 10 | d
            }
        }
        (Mvn, [R { n: d, x, .. }, R { n: m, .. }, by, ..]) => 0x2A20_03E0 | sf(x) | shifted(by)? | m << 16 | d,
        (Neg, [R { n: d, x, .. }, R { n: m, .. }, by, ..]) => 0x4B00_03E0 | sf(x) | shifted(by)? | m << 16 | d,
        (Cmp | Cmn | Tst, [first @ R { x, .. }, second, third, ..]) => {
            let name = [Subs, Adds, Ands][among(&[Cmp, Cmn, Tst])? as usize];
            encode(name, &[R { n: 31, x, sp: false }, first, second, third, Nil])?
        }
        (Add | Adds | Sub | Subs, [R { n: d, x, sp }, R { n, sp: from, .. }, second, by, ..]) => {
            let (minus, flags) = (matches!(mnemonic, Sub | Subs) as u32, matches!(mnemonic, Adds | Subs) as u32);
            match second {
                Imm(value) => {
                    let (minus, value) = if value < 0 { (minus ^ 1, -value) } else { (minus, value) };
                    let (up, value) = match by {
                        Shift { kind: 0, amount: 12 } => (1, value),
                        _ if value > 4095 && value & 0xFFF == 0 => (1, value >> 12),
                        _ => (0, value),
                    };
                    if value > 4095 {
                        return None;
                    }
                    0x1100_0000 | sf(x) | minus << 30 | flags << 29 | up << 22 | (value as u32) << 10 | n << 5 | d
                }
                R { n: m, x: wide, .. } => match by {
                    Extend { option, amount } => 0x0B20_0000 | sf(x) | minus << 30 | flags << 29 | m << 16 | option << 13 | amount << 10 | n << 5 | d,
                    Nil if sp || from => 0x0B20_0000 | sf(x) | minus << 30 | flags << 29 | m << 16 | (2 + wide as u32) << 13 | n << 5 | d,
                    _ => 0x0B00_0000 | sf(x) | minus << 30 | flags << 29 | shifted(by)? | m << 16 | n << 5 | d,
                },
                _ => return None,
            }
        }
        (And | Ands | Orr | Eor | Bic | Bics | Orn | Eon, [R { n: d, x, .. }, R { n, .. }, second, by, ..]) => {
            let (operation, not) = [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 1)][among(&[And, Bic, Orr, Orn, Eor, Eon, Ands, Bics])? as usize];
            match second {
                Imm(value) => 0x1200_0000 | sf(x) | operation << 29 | bitmask(if not == 1 { !value } else { value } as u64, x)? << 10 | n << 5 | d,
                R { n: m, .. } => 0x0A00_0000 | sf(x) | operation << 29 | not << 21 | shifted(by)? | m << 16 | n << 5 | d,
                _ => return None,
            }
        }
        (Adc | Adcs | Sbc | Sbcs, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, ..]) => {
            0x1A00_0000 | sf(x) | (matches!(mnemonic, Sbc | Sbcs) as u32) << 30 | (matches!(mnemonic, Adcs | Sbcs) as u32) << 29 | m << 16 | n << 5 | d
        }
        (Lsl | Lsr | Asr | Ror, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, ..]) => 0x1AC0_2000 | sf(x) | m << 16 | among(&[Lsl, Lsr, Asr, Ror])? << 10 | n << 5 | d,
        (Lsl, [d, n @ R { x, .. }, Imm(by), ..]) => {
            let bits = if x { 64 } else { 32 };
            encode(Ubfm, &[d, n, Imm((bits - by) % bits), Imm(bits - 1 - by), Nil])?
        }
        (Lsr, [d, n @ R { x, .. }, Imm(by), ..]) => encode(Ubfm, &[d, n, Imm(by), Imm(if x { 63 } else { 31 }), Nil])?,
        (Asr, [d, n @ R { x, .. }, Imm(by), ..]) => encode(Sbfm, &[d, n, Imm(by), Imm(if x { 63 } else { 31 }), Nil])?,
        (Ror, [d, n, by @ Imm(_), ..]) => encode(Extr, &[d, n, n, by, Nil])?,
        (Extr, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, Imm(by), _]) => 0x1380_0000 | sf(x) | (x as u32) << 22 | m << 16 | (by as u32) << 10 | n << 5 | d,
        (Ubfx | Sbfx | Bfxil, [d, n, Imm(low), Imm(width), _]) => encode([Ubfm, Sbfm, Bfm][among(&[Ubfx, Sbfx, Bfxil])? as usize], &[d, n, Imm(low), Imm(low + width - 1), Nil])?,
        (Bfi | Ubfiz | Sbfiz, [d, n @ R { x, .. }, Imm(low), Imm(width), _]) => {
            let bits = if x { 64 } else { 32 };
            encode([Bfm, Ubfm, Sbfm][among(&[Bfi, Ubfiz, Sbfiz])? as usize], &[d, n, Imm((bits - low) % bits), Imm(width - 1), Nil])?
        }
        (Uxtb | Uxth, [d, n, ..]) => encode(Ubfm, &[d, n, Imm(0), Imm(if mnemonic == Uxtb { 7 } else { 15 }), Nil])?,
        (Sxtb | Sxth | Sxtw, [d, n, ..]) => encode(Sbfm, &[d, n, Imm(0), Imm([7, 15, 31][among(&[Sxtb, Sxth, Sxtw])? as usize]), Nil])?,
        (Sbfm | Bfm | Ubfm, [R { n: d, x, .. }, R { n, .. }, Imm(immr), Imm(imms), _]) => {
            0x1300_0000 | sf(x) | among(&[Sbfm, Bfm, Ubfm])? << 29 | (x as u32) << 22 | (immr as u32) << 16 | (imms as u32) << 10 | n << 5 | d
        }
        (Csel | Csinc | Csinv | Csneg, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, When(when), _]) => {
            let kind = among(&[Csel, Csinc, Csinv, Csneg])?;
            0x1A80_0000 | sf(x) | (kind >> 1) << 30 | m << 16 | when.0 << 12 | (kind & 1) << 10 | n << 5 | d
        }
        (Cset | Csetm, [R { n: d, x, .. }, When(when), ..]) => (if mnemonic == Cset { 0x1A9F_07E0 } else { 0x5A9F_03E0 }) | sf(x) | (when.0 ^ 1) << 12 | d,
        (Ccmp | Ccmn, [R { n, x, .. }, second, Imm(flags), When(when), _]) => {
            let (field, immediate) = match second {
                Imm(value) => (value as u32 & 31, 1),
                R { n: m, .. } => (m, 0),
                _ => return None,
            };
            0x3A40_0000 | sf(x) | is(Ccmp) << 30 | field << 16 | when.0 << 12 | immediate << 11 | n << 5 | flags as u32
        }
        (Clz | Rbit | Rev16 | Rev, [R { n: d, x, .. }, R { n, .. }, ..]) => {
            let kind = [0, 1, 2 + x as u32, 4][among(&[Rbit, Rev16, Rev, Clz])? as usize];
            0x5AC0_0000 | sf(x) | kind << 10 | n << 5 | d
        }
        (Mul | Mneg, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, ..]) => 0x1B00_7C00 | sf(x) | is(Mneg) << 15 | m << 16 | n << 5 | d,
        (Madd | Msub, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, R { n: a, .. }, _]) => 0x1B00_0000 | sf(x) | is(Msub) << 15 | m << 16 | a << 10 | n << 5 | d,
        (Smull | Umull, [R { n: d, .. }, R { n, .. }, R { n: m, .. }, ..]) => 0x9B20_7C00 | is(Umull) << 23 | m << 16 | n << 5 | d,
        (Smaddl | Umaddl | Smsubl | Umsubl, [R { n: d, .. }, R { n, .. }, R { n: m, .. }, R { n: a, .. }, _]) => {
            0x9B20_0000 | (matches!(mnemonic, Umaddl | Umsubl) as u32) << 23 | (matches!(mnemonic, Smsubl | Umsubl) as u32) << 15 | m << 16 | a << 10 | n << 5 | d
        }
        (Sdiv | Udiv, [R { n: d, x, .. }, R { n, .. }, R { n: m, .. }, ..]) => 0x1AC0_0800 | sf(x) | is(Sdiv) << 10 | m << 16 | n << 5 | d,
        (Fmov, [F { n: d, size }, F { n, .. }, ..]) => 0x1E20_4000 | (size - 2) << 22 | n << 5 | d,
        (Fmov, [F { n: d, size }, R { n, x, .. }, ..]) => 0x1E27_0000 | sf(x) | (size - 2) << 22 | n << 5 | d,
        (Fmov, [R { n: d, x, .. }, F { n, size }, ..]) => 0x1E26_0000 | sf(x) | (size - 2) << 22 | n << 5 | d,
        (Fabs | Fneg | Fsqrt, [F { n: d, size }, F { n, .. }, ..]) => 0x1E20_4000 | (size - 2) << 22 | (1 + among(&[Fabs, Fneg, Fsqrt])?) << 15 | n << 5 | d,
        (Fcvt, [F { n: d, size: to }, F { n, size: from }, ..]) => 0x1E22_4000 | (from - 2) << 22 | (to - 2) << 15 | n << 5 | d,
        (Fmul | Fdiv | Fadd | Fsub | Fmax | Fmin | Fmaxnm | Fminnm | Fnmul, [F { n: d, size }, F { n, .. }, F { n: m, .. }, ..]) => {
            0x1E20_0800 | (size - 2) << 22 | m << 16 | among(&[Fmul, Fdiv, Fadd, Fsub, Fmax, Fmin, Fmaxnm, Fminnm, Fnmul])? << 12 | n << 5 | d
        }
        (Fmadd | Fmsub | Fnmadd | Fnmsub, [F { n: d, size }, F { n, .. }, F { n: m, .. }, F { n: a, .. }, _]) => {
            let kind = among(&[Fmadd, Fmsub, Fnmadd, Fnmsub])?;
            0x1F00_0000 | (size - 2) << 22 | (kind >> 1) << 21 | m << 16 | (kind & 1) << 15 | a << 10 | n << 5 | d
        }
        (Fcmp | Fcmpe, [F { n, size }, second, ..]) => {
            let (m, zero) = match second {
                F { n: m, .. } => (m, 0),
                Zero => (0, 1),
                _ => return None,
            };
            0x1E20_2000 | (size - 2) << 22 | m << 16 | n << 5 | is(Fcmpe) << 4 | zero << 3
        }
        (Fcsel, [F { n: d, size }, F { n, .. }, F { n: m, .. }, When(when), _]) => 0x1E20_0C00 | (size - 2) << 22 | m << 16 | when.0 << 12 | n << 5 | d,
        (Scvtf | Ucvtf, [F { n: d, size }, R { n, x, .. }, ..]) => 0x1E22_0000 | sf(x) | (size - 2) << 22 | is(Ucvtf) << 16 | n << 5 | d,
        (Fcvtzs | Fcvtzu, [R { n: d, x, .. }, F { n, size }, ..]) => 0x1E38_0000 | sf(x) | (size - 2) << 22 | is(Fcvtzu) << 16 | n << 5 | d,
        (Fcvtns | Fcvtnu, [R { n: d, x, .. }, F { n, size }, ..]) => 0x1E20_0000 | sf(x) | (size - 2) << 22 | is(Fcvtnu) << 16 | n << 5 | d,
        (Shadd | Sqadd | Shsub | Sqsub | Uhadd | Uqadd | Uhsub | Uqsub, [V { n: d, q, size }, V { n, .. }, V { n: m, .. }, ..]) => {
            let at = among(&[Shadd, Sqadd, Shsub, Sqsub, Uhadd, Uqadd, Uhsub, Uqsub])?;
            0x0E20_0400 | (q as u32) << 30 | (at >> 2) << 29 | size << 22 | m << 16 | [0, 1, 4, 5][at as usize & 3] << 11 | n << 5 | d
        }
        (Sqxtn | Sqxtun | Uqxtn, [F { n: d, size }, F { n, .. }, ..]) => [0x5E21_4800, 0x7E21_2800, 0x7E21_4800][among(&[Sqxtn, Sqxtun, Uqxtn])? as usize] | size << 22 | n << 5 | d,
        (Ldp | Stp, [first, second, Mem { base, offset, mode }, ..]) => {
            let (a, b, kind, scale) = match (first, second) {
                (R { n: a, x, .. }, R { n: b, .. }) => (a, b, 0x2800_0000 | (x as u32) << 31, 2 + x as u32),
                (F { n: a, size }, F { n: b, .. }) => (a, b, 0x2C00_0000 | (size - 2) << 30, size),
                _ => return None,
            };
            if offset & ((1 << scale) - 1) != 0 || !(-64..64).contains(&(offset >> scale)) {
                return None;
            }
            kind | [2, 3, 1][mode as usize] << 23 | is(Ldp) << 22 | ((offset >> scale) as u32 & 0x7F) << 15 | b << 10 | base << 5 | a
        }
        (Ldaxr | Ldaxrb | Ldaxrh, [R { n, x, .. }, Mem { base, offset: 0, mode: 0 }, ..]) => {
            0x085F_FC00 | (if mnemonic == Ldaxr { 2 + x as u32 } else { is(Ldaxrh) }) << 30 | base << 5 | n
        }
        (Stlxr | Stlxrb | Stlxrh, [R { n: done, .. }, R { n, x, .. }, Mem { base, offset: 0, mode: 0 }, ..]) => {
            0x0800_FC00 | (if mnemonic == Stlxr { 2 + x as u32 } else { is(Stlxrh) }) << 30 | done << 16 | base << 5 | n
        }
        (Ldr | Str | Ldrb | Strb | Ldrh | Strh | Ldrsb | Ldrsh | Ldrsw, [data, address, ..]) => {
            let load = !matches!(mnemonic, Str | Strb | Strh) as u32;
            let (n, size, operation) = match (data, mnemonic) {
                (F { n, size }, Ldr | Str) => (n, size, 0x3C00_0000 | (size & 3) << 30 | (if size == 4 { 2 + load } else { load }) << 22),
                (R { n, .. }, Ldrb | Strb) => (n, 0, 0x3800_0000 | load << 22),
                (R { n, .. }, Ldrh | Strh) => (n, 1, 0x7800_0000 | load << 22),
                (R { n, x, .. }, Ldrsb) => (n, 0, 0x3800_0000 | (3 - x as u32) << 22),
                (R { n, x, .. }, Ldrsh) => (n, 1, 0x7800_0000 | (3 - x as u32) << 22),
                (R { n, .. }, Ldrsw) => (n, 2, 0xB880_0000),
                (R { n, x, .. }, Ldr | Str) => (n, 2 + x as u32, 0xB800_0000 | (x as u32) << 30 | load << 22),
                _ => return None,
            };
            match address {
                Mem { base, offset, mode: 0 } if offset >= 0 && offset & ((1 << size) - 1) == 0 && offset >> size < 4096 => operation | 0x0100_0000 | ((offset >> size) as u32) << 10 | base << 5 | n,
                Mem { base, offset, mode } if (-256..256).contains(&offset) => operation | (offset as u32 & 0x1FF) << 12 | [0, 3, 1][mode as usize] << 10 | base << 5 | n,
                Index { base, index, option } => operation | 0x0020_0800 | index << 16 | (option & 7) << 13 | (option >> 3) << 12 | base << 5 | n,
                _ => return None,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32 % n
        }

        fn register(&mut self, x: bool) -> Op {
            Op::R { n: self.below(32), x, sp: false }
        }

        fn value(&mut self, x: bool) -> i64 {
            let any = (self.below(1 << 16) as u64) << 48 | (self.below(1 << 16) as u64) << 32 | (self.below(1 << 16) as u64) << 16 | self.below(1 << 16) as u64;
            let run = (u64::MAX >> self.below(64)).rotate_right(self.below(64));
            let value = match self.below(6) {
                0 => self.below(4096) as u64,
                1 => (self.below(4096) as u64) << 12,
                2 => 1 << self.below(64),
                3 => run,
                4 => (run & 0xFF) * 0x0101_0101_0101_0101,
                _ => any,
            };
            if x { value as i64 } else { value as u32 as i64 }
        }
    }

    fn operands(r: &mut Random, mnemonic: M) -> [Op; 5] {
        use M::*;
        use Op::{Imm, Nil};
        let x = r.below(2) == 1;
        let bits = if x { 64 } else { 32 };
        let float = |r: &mut Random, size: u32| Op::F { n: r.below(32), size };
        let size = 2 + r.below(2);
        let when = Op::When(Cond(r.below(14)));
        let shift = |r: &mut Random, kinds: u32| if r.below(2) == 0 { Nil } else { Op::Shift { kind: r.below(kinds), amount: r.below(bits) } };
        let amount = |r: &mut Random| Imm(r.below(bits) as i64);
        let (d, n, m, a) = (r.register(x), r.register(x), r.register(x), r.register(x));
        let (wn, wm) = (r.register(false), r.register(false));
        let base = r.below(32);
        match mnemonic {
            B | Bl | Cbz | Cbnz | Tbz | Tbnz | Adr | Adrp | BCond(_) => [Op::To(Label::Local(0, 0)); 5],
            Add | Adds | Sub | Subs if r.below(3) == 0 => {
                let operand = |r: &mut Random| Op::R { n: r.below(31), x, sp: false };
                [operand(r), operand(r), Imm(if r.below(2) == 0 { r.below(4096) } else { r.below(4096) << 12 } as i64), Nil, Nil]
            }
            Add | Sub if x && r.below(3) == 0 => [Op::R { n: r.below(31), x, sp: false }, Op::R { n: r.below(31), x, sp: false }, wm, Op::Extend { option: [0, 1, 2, 4, 5, 6][r.below(6) as usize], amount: r.below(5) }, Nil],
            Add | Adds | Sub | Subs => [d, n, m, shift(r, 3), Nil],
            Cmp | Cmn if r.below(2) == 0 => [Op::R { n: r.below(31), x, sp: false }, Imm(r.below(4096) as i64), Nil, Nil, Nil],
            Cmp | Cmn => [n, m, shift(r, 3), Nil, Nil],
            And | Orr | Eor | Ands if r.below(2) == 0 => [Op::R { n: r.below(31), x, sp: false }, n, Imm(r.value(x)), Nil, Nil],
            Tst if r.below(2) == 0 => [n, Imm(r.value(x)), Nil, Nil, Nil],
            And | Orr | Eor | Ands | Bic | Bics | Orn | Eon => [d, n, m, shift(r, 4), Nil],
            Tst => [n, m, shift(r, 4), Nil, Nil],
            Mvn => [d, m, shift(r, 4), Nil, Nil],
            Neg => [d, m, shift(r, 3), Nil, Nil],
            Mov if r.below(2) == 0 => [Op::R { n: r.below(31), x, sp: false }, Imm(r.value(x)), Nil, Nil, Nil],
            Mov => [d, m, Nil, Nil, Nil],
            Movz | Movk => [d, Imm(r.below(1 << 16) as i64), if r.below(2) == 0 { Nil } else { Op::Shift { kind: 0, amount: 16 * r.below(bits / 16) } }, Nil, Nil],
            Adc | Adcs | Sbc | Sbcs | Mul | Mneg | Sdiv | Udiv => [d, n, m, Nil, Nil],
            Lsl | Lsr | Asr | Ror if r.below(2) == 0 => [d, n, amount(r), Nil, Nil],
            Lsl | Lsr | Asr | Ror => [d, n, m, Nil, Nil],
            Extr => [d, n, m, amount(r), Nil],
            Sbfm | Bfm | Ubfm => [d, n, amount(r), amount(r), Nil],
            Ubfx | Sbfx | Bfxil | Bfi | Ubfiz | Sbfiz => {
                let low = r.below(bits);
                [d, n, Imm(low as i64), Imm(1 + r.below(bits - low) as i64), Nil]
            }
            Uxtb | Uxth => [wn, wm, Nil, Nil, Nil],
            Sxtb | Sxth => [d, wn, Nil, Nil, Nil],
            Sxtw => [r.register(true), wn, Nil, Nil, Nil],
            Csel | Csinc | Csinv | Csneg => [d, n, m, when, Nil],
            Cset | Csetm => [d, when, Nil, Nil, Nil],
            Ccmp | Ccmn => [n, if r.below(2) == 0 { m } else { Imm(r.below(32) as i64) }, Imm(r.below(16) as i64), when, Nil],
            Clz | Rbit | Rev16 | Rev => [d, n, Nil, Nil, Nil],
            Madd | Msub => [d, n, m, a, Nil],
            Smull | Umull => [r.register(true), wn, wm, Nil, Nil],
            Smaddl | Umaddl | Smsubl | Umsubl => [r.register(true), wn, wm, r.register(true), Nil],
            Br | Blr => [r.register(true), Nil, Nil, Nil, Nil],
            Ret => [Nil; 5],
            Mrs => [r.register(true), Op::Nzcv, Nil, Nil, Nil],
            Msr => [Op::Nzcv, r.register(true), Nil, Nil, Nil],
            Fmov => match r.below(3) {
                0 => [float(r, size), float(r, size), Nil, Nil, Nil],
                1 => [float(r, 2 + x as u32), n, Nil, Nil, Nil],
                _ => [d, float(r, 2 + x as u32), Nil, Nil, Nil],
            },
            Fabs | Fneg | Fsqrt => [float(r, size), float(r, size), Nil, Nil, Nil],
            Fcvt => [float(r, size), float(r, 5 - size), Nil, Nil, Nil],
            Fmul | Fdiv | Fadd | Fsub | Fmax | Fmin | Fmaxnm | Fminnm | Fnmul => [float(r, size), float(r, size), float(r, size), Nil, Nil],
            Fmadd | Fmsub | Fnmadd | Fnmsub => [float(r, size), float(r, size), float(r, size), float(r, size), Nil],
            Fcmp | Fcmpe => [float(r, size), if r.below(4) == 0 { Op::Zero } else { float(r, size) }, Nil, Nil, Nil],
            Fcsel => [float(r, size), float(r, size), float(r, size), when, Nil],
            Scvtf | Ucvtf => [float(r, size), n, Nil, Nil, Nil],
            Fcvtzs | Fcvtzu | Fcvtns | Fcvtnu => [d, float(r, size), Nil, Nil, Nil],
            Shadd | Sqadd | Shsub | Sqsub | Uhadd | Uqadd | Uhsub | Uqsub => {
                let (q, size) = (r.below(2) == 1, r.below(2));
                [(); 5].map(|_| Op::V { n: r.below(32), q, size }).map(|op| op).into_iter().take(3).chain([Nil, Nil]).collect::<Vec<_>>().try_into().unwrap()
            }
            Sqxtn | Sqxtun | Uqxtn => {
                let size = r.below(3);
                [float(r, size), float(r, size + 1), Nil, Nil, Nil]
            }
            Ldaxr | Ldaxrb | Ldaxrh => [Op::R { n: r.below(31), x: x && mnemonic == Ldaxr, sp: false }, Op::Mem { base, offset: 0, mode: 0 }, Nil, Nil, Nil],
            Stlxr | Stlxrb | Stlxrh => {
                let done = (0..31).find(|&n| n != base).unwrap();
                [Op::R { n: done, x: false, sp: false }, Op::R { n: 30, x: x && mnemonic == Stlxr, sp: false }, Op::Mem { base, offset: 0, mode: 0 }, Nil, Nil]
            }
            Ldp | Stp => {
                let (kind, scale) = (r.below(2), 2 + x as i64);
                let first = r.below(31);
                let pair = |n: u32| if kind == 0 { Op::R { n, x, sp: false } } else { Op::F { n, size: 2 + x as u32 } };
                let mode = r.below(3);
                let base = (0..32).map(|i| (base + i) % 32).find(|&at| at == 31 || at != first && at != (first + 1) % 31).unwrap();
                [pair(first), pair((first + 1) % 31), Op::Mem { base, offset: (r.below(128) as i64 - 64) << scale, mode }, Nil, Nil]
            }
            Ldr | Str | Ldrb | Strb | Ldrh | Strh | Ldrsb | Ldrsh | Ldrsw => {
                let n = r.below(31);
                let float = matches!(mnemonic, Ldr | Str) && r.below(2) == 0;
                let size = r.below(5);
                let (data, scale) = match mnemonic {
                    _ if float => (Op::F { n, size }, size),
                    Ldr | Str => (Op::R { n, x, sp: false }, 2 + x as u32),
                    Ldrsw => (Op::R { n, x: true, sp: false }, 2),
                    Ldrsb | Ldrsh => (Op::R { n, x, sp: false }, matches!(mnemonic, Ldrsh) as u32),
                    _ => (Op::R { n, x: false, sp: false }, matches!(mnemonic, Ldrh | Strh) as u32),
                };
                let base = if base == n && !float { 31 } else { base };
                let address = match r.below(4) {
                    0 => Op::Mem { base, offset: (r.below(4096) as i64) << scale, mode: 0 },
                    1 => Op::Mem { base, offset: r.below(512) as i64 - 256, mode: 1 + r.below(2) },
                    2 => Op::Mem { base, offset: -(r.below(256) as i64), mode: 0 },
                    _ => Op::Index { base, index: r.below(32), option: [2, 6][r.below(2) as usize] | if scale == 2 && !float { 8 * r.below(2) } else { 0 } },
                };
                [data, address, Nil, Nil, Nil]
            }
        }
    }

    fn written(op: &Op) -> String {
        let general = |n: u32, x: bool, sp: bool| match (n, x) {
            (31, _) if sp => "sp".to_owned(),
            (31, true) => "xzr".to_owned(),
            (31, false) => "wzr".to_owned(),
            _ => Reg { n, x }.to_string(),
        };
        const EXTENSIONS: [&str; 8] = ["uxtb", "uxth", "uxtw", "uxtx", "sxtb", "sxth", "sxtw", "sxtx"];
        match *op {
            Op::R { n, x, sp } => general(n, x, sp),
            Op::F { n, size } => format!("{}{n}", ["b", "h", "s", "d", "q"][size as usize]),
            Op::V { n, q, size } => format!("v{n}.{}", [["8b", "4h"], ["16b", "8h"]][q as usize][size as usize]),
            Op::Imm(value) => format!("#{value}"),
            Op::Zero => "#0.0".to_owned(),
            Op::Mem { base, offset, mode } => {
                let base = general(base, true, true);
                [format!("[{base}, #{offset}]"), format!("[{base}, #{offset}]!"), format!("[{base}], #{offset}")][mode as usize].clone()
            }
            Op::Index { base, index, option } => format!("[{}, {}, {}{}]", general(base, true, true), general(index, false, false), EXTENSIONS[option as usize & 7], if option & 8 != 0 { " #2" } else { "" }),
            Op::Shift { kind, amount } => format!("{} #{amount}", ["lsl", "lsr", "asr", "ror"][kind as usize]),
            Op::Extend { option, amount } => format!("{} #{amount}", EXTENSIONS[option as usize]),
            Op::When(condition) => condition.to_string(),
            Op::Nzcv => "nzcv".to_owned(),
            _ => unreachable!(),
        }
    }

    #[test]
    #[ignore = "needs an AArch64 assembler in RECOMP_AS, run with --ignored"]
    fn every_form_is_the_assemblers() {
        let assembler = std::env::var("RECOMP_AS").unwrap();
        let count: usize = std::env::var("RECOMP_FUZZ").ok().and_then(|count| count.parse().ok()).unwrap_or(200_000);
        let mut r = Random(0x9E37_79B9_7F4A_7C15);
        let (mut lines, mut words, mut refused) = (String::new(), Vec::new(), Vec::new());
        let mut asked = std::collections::BTreeMap::new();
        while words.len() + refused.len() < count {
            let mnemonic = EVERY[r.below(EVERY.len() as u32) as usize];
            let ops = operands(&mut r, mnemonic);
            if matches!(ops[0], Op::To(_)) {
                continue;
            }
            let line = format!("\t{mnemonic} {}\n", ops.iter().take_while(|op| **op != Op::Nil).map(written).collect::<Vec<_>>().join(", "));
            *asked.entry(mnemonic.to_string()).or_insert(0) += 1;
            match encode(mnemonic, &ops) {
                Some(word) => {
                    words.push((word, line.clone()));
                    lines.push_str(&line);
                }
                None => refused.push(line),
            }
        }
        let object = std::env::temp_dir().join(format!("forms-{}.o", std::process::id()));
        let assemble = |text: &str| {
            let mut child = Command::new(&assembler).arg("-o").arg(&object).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            let text = text.to_owned();
            let fed = std::thread::spawn(move || std::io::Write::write_all(&mut input, text.as_bytes()).unwrap());
            let output = child.wait_with_output().unwrap();
            fed.join().unwrap();
            String::from_utf8(output.stderr).unwrap()
        };
        let complaints = assemble(&lines);
        assert!(complaints.is_empty(), "{}", complaints.lines().take(20).collect::<Vec<_>>().join("\n"));
        let theirs = crate::codegen::bare::text_of(&std::fs::read(&object).unwrap());
        assert_eq!(theirs.len(), words.len());
        let wrong: Vec<_> = words.iter().zip(&theirs).filter(|((ours, _), theirs)| ours != *theirs).collect();
        assert!(wrong.is_empty(), "{} wrong, {:08X?}", wrong.len(), &wrong[..wrong.len().min(10)]);
        let complaints = assemble(&refused.concat());
        let errors = complaints.lines().filter(|line| line.contains("Error:")).count();
        println!("{} words of {} mnemonics are the assembler's; {} lines refused, {errors} by the assembler too", words.len(), asked.len(), refused.len());
        assert_eq!(errors, refused.len());
        let _ = std::fs::remove_file(object);
    }
}
