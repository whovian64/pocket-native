use std::collections::{BTreeMap, BTreeSet, HashMap};

use recomp_abi::pieces::{self, Contents, Unit};
use recomp_emit::emit;

use super::a64::direct;
use super::words::{led, Code, Label, Mark, Out, Reach, Sub};
use crate::arm::Flow;
use crate::discover::{decode, Finder, Function, Mode, Places, Program, Source};

const MOST: usize = 2_000;

pub struct Part<'a> {
    program: &'a Program,
    finder: Finder<'a>,
    left: BTreeMap<u32, Function>,
    blocks: Places,
    jumped: Vec<u32>,
}

pub struct Chunk {
    pub unit: usize,
    pub steady: bool,
    pub functions: Vec<(u32, Function)>,
    pub instructions: usize,
}

pub enum Next {
    Translate(Chunk),
    Hot(Chunk),
    Looking,
    Done,
}

pub type Taken = Vec<(usize, u32, Vec<u32>)>;

const LOOKED: usize = 50_000;

pub struct Work<'a> {
    pub parts: Vec<Part<'a>>,
    looking: bool,
    pub found: usize,
}

impl<'a> Work<'a> {
    pub fn new(programs: &'a [(String, Program)]) -> Work<'a> {
        let part = |(_, program): &'a (String, Program)| Part {
            program,
            finder: Finder::new(program),
            left: BTreeMap::new(),
            blocks: Places::new(&program.text),
            jumped: Vec::new(),
        };
        Work { parts: programs.iter().map(part).collect(), looking: true, found: 0 }
    }

    pub fn had(&mut self, piece: &Contents) {
        for (part, unit) in self.parts.iter_mut().zip(&piece.units) {
            unit.blocks.iter().for_each(|&[address, _]| part.blocks.put(address));
        }
        for &[address, unit] in &piece.wants {
            if let Some(part) = self.parts.get_mut(unit as usize) {
                part.jumped.push(address);
            }
        }
    }

    pub fn next(&mut self, hot: &[u32], size: usize) -> Next {
        let hot = self.hot(hot, size);
        if hot.instructions > 0 {
            return Next::Hot(hot);
        }
        if self.looking {
            let part = self.parts.iter_mut().find_map(|part| part.finder.look(LOOKED).then_some(()));
            self.looking = part.is_some();
            self.take_found();
            return Next::Looking;
        }
        for unit in 0..self.parts.len() {
            let mut chunk = Chunk { unit, steady: self.parts.len() == 1, functions: Vec::new(), instructions: 0 };
            let part = &mut self.parts[unit];
            while chunk.instructions < size {
                let Some((entry, function)) = part.left.pop_first() else { break };
                part.add(&mut chunk, entry, function);
            }
            if chunk.instructions > 0 || part.missing(&mut chunk, size) {
                return Next::Translate(chunk);
            }
        }
        Next::Done
    }

    fn take_found(&mut self) {
        for part in &mut self.parts {
            for (entry, function) in part.finder.take() {
                self.found += function.instructions.len();
                part.left.insert(entry, function);
            }
        }
    }

    fn hot(&mut self, hot: &[u32], size: usize) -> Chunk {
        let mut chunk = Chunk { unit: 0, steady: self.parts.len() == 1, functions: Vec::new(), instructions: 0 };
        for &address in hot {
            let Some(entry) = self.parts[0].finder.at(address) else { continue };
            self.take_found();
            let part = &mut self.parts[0];
            if let Some(function) = part.left.remove(&entry) {
                part.add(&mut chunk, entry, function);
            }
            if chunk.instructions >= size {
                break;
            }
        }
        chunk
    }
}

impl Part<'_> {
    fn add(&mut self, chunk: &mut Chunk, entry: u32, function: Function) {
        let finder = &self.finder;
        let mut pieces: Vec<(Vec<u32>, BTreeSet<u32>)> = Vec::new();
        let (mut taken, mut last) = (false, None);
        let named = |address| function.mode.named(address);
        let (entry, least) = (entry & !1, if function.mode == Mode::Arm { 4 } else { 2 });
        for &address in &function.instructions {
            if finder.is_label(named(address)) || last.is_none_or(|last: u32| address - last > 4 || address - last < least) {
                taken = !self.blocks.has(named(address));
                if taken {
                    if pieces.last().is_none_or(|(instructions, _)| instructions.len() >= MOST) {
                        pieces.push(Default::default());
                    }
                    self.blocks.put(named(address));
                    pieces.last_mut().expect("just made").1.insert(address);
                }
            }
            if taken {
                pieces.last_mut().expect("it has a label").0.push(address);
            }
            last = Some(address);
        }
        for (instructions, labels) in pieces {
            let Some(&first) = labels.first() else { continue };
            let start = if labels.contains(&entry) { entry } else { first };
            chunk.instructions += instructions.len();
            chunk.functions.push((start, Function { source: function.source, mode: function.mode, instructions, labels }));
        }
    }

    fn missing(&mut self, chunk: &mut Chunk, size: usize) -> bool {
        while let Some(address) = self.jumped.pop_if(|_| chunk.instructions < size) {
            if !self.blocks.has(address) {
                self.block_from(chunk, address);
            }
        }
        chunk.instructions > 0
    }

    fn block_from(&mut self, chunk: &mut Chunk, address: u32) {
        let (start, mode) = if address & 1 == 0 { (address, Mode::Arm) } else { (address & !1, Mode::Thumb) };
        self.blocks.put(mode.named(start));
        let (mut instructions, mut labels, mut address) = (Vec::new(), BTreeSet::from([start]), start);
        while instructions.len() < MOST && (address == start || !self.blocks.has(mode.named(address))) {
            let Some((instruction, size)) = decode(&self.program.text, address, mode) else { break };
            if instruction.flow == Flow::Undefined {
                break;
            }
            instructions.push(address);
            address += size;
            let comes_back = match instruction.flow {
                Flow::Branch { link, .. } | Flow::BranchRegister { link, .. } => link,
                Flow::CallOtherMode { .. } | Flow::Svc => true,
                Flow::Return | Flow::IndirectJump | Flow::JumpTable | Flow::AddressTable { .. } | Flow::LoadPcLiteral { .. } => false,
                Flow::Undefined | Flow::LiteralLoad { .. } | Flow::Other => continue,
            };
            if !comes_back && !instruction.is_conditional() {
                break;
            }
            if comes_back && !self.blocks.has(mode.named(address)) {
                labels.insert(address);
                self.blocks.put(mode.named(address));
            } else if comes_back {
                break;
            }
        }
        if instructions.is_empty() {
            return;
        }
        labels.retain(|label| instructions.binary_search(label).is_ok());
        chunk.instructions += instructions.len();
        chunk.functions.push((start, Function { source: Source::Hint, mode, instructions, labels }));
    }
}

#[derive(Default)]
pub struct Piece {
    code: Code,
    pub taken: Taken,
    pub left: direct::Left,
}

fn functions(out: &mut Out, program: &Program, chunk: &Chunk, left: &mut direct::Left) -> Taken {
    let mut taken = Taken::new();
    for (entry, function) in &chunk.functions {
        let mark = out.mark();
        let blocks = direct::function(out, program, *entry, function, &function.labels, chunk.unit as u32, chunk.steady, left);
        if blocks.is_empty() {
            out.truncate(mark);
        } else {
            let bit = (function.mode == Mode::Thumb) as u32;
            taken.push((chunk.unit, *entry | bit, blocks.into_iter().map(|block| block | bit).collect()));
        }
    }
    taken
}

pub fn write(program: &Program, chunk: &Chunk) -> Result<Piece, String> {
    let mut out = Out::code_of(chunk.unit > 0);
    let mut left = direct::Left::new();
    let taken = functions(&mut out, program, chunk, &mut left);
    out.settle(Mark::default(), true);
    let code = out.into_code();
    match code.failed {
        Some(mnemonic) => Err(format!("a {mnemonic} there is no word for, or whose way is too far")),
        None => Ok(Piece { code, taken, left }),
    }
}

impl Piece {
    pub fn add(&mut self, other: Piece) {
        let mut out = Out::Code(std::mem::take(&mut self.code));
        out.append(&Out::Code(other.code));
        self.code = out.into_code();
        self.taken.extend(other.taken);
        other.left.into_iter().for_each(|(kind, count)| *self.left.entry(kind).or_default() += count);
    }

    pub fn goes_to(&self, work: &mut Work) {
        for &(.., label) in &self.code.refs {
            match label {
                Label::Way { u, at } | Label::Inner { u, at } => work.parts[u as usize].jumped.push(at),
                _ => {}
            }
        }
    }

    pub fn link(self, programs: &[(String, Program)], modules: &[(String, u64)], stamp: u64, title: u64) -> Result<Contents, String> {
        let has: BTreeSet<Label> = self.code.labels.iter().map(|&(label, _)| label).collect();
        let called: BTreeSet<Label> = self.code.refs.iter().map(|&(.., label)| label).filter(|label| matches!(label, Label::Inner { .. } | Label::Way { .. }) && !has.contains(label)).collect();
        let used: BTreeSet<usize> = self.taken.iter().map(|&(unit, ..)| unit).collect();
        let mut out = Out::Code(self.code);
        let mut wants = Vec::new();
        for label in called {
            let (u, at, to) = match label {
                Label::Inner { u, at } => (u, at, Sub::Call),
                Label::Way { u, at } => (u, at, Sub::Go),
                _ => continue,
            };
            wants.push([at, u]);
            emit!(out, "{label}:");
            emit!(out, "\tmovz w22, #{}", at & 0xFFFF);
            emit!(out, "\tmovk w22, #{}, lsl #16", at >> 16);
            if u > 0 {
                emit!(out, "\tadd w22, w22, w27");
            }
            emit!(out, "\tb {}", Label::Shared(u, to));
        }
        wants.sort_unstable();
        wants.dedup();
        for &unit in &used {
            let mut shared = Out::code_of(unit > 0);
            direct::shared(&mut shared, unit as u32, &programs[unit].1);
            shared.settle(Mark::default(), true);
            out.append(&shared);
        }
        let mut code = out.into_code();
        if let Some(mnemonic) = code.failed {
            return Err(format!("a {mnemonic} there is no word for"));
        }

        let places: HashMap<Label, u32> = code.labels.iter().copied().collect();
        let from = pieces::data_after(code.words.len());
        for (at, reach, label) in std::mem::take(&mut code.refs) {
            let place = match label {
                Label::Table(u) => Some(pieces::table_place(u)),
                _ => None,
            };
            let word = &mut code.words[at as usize];
            let there = match place {
                Some(place) => led_to(*word, reach, at, from + place),
                None => places.get(&label).and_then(|&to| led(*word, reach, to as i64 - at as i64)),
            };
            *word = there.ok_or_else(|| format!("no way to {label}"))?;
        }

        let place = |label: Label| 4 * places[&label];
        let units = programs.iter().enumerate().map(|(unit, (name, program))| {
            let u = unit as u32;
            let taken = self.taken.iter().filter(|(of, ..)| *of == unit);
            let mut blocks: Vec<[u32; 2]> = taken.flat_map(|(.., blocks)| blocks.iter().map(|&at| [at, place(Label::Way { u, at })])).collect();
            blocks.sort_unstable();
            let (base, size) = pieces::span(program.text.base, program.text.bytes.len(), unit);
            let enter = if blocks.is_empty() { pieces::NO_WAY } else { place(Label::Shared(u, Sub::Enter)) };
            Unit { name: name.clone(), base, size, enter, blocks }
        });
        Ok(Contents {
            far: programs[0].1.far,
            stamp,
            title,
            units: units.collect(),
            wants,
            hashes: modules.iter().map(|(module, hash)| format!("{module} {hash:016X}\n")).collect(),
            code: code.words,
        })
    }
}

fn led_to(word: u32, reach: Reach, at: u32, to: u32) -> Option<u32> {
    match reach {
        Reach::Page => {
            let pages = (to >> 12) - (at * 4 >> 12);
            Some(word | (pages & 3) << 29 | (pages >> 2) << 5)
        }
        Reach::Low12(scale) => Some(word | ((to & 0xFFF) >> scale) << 10),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn text_of(object: &[u8]) -> Vec<u32> {
    let long = |at: usize| u64::from_le_bytes(object[at..at + 8].try_into().unwrap()) as usize;
    let half = |at: usize| u16::from_le_bytes([object[at], object[at + 1]]) as usize;
    let Some(at) = (0..half(0x3C)).map(|i| long(0x28) + i * half(0x3A)).find(|&at| long(at + 8) & 4 != 0 && long(at + 32) != 0) else { return Vec::new() };
    object[long(at + 24)..][..long(at + 32)].chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn code_of(words: &[u32]) -> Vec<u32> {
        let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let programs = [(String::new(), Program { text: crate::image::Segment { base: 0x10_0000, bytes }, seeds: vec![(0x10_0000, Source::Entry)], slots: None, far: false })];
        let mut work = Work::new(&programs);
        let chunk = loop {
            match work.next(&[], 100) {
                Next::Translate(chunk) | Next::Hot(chunk) => break chunk,
                Next::Looking => {}
                Next::Done => panic!("no code found"),
            }
        };
        write(&programs[0].1, &chunk).unwrap().code.words
    }

    #[test]
    fn barriers_are_the_host_s() {
        let code = code_of(&[0xE581_0000, 0xEE07_0FBA, 0xE582_0000, 0xEE07_0F9A, 0xE583_0000, 0xE12F_FF1E]);
        assert!(code.windows(5).any(|words| words == [0xB900_0020, 0xD503_3BBF, 0xB900_0040, 0xD503_3B9F, 0xB900_0060]), "{code:08X?}");
    }

    /// cmp r0, 0, an add under the condition, and a loop that starts there.
    #[test]
    fn a_sum_alone_at_a_block_s_end_is_a_select_under_any_condition() {
        for condition in 0..14 {
            let code = code_of(&[0xE350_0000, condition << 28 | 0x0281_1004, 0xE250_0001, 0x1AFF_FFFD, 0xE12F_FF1E]);
            assert_eq!(code.iter().filter(|&word| word & 0xFFE0_0C00 == 0x1A80_0000).count(), 1, "{condition}: {code:08X?}");
        }
    }

    #[test]
    #[ignore = "needs titles in RECOMP_ROMS and an AArch64 assembler in RECOMP_AS, run with --ignored"]
    fn every_word_is_the_assemblers() {
        let assembler = std::env::var("RECOMP_AS").unwrap();
        for rom in std::env::var("RECOMP_ROMS").unwrap().split_whitespace() {
            let title = crate::rom::Title::load(rom).unwrap();
            let programs = crate::programs(&title).unwrap();
            let work = std::sync::Mutex::new(Work::new(&programs));
            let words = std::sync::atomic::AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for worker in 0..4 {
                    let (programs, work, words, assembler) = (&programs, &work, &words, &assembler);
                    scope.spawn(move || {
                        let object = std::env::temp_dir().join(format!("words-{}-{worker}.o", std::process::id()));
                        loop {
                            let next = work.lock().unwrap().next(&[], 20_000);
                            let chunk = match next {
                                Next::Translate(chunk) | Next::Hot(chunk) => chunk,
                                Next::Looking => continue,
                                Next::Done => break,
                            };
                            let program = &programs[chunk.unit].1;
                            let mut text = Out::Text("\t.text\n\t.arch armv8-a\n".to_owned());
                            functions(&mut text, program, &chunk, &mut direct::Left::new());
                            let mut child = Command::new(assembler).arg("-o").arg(&object).stdin(Stdio::piped()).spawn().unwrap();
                            child.stdin.take().unwrap().write_all(text.into_text().as_bytes()).unwrap();
                            assert!(child.wait().unwrap().success());
                            let theirs = text_of(&std::fs::read(&object).unwrap());
                            let piece = write(program, &chunk).unwrap();
                            piece.goes_to(&mut work.lock().unwrap());
                            let ours = piece.code;
                            let at = ours.words.iter().zip(&theirs).position(|(ours, theirs)| ours != theirs);
                            assert!(at.is_none() && ours.words.len() == theirs.len(), "{rom}: {} words for {}, first at {at:?}: {:08X?} for {:08X?}", ours.words.len(), theirs.len(), at.map(|at| ours.words[at]), at.map(|at| theirs[at]));
                            words.fetch_add(theirs.len(), std::sync::atomic::Ordering::Relaxed);
                        }
                        let _ = std::fs::remove_file(object);
                    });
                }
            });
            println!("{rom}: {} words, all the assembler's", words.into_inner());
        }
    }
}
