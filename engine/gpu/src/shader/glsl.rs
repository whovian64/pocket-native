//! a vertex shader program turned into GLSL ahead of time, doing operation
//! for operation what shade.vert does interpreting it, so the GPU runs the
//! title's instructions instead of an interpreter. everything the program
//! fixes is worked out here, the instructions, their swizzles and masks,
//! where each input sits and where each output goes, and only what changes
//! from draw to draw, the uniforms and the viewport, is read as it runs.
//!
//! a program without flow instructions becomes straight code. one with
//! them becomes runs of instructions between the addresses execution can
//! come in at, with shade.vert's block stack between them, so calls, ifs,
//! loops, jumps and breaks behave exactly as interpreted, odd ones too.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use super::isa::OpCode;
use super::{Op, Operand, Ops, Program, ShaderUnit, PROGRAM_SIZE};

/// the semantics shade.vert's main reads, one per output component.
pub(crate) const SEMANTICS: usize = 24;

/// executed instructions after which shade.vert gives up on a program. the
/// translation stops a run that crosses it before it writes an output
/// shade.vert would not have.
const BUDGET: u32 = 0x10000;

/// the address an end sends execution to, past any block's end.
const FINISHED: u32 = u32::MAX;

/// reachable instructions past which a program stays interpreted. real
/// ones are far shorter, but execution falling into the words after a
/// program runs to the end of the program memory, and a shader that long
/// takes a long while to compile.
const LONGEST: usize = 1024;

/// the blocks shade.vert's stack holds, pushes past them are dropped.
const BLOCK_LIMIT: usize = 16;

/// the states, where execution is and the blocks open, the translation
/// follows a program through before it leaves it to the interpreter.
const STATES: usize = 1 << 16;

impl ShaderUnit {
    /// the program from its entry point translated, as translate does.
    #[cfg(test)]
    pub(crate) fn translate(&self, semantics: &[u32; SEMANTICS]) -> Result<String, String> {
        let program = self.prepared().ok_or("the program was not prepared")?;
        translate(&program, self.entry_point, semantics, None)
    }

    /// the program as prepare decoded it, to translate it elsewhere.
    pub(crate) fn prepared(&self) -> Option<Arc<Program>> {
        self.decoded.clone()
    }
}

/// a program from an entry point as a GLSL vertex shader with shade.vert's
/// interface, its outputs going where semantics says, as hardware.rs has them.
/// with switches, what those on/off uniforms turn off is left out.
pub(crate) fn translate(program: &Program, entry_point: u32, semantics: &[u32; SEMANTICS], switches: Option<u16>) -> Result<String, String> {
    let translator = Translator::new(program, entry_point, switches)?;
    let length: usize = translator.runs.values().map(|run| run.length() as usize).sum();
    if length > LONGEST {
        return Err(format!("{length} reachable instructions, more than {LONGEST}"));
    }
    let flows = translator.flows();
    let (source, form) = translator.shader(semantics);
    // which form each program took, for telling what costs the GPU its time:
    // a dispatch loop runs far slower than structured code on a phone GPU
    log::info!("vertex program from {entry_point}: {length} instructions, {form}{}", if flows { "" } else { " (no flow)" });
    Ok(source)
}

/// whether a translated program is a dispatch loop.
pub(crate) fn loops(source: &str) -> bool {
    source.contains("switch (pc)")
}

/// a vertex shader in GLSL to SPIR-V, or why not, which tells the tests the
/// translation is valid GLSL.
#[cfg(test)]
/// naga can panic on some inputs, so a panic is an error too, and the caller
/// keeps the interpreter to fall back on.
pub(crate) fn compile(source: &str) -> Result<Vec<u32>, String> {
    use naga::back::spv;
    use naga::front::glsl;
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let run = || -> Result<Vec<u32>, String> {
        let module = glsl::Frontend::default()
            .parse(&glsl::Options::from(naga::ShaderStage::Vertex), source)
            .map_err(|errors| errors.emit_to_string_with_path(source, "translated vertex shader"))?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .map_err(|error| error.emit_to_string_with_path(source, "translated vertex shader"))?;
        let options = spv::Options {
            // no newer, naga's private arrays carry a stride later versions
            // reject
            lang_version: (1, 0),
            // the default flags turn y around, as WebGPU wants, and label
            // everything
            flags: spv::WriterFlags::empty(),
            // the default counts every loop's iterations
            force_loop_bounding: false,
            ..spv::Options::default()
        };
        let pipeline = spv::PipelineOptions { shader_stage: naga::ShaderStage::Vertex, entry_point: "main".into() };
        spv::write_vec(&module, &info, &options, Some(&pipeline)).map_err(|error| error.to_string())
    };
    std::panic::catch_unwind(run).unwrap_or_else(|_| Err("naga panicked".to_owned()))
}

/// instructions from one address up to the next place execution can come
/// in at or go elsewhere.
struct Run {
    /// the arithmetic instructions, by address.
    body: Vec<u32>,
    exit: Exit,
}

#[derive(Clone, Copy)]
enum Exit {
    /// on to the next address, maybe past the program.
    Fall(u32),
    End,
    /// the flow instruction at an address.
    Flow(u32),
}

impl Run {
    /// the instructions it executes, as shade.vert counts them.
    fn length(&self) -> u32 {
        self.body.len() as u32 + u32::from(!matches!(self.exit, Exit::Fall(_)))
    }
}

/// what is known of a number a program works out: which one it is, 0 for any,
/// and whether it can be as large as what dividing by zero gives.
#[derive(Clone, Copy, PartialEq, Default)]
struct Known {
    id: u32,
    high: bool,
    low: bool,
}

impl Known {
    const LARGE: Known = Known { id: 0, high: true, low: true };

    fn large(self) -> bool {
        self.high || self.low
    }
}

/// the temporary registers' numbers.
type Temps = [[Known; 4]; 16];

/// what holds of the temporaries whichever of two ways was taken.
fn either(a: &Temps, b: &Temps) -> Temps {
    std::array::from_fn(|register| {
        std::array::from_fn(|i| {
            let (a, b) = (a[register][i], b[register][i]);
            Known { id: if a.id == b.id { a.id } else { 0 }, high: a.high || b.high, low: a.low || b.low }
        })
    })
}

struct Translator<'a> {
    ops: &'a Ops,
    temps: Temps,
    /// the numbers named so far.
    names: u32,
    /// the numbers a dot product adds up the squares of.
    squares: HashMap<u32, Vec<u32>>,
    /// the numbers no larger than one over this one, so their product is
    /// small: a vector's by one over its length.
    over: HashMap<u32, Vec<u32>>,
    /// one over the root of an ordinary number, never 0.
    roots: HashSet<u32>,
    /// what the temporaries hold where each loop open here is left.
    left: Vec<Temps>,
    /// the input registers stage_shading packs, those read from the entry on
    /// whatever the on/off uniforms.
    packed: u16,
    entry: u32,
    /// the runs execution can reach, by their first address.
    runs: BTreeMap<u32, Run>,
    /// the input registers the reachable code reads.
    read: u16,
    switches: Option<u16>,
    /// the uniforms looked up by address in the code just before, by the
    /// variable each is in, good until the address or the scope changes.
    looked_up: Vec<(String, String)>,
    lookups: usize,
}

impl<'a> Translator<'a> {
    fn new(program: &'a Program, entry: u32, switches: Option<u16>) -> Result<Translator<'a>, String> {
        let ops = &program.ops;
        let runs = runs(ops, entry, switches)?;
        Ok(Translator { ops, temps: Temps::default(), names: 512, squares: HashMap::new(), over: HashMap::new(), roots: HashSet::new(), left: Vec::new(), packed: program.reads(entry).0, entry, runs, read: 0, switches, looked_up: Vec::new(), lookups: 0 })
    }

    /// whether anything reachable is a flow instruction, which needs the
    /// block stack, otherwise the program runs straight to its end.
    fn flows(&self) -> bool {
        self.runs.values().any(|run| matches!(run.exit, Exit::Flow(_)))
    }

    fn shader(mut self, semantics: &[u32; SEMANTICS]) -> (String, &'static str) {
        let mut run = String::new();
        let flows = self.flows() && !self.structured(&mut run);
        let form = if flows { "dispatch loop" } else { "structured" };
        if flows {
            self.dispatch(&mut run);
        } else if run.is_empty() {
            self.straight(&mut run);
        }

        let mut out = String::with_capacity(run.len() + 8192);
        out.push_str(HEADER);
        if flows {
            out.push_str(BLOCKS);
        }
        out.push_str("void run() {\n");
        // the inputs the code reads, each once, where stage_shading packed
        // them, a vertex's read registers in order
        let stride = self.packed.count_ones();
        if self.read != 0 {
            let _ = writeln!(out, "    uint base = uint(gl_VertexIndex) * {stride}u;");
        }
        for register in (0..16).filter(|register| self.read & (1 << register) != 0) {
            let slot = (self.packed & ((1u16 << register) - 1)).count_ones();
            let _ = writeln!(out, "    vec4 v{register} = inputs[base + {slot}u];");
        }
        out.push_str(&run);
        out.push_str("}\n\n");

        out.push_str("void main() {\n");
        for register in 0..16 {
            let _ = writeln!(out, "    temp{register} = vec4(0.0, 0.0, 0.0, 1.0);");
            let _ = writeln!(out, "    output{register} = vec4(0.0);");
        }
        out.push_str("    address = ivec3(0);\n");
        out.push_str("    condition = bvec2(false);\n");
        if flows {
            out.push_str("    blocks = 0;\n");
        }
        out.push_str("    run();\n");
        let component = |which: usize, missing: &str| semantic(semantics[which], missing);
        let vector = |range: std::ops::Range<usize>, missing: &str| {
            range.map(|which| component(which, missing)).collect::<Vec<_>>().join(", ")
        };
        let _ = writeln!(out, "    vec4 position = vec4({});", vector(0..4, "0.0"));
        out.push_str("    if (depth_map.z < 0.0 || depth_map.z != 0.0 && position.w != 1.0) {\n        position = vec4(position.xy * depth_map.zw, position.zw);\n    }\n");
        out.push_str(EPILOGUE);
        let _ = writeln!(out, "    out_color = vec4({});", vector(4..8, "1.0"));
        let _ = writeln!(out, "    out_texcoords01 = vec4({});", vector(8..12, "0.0"));
        let _ = writeln!(out, "    out_texcoord2 = vec2({});", vector(12..14, "0.0"));
        out.push_str("    out_depth = position.z / position.w * depth_map.x + depth_map.y;\n");
        let _ = writeln!(out, "    out_quaternion = vec4({});", vector(14..18, "0.0"));
        let _ = writeln!(out, "    out_view = vec4({}, {});", vector(18..21, "0.0"), component(21, "1.0"));
        out.push_str("}\n");
        (out, form)
    }

    /// a program without flow, its runs one after another from the entry.
    fn straight(&mut self, out: &mut String) {
        let mut at = self.entry;
        while let Some(run) = self.runs.get(&at) {
            let (body, exit) = (run.body.clone(), run.exit);
            for address in body {
                self.instruction(out, address, "    ");
            }
            match exit {
                Exit::Fall(next) => at = next,
                _ => break,
            }
        }
    }

    fn structured(&mut self, out: &mut String) -> bool {
        if !self.flows() {
            return false;
        }
        let read = self.read;
        let mut code = String::new();
        let mut counts = (0, 0);
        match self.region(&mut code, self.entry, PROGRAM_SIZE as u32, 0, 0, 1, &mut counts) {
            Some(cost) if cost <= u64::from(BUDGET) => {
                out.push_str(&code);
                true
            }
            _ => {
                self.read = read;
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn region(
        &mut self,
        out: &mut String,
        start: u32,
        end: u32,
        depth: usize,
        loops: usize,
        indent: usize,
        counts: &mut (usize, usize),
    ) -> Option<u64> {
        use OpCode::*;
        let base = "    ".repeat(indent);
        self.looked_up.clear();
        let mut cost = 0u64;
        let mut skips: Vec<(usize, u32)> = Vec::new();
        let mut jumped: Vec<(u32, Temps)> = Vec::new();
        let mut open = String::new();
        let mut dead = false;
        let mut at = start;
        let mut lowest = start;
        while at < end {
            skips.retain(|&(_, destination)| destination > at);
            jumped.retain(|(destination, temps)| {
                if *destination <= at {
                    self.temps = either(&self.temps, temps);
                }
                *destination > at
            });
            let guard = skips.iter().map(|(n, _)| format!("skip{n}")).collect::<Vec<_>>().join(" || ");
            if guard != open {
                self.looked_up.clear();
                if !open.is_empty() {
                    let _ = writeln!(out, "{base}}}");
                }
                if !guard.is_empty() {
                    let _ = writeln!(out, "{base}if (!({guard})) {{");
                }
                open = guard.clone();
                dead = false;
            }
            let inner = indent + usize::from(!open.is_empty());
            let pad = "    ".repeat(inner);
            if dead {
                if at as usize >= PROGRAM_SIZE {
                    break;
                }
                let op = &self.ops[at as usize];
                let (destination, count) = op.instruction.flow_target();
                at = match op.opcode {
                    IfU | IfC => (destination + count).max(at + 1),
                    Loop => (destination + 1).max(at + 1),
                    _ => at + 1,
                };
                continue;
            }
            if at as usize >= PROGRAM_SIZE {
                let _ = writeln!(out, "{pad}return;");
                break;
            }
            counts.0 += 1;
            if counts.0 > LONGEST * 4 {
                return None;
            }
            cost += 1;
            let op = self.ops[at as usize];
            let (destination, count) = op.instruction.flow_target();
            let next = at + 1;
            let switches = self.switches;
            let taken = |op: &Op| taken(op, switches);
            match (op.opcode, fixed(&op, self.switches)) {
                (CallU | JmpU, Some(false)) => {
                    at = next;
                    continue;
                }
                // A known, unconditional tail jump to an earlier routine.
                // Only at top level, outside pending conditional skips. Each
                // such jump must reach a new low, so a cycle falls back.
                (JmpU, Some(true)) if depth == 0 && skips.is_empty() && destination < lowest => {
                    lowest = destination;
                    at = destination;
                    continue;
                }
                // past what it jumps over, unless a skip open here ends
                // inside it
                (JmpU, Some(true)) if destination > at && destination <= end && skips.iter().all(|&(_, to)| to >= destination) => {
                    at = destination;
                    continue;
                }
                (CallU, Some(true)) => {
                    if depth >= BLOCK_LIMIT {
                        return None;
                    }
                    cost += self.region(out, destination, destination + count, depth + 1, loops, inner, counts)?;
                    at = next;
                    continue;
                }
                (IfU, Some(on)) => {
                    let after = destination + count;
                    if destination < next || after > end || depth >= BLOCK_LIMIT || skips.iter().any(|&(_, to)| to < after) {
                        return None;
                    }
                    let (from, to) = if on { (next, destination) } else { (destination, after) };
                    cost += self.region(out, from, to, depth + 1, loops, inner, counts)?;
                    at = after;
                    continue;
                }
                _ => {}
            }
            match op.opcode {
                End => {
                    let _ = writeln!(out, "{pad}return;");
                    if open.is_empty() {
                        break;
                    }
                    dead = true;
                    at = next;
                }
                Call | CallC | CallU => {
                    if depth >= BLOCK_LIMIT {
                        return None;
                    }
                    let _ = writeln!(out, "{pad}if ({}) {{", taken(&op));
                    let before = self.temps;
                    cost += self.region(out, destination, destination + count, depth + 1, loops, inner + 1, counts)?;
                    if op.opcode != Call {
                        self.temps = either(&before, &self.temps);
                    }
                    let _ = writeln!(out, "{pad}}}");
                    at = next;
                }
                IfU | IfC => {
                    let after = destination + count;
                    if destination < next || after > end || depth >= BLOCK_LIMIT || skips.iter().any(|&(_, to)| to < after) {
                        return None;
                    }
                    let _ = writeln!(out, "{pad}if ({}) {{", taken(&op));
                    let before = self.temps;
                    let body = self.region(out, next, destination, depth + 1, loops, inner + 1, counts)?;
                    let _ = writeln!(out, "{pad}}} else {{");
                    let then = std::mem::replace(&mut self.temps, before);
                    let otherwise = self.region(out, destination, after, depth + 1, loops, inner + 1, counts)?;
                    self.temps = either(&then, &self.temps);
                    let _ = writeln!(out, "{pad}}}");
                    cost += body.max(otherwise);
                    at = after;
                }
                JmpC | JmpU => {
                    if destination <= at || destination > end {
                        return None;
                    }
                    if !open.is_empty() {
                        let _ = writeln!(out, "{base}}}");
                        open.clear();
                    }
                    let n = counts.1;
                    counts.1 += 1;
                    let taken = taken(&op);
                    if guard.is_empty() {
                        let _ = writeln!(out, "{base}bool skip{n} = {taken};");
                    } else {
                        let _ = writeln!(out, "{base}bool skip{n} = !({guard}) && {taken};");
                    }
                    skips.push((n, destination));
                    jumped.push((destination, self.temps));
                    at = next;
                }
                Loop => {
                    let after = destination + 1;
                    if destination < at || after > end || depth >= BLOCK_LIMIT || skips.iter().any(|&(_, to)| to < after) {
                        return None;
                    }
                    let integer = op.instruction.integer_index();
                    let _ = writeln!(out, "{pad}{{");
                    let _ = writeln!(out, "{pad}    ivec4 integer{loops} = integers[{integer}];");
                    let _ = writeln!(out, "{pad}    address.z = integer{loops}.y;");
                    let _ = writeln!(out, "{pad}    for (uint lap{loops} = 0u; lap{loops} <= uint(integer{loops}.x); lap{loops}++) {{");
                    // gone over till what a lap leaves holds as it starts too
                    loop {
                        let (before, counted) = (self.temps, *counts);
                        self.left.push(before);
                        let lap = self.region(&mut String::new(), next, after, depth + 1, loops + 1, inner + 2, counts);
                        self.left.pop();
                        lap?;
                        *counts = counted;
                        self.temps = either(&before, &self.temps);
                        if self.temps == before {
                            break;
                        }
                    }
                    self.left.push(self.temps);
                    let body = self.region(out, next, after, depth + 1, loops + 1, inner + 2, counts)?;
                    self.temps = either(&self.left.pop().unwrap_or_default(), &self.temps);
                    let _ = writeln!(out, "{pad}        address.z += integer{loops}.z;");
                    let _ = writeln!(out, "{pad}    }}");
                    let _ = writeln!(out, "{pad}}}");
                    cost += 256 * body;
                    at = after;
                }
                Break | BreakC => {
                    if loops == 0 {
                        return None;
                    }
                    if let Some(left) = self.left.last_mut() {
                        *left = either(left, &self.temps);
                    }
                    let _ = writeln!(out, "{pad}if ({}) {{", taken(&op));
                    let _ = writeln!(out, "{pad}    break;");
                    let _ = writeln!(out, "{pad}}}");
                    if op.opcode == Break {
                        if open.is_empty() {
                            break;
                        }
                        dead = true;
                    }
                    at = next;
                }
                _ => {
                    self.instruction(out, at, &pad);
                    at = next;
                }
            }
        }
        if !open.is_empty() {
            let _ = writeln!(out, "{base}}}");
        }
        self.looked_up.clear();
        Some(cost)
    }

    /// a program with flow, its runs picked by address, the block stack
    /// handled between them as shade.vert handles it between instructions.
    /// every address a block can end at starts a run, so no end goes by
    /// unseen.
    fn dispatch(&mut self, out: &mut String) {
        let _ = writeln!(out, "    uint pc = {}u;", self.entry);
        out.push_str("    uint budget = 0u;\n");
        out.push_str("    while (true) {\n");
        out.push_str(BLOCK_ENDS);
        let _ = writeln!(out, "        if (pc >= {PROGRAM_SIZE}u || budget >= {BUDGET}u) {{");
        out.push_str("            return;\n");
        out.push_str("        }\n");
        out.push_str("        switch (pc) {\n");
        let starts: Vec<u32> = self.runs.keys().copied().collect();
        for start in starts {
            let run = &self.runs[&start];
            let (length, body, exit) = (run.length(), run.body.clone(), run.exit);
            let _ = writeln!(out, "        case {start}u:");
            let _ = writeln!(out, "            budget += {length}u;");
            self.looked_up.clear();
            for (i, address) in (0u32..).zip(body) {
                // shade.vert runs instruction i of the run only while the
                // budget before the run plus i is under the limit
                let op = &self.ops[address as usize];
                if i > 0 && op.opcode.writes() && op.destination < 0x10 {
                    let _ = writeln!(out, "            if (budget >= {}u) {{", BUDGET + length - i);
                    out.push_str("                return;\n");
                    out.push_str("            }\n");
                }
                // from wherever it came
                self.temps = [[Known::LARGE; 4]; 16];
                self.instruction(out, address, "            ");
            }
            match exit {
                Exit::Fall(next) => {
                    let _ = writeln!(out, "            pc = {next}u;");
                }
                Exit::End => {
                    let _ = writeln!(out, "            pc = {FINISHED}u;");
                }
                Exit::Flow(at) => self.flow(out, at),
            }
            out.push_str("            break;\n");
        }
        out.push_str("        default:\n");
        let _ = writeln!(out, "            pc = {FINISHED}u;");
        out.push_str("            break;\n");
        out.push_str("        }\n");
        out.push_str("    }\n");
    }

    /// a flow instruction, as shade.vert's run does it.
    fn flow(&self, out: &mut String, at: u32) {
        let op = &self.ops[at as usize];
        let (destination, count) = op.instruction.flow_target();
        let next = at + 1;
        let taken = taken(op, self.switches);
        let indent = "            ";
        match op.opcode {
            OpCode::Call | OpCode::CallC | OpCode::CallU => {
                let _ = writeln!(out, "{indent}if ({taken}) {{");
                let _ = writeln!(out, "{indent}    pc = enter({destination}u, {count}u, {next}u);");
                let _ = writeln!(out, "{indent}}} else {{");
                let _ = writeln!(out, "{indent}    pc = {next}u;");
                let _ = writeln!(out, "{indent}}}");
            }
            OpCode::JmpC | OpCode::JmpU => {
                let _ = writeln!(out, "{indent}pc = {taken} ? {destination}u : {next}u;");
            }
            OpCode::IfU | OpCode::IfC => {
                // the body, then on past the else block, or the else block
                let body = destination - next.min(destination);
                let after = destination + count;
                let _ = writeln!(out, "{indent}if ({taken}) {{");
                let _ = writeln!(out, "{indent}    pc = enter({next}u, {body}u, {after}u);");
                let _ = writeln!(out, "{indent}}} else {{");
                let _ = writeln!(out, "{indent}    pc = enter({destination}u, {count}u, {after}u);");
                let _ = writeln!(out, "{indent}}}");
            }
            OpCode::Loop => {
                let integer = op.instruction.integer_index();
                let end = destination + 1;
                let _ = writeln!(out, "{indent}{{");
                let _ = writeln!(out, "{indent}    ivec4 integer = integers[{integer}];");
                let _ = writeln!(out, "{indent}    address.z = integer.y;");
                let _ = writeln!(out, "{indent}    if (blocks < 16) {{");
                let _ = writeln!(out, "{indent}        block_end[blocks] = {end}u;");
                let _ = writeln!(out, "{indent}        block_return[blocks] = {end}u;");
                let _ = writeln!(out, "{indent}        block_repeat[blocks] = uint(integer.x);");
                let _ = writeln!(out, "{indent}        block_increment[blocks] = integer.z;");
                let _ = writeln!(out, "{indent}        block_start[blocks] = {next}u;");
                let _ = writeln!(out, "{indent}        block_loop[blocks] = true;");
                let _ = writeln!(out, "{indent}        blocks++;");
                let _ = writeln!(out, "{indent}    }}");
                let _ = writeln!(out, "{indent}    pc = {next}u;");
                let _ = writeln!(out, "{indent}}}");
            }
            OpCode::Break | OpCode::BreakC => {
                // out of the innermost loop and anything open inside it
                let _ = writeln!(out, "{indent}{{");
                let _ = writeln!(out, "{indent}    uint next = {next}u;");
                let _ = writeln!(out, "{indent}    if ({taken}) {{");
                let _ = writeln!(out, "{indent}        while (blocks > 0) {{");
                let _ = writeln!(out, "{indent}            blocks--;");
                let _ = writeln!(out, "{indent}            if (block_loop[blocks]) {{");
                let _ = writeln!(out, "{indent}                next = block_return[blocks];");
                let _ = writeln!(out, "{indent}                break;");
                let _ = writeln!(out, "{indent}            }}");
                let _ = writeln!(out, "{indent}        }}");
                let _ = writeln!(out, "{indent}    }}");
                let _ = writeln!(out, "{indent}    pc = next;");
                let _ = writeln!(out, "{indent}}}");
            }
            _ => unreachable!("only flow instructions end a run with flow"),
        }
    }

    /// an arithmetic instruction, as shade.vert's arithmetic and
    /// multiply_add do it, all its sources read before anything is written.
    fn instruction(&mut self, out: &mut String, at: u32, indent: &str) {
        use OpCode::*;
        let op = self.ops[at as usize];
        let sources = match op.opcode {
            Mad | MadI => 3,
            Add | Dp3 | Dp4 | Dph | DphI | Dst | DstI | Mul | Sge | SgeI | Slt | SltI | Max | Min | Cmp => 2,
            Ex2 | Lg2 | LitP | Flr | Rcp | Rsq | Mov | Mova => 1,
            // nop, emits and the encodings that do nothing
            _ => return,
        };
        let mask = mask(op.mask);
        let effect = match op.opcode {
            Mova => op.mask & 0b1100 != 0,
            Cmp | LitP => true,
            _ => !mask.is_empty(),
        };
        if !effect {
            return;
        }
        // one over what was held short of infinity is still nothing, its
        // logarithm still as large
        let vast = self.known(&op.sources[0])[0].large();
        let (held, sum) = self.hold(&op, sources);
        let result_of = |product: String, add: &str| match (held, sum) {
            (true, _) => format!("capped(capped({product}){add})"),
            (_, true) => format!("capped({product}{add})"),
            _ => format!("{product}{add}"),
        };
        let mut from = ["a", "b", "c"].map(str::to_owned);
        for (from, source) in from.iter_mut().zip(&op.sources[..sources]) {
            *from = self.operand(out, source, indent);
        }
        // the ones that read a source once take it where they do
        let once = matches!(op.opcode, Add | Dp3 | Dp4 | Mul | Sge | SgeI | Slt | SltI | Flr | Mov | Mad | MadI);
        if !once {
            let _ = writeln!(out, "{indent}{{");
            for (name, from) in ["a", "b", "c"].iter().zip(&mut from[..sources]) {
                let _ = writeln!(out, "{indent}    vec4 {name} = {from};");
                *from = (*name).to_owned();
            }
        }
        let [a, b, c] = &from;
        let result = match op.opcode {
            Add => result_of(a.clone(), &format!(" + {b}")),
            Dp3 | Dp4 | Dph | DphI => {
                let count = if op.opcode == Dp4 { 4 } else { 3 };
                // the first source's w taken as one
                let add = if matches!(op.opcode, Dph | DphI) { " + b.w" } else { "" };
                match (held, sum) {
                    (true, _) => format!("capped(vec4(sum{count}(capped(multiply4({a}, {b}))){add}))"),
                    (_, true) => format!("capped(vec4(dot{count}({a}, {b}){add}))"),
                    _ => format!("vec4(dot{count}({a}, {b}){add})"),
                }
            }
            Dst | DstI if held => "vec4(1.0, capped(vec4(multiply(a.y, b.y))).x, a.z, b.w)".to_owned(),
            Dst | DstI => "vec4(1.0, multiply(a.y, b.y), a.z, b.w)".to_owned(),
            Ex2 => result_of("vec4(exp2(a.x))".to_owned(), ""),
            Lg2 if vast => result_of("vec4(vast(a.x) ? a.x : log2(a.x))".to_owned(), ""),
            Lg2 => result_of("vec4(log2(a.x))".to_owned(), ""),
            LitP => {
                let _ = writeln!(out, "{indent}    condition = bvec2(a.x >= 0.0, a.w >= 0.0);");
                "vec4(max(a.x, 0.0), clamp(a.y, -127.9961, 127.9961), 0.0, max(a.w, 0.0))".to_owned()
            }
            Mul if held => format!("capped(multiply4({a}, {b}))"),
            Mul => format!("multiply4({a}, {b})"),
            Sge | SgeI => format!("vec4(greaterThanEqual({a}, {b}))"),
            Slt | SltI => format!("vec4(lessThan({a}, {b}))"),
            Flr => format!("floor({a})"),
            // NaN behaving as on hardware, max(0, NaN) is NaN but
            // max(NaN, 0) is 0
            Max => "vec4(a.x > b.x ? a.x : b.x, a.y > b.y ? a.y : b.y, a.z > b.z ? a.z : b.z, a.w > b.w ? a.w : b.w)"
                .to_owned(),
            Min => "vec4(a.x < b.x ? a.x : b.x, a.y < b.y ? a.y : b.y, a.z < b.z ? a.z : b.z, a.w < b.w ? a.w : b.w)"
                .to_owned(),
            Rcp | Rsq => {
                let over = if op.opcode == Rcp { "1.0 / a.x" } else { "1.0 / sqrt(a.x)" };
                result_of(if vast { format!("vec4(vast(a.x) ? 0.0 : {over})") } else { format!("vec4({over})") }, "")
            }
            Mov => a.clone(),
            Mad | MadI => result_of(format!("multiply4({a}, {b})"), &format!(" + {c}")),
            Mova => {
                if op.mask & 0b1000 != 0 {
                    let _ = writeln!(out, "{indent}    address.x = to_int(a.x);");
                }
                if op.mask & 0b0100 != 0 {
                    let _ = writeln!(out, "{indent}    address.y = to_int(a.y);");
                }
                self.looked_up.clear();
                let _ = writeln!(out, "{indent}}}");
                return;
            }
            Cmp => {
                let [x, y] = op.instruction.compare_modes();
                let (x, y) = (compare(x, "a.x", "b.x"), compare(y, "a.y", "b.y"));
                let _ = writeln!(out, "{indent}    condition = bvec2({x}, {y});");
                let _ = writeln!(out, "{indent}}}");
                return;
            }
            _ => unreachable!("every opcode with sources has a result"),
        };
        let destination = register(op.destination);
        // the components it doesn't write keep their values
        let _ = match mask.len() {
            0 => Ok(()),
            4 => writeln!(out, "{indent}{destination} = {result};"),
            _ => writeln!(out, "{indent}{destination}.{mask} = ({result}).{mask};"),
        };
        if !once {
            let _ = writeln!(out, "{indent}}}");
        }
    }

    /// what a source is known to hold.
    fn known(&self, operand: &Operand) -> [Known; 4] {
        let register = operand.register;
        operand.swizzle.map(|component| {
            let i = component as usize & 3;
            let named = |id: u32| Known { id, ..Known::default() };
            let known = match register {
                0x10..=0x1F => self.temps[register as usize - 0x10][i],
                0..=0x0F => named(1 + register * 4 + i as u32),
                _ if operand.index == 0 => named(1 + (register - 0x10) * 4 + i as u32),
                _ => Known::default(),
            };
            if operand.negate { Known { high: known.low, low: known.high, ..known } } else { known }
        })
    }

    /// notes what an instruction leaves in its temporary, and whether its
    /// products or its result could go past the largest float and have to be
    /// held short of it. only one over something, a logarithm or a power is
    /// that large.
    fn hold(&mut self, op: &Op, sources: usize) -> (bool, bool) {
        use OpCode::*;
        let none = [Known::default(); 4];
        let mut from = [none; 3];
        for (from, source) in from.iter_mut().zip(&op.sources[..sources]) {
            *from = self.known(source);
        }
        let ([a, b, c], small) = (from, Known::default());
        let fits = |x: Known, y: Known| {
            let over = |x: Known, y: Known| x.id != 0 && self.over.get(&y.id).is_some_and(|under| under.contains(&x.id));
            !x.large() && !y.large() || over(x, y) || over(y, x)
        };
        let product: [bool; 4] = std::array::from_fn(|i| !fits(a[i], b[i]));
        let of = |large: bool| if large { Known::LARGE } else { small };
        let writes = |i: usize| op.mask & (0b1000 >> i) != 0;
        let any = |large: [bool; 4]| (0..4).any(|i| writes(i) && large[i]);
        let mut same = true;
        let (mut held, mut sum) = (false, false);
        let mut result: [Known; 4] = match op.opcode {
            Add => {
                let large = std::array::from_fn(|i| a[i].large() || b[i].large());
                (same, sum) = (false, any(large));
                large.map(of)
            }
            Mul => {
                (same, held) = (false, any(product));
                product.map(of)
            }
            Mad | MadI => {
                let large = std::array::from_fn(|i| product[i] || c[i].large());
                (same, held, sum) = (false, any(product), any(large));
                large.map(of)
            }
            Dst | DstI => {
                (same, held) = (false, writes(1) && product[1]);
                [small, of(product[1]), a[2], b[3]]
            }
            Dp3 | Dp4 | Dph | DphI => {
                let count = if op.opcode == Dp4 { 4 } else { 3 };
                held = product[..count].contains(&true);
                sum = held || matches!(op.opcode, Dph | DphI) && b[3].large();
                [of(sum); 4]
            }
            // back from one over the root to the root
            Rcp if self.roots.contains(&a[0].id) => [small; 4],
            Rcp | Rsq | Ex2 | Lg2 => {
                sum = true;
                [Known { id: 0, high: op.opcode != Lg2, low: matches!(op.opcode, Rcp | Lg2) }; 4]
            }
            Max | Min => {
                same = false;
                std::array::from_fn(|i| {
                    let (a, b) = (a[i], b[i]);
                    let (either, both) = ((a.high || b.high, a.low || b.low), (a.high && b.high, a.low && b.low));
                    if op.opcode == Max { Known { id: 0, high: either.0, low: both.1 } } else { Known { id: 0, high: both.0, low: either.1 } }
                })
            }
            LitP => {
                same = false;
                [Known { id: 0, low: false, ..a[0] }, small, small, Known { id: 0, low: false, ..a[3] }]
            }
            Flr => {
                same = false;
                a.map(|a| Known { id: 0, ..a })
            }
            Mov => a,
            Sge | SgeI | Slt | SltI => none,
            _ => return (false, false),
        };
        if !(0x10..0x20).contains(&op.destination) {
            return (false, false);
        }
        if op.opcode != Mov {
            for i in 0..4 {
                self.names += u32::from(i == 0 || !same);
                result[i].id = self.names;
            }
            let id = result[0].id;
            match op.opcode {
                Dp3 | Dp4 => {
                    let ids: Vec<u32> = a[..if op.opcode == Dp4 { 4 } else { 3 }].iter().map(|a| a.id).collect();
                    if !ids.contains(&0) && ids.iter().zip(&b).all(|(&a, b)| a == b.id) {
                        self.squares.insert(id, ids);
                    }
                }
                Rsq if a[0].id != 0 => {
                    let mut under = self.squares.get(&a[0].id).cloned().unwrap_or_default();
                    under.push(a[0].id);
                    self.over.insert(id, under);
                    if !a[0].large() {
                        self.roots.insert(id);
                    }
                }
                _ => {}
            }
        }
        for i in (0..4).filter(|&i| writes(i)) {
            self.temps[op.destination as usize - 0x10][i] = result[i];
        }
        (held, sum)
    }

    /// a source's value with its swizzle and negation, as shade.vert's
    /// source and operand read it.
    fn operand(&mut self, out: &mut String, operand: &Operand, indent: &str) -> String {
        let register = operand.register;
        let value = if register < 0x10 {
            if self.packed & (1 << register) == 0 {
                // nothing packed for it, shade.vert reads zero
                "vec4(0.0)".to_owned()
            } else {
                self.read |= 1 << register;
                format!("v{register}")
            }
        } else if register < 0x20 {
            format!("temp{}", register - 0x10)
        } else {
            let uniform = register - 0x20;
            match operand.index {
                0 => format!("floats[{uniform}]"),
                index => {
                    let value = format!("uniform_at({uniform} + address.{})", ["x", "y", "z"][(index as usize - 1).min(2)]);
                    match self.looked_up.iter().find(|(known, _)| *known == value) {
                        Some((_, name)) => name.clone(),
                        None => {
                            self.lookups += 1;
                            let name = format!("at{}", self.lookups);
                            let _ = writeln!(out, "{indent}vec4 {name} = {value};");
                            self.looked_up.push((value, name.clone()));
                            name
                        }
                    }
                }
            }
        };
        let swizzled = if operand.swizzle == [0, 1, 2, 3] {
            value
        } else {
            let swizzle: String = operand.swizzle.iter().map(|&component| b"xyzw"[component as usize & 3] as char).collect();
            format!("{value}.{swizzle}")
        };
        if operand.negate {
            format!("-{swizzled}")
        } else {
            swizzled
        }
    }
}

/// every address execution can come in at, the entry and whatever the flow
/// instructions at some addresses can send it to, a block's end included,
/// so that runs split there.
fn starts(ops: &Ops, entry: u32, flows: impl IntoIterator<Item = u32>) -> BTreeSet<u32> {
    let mut starts = BTreeSet::from([entry]);
    for at in flows {
        let op = &ops[at as usize];
        let (destination, count) = op.instruction.flow_target();
        let next = at + 1;
        match op.opcode {
            OpCode::Call | OpCode::CallC | OpCode::CallU => starts.extend([destination, destination + count, next]),
            // the body's end is the destination, or the body's start when
            // the destination comes first
            OpCode::IfU | OpCode::IfC => starts.extend([next, destination, destination + count]),
            OpCode::JmpC | OpCode::JmpU => starts.extend([destination, next]),
            OpCode::Loop => starts.extend([next, destination + 1]),
            OpCode::Break | OpCode::BreakC | OpCode::End => {
                starts.insert(next);
            }
            _ => {}
        }
    }
    starts
}

/// the runs execution can reach from an entry point.
fn runs(ops: &Ops, entry: u32, switches: Option<u16>) -> Result<BTreeMap<u32, Run>, String> {
    // split where any word could send execution, then again only where the
    // reachable flow does, without earlier programs' leftovers
    let everywhere = starts(ops, entry, 0..ops.len() as u32);
    let first = reachable(ops, &everywhere, entry, switches)?;
    let flows: Vec<u32> = first
        .values()
        .filter_map(|run| match run.exit {
            Exit::Flow(at) => Some(at),
            _ => None,
        })
        .collect();
    reachable(ops, &starts(ops, entry, flows), entry, switches)
}

/// every instruction execution can reach from an entry point, by address,
/// none where its flow goes too many ways to follow.
pub(super) fn reachable_ops(ops: &Ops, entry: u32) -> Option<Vec<u32>> {
    let runs = runs(ops, entry, None).ok()?;
    Some(
        runs.into_values()
            .flat_map(|run| {
                let flow = match run.exit {
                    Exit::Flow(at) => Some(at),
                    _ => None,
                };
                run.body.into_iter().chain(flow)
            })
            .collect(),
    )
}

/// the run from start, up to the next start, an end or a flow instruction.
fn scan(ops: &Ops, starts: &BTreeSet<u32>, start: u32) -> Run {
    let mut body = Vec::new();
    let mut at = start;
    let exit = loop {
        if at as usize >= PROGRAM_SIZE || (at != start && starts.contains(&at)) {
            break Exit::Fall(at);
        }
        match ops[at as usize].opcode {
            OpCode::End => break Exit::End,
            OpCode::Call
            | OpCode::CallC
            | OpCode::CallU
            | OpCode::IfU
            | OpCode::IfC
            | OpCode::JmpC
            | OpCode::JmpU
            | OpCode::Loop
            | OpCode::Break
            | OpCode::BreakC => break Exit::Flow(at),
            _ => body.push(at),
        }
        at += 1;
    };
    Run { body, exit }
}

/// a block open on the stack as the translation follows execution, all of
/// it but how many more times a loop goes round, which the uniforms decide.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Open {
    end: u32,
    /// where execution goes once the block is done.
    back: u32,
    /// where a loop goes round again from.
    start: u32,
    is_loop: bool,
}

/// the runs execution can reach from the entry, following it with the blocks it
/// has open, every way a condition or a loop's count could send it. a block's
/// end is only an end with the block open.
fn reachable(ops: &Ops, starts: &BTreeSet<u32>, entry: u32, switches: Option<u16>) -> Result<BTreeMap<u32, Run>, String> {
    let mut runs = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut pending = vec![(entry, Vec::new())];
    while let Some((at, open)) = pending.pop() {
        for (at, open) in settle(at, open) {
            if at as usize >= PROGRAM_SIZE || !seen.insert((at, open.clone())) {
                continue;
            }
            if seen.len() > STATES {
                return Err(format!("its flow goes more than {STATES} ways"));
            }
            let exit = runs.entry(at).or_insert_with(|| scan(ops, starts, at)).exit;
            match exit {
                Exit::Fall(next) => pending.push((next, open)),
                Exit::End => {}
                Exit::Flow(flow) => pending.extend(follow(&ops[flow as usize], flow, open, switches)),
            }
        }
    }
    Ok(runs)
}

/// where execution goes once the blocks ending where it is are done,
/// innermost first, as the top of the dispatch loop works it out, a loop
/// going round again or not.
fn settle(at: u32, open: Vec<Open>) -> Vec<(u32, Vec<Open>)> {
    let mut settled = Vec::new();
    let mut seen = HashSet::new();
    let mut pending = vec![(at, open)];
    while let Some((at, mut open)) = pending.pop() {
        if !seen.insert((at, open.clone())) {
            continue;
        }
        match open.last().cloned() {
            Some(top) if top.end == at => {
                if top.is_loop {
                    pending.push((top.start, open.clone()));
                }
                open.pop();
                pending.push((top.back, open));
            }
            _ => settled.push((at, open)),
        }
    }
    settled
}

/// where a flow instruction can send execution and the blocks it leaves
/// open, both ways where its condition decides.
fn follow(op: &Op, at: u32, open: Vec<Open>, switches: Option<u16>) -> Vec<(u32, Vec<Open>)> {
    let (destination, count) = op.instruction.flow_target();
    let next = at + 1;
    let push = |mut open: Vec<Open>, block: Open| {
        if open.len() < BLOCK_LIMIT {
            open.push(block);
        }
        open
    };
    let call = Open { end: destination + count, back: next, start: destination, is_loop: false };
    let fixed = fixed(op, switches);
    match op.opcode {
        OpCode::CallU | OpCode::JmpU if fixed == Some(false) => vec![(next, open)],
        OpCode::CallU if fixed == Some(true) => vec![(destination, push(open, call))],
        OpCode::JmpU if fixed == Some(true) => vec![(destination, open)],
        OpCode::Call => vec![(destination, push(open, call))],
        OpCode::CallC | OpCode::CallU => vec![(destination, push(open.clone(), call)), (next, open)],
        OpCode::IfU | OpCode::IfC => {
            let after = destination + count;
            let body = Open { end: next + (destination - next.min(destination)), back: after, start: next, is_loop: false };
            let otherwise = Open { end: after, back: after, start: destination, is_loop: false };
            match fixed {
                Some(true) => vec![(next, push(open, body))],
                Some(false) => vec![(destination, push(open, otherwise))],
                None => vec![(next, push(open.clone(), body)), (destination, push(open, otherwise))],
            }
        }
        OpCode::JmpC | OpCode::JmpU => vec![(destination, open.clone()), (next, open)],
        OpCode::Loop => {
            let block = Open { end: destination + 1, back: destination + 1, start: next, is_loop: true };
            vec![(next, push(open, block))]
        }
        OpCode::Break => vec![broken(open, next)],
        OpCode::BreakC => vec![broken(open.clone(), next), (next, open)],
        _ => Vec::new(),
    }
}

/// a break, out of the innermost loop and whatever is open inside it, or
/// on with nothing open when no loop is.
fn broken(mut open: Vec<Open>, next: u32) -> (u32, Vec<Open>) {
    while let Some(block) = open.pop() {
        if block.is_loop {
            return (block.back, open);
        }
    }
    (next, open)
}

/// whether an on/off uniform's flow instruction is taken, with the
/// uniforms' values known.
fn fixed(op: &Op, switches: Option<u16>) -> Option<bool> {
    let set = switches? & (1 << op.instruction.bool_index()) != 0;
    match op.opcode {
        OpCode::CallU | OpCode::IfU => Some(set),
        OpCode::JmpU => Some(set == (op.instruction.0 & 1 == 0)),
        _ => None,
    }
}

/// whether a flow instruction is taken, as shade.vert's flow_condition
/// works it out, its fields folded in.
fn taken(op: &Op, switches: Option<u16>) -> String {
    if let Some(taken) = fixed(op, switches) {
        return taken.to_string();
    }
    let instruction = op.instruction;
    let set = format!("((bools & {}u) != 0u)", 1u32 << instruction.bool_index());
    match op.opcode {
        OpCode::Call | OpCode::Break => "true".to_owned(),
        OpCode::CallU | OpCode::IfU => set,
        // the low bit of its count turns it around
        OpCode::JmpU if instruction.0 & 1 == 0 => set,
        OpCode::JmpU => format!("!{set}"),
        _ => {
            let [x, y] = instruction.condition_reference();
            let x = if x { "condition.x" } else { "!condition.x" };
            let y = if y { "condition.y" } else { "!condition.y" };
            match instruction.condition_op() {
                0 => format!("({x} || {y})"),
                1 => format!("({x} && {y})"),
                2 => x.to_owned(),
                _ => y.to_owned(),
            }
        }
    }
}

/// a comparison as shade.vert's compare makes it. not equal is true for
/// NaN there, which only negating equal keeps whatever the compiler.
fn compare(mode: u32, a: &str, b: &str) -> String {
    match mode {
        0 => format!("{a} == {b}"),
        1 => format!("!({a} == {b})"),
        2 => format!("{a} < {b}"),
        3 => format!("{a} <= {b}"),
        4 => format!("{a} > {b}"),
        5 => format!("{a} >= {b}"),
        _ => "true".to_owned(),
    }
}

/// the components a write mask selects, its most significant bit x.
fn mask(mask: u32) -> String {
    [(8, 'x'), (4, 'y'), (2, 'z'), (1, 'w')]
        .iter()
        .filter(|&&(bit, _)| mask & bit != 0)
        .map(|&(_, component)| component)
        .collect()
}

/// an output or temporary register a destination names.
fn register(destination: u32) -> String {
    if destination < 0x10 {
        format!("output{destination}")
    } else {
        format!("temp{}", destination - 0x10)
    }
}

/// a semantic component's value, as shade.vert's semantic reads it, the
/// default for one no register carries, zero for one past the enabled
/// registers.
fn semantic(slot: u32, missing: &str) -> String {
    if slot == u32::MAX {
        missing.to_owned()
    } else if slot >= 64 {
        "0.0".to_owned()
    } else {
        format!("output{}.{}", slot >> 2, ['x', 'y', 'z', 'w'][(slot & 3) as usize])
    }
}

/// shade.vert's interface and the helpers its arithmetic uses, the same
/// layouts so stage_shading fills it the same way, and no program buffer.
const HEADER: &str = r#"#version 450

layout(location = 0) out vec4 out_color;
layout(location = 1) out vec4 out_texcoords01;
layout(location = 2) out vec2 out_texcoord2;
layout(location = 3) noperspective out float out_depth;
layout(location = 4) out vec4 out_quaternion;
layout(location = 5) out vec4 out_view;

layout(std430, set = 0, binding = 6) readonly buffer Shading {
    vec4 floats[96];
    ivec4 integers[4];
    uint bools;
    uint entry;
    uint stride;
    uint pad;
    uint slots[16];
    uint semantics[24];
    vec4 depth_map;
    vec4 viewport;
};

layout(std430, set = 0, binding = 7) readonly buffer Inputs {
    vec4 inputs[];
};

vec4 temp0, temp1, temp2, temp3, temp4, temp5, temp6, temp7, temp8, temp9, temp10, temp11, temp12, temp13, temp14, temp15;
vec4 output0, output1, output2, output3, output4, output5, output6, output7, output8, output9, output10, output11, output12, output13, output14, output15;
ivec3 address;
bvec2 condition;

float multiply(float a, float b) {
    float product = a * b;
    return mix(product, mix(mix(0.0, product, isnan(b)), product, isnan(a)), isnan(product));
}

int to_int(float value) {
    return isnan(value) ? 0 : int(clamp(value, -2147483648.0, 2147483520.0));
}

vec4 multiply4(vec4 a, vec4 b) {
    vec4 product = a * b;
    return mix(product, mix(mix(vec4(0.0), product, isnan(b)), product, isnan(a)), isnan(product));
}

vec4 capped(vec4 value) {
    return value;
}

bool vast(float value) {
    return false;
}

float sum3(vec4 value) {
    return value.x + value.y + value.z;
}

float sum4(vec4 value) {
    return value.x + value.y + value.z + value.w;
}

float dot3(vec4 a, vec4 b) {
    return sum3(multiply4(a, b));
}

float dot4(vec4 a, vec4 b) {
    return sum4(multiply4(a, b));
}

vec4 uniform_at(int index) {
    vec4 value = floats[min(uint(index), 95u)];
    return uint(index) < 96u ? value : vec4(0.0);
}

"#;

/// shade.vert's block stack and enter, for programs with flow.
const BLOCKS: &str = r#"uint block_end[16];
uint block_return[16];
uint block_repeat[16];
int block_increment[16];
uint block_start[16];
bool block_loop[16];
int blocks;

uint enter(uint start, uint count, uint return_address) {
    if (blocks < 16) {
        block_end[blocks] = start + count;
        block_return[blocks] = return_address;
        block_repeat[blocks] = 0u;
        block_increment[blocks] = 0;
        block_start[blocks] = start;
        block_loop[blocks] = false;
        blocks++;
    }
    return start;
}

"#;

/// shade.vert's handling of the blocks that end where execution is, a
/// loop going round again, anything else returning, innermost first. naga
/// evaluates both sides of &&, so the stack is looked at only once it
/// holds something.
const BLOCK_ENDS: &str = r#"        while (blocks > 0) {
            int top = blocks - 1;
            if (pc != block_end[top]) {
                break;
            }
            address.z += block_increment[top];
            if (block_repeat[top] == 0u) {
                pc = block_return[top];
                blocks--;
            } else {
                block_repeat[top]--;
                pc = block_start[top];
            }
        }
"#;

/// shade.vert's main from the position on, the PICA placing vertices on a
/// sixteenth of a pixel, halves to even as both round them, and clipping z
/// to -w..0, which Vulkan has as 0..w.
const EPILOGUE: &str = r#"    if (position.w > 1e-5) {
        vec2 window = viewport.xy + (position.xy / position.w * 0.5 + 0.5) * viewport.zw;
        window = roundEven(window * 16.0) / 16.0;
        vec2 placed = ((window - viewport.xy) / viewport.zw * 2.0 - 1.0) * position.w;
        position = vec4(placed, position.z, position.w);
    }
    // z on an end of the range the PICA draws when it misses one only by
    // rounding, as clip_triangle has it
    float z_over_w = position.z / position.w;
    if (z_over_w > 0.0 && z_over_w < 1e-8) {
        position.z = 0.0;
    } else if (z_over_w < -1.0 && z_over_w > -1.00001) {
        position.z = -position.w;
    }
    gl_Position = vec4(position.xy, -position.z, position.w);
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// a little random number generator, the same numbers every run.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }

        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }
    }

    /// an arithmetic instruction of any kind, its registers, swizzles,
    /// masks and address registers random.
    fn arithmetic(random: &mut Random) -> u32 {
        let ops = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x12, 0x13];
        let (destination, index, descriptor) = (random.below(32), random.below(4), random.below(128));
        let (wide, narrow) = (random.below(0x80), random.below(0x20));
        match random.below(10) {
            0..=4 => {
                let op = ops[random.below(ops.len() as u32) as usize];
                (op << 26) | (destination << 21) | (index << 19) | (wide << 12) | (narrow << 7) | descriptor
            }
            5 => {
                let op = [0x18, 0x19, 0x1A, 0x1B][random.below(4) as usize];
                (op << 26) | (destination << 21) | (index << 19) | (narrow << 14) | (wide << 7) | descriptor
            }
            6 => (0x2E << 26) | (random.below(8) << 24) | (random.below(8) << 21) | (index << 19) | (wide << 12) | (narrow << 7) | descriptor,
            7 => {
                let (src1, src3) = (random.below(0x20), random.below(0x20));
                (0b111 << 29) | (destination << 24) | (index << 22) | (src1 << 17) | (wide << 10) | (src3 << 5) | (descriptor & 0x1F)
            }
            8 => {
                let (src1, src2) = (random.below(0x20), random.below(0x20));
                (0b110 << 29) | (destination << 24) | (index << 22) | (src1 << 17) | (src2 << 12) | (wide << 5) | (descriptor & 0x1F)
            }
            // the encodings that do nothing, and a nop
            _ => [0x10 << 26, 0x1C << 26, 0x21 << 26][random.below(3) as usize] | random.below(1 << 20),
        }
    }

    /// a flow instruction of any kind, whatever it points at.
    fn flow(random: &mut Random, at: u32, length: u32) -> u32 {
        let destination = random.below(length + 1);
        let count = random.below(6);
        let condition = random.below(1 << 4) << 22;
        let target = (destination << 10) | count;
        match random.below(11) {
            0 => (0x24 << 26) | target,
            1 => (0x25 << 26) | condition | target,
            2 => (0x26 << 26) | condition | target,
            3 => (0x27 << 26) | condition | target,
            4 => (0x28 << 26) | condition | target,
            5 => (0x2C << 26) | condition | target,
            6 => (0x2D << 26) | condition | target,
            // a loop whose body is the next few instructions
            7 => (0x29 << 26) | (random.below(4) << 22) | ((at + 1 + random.below(4)) << 10),
            8 => 0x20 << 26,
            9 => (0x23 << 26) | condition,
            _ => 0x22 << 26,
        }
    }

    fn unit(program: &[u32], entry: u32, random: &mut Random) -> ShaderUnit {
        let mut unit = ShaderUnit::new();
        for (i, &word) in program.iter().enumerate() {
            unit.program[i] = word;
        }
        for descriptor in unit.descriptors.iter_mut() {
            *descriptor = random.next() & 0x7FFF_FFFF;
        }
        unit.entry_point = entry;
        unit.prepare();
        unit
    }

    /// words an earlier program left past a program's end change nothing about
    /// it.
    #[test]
    fn leftover_words_change_nothing() {
        let mut clean = ShaderUnit::new();
        // an if on switch 2 around a second move, out of inputs 1 and 3, a
        // move's second operand input 0
        clean.program[0] = 0x13 << 26 | 1 << 12;
        clean.program[1] = 0x27 << 26 | 2 << 22 | 3 << 10;
        clean.program[2] = 0x13 << 26 | 3 << 12;
        clean.program[3] = 0x22 << 26;
        clean.descriptors[0] = 0xF | 0x1B << 5;
        let mut left = clean.clone();
        left.program[4] = 0x27 << 26 | 9 << 22 | 6 << 10;
        left.program[5] = 0x13 << 26 | 2 << 12;
        left.program[6] = 0x22 << 26;
        let semantics = std::array::from_fn(|i| if i < 4 { i as u32 } else { u32::MAX });
        let [clean, left] = [clean, left].map(|mut unit| {
            unit.prepare();
            assert_eq!((unit.inputs_read(), unit.switches_read()), (0b1011, 0b100));
            [None, Some(0), Some(4)].map(|switches| translate(&unit.prepared().unwrap(), 0, &semantics, switches).unwrap())
        });
        assert_eq!(clean, left);
        // from the other's entry it is the other
        let mut other = ShaderUnit::new();
        other.program[4] = 0x27 << 26 | 9 << 22 | 6 << 10;
        other.program[5] = 0x13 << 26 | 2 << 12;
        other.program[6] = 0x22 << 26;
        other.entry_point = 4;
        other.prepare();
        assert_eq!((other.inputs_read(), other.switches_read()), (0b101, 1 << 9));
    }

    /// semantics the way raster.rs makes them, some components on output
    /// registers, some missing and some past the enabled ones.
    fn semantics(random: &mut Random) -> [u32; SEMANTICS] {
        std::array::from_fn(|_| match random.below(8) {
            0 => u32::MAX,
            1 => u32::MAX - 1,
            _ => random.below(64),
        })
    }

    /// translates and compiles, failing with the source on any error, and
    /// checks the SPIR-V with spirv-val when it is installed.
    fn compiles(unit: &ShaderUnit, semantics: &[u32; SEMANTICS]) -> String {
        let glsl = unit.translate(semantics).unwrap();
        let words = compile(&glsl).unwrap_or_else(|error| panic!("{error}\n{glsl}"));
        static CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let check = CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("zakuro-translated-{}-{check}.spv", std::process::id()));
        std::fs::write(&path, words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        if let Ok(output) = std::process::Command::new("spirv-val").arg("--target-env").arg("vulkan1.3").arg(&path).output() {
            assert!(output.status.success(), "{}\n{glsl}", String::from_utf8_lossy(&output.stderr));
        }
        let _ = std::fs::remove_file(path);
        glsl
    }

    /// programs of nothing but arithmetic come out straight, with no
    /// dispatch, and compile.
    #[test]
    fn straight_programs_compile() {
        let mut random = Random(11);
        for _ in 0..150 {
            let length = 1 + random.below(40);
            let mut program: Vec<u32> = (0..length).map(|_| arithmetic(&mut random)).collect();
            program.push(0x22 << 26);
            let unit = unit(&program, 0, &mut random);
            let glsl = compiles(&unit, &semantics(&mut random));
            assert!(!glsl.contains("switch"), "{glsl}");
        }
    }

    /// programs with flow of every kind, wherever it points, compile, the
    /// odd ones too, jumps out of ifs, calls that never return, breaks
    /// with no loop and runs past the end of the program.
    #[test]
    fn programs_with_flow_compile() {
        let mut random = Random(12);
        let mut compiled = 0;
        for _ in 0..250 {
            let length = 4 + random.below(40);
            let mut program = Vec::new();
            for at in 0..length {
                program.push(if random.below(4) == 0 { flow(&mut random, at, length) } else { arithmetic(&mut random) });
            }
            program.push(0x22 << 26);
            let entry = random.below(4);
            let unit = unit(&program, entry, &mut random);
            // falling into the words after the program leaves it to the
            // interpreter
            let semantics = semantics(&mut random);
            if unit.translate(&semantics).is_ok() {
                compiles(&unit, &semantics);
                compiled += 1;
            }
        }
        assert!(compiled > 150, "only {compiled} of 250 programs translated");
    }

    /// with the on/off uniforms known, the same programs compile, no
    /// longer than without and no longer reading them, and what they turn
    /// off is gone.
    #[test]
    fn programs_with_their_switches_known_compile_shorter() {
        let mut random = Random(15);
        let (mut compiled, mut shorter) = (0, 0);
        for _ in 0..250 {
            let length = 4 + random.below(40);
            let mut program = Vec::new();
            for at in 0..length {
                program.push(if random.below(3) == 0 { flow(&mut random, at, length) } else { arithmetic(&mut random) });
            }
            program.push(0x22 << 26);
            let unit = unit(&program, random.below(4), &mut random);
            let semantics = semantics(&mut random);
            let Ok(general) = unit.translate(&semantics) else { continue };
            let switches = random.below(1 << 16) as u16;
            let decoded = unit.prepared().unwrap();
            let folded = translate(&decoded, unit.entry_point, &semantics, Some(switches)).expect("what translates whole translates folded");
            compile(&folded).unwrap_or_else(|error| panic!("{error}\n{folded}"));
            assert!(folded.lines().count() <= general.lines().count(), "{folded}\n{general}");
            assert!(!folded.contains("bools &"), "{folded}");
            compiled += 1;
            shorter += usize::from(folded.lines().count() < general.lines().count());
        }
        assert!(compiled > 150 && shorter > 50, "{compiled} compiled, {shorter} shorter");
    }

    /// a uniform tail jump to an earlier routine at the top level is written
    /// out as straight code instead of a dispatch loop.
    #[test]
    fn a_uniform_tail_jump_to_an_earlier_routine_stays_structured() {
        let mut random = Random(16);
        let mut program = vec![0u32; 8];
        program[0] = 0x21 << 26;
        program[1] = 0x21 << 26;
        program[2] = 0x22 << 26;
        program[3] = 0x21 << 26;
        program[4] = 0x21 << 26;
        // JmpU to 0, taken when bool 0 is set in the switches.
        program[5] = 0x2D << 26;
        program[6] = 0x22 << 26;
        let unit = unit(&program, 4, &mut random);
        let semantics: [u32; SEMANTICS] = std::array::from_fn(|_| u32::MAX);
        let decoded = unit.prepared().unwrap();
        let folded = translate(&decoded, 4, &semantics, Some(1)).unwrap();
        assert!(!folded.contains("switch (pc)"), "{folded}");
        let general = translate(&decoded, 4, &semantics, None).unwrap();
        assert!(general.contains("switch (pc)"), "{general}");
    }

    /// execution falling into the words after a program, which run to the
    /// end of the program memory, leaves the program to the interpreter.
    #[test]
    fn programs_running_into_the_rest_of_memory_stay_interpreted() {
        let mut random = Random(14);
        // a jump past the end into words of zero, each an add
        let program = [(0x2C << 26) | (1 << 22) | (8 << 10), 0x22 << 26];
        let unit = unit(&program, 0, &mut random);
        assert!(unit.translate(&semantics(&mut random)).is_err());
    }

    /// a program running into the last word and past it, inside a call
    /// whose end is just past the program, returns from the call there,
    /// as the interpreter does.
    #[test]
    fn a_call_can_end_past_the_program() {
        let mut random = Random(13);
        let mut program = vec![0u32; PROGRAM_SIZE];
        // call 4090 for 6 instructions, the end at 4096, then end
        program[0] = (0x24 << 26) | (4090 << 10) | 6;
        program[1] = 0x22 << 26;
        for word in &mut program[4090..] {
            *word = arithmetic(&mut random) & !(0x3F << 26) | (0x13 << 26);
        }
        let unit = unit(&program, 0, &mut random);
        let glsl = compiles(&unit, &semantics(&mut random));
        assert!(!glsl.contains("switch"), "{glsl}");
    }
}
