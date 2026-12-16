//! hid:USER, buttons, circle pad, touch screen and motion sensors.

use serde::{Deserialize, Serialize};


use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::object::{KObject, SharedMemory};
use crate::kernel::sync::ResetType;
use crate::System;

pub const SHARED_MEMORY_SIZE: u32 = 0x2B0;

/// offsets of the four ring buffers inside the shared block.
const PAD_BASE: u32 = 0x00;
const TOUCH_BASE: u32 = 0xA8;
const ACCELEROMETER_BASE: u32 = 0x108;
const GYROSCOPE_BASE: u32 = 0x158;

/// where the motion sensors' samples start in their sections, past the
/// header and the raw sample, and how many each keeps.
const MOTION_ENTRIES: u32 = 0x20;
const ACCELEROMETER_SAMPLES: u32 = 8;
const GYROSCOPE_SAMPLES: u32 = 32;
/// what the accelerometer reads for one g.
const ONE_G: f32 = 512.0;
/// what the gyroscope reads for one degree a second.
const ONE_DPS: f32 = 14.375;
/// how far a full tilt turns the console, in radians.
const MOST_TILT: f32 = std::f32::consts::FRAC_PI_3;

bitflags::bitflags! {
    /// button bits exactly as the hardware reports them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct PadState: u32 {
        const A = 1 << 0;
        const B = 1 << 1;
        const SELECT = 1 << 2;
        const START = 1 << 3;
        const RIGHT = 1 << 4;
        const LEFT = 1 << 5;
        const UP = 1 << 6;
        const DOWN = 1 << 7;
        const R = 1 << 8;
        const L = 1 << 9;
        const X = 1 << 10;
        const Y = 1 << 11;
        /// the New 3DS's and the Circle Pad Pro's, which ir:rst reports and
        /// not HID, in the same places.
        const ZL = 1 << 14;
        const ZR = 1 << 15;
        const C_STICK_RIGHT = 1 << 24;
        const C_STICK_LEFT = 1 << 25;
        const C_STICK_UP = 1 << 26;
        const C_STICK_DOWN = 1 << 27;
        /// set by the driver when the circle pad is pushed far enough in a
        /// direction, games use these instead of reading the axes.
        const CIRCLE_RIGHT = 1 << 28;
        const CIRCLE_LEFT = 1 << 29;
        const CIRCLE_UP = 1 << 30;
        const CIRCLE_DOWN = 1 << 31;
    }
}

/// what the frontend feeds in each frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct InputState {
    #[serde(with = "zakuro_common::serial::flags")]
    pub buttons: PadState,
    /// circle pad, -1.0 to 1.0 on each axis.
    pub circle_x: f32,
    pub circle_y: f32,
    /// the C-stick, the same way.
    pub c_stick_x: f32,
    pub c_stick_y: f32,
    /// touch position in screen pixels, when touched.
    pub touch: Option<(u16, u16)>,
    /// how far the console is tilted, for the motion sensors, -1.0 to 1.0
    /// on each axis, x to the right and y down as on the screen.
    pub tilt: (f32, f32),
    /// a real device's motion sensors, which stand in for the tilt: the
    /// acceleration in g and the rotation in degrees a second, on the
    /// 3DS's axes, x to the right, y out of the screen and z down it.
    pub motion: Option<([f32; 3], [f32; 3])>,
    /// the player blowing into the microphone.
    pub blow: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct HidState {
    /// the block and the events, the service's to keep: each GetIPCHandles
    /// gets handles of its own, a title closing them and asking again new ones
    pub shared_memory: Option<crate::kernel::object::ObjectId>,
    pub shared_memory_address: u32,
    /// the physical pages behind the block.
    pub shared_memory_paddr: u32,
    pub event_objects: Vec<crate::kernel::object::ObjectId>,
    #[serde(with = "zakuro_common::serial::flags")]
    pub previous: PadState,
    pub pad_index: u32,
    pub touch_index: u32,
    /// how many times a title turned each sensor on and not yet off, they
    /// report only while on.
    pub accelerometer_users: u32,
    pub gyroscope_users: u32,
    pub accelerometer_index: u32,
    pub gyroscope_index: u32,
    /// the tick each section's ring last started over at, and the one
    /// before, for the pad, touch, accelerometer and gyroscope.
    pub reset_ticks: [(u64, u64); 4],
    /// the console's turn at the last sample, as an axis times its angle.
    pub turn: [f32; 3],
    /// the input the frontend gave last.
    pub input: InputState,
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    match header.command_id() {
        // GetIPCHandles -> shared memory plus five event handles.
        0x000A => {
            ensure_resources(system);
            let kernel = &mut system.kernel;
            let handle = system.services.hid.shared_memory.map_or(0, |block| kernel.handles.create(&mut kernel.objects, block, "HID shared memory"));
            let events: Vec<u32> = system.services.hid.event_objects.iter().map(|&event| kernel.handles.create(&mut kernel.objects, event, "HID event")).collect();

            buffer.set(&mut system.memory, 0, Header::new(0x000A, 1, 7).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::handles(6));
            buffer.set(&mut system.memory, 3, handle);
            for (i, event) in events.iter().enumerate() {
                buffer.set(&mut system.memory, 4 + i as u32, *event);
            }
            true
        }
        // EnableAccelerometer / DisableAccelerometer / EnableGyroscopeLow /
        // DisableGyroscopeLow
        0x0011..=0x0014 => {
            let hid = &mut system.services.hid;
            match header.command_id() {
                0x0011 => hid.accelerometer_users += 1,
                0x0012 => hid.accelerometer_users = hid.accelerometer_users.saturating_sub(1),
                0x0013 => hid.gyroscope_users += 1,
                _ => hid.gyroscope_users = hid.gyroscope_users.saturating_sub(1),
            }
            buffer.reply(&mut system.memory, header.command_id(), &[]);
            true
        }
        // GetGyroscopeLowRawToDpsCoefficient
        0x0015 => {
            buffer.reply(&mut system.memory, 0x0015, &[ONE_DPS.to_bits()]);
            true
        }
        // GetGyroscopeLowCalibrateParam, each axis's zero then its reading
        // at a full turn either way, as Citra measured them
        0x0016 => {
            let [zero, full, back] = [0u32, 6700, (-6700i16) as u16 as u32];
            buffer.reply(&mut system.memory, 0x0016, &[zero | full << 16, back | zero << 16, full | back << 16, zero | full << 16, back]);
            true
        }
        // GetSoundVolume
        0x0017 => {
            buffer.reply(&mut system.memory, 0x0017, &[0x3F]);
            true
        }
        _ => false,
    }
}

fn ensure_resources(system: &mut System) {
    if system.services.hid.shared_memory.is_some() {
        return;
    }

    let block = system
        .memory
        .phys
        .allocate(crate::memory::MemoryRegion::Base, SHARED_MEMORY_SIZE)
        .expect("HID shared memory");
    let object = system
        .kernel
        .objects
        .insert(KObject::SharedMemory(SharedMemory {
            name: "HID".into(),
            address: 0,
            size: SHARED_MEMORY_SIZE,
            paddr: block.addr,
            mapped_at: None,
        }));
    system.kernel.objects.add_ref(object);
    system.services.hid.shared_memory = Some(object);

    for name in [
        "HID:PadOrTouch1",
        "HID:PadOrTouch2",
        "HID:Accelerometer",
        "HID:Gyroscope",
        "HID:DebugPad",
    ] {
        let object = system.kernel.objects.insert(KObject::Event(crate::kernel::sync::Event::new(ResetType::OneShot, name)));
        // signalled every frame, so kept whatever the title does with its
        // handle, a closed one can't hand the event's place to the next object
        system.kernel.objects.add_ref(object);
        system.services.hid.event_objects.push(object);
    }
}

/// the C-stick's direction bits.
pub const C_STICK: PadState = PadState::C_STICK_RIGHT
    .union(PadState::C_STICK_LEFT)
    .union(PadState::C_STICK_UP)
    .union(PadState::C_STICK_DOWN);

/// the direction bits a stick pushed this far sets, right, left, up and down,
/// past half way on an axis.
pub fn directions(x: f32, y: f32, [right, left, up, down]: [PadState; 4]) -> PadState {
    const THRESHOLD: f32 = 0.5;
    let mut bits = PadState::empty();
    bits.set(right, x > THRESHOLD);
    bits.set(left, x < -THRESHOLD);
    bits.set(up, y > THRESHOLD);
    bits.set(down, y < -THRESHOLD);
    bits
}

/// offset of a section's ring of samples, past its header.
const SECTION_ENTRIES: u32 = 0x28;

/// writes a word into the shared block's physical pages.
fn put32(system: &mut System, paddr: u32, value: u32) {
    system.memory.write_physical(paddr, &value.to_le_bytes());
}

/// writes a halfword into the shared block's physical pages.
fn put16(system: &mut System, paddr: u32, value: u16) {
    system.memory.write_physical(paddr, &value.to_le_bytes());
}

/// the sections, in the order their reset ticks are kept.
const PAD: usize = 0;
const TOUCH: usize = 1;
const ACCELEROMETER: usize = 2;
const GYROSCOPE: usize = 3;

/// writes the header every HID section starts with, the ticks its ring last
/// started over at, the latest then the one before, and the index of the
/// sample just written. readers count new samples by the index and take a
/// changed tick as the ring having come round, so it moves only then.
fn write_section_header(system: &mut System, section: u32, which: usize, index: u32, tick: u64) {
    let ticks = &mut system.services.hid.reset_ticks[which];
    if index == 0 {
        *ticks = (tick & 0x7FFF_FFFF_FFFF_FFFF, ticks.0);
    }
    let (latest, previous) = *ticks;
    put32(system, section, latest as u32);
    put32(system, section + 4, (latest >> 32) as u32);
    put32(system, section + 8, previous as u32);
    put32(system, section + 12, (previous >> 32) as u32);
    put32(system, section + 0x10, index);
}

/// appends one sample to each ring buffer and signals the pad event.
pub fn update(system: &mut System, input: InputState) {
    let base = system.services.hid.shared_memory_paddr;
    if base == 0 {
        return;
    }

    // ZL, ZR and the C-stick are ir:rst's to report
    let mut buttons = input.buttons & !(PadState::ZL | PadState::ZR | C_STICK);
    // the driver synthesises the circle-pad direction bits from the axes.
    buttons |= directions(input.circle_x, input.circle_y, [
        PadState::CIRCLE_RIGHT,
        PadState::CIRCLE_LEFT,
        PadState::CIRCLE_UP,
        PadState::CIRCLE_DOWN,
    ]);

    let previous = system.services.hid.previous;
    let additions = buttons.bits() & !previous.bits();
    let removals = !buttons.bits() & previous.bits();
    system.services.hid.previous = buttons;

    let index = system.services.hid.pad_index;
    let next = (index + 1) % 8;
    system.services.hid.pad_index = next;

    let tick = system.cpu.cycles;
    write_section_header(system, base + PAD_BASE, PAD, next, tick);
    // the buttons held now, past the header
    put32(system, base + PAD_BASE + 0x1C, buttons.bits());

    // circle pad range is roughly +-150 on hardware.
    let circle_x = (input.circle_x.clamp(-1.0, 1.0) * 150.0) as i16;
    let circle_y = (input.circle_y.clamp(-1.0, 1.0) * 150.0) as i16;

    let entry = base + PAD_BASE + SECTION_ENTRIES + next * 0x10;
    put32(system, entry, buttons.bits());
    put32(system, entry + 4, additions);
    put32(system, entry + 8, removals);
    put16(system, entry + 12, circle_x as u16);
    put16(system, entry + 14, circle_y as u16);

    // touch screen.
    let touch_index = system.services.hid.touch_index;
    let touch_next = (touch_index + 1) % 8;
    system.services.hid.touch_index = touch_next;
    write_section_header(system, base + TOUCH_BASE, TOUCH, touch_next, tick);
    // the touch section's entries start earlier than the pad's, its header
    // has no circle-pad fields to make room for.
    let touch_entry = base + TOUCH_BASE + 0x20 + touch_next * 8;
    match input.touch {
        Some((x, y)) => {
            put16(system, touch_entry, x);
            put16(system, touch_entry + 2, y);
            put32(system, touch_entry + 4, 1);
        }
        None => {
            put16(system, touch_entry, 0);
            put16(system, touch_entry + 2, 0);
            put32(system, touch_entry + 4, 0);
        }
    }

    let objects = system.services.hid.event_objects.clone();
    for object in objects.iter().take(2) {
        system.kernel.signal_event(*object);
    }

    // the sensors report the console upright and turned by the tilt, the
    // way Citra's mouse tilting turns it, and titles that turn one on wait
    // for its event
    let (x, y) = input.tilt;
    let length = x.hypot(y).max(1.0);
    let turn = [-y / length * MOST_TILT, 0.0, x / length * MOST_TILT];
    let before = std::mem::replace(&mut system.services.hid.turn, turn);
    let back = turn.map(|c| -c);
    let (gravity, rate) = match input.motion {
        Some((acceleration, rotation)) => (acceleration.map(|c| (c * ONE_G) as i16), rotation.map(|c| (c * ONE_DPS) as i16)),
        None => (
            turned([0.0, -ONE_G, 0.0], back).map(|c| c as i16),
            turned(std::array::from_fn(|i| (turn[i] - before[i]).to_degrees() * 60.0 * ONE_DPS), back).map(|c| c as i16),
        ),
    };
    let hid = &system.services.hid;
    if hid.accelerometer_users > 0 {
        let index = (hid.accelerometer_index + 1) % ACCELEROMETER_SAMPLES;
        system.services.hid.accelerometer_index = index;
        // Citra's raw sample, found close to twice the calibrated one on hardware
        let [x, y, z] = gravity;
        let raw = [-2 * x, -2 * z, 2 * y];
        motion_sample(system, base + ACCELEROMETER_BASE, ACCELEROMETER, index, tick, raw, gravity);
        if let Some(&event) = objects.get(2) {
            system.kernel.signal_event(event);
        }
    }
    let hid = &system.services.hid;
    if hid.gyroscope_users > 0 {
        let index = (hid.gyroscope_index + 1) % GYROSCOPE_SAMPLES;
        system.services.hid.gyroscope_index = index;
        motion_sample(system, base + GYROSCOPE_BASE, GYROSCOPE, index, tick, rate, rate);
        if let Some(&event) = objects.get(3) {
            system.kernel.signal_event(event);
        }
    }
}

/// writes a motion sensor's raw sample, and its sample as entry index.
fn motion_sample(system: &mut System, section: u32, which: usize, index: u32, tick: u64, raw: [i16; 3], sample: [i16; 3]) {
    write_section_header(system, section, which, index, tick);
    for (at, sample) in [(section + 0x18, raw), (section + MOTION_ENTRIES + index * 6, sample)] {
        for (i, value) in sample.iter().enumerate() {
            put16(system, at + i as u32 * 2, *value as u16);
        }
    }
}

/// a vector turned about an axis by the axis's length, in radians.
fn turned(v: [f32; 3], by: [f32; 3]) -> [f32; 3] {
    let angle = by.iter().map(|c| c * c).sum::<f32>().sqrt();
    if angle == 0.0 {
        return v;
    }
    let k = by.map(|c| c / angle);
    let (sin, cos) = angle.sin_cos();
    let along = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
    let cross = [k[1] * v[2] - k[2] * v[1], k[2] * v[0] - k[0] * v[2], k[0] * v[1] - k[1] * v[0]];
    std::array::from_fn(|i| v[i] * cos + cross[i] * sin + k[i] * along * (1.0 - cos))
}

/// parses frame:BUTTON[+BUTTON...] entries separated by commas, where @XxY
/// touches the bottom screen at X, Y and CUP, CDOWN, CLEFT and CRIGHT push
/// the circle pad, into frame order.
pub fn parse_input_script(spec: &str) -> Vec<(u64, PadState, Option<(u16, u16)>)> {
    let mut script: Vec<_> = spec
        .split(',')
        .filter_map(|entry| {
            let (frame, buttons) = entry.trim().split_once(':')?;
            let mut touch = None;
            let buttons = buttons.split('+').try_fold(PadState::empty(), |held, name| {
                if let Some((x, y)) = name.trim().strip_prefix('@').and_then(|at| at.split_once('x')) {
                    touch = Some((x.parse().ok()?, y.parse().ok()?));
                    return Some(held);
                }
                let button = match name.trim().to_ascii_uppercase().as_str() {
                    "A" => PadState::A,
                    "B" => PadState::B,
                    "X" => PadState::X,
                    "Y" => PadState::Y,
                    "L" => PadState::L,
                    "R" => PadState::R,
                    "START" => PadState::START,
                    "SELECT" => PadState::SELECT,
                    "UP" => PadState::UP,
                    "DOWN" => PadState::DOWN,
                    "LEFT" => PadState::LEFT,
                    "RIGHT" => PadState::RIGHT,
                    "CUP" => PadState::CIRCLE_UP,
                    "CDOWN" => PadState::CIRCLE_DOWN,
                    "CLEFT" => PadState::CIRCLE_LEFT,
                    "CRIGHT" => PadState::CIRCLE_RIGHT,
                    other => {
                        eprintln!("unknown button '{other}' in ZAKURO_INPUT");
                        return None;
                    }
                };
                Some(held | button)
            })?;
            Some((frame.trim().parse().ok()?, buttons, touch))
        })
        .collect();
    script.sort_by_key(|entry| entry.0);
    script
}

/// what a script parsed by parse_input_script holds down on a frame, each
/// entry for six frames.
pub fn scripted_input(script: &[(u64, PadState, Option<(u16, u16)>)], frame: u64) -> InputState {
    // the script is in frame order, the entries held are those that began
    // in the last six frames
    let held = || script[script.partition_point(|(start, ..)| start + 6 <= frame)..script.partition_point(|(start, ..)| *start <= frame)].iter();
    let buttons = held().fold(PadState::empty(), |held, (_, buttons, _)| held | *buttons);
    let touch = held().find_map(|(.., touch)| *touch);
    // the circle pad's directions push it all the way
    let axis = |plus: PadState, minus: PadState| buttons.contains(plus) as i8 as f32 - buttons.contains(minus) as i8 as f32;
    InputState {
        buttons,
        touch,
        circle_x: axis(PadState::CIRCLE_RIGHT, PadState::CIRCLE_LEFT),
        circle_y: axis(PadState::CIRCLE_UP, PadState::CIRCLE_DOWN),
        ..Default::default()
    }
}
