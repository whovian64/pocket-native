//! the vertex and geometry shaders run over several vertices or primitives
//! at once, one lane each, so
//! that every instruction works through all of them together with vector
//! instructions. a lane computes exactly what the interpreter computes for
//! its vertex, operation for operation, and the rare operations run lane by
//! lane through the interpreter's own arithmetic. where the vertices branch
//! apart, the ones going the other way carry on in a copy of the batch.

use wide::f32x8;

use super::isa::OpCode;
use super::{Block, Op, Operand, Program, ShaderUnit, Vec4};
use super::{FLOAT_UNIFORMS, INPUT_REGISTERS, OUTPUT_REGISTERS, PROGRAM_SIZE, TEMP_REGISTERS};

/// how many vertices a batch shades together.
pub const LANES: usize = 8;

/// one component of a register, for every lane.
type Lanes = f32x8;
/// a register for every lane, a row of lanes per component.
type Wide = [Lanes; 4];

const ZERO: Wide = [f32x8::ZERO; 4];

static ZERO_WIDE: Wide = [f32x8::ZERO; 4];

/// all 96 float uniforms in lane form, one `[x y z w]` row per uniform
/// with each component holding eight lanes: persisted per draw so scalar
/// draws splat once and fixed-mode batches overwrite only their range.
pub(crate) struct WideUniforms {
    rows: [Wide; FLOAT_UNIFORMS],
}

impl WideUniforms {
    fn new() -> WideUniforms {
        WideUniforms { rows: [ZERO; FLOAT_UNIFORMS] }
    }

    /// splats every scalar uniform of the unit into all eight lanes.
    pub fn splat_from(&mut self, unit: &ShaderUnit) {
        for (row, uniform) in self.rows.iter_mut().zip(unit.float_uniforms.iter()) {
            *row = std::array::from_fn(|component| f32x8::splat(uniform[component]));
        }
    }

    /// overwrites one lane's component of one uniform, used for the fixed
    /// geometry mode's per-invocation uniform range.
    #[inline]
    pub fn set_lane(&mut self, index: usize, component: usize, lane: usize, value: f32) {
        if let Some(row) = self.rows.get_mut(index) {
            let mut values = row[component].to_array();
            values[lane] = value;
            row[component] = f32x8::from(values);
        }
    }
}

/// where an instruction reads its float uniforms from: the scalar unit
/// (splatting on read as the original batch interpreter) or the prepared
/// per-lane table for fixed geometry.
trait UniformSource {
    fn checked<'a>(&'a self, index: i32, scratch: &'a mut Wide) -> &'a Wide;
    fn indexed(&self, base: i32, offsets: &[i32; LANES], out: &mut Wide);
}

struct ScalarUniforms<'a> {
    unit: &'a ShaderUnit,
}

impl UniformSource for ScalarUniforms<'_> {
    #[inline(always)]
    fn checked<'a>(&'a self, index: i32, scratch: &'a mut Wide) -> &'a Wide {
        if (0..FLOAT_UNIFORMS as i32).contains(&index) {
            *scratch = self.unit.float_uniforms[index as usize].map(f32x8::splat);
            scratch
        } else {
            &ZERO_WIDE
        }
    }

    fn indexed(&self, base: i32, offsets: &[i32; LANES], out: &mut Wide) {
        let picked: [Vec4; LANES] = std::array::from_fn(|lane| uniform(self.unit, base.wrapping_add(offsets[lane])));
        *out = std::array::from_fn(|component| f32x8::from(picked.map(|value| value[component])));
    }
}

impl UniformSource for WideUniforms {
    #[inline(always)]
    fn checked<'a>(&'a self, index: i32, _scratch: &'a mut Wide) -> &'a Wide {
        if (0..FLOAT_UNIFORMS as i32).contains(&index) {
            &self.rows[index as usize]
        } else {
            &ZERO_WIDE
        }
    }

    fn indexed(&self, base: i32, offsets: &[i32; LANES], out: &mut Wide) {
        *out = std::array::from_fn(|component| {
            let values: [f32; LANES] = std::array::from_fn(|lane| {
                let index = base.wrapping_add(offsets[lane]);
                if (0..FLOAT_UNIFORMS as i32).contains(&index) {
                    self.rows[index as usize][component].to_array()[lane]
                } else {
                    0.0
                }
            });
            f32x8::from(values)
        });
    }
}

/// super::TEMP_START in every lane.
const TEMP_START: Wide = [f32x8::ZERO, f32x8::ZERO, f32x8::ZERO, f32x8::ONE];

/// a batch of vertices' registers.
#[derive(Clone)]
struct Batch {
    input: [Wide; INPUT_REGISTERS],
    output: [Wide; OUTPUT_REGISTERS],
    temp: [Wide; TEMP_REGISTERS],
    /// a0 and a1 for every lane, the loop counter is the same for all.
    address: [[i32; LANES]; 2],
    loop_counter: i32,
    condition: [[bool; LANES]; 2],
}

/// every lane, one bit each.
const ALL: u8 = u8::MAX;

/// the output registers of lanes that went their own way at a branch.
type Fork = (u8, [Wide; OUTPUT_REGISTERS]);

/// one emitted triangle, as each vertex's output registers.
pub(super) type Triangle = [[Vec4; OUTPUT_REGISTERS]; 3];

/// what the lanes of a geometry shader emit, each its own vertices and
/// triangles, the way the interpreter's emitter keeps them for one.
pub(super) struct Emitters {
    slot: [usize; LANES],
    completes: [bool; LANES],
    slots: [Triangle; LANES],
    pub(super) triangles: [Vec<Triangle>; LANES],
}

impl Emitters {
    pub(super) fn new() -> Emitters {
        Emitters {
            slot: [0; LANES],
            completes: [false; LANES],
            slots: [[[[0.0; 4]; OUTPUT_REGISTERS]; 3]; LANES],
            triangles: std::array::from_fn(|_| Vec::new()),
        }
    }

    /// as new, for the next primitives, but for the triangles' memory.
    pub(super) fn clear(&mut self, program: &Program) {
        self.slot = [0; LANES];
        self.completes = [false; LANES];
        self.triangles.iter_mut().for_each(Vec::clear);
        for register in (0..OUTPUT_REGISTERS).filter(|register| program.outputs & (1 << register) != 0) {
            self.slots.iter_mut().flatten().for_each(|vertex| vertex[register] = [0.0; 4]);
        }
    }
}

/// shades up to LANES vertices, writing their output registers.
pub(super) fn run(
    unit: &ShaderUnit,
    program: &Program,
    inputs: &[[Vec4; INPUT_REGISTERS]],
    outputs: &mut [[Vec4; OUTPUT_REGISTERS]],
    blocks: &mut Vec<Block>,
    forks: &mut Vec<Fork>,
) {
    debug_assert!(!inputs.is_empty() && inputs.len() <= LANES);
    let mut batch = start(program, inputs);
    blocks.clear();
    forks.clear();
    let finished = execute(&ScalarUniforms { unit }, unit, program, &mut batch, blocks, forks, unit.entry_point, 0, ALL, None::<&mut Emitters>);
    forks.push((finished, batch.output));
    // each lane's outputs from the copy it finished in. the registers
    // nothing writes stay zero, as they come
    for (lanes, registers) in forks.iter() {
        for register in (0..OUTPUT_REGISTERS).filter(|register| program.outputs & (1 << register) != 0) {
            for component in 0..4 {
                let values = registers[register][component].to_array();
                for (lane, output) in outputs.iter_mut().enumerate() {
                    if lanes & (1 << lane) != 0 {
                        output[register][component] = values[lane];
                    }
                }
            }
        }
    }
}

/// runs the geometry shader over up to LANES primitives' inputs, each
/// lane's triangles going in its emitter. lanes past the last primitive
/// repeat it and what they emit is theirs to drop.
pub(super) fn run_geometry(
    unit: &ShaderUnit,
    program: &Program,
    inputs: &[[Vec4; INPUT_REGISTERS]],
    emitters: &mut Emitters,
    blocks: &mut Vec<Block>,
    forks: &mut Vec<Fork>,
) {
    debug_assert!(!inputs.is_empty() && inputs.len() <= LANES);
    let mut batch = start(program, inputs);
    blocks.clear();
    forks.clear();
    execute(&ScalarUniforms { unit }, unit, program, &mut batch, blocks, forks, unit.entry_point, 0, ALL, Some(emitters));
}

/// a batch with the inputs in its lanes and everything else zero.
fn start(program: &Program, inputs: &[[Vec4; INPUT_REGISTERS]]) -> Batch {
    let mut batch = Batch {
        input: [ZERO; INPUT_REGISTERS],
        output: [ZERO; OUTPUT_REGISTERS],
        temp: [TEMP_START; TEMP_REGISTERS],
        address: [[0; LANES]; 2],
        loop_counter: 0,
        condition: [[false; LANES]; 2],
    };
    // lanes past the last vertex repeat it, so that they branch its way.
    // only the registers the program reads matter
    let last = inputs.len() - 1;
    for register in (0..INPUT_REGISTERS).filter(|register| program.inputs & (1 << register) != 0) {
        for (component, row) in batch.input[register].iter_mut().enumerate() {
            let lanes: [f32; LANES] = std::array::from_fn(|lane| inputs[lane.min(last)][register][component]);
            *row = f32x8::from(lanes);
        }
    }
    batch
}

trait EmitSink {
    fn set_emit(&mut self, active: u8, slot: usize, completes: bool);
    fn emit(&mut self, batch: &Batch, program: &Program, active: u8);
}

impl EmitSink for Emitters {
    fn set_emit(&mut self, active: u8, slot: usize, completes: bool) {
        for lane in (0..LANES).filter(|lane| active & (1 << lane) != 0) {
            self.slot[lane] = slot;
            self.completes[lane] = completes;
        }
    }

    fn emit(&mut self, batch: &Batch, program: &Program, active: u8) {
        emit(batch, program, active, self);
    }
}

struct StreamScratch {
    records: [Vec<Vec4>; LANES],
    slots: Vec<Vec4>,
    written: [[bool; 3]; LANES],
}

impl StreamScratch {
    fn new() -> StreamScratch {
        StreamScratch {
            records: std::array::from_fn(|_| Vec::new()),
            slots: vec![super::ZERO; LANES * 3 * OUTPUT_REGISTERS],
            written: [[false; 3]; LANES],
        }
    }
}

thread_local! {
    static STREAM_SCRATCH: std::cell::RefCell<StreamScratch> = std::cell::RefCell::new(StreamScratch::new());
    static FIXED_UNIFORMS: std::cell::RefCell<WideUniforms> = std::cell::RefCell::new(WideUniforms::new());
    static STREAM_BLOCKS: std::cell::RefCell<Vec<Block>> = std::cell::RefCell::new(Vec::with_capacity(16));
    static STREAM_FORKS: std::cell::RefCell<Vec<Fork>> = std::cell::RefCell::new(Vec::new());
}

/// streams completed triangles as only the mapped output registers of each
/// vertex, copied into the flat scratch records of each lane.
struct StreamEmitter<'a> {
    regs: &'a [u8],
    slot: [usize; LANES],
    completes: [bool; LANES],
    counts: [u32; LANES],
    valid: u8,
    scratch: &'a mut StreamScratch,
}

impl<'a> StreamEmitter<'a> {
    fn new(regs: &'a [u8], valid: u8, scratch: &'a mut StreamScratch) -> StreamEmitter<'a> {
        for record in &mut scratch.records {
            record.clear();
        }
        for written in &mut scratch.written {
            *written = [false; 3];
        }
        StreamEmitter {
            regs,
            slot: [0; LANES],
            completes: [false; LANES],
            counts: [0; LANES],
            valid,
            scratch,
        }
    }
}

impl EmitSink for StreamEmitter<'_> {
    #[inline]
    fn set_emit(&mut self, active: u8, slot: usize, completes: bool) {
        let mut lanes = active & self.valid;
        while lanes != 0 {
            let lane = lanes.trailing_zeros() as usize;
            self.slot[lane] = slot;
            self.completes[lane] = completes;
            lanes &= lanes - 1;
        }
    }

    fn emit(&mut self, batch: &Batch, _program: &Program, active: u8) {
        let lanes = active & self.valid;
        if lanes == 0 {
            return;
        }
        for (index, &register) in self.regs.iter().enumerate() {
            for component in 0..4 {
                let values = batch.output[register as usize][component].to_array();
                let mut bits = lanes;
                while bits != 0 {
                    let lane = bits.trailing_zeros() as usize;
                    let slot = self.slot[lane];
                    let at = (lane * 3 + slot) * OUTPUT_REGISTERS + index;
                    self.scratch.slots[at][component] = values[lane];
                    bits &= bits - 1;
                }
            }
        }
        let nregs = self.regs.len();
        let mut bits = lanes;
        while bits != 0 {
            let lane = bits.trailing_zeros() as usize;
            let slot = self.slot[lane];
            self.scratch.written[lane][slot] = true;
            if self.completes[lane] {
                for target in 0..3 {
                    let base = (lane * 3 + target) * OUTPUT_REGISTERS;
                    if self.scratch.written[lane][target] {
                        let record = &mut self.scratch.records[lane];
                        record.extend_from_slice(&self.scratch.slots[base..base + nregs]);
                    } else {
                        self.scratch.records[lane].resize(self.scratch.records[lane].len() + nregs, super::ZERO);
                    }
                }
                self.counts[lane] = self.counts[lane].saturating_add(1);
            }
            bits &= bits - 1;
        }
    }
}

pub(crate) fn with_fixed_uniforms<R>(unit: &ShaderUnit, run: impl FnOnce(&mut WideUniforms) -> R) -> R {
    FIXED_UNIFORMS.with_borrow_mut(|uniforms| {
        uniforms.splat_from(unit);
        run(uniforms)
    })
}

pub(crate) fn stream_geometry(
    unit: &ShaderUnit,
    inputs: &[[Vec4; INPUT_REGISTERS]],
    regs: &[u8],
    wide: Option<&WideUniforms>,
    mut vertex: impl FnMut(&[Vec4]),
) {
    let decoded;
    let program = match &unit.decoded {
        Some(program) => program.as_ref(),
        None => {
            decoded = Program::decode(unit);
            &decoded
        }
    };
    STREAM_SCRATCH.with_borrow_mut(|scratch| {
        STREAM_BLOCKS.with_borrow_mut(|blocks| {
            STREAM_FORKS.with_borrow_mut(|forks| {
                for group in inputs.chunks(LANES) {
                    let mut batch = start(program, group);
                    let valid = ALL >> (LANES - group.len());
                    let mut sink = StreamEmitter::new(regs, valid, scratch);
                    blocks.clear();
                    forks.clear();
                    match wide {
                        Some(values) => execute(values, unit, program, &mut batch, blocks, forks, unit.entry_point, 0, valid, Some(&mut sink)),
                        None => execute(&ScalarUniforms { unit }, unit, program, &mut batch, blocks, forks, unit.entry_point, 0, valid, Some(&mut sink)),
                    };
                    for lane in 0..group.len() {
                        let records = &sink.scratch.records[lane];
                        for i in 0..sink.counts[lane] as usize * 3 {
                            vertex(&records[i * regs.len()..(i + 1) * regs.len()]);
                        }
                    }
                }
            });
        });
    });
}

/// each active lane's output registers into its emitter's slot, a
/// triangle out when the slot completes one.
fn emit(batch: &Batch, program: &Program, active: u8, emitters: &mut Emitters) {
    for register in (0..OUTPUT_REGISTERS).filter(|register| program.outputs & (1 << register) != 0) {
        for component in 0..4 {
            let values = batch.output[register][component].to_array();
            for lane in (0..LANES).filter(|lane| active & (1 << lane) != 0) {
                let slot = emitters.slot[lane];
                emitters.slots[lane][slot][register][component] = values[lane];
            }
        }
    }
    for lane in (0..LANES).filter(|lane| active & (1 << lane) != 0) {
        if emitters.completes[lane] {
            let triangle = emitters.slots[lane];
            emitters.triangles[lane].push(triangle);
        }
    }
}

/// runs the program over the batch from pc on, for the lanes in active. at a
/// branch they part at, the ones going the other way carry on in a copy of the
/// batch, whose outputs go in forks.
#[allow(clippy::too_many_arguments)]
fn execute<S: EmitSink, U: UniformSource + ?Sized>(
    uniforms: &U,
    unit: &ShaderUnit,
    program: &Program,
    batch: &mut Batch,
    blocks: &mut Vec<Block>,
    forks: &mut Vec<Fork>,
    mut pc: u32,
    mut budget: u32,
    mut active: u8,
    mut emitters: Option<&mut S>,
) -> u8 {
    // where uniforms go to be read like registers
    let mut scratch = [ZERO; 3];

    loop {
        while let Some(top) = blocks.last_mut() {
            if pc != top.end {
                break;
            }
            batch.loop_counter = batch.loop_counter.wrapping_add(top.increment);
            if top.repeat == 0 {
                pc = top.return_address;
                blocks.pop();
            } else {
                top.repeat -= 1;
                pc = top.start;
            }
        }
        // a program that never ends is a decoding bug, the interpreter caps
        // it and so does this
        if pc as usize >= PROGRAM_SIZE || budget >= 0x10000 {
            break;
        }
        budget += 1;

        let op = &program.ops[pc as usize];
        match op.opcode {
            OpCode::End => break,
            OpCode::Nop => pc += 1,
            // what a vertex shader runs has nothing to emit to
            OpCode::SetEmit => {
                if let Some(emitters) = emitters.as_deref_mut() {
                    let (slot, completes) = (op.instruction.emit_vertex().min(2), op.instruction.emit_primitive());
                    emitters.set_emit(active, slot, completes);
                }
                pc += 1;
            }
            OpCode::Emit => {
                if let Some(emitters) = emitters.as_deref_mut() {
                    emitters.emit(batch, program, active);
                }
                pc += 1;
            }
            OpCode::Mad | OpCode::MadI => {
                let [sa, sb, sc] = &mut scratch;
                let a = operand(uniforms, batch, &op.sources[0], sa);
                let b = operand(uniforms, batch, &op.sources[1], sb);
                let c = operand(uniforms, batch, &op.sources[2], sc);
                let result: Wide = std::array::from_fn(|i| multiply(a.row(i), b.row(i)) + c.row(i));
                write(batch, op, &result);
                pc += 1;
            }
            OpCode::Loop => {
                let instruction = op.instruction;
                let integers = unit.int_uniforms[instruction.integer_index() as usize & 3];
                let (last, _) = instruction.flow_target();
                batch.loop_counter = integers[1] as i32;
                blocks.push(Block {
                    end: last + 1,
                    return_address: last + 1,
                    repeat: integers[0] as u32,
                    increment: integers[2] as i8 as i32,
                    start: pc + 1,
                    is_loop: true,
                });
                pc += 1;
            }
            OpCode::Call
            | OpCode::CallU
            | OpCode::CallC
            | OpCode::JmpC
            | OpCode::JmpU
            | OpCode::IfC
            | OpCode::IfU
            | OpCode::Break
            | OpCode::BreakC => {
                let taken = condition(unit, batch, op) & active;
                let others = active & !taken;
                if taken != 0 && others != 0 {
                    // the lanes that do not take it carry on in a copy
                    let mut copy = batch.clone();
                    let mut copy_blocks = blocks.clone();
                    let next = branch(op, pc, false, &mut copy_blocks);
                    let finished =
                        execute(uniforms, unit, program, &mut copy, &mut copy_blocks, forks, next, budget, others, emitters.as_deref_mut());
                    // Geometry writes its output as it emits, so only vertex
                    // shading needs to collect registers after a branch.
                    if emitters.is_none() {
                        forks.push((finished, copy.output));
                    }
                    active = taken;
                }
                pc = branch(op, pc, taken != 0, blocks);
            }
            _ => {
                arithmetic(uniforms, batch, op, &mut scratch);
                pc += 1;
            }
        }
    }
    active
}

/// where a flow instruction goes, taken or not, entering or leaving the
/// blocks that takes.
fn branch(op: &Op, pc: u32, taken: bool, blocks: &mut Vec<Block>) -> u32 {
    let (destination, count) = op.instruction.flow_target();
    let mut enter = |start: u32, count: u32, return_address: u32| {
        blocks.push(Block { end: start + count, return_address, repeat: 0, increment: 0, start, is_loop: false });
        start
    };
    match op.opcode {
        OpCode::Call | OpCode::CallU | OpCode::CallC if taken => enter(destination, count, pc + 1),
        OpCode::JmpC | OpCode::JmpU if taken => destination,
        OpCode::IfC | OpCode::IfU if taken => enter(pc + 1, destination - (pc + 1).min(destination), destination + count),
        OpCode::IfC | OpCode::IfU => enter(destination, count, destination + count),
        // leave the innermost loop, and any if or call inside it
        OpCode::Break | OpCode::BreakC if taken => {
            let mut next = pc + 1;
            while let Some(block) = blocks.pop() {
                if block.is_loop {
                    next = block.return_address;
                    break;
                }
            }
            next
        }
        _ => pc + 1,
    }
}

/// the shader's multiply, zero rather than NaN for zero times infinity.
/// a NaN is rare, so the lanes are only looked at when there is one.
#[inline(always)]
fn multiply(a: Lanes, b: Lanes) -> Lanes {
    let product = a * b;
    let nan = product.is_nan();
    if !nan.any() {
        return product;
    }
    let fixed = nan & !a.is_nan() & !b.is_nan();
    fixed.select(f32x8::ZERO, product)
}

/// every lane of a row through f, the interpreter's arithmetic one value
/// at a time, for the operations too rare to be worth doing wide.
#[inline(always)]
fn each(row: Lanes, f: impl Fn(f32) -> f32) -> Lanes {
    f32x8::from(row.to_array().map(f))
}

/// a float uniform, none past the last one.
#[inline(always)]
fn uniform(unit: &ShaderUnit, index: i32) -> Vec4 {
    if (0..FLOAT_UNIFORMS as i32).contains(&index) {
        unit.float_uniforms[index as usize]
    } else {
        super::ZERO
    }
}

/// a source as an instruction reads it, its rows in swizzled order, read
/// where they are, and whether they are negated.
struct Source<'a> {
    rows: [&'a Lanes; 4],
    negate: bool,
}

impl Source<'_> {
    #[inline(always)]
    fn row(&self, component: usize) -> Lanes {
        let row = *self.rows[component];
        if self.negate { -row } else { row }
    }
}

/// a source's value in every lane, swizzled and negated as its descriptor
/// says. a uniform is the same in every lane unless an address register
/// offsets it, and is put in scratch.
#[inline(always)]
fn operand<'a, U: UniformSource + ?Sized>(
    uniforms: &'a U,
    batch: &'a Batch,
    operand: &Operand,
    scratch: &'a mut Wide,
) -> Source<'a> {
    let register = operand.register;
    let value: &'a Wide = match register {
        0x00..=0x0F => &batch.input[register as usize],
        0x10..=0x1F => &batch.temp[(register - 0x10) as usize],
        _ => {
            let base = register as i32 - 0x20;
            match operand.index {
                0 => uniforms.checked(base, scratch),
                3 => uniforms.checked(base.wrapping_add(batch.loop_counter), scratch),
                index => {
                    uniforms.indexed(base, &batch.address[index as usize - 1], scratch);
                    scratch
                }
            }
        }
    };
    Source { rows: operand.swizzle.map(|component| &value[component as usize]), negate: operand.negate }
}

#[inline(always)]
fn write(batch: &mut Batch, op: &Op, value: &Wide) {
    let register = op.destination;
    let slot = match register {
        0x00..=0x0F => &mut batch.output[register as usize],
        0x10..=0x1F => &mut batch.temp[(register - 0x10) as usize],
        _ => return,
    };
    // the mask's most significant bit selects x
    for (component, row) in slot.iter_mut().enumerate() {
        if op.mask & (0b1000 >> component) != 0 {
            *row = value[component];
        }
    }
}

/// what a sum of floats starts from, so that dot products add up exactly
/// the way the interpreter's do.
#[inline(always)]
fn sum_start() -> f32 {
    std::iter::empty::<f32>().sum()
}

/// a dot product over the first count components, in every lane.
#[inline(always)]
fn dot(a: &Source, b: &Source, count: usize) -> Lanes {
    let mut sum = f32x8::splat(sum_start());
    for component in 0..count {
        sum += multiply(a.row(component), b.row(component));
    }
    sum
}

/// true or false in every lane, as one and zero.
#[inline(always)]
fn select(mask: Lanes) -> Lanes {
    mask.select(f32x8::ONE, f32x8::ZERO)
}

#[inline(always)]
fn arithmetic<U: UniformSource + ?Sized>(uniforms: &U, batch: &mut Batch, op: &Op, scratch: &mut [Wide; 3]) {
    let [sa, sb, _] = scratch;
    let a = operand(uniforms, batch, &op.sources[0], sa);
    let b = operand(uniforms, batch, &op.sources[1], sb);
    let pairs = |f: fn(Lanes, Lanes) -> Lanes| -> Wide { std::array::from_fn(|i| f(a.row(i), b.row(i))) };
    let result: Wide = match op.opcode {
        OpCode::Add => pairs(|x, y| x + y),
        OpCode::Mul => pairs(multiply),
        // x when it is greater, else y, which is how NaN behaves on hardware
        OpCode::Max => pairs(|x, y| x.simd_gt(y).select(x, y)),
        OpCode::Min => pairs(|x, y| x.simd_lt(y).select(x, y)),
        OpCode::Dp3 => [dot(&a, &b, 3); 4],
        OpCode::Dp4 => [dot(&a, &b, 4); 4],
        OpCode::Dph | OpCode::DphI => [dot(&a, &b, 3) + b.row(3); 4],
        OpCode::Mov => std::array::from_fn(|i| a.row(i)),
        OpCode::Flr => std::array::from_fn(|i| each(a.row(i), f32::floor)),
        OpCode::Rcp => [f32x8::ONE / a.row(0); 4],
        OpCode::Rsq => [f32x8::ONE / a.row(0).sqrt(); 4],
        OpCode::Ex2 => [each(a.row(0), f32::exp2); 4],
        OpCode::Lg2 => [each(a.row(0), f32::log2); 4],
        OpCode::Sge | OpCode::SgeI => pairs(|x, y| select(x.simd_ge(y))),
        OpCode::Slt | OpCode::SltI => pairs(|x, y| select(x.simd_lt(y))),
        OpCode::Dst | OpCode::DstI => [f32x8::ONE, multiply(a.row(1), b.row(1)), a.row(2), b.row(3)],
        OpCode::LitP => {
            let (x, y, w) = (a.row(0), a.row(1), a.row(3));
            let conditions = [x.to_array().map(|x| x >= 0.0), w.to_array().map(|w| w >= 0.0)];
            let result = [each(x, |x| x.max(0.0)), each(y, |y| y.clamp(-127.9961, 127.9961)), f32x8::ZERO, each(w, |w| w.max(0.0))];
            batch.condition = conditions;
            result
        }
        OpCode::Mova => {
            let (x, y) = (a.row(0).to_array(), a.row(1).to_array());
            if op.mask & 0b1000 != 0 {
                batch.address[0] = x.map(|x| x as i32);
            }
            if op.mask & 0b0100 != 0 {
                batch.address[1] = y.map(|y| y as i32);
            }
            return;
        }
        OpCode::Cmp => {
            let modes = op.instruction.compare_modes();
            let conditions: [[bool; LANES]; 2] = std::array::from_fn(|component| {
                let (x, y) = (a.row(component).to_array(), b.row(component).to_array());
                std::array::from_fn(|lane| super::compare(modes[component], x[lane], y[lane]))
            });
            batch.condition = conditions;
            return;
        }
        other => {
            log::debug!("unimplemented shader opcode {other:?}");
            return;
        }
    };
    write(batch, op, &result);
}

/// the lanes a flow instruction goes its way in, one bit each.
fn condition(unit: &ShaderUnit, batch: &Batch, op: &Op) -> u8 {
    let instruction = op.instruction;
    let all = |taken: bool| if taken { ALL } else { 0 };
    match op.opcode {
        OpCode::Call | OpCode::Break => ALL,
        OpCode::CallU | OpCode::IfU => all(unit.bool_uniforms & (1 << instruction.bool_index()) != 0),
        // jmpu can test for either value, the low bit of its count inverts it
        OpCode::JmpU => {
            let set = unit.bool_uniforms & (1 << instruction.bool_index()) != 0;
            all(set == (instruction.flow_target().1 & 1 == 0))
        }
        _ => {
            let reference = instruction.condition_reference();
            let mut lanes = 0;
            for lane in 0..LANES {
                let x = batch.condition[0][lane] == reference[0];
                let y = batch.condition[1][lane] == reference[1];
                let taken = match instruction.condition_op() {
                    0 => x || y,
                    1 => x && y,
                    2 => x,
                    _ => y,
                };
                lanes |= (taken as u8) << lane;
            }
            lanes
        }
    }
}
