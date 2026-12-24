//! the handheld's buttons and sticks from evdev, and what they are to the
//! title under the controls settings.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zakuro_core::services::hid::PadState;

use crate::settings::{Buttons, Dpad, Invert, Key, RightStick, Settings, Speed, Stick};

pub const A: u16 = 305;
pub const B: u16 = 304;
pub const X: u16 = 307;
pub const Y: u16 = 308;
pub const L1: u16 = 310;
pub const R1: u16 = 311;
pub const L2: u16 = 312;
pub const R2: u16 = 313;
pub const SELECT: u16 = 704;
pub const START: u16 = 705;
pub const L3: u16 = 706;
pub const R3: u16 = 707;
pub const FN: u16 = 708;
pub const UP: u16 = 544;
pub const DOWN: u16 = 545;
pub const LEFT: u16 = 546;
pub const RIGHT: u16 = 547;
/// a stick pushed past halfway up, down, left or right, as a key of its own
/// that binds as a button does.
pub const LEFT_STICK: [u16; 4] = [0x1000, 0x1001, 0x1002, 0x1003];
pub const RIGHT_STICK: [u16; 4] = [0x1004, 0x1005, 0x1006, 0x1007];
/// the touch controls' button that blows into the microphone.
pub const BLOW: u16 = 0x1008;

/// the handheld's inputs a mapping can put on a 3DS one, in the order the
/// menu goes through them.
const KEYS: [(Key, u16); 24] = [
    (Key::A, A),
    (Key::B, B),
    (Key::X, X),
    (Key::Y, Y),
    (Key::L, L1),
    (Key::R, R1),
    (Key::L2, L2),
    (Key::R2, R2),
    (Key::L3, L3),
    (Key::R3, R3),
    (Key::Select, SELECT),
    (Key::Start, START),
    (Key::Up, UP),
    (Key::Down, DOWN),
    (Key::Left, LEFT),
    (Key::Right, RIGHT),
    (Key::LeftStickUp, LEFT_STICK[0]),
    (Key::LeftStickDown, LEFT_STICK[1]),
    (Key::LeftStickLeft, LEFT_STICK[2]),
    (Key::LeftStickRight, LEFT_STICK[3]),
    (Key::RightStickUp, RIGHT_STICK[0]),
    (Key::RightStickDown, RIGHT_STICK[1]),
    (Key::RightStickLeft, RIGHT_STICK[2]),
    (Key::RightStickRight, RIGHT_STICK[3]),
];

/// the handheld's inputs by the word a shortcut has for each in the
/// settings and the name the menu shows.
const NAMES: [(u16, &str, &str); 25] = [
    (A, "A", "A"),
    (B, "B", "B"),
    (X, "X", "X"),
    (Y, "Y", "Y"),
    (L1, "L1", "L1"),
    (R1, "R1", "R1"),
    (L2, "L2", "L2"),
    (R2, "R2", "R2"),
    (L3, "L3", "L3"),
    (R3, "R3", "R3"),
    (SELECT, "Select", "Select"),
    (START, "Start", "Start"),
    (FN, "FN", "FN"),
    (UP, "Up", "D-pad ↑"),
    (DOWN, "Down", "D-pad ↓"),
    (LEFT, "Left", "D-pad ←"),
    (RIGHT, "Right", "D-pad →"),
    (LEFT_STICK[0], "LeftStickUp", "Left stick ↑"),
    (LEFT_STICK[1], "LeftStickDown", "Left stick ↓"),
    (LEFT_STICK[2], "LeftStickLeft", "Left stick ←"),
    (LEFT_STICK[3], "LeftStickRight", "Left stick →"),
    (RIGHT_STICK[0], "RightStickUp", "Right stick ↑"),
    (RIGHT_STICK[1], "RightStickDown", "Right stick ↓"),
    (RIGHT_STICK[2], "RightStickLeft", "Right stick ←"),
    (RIGHT_STICK[3], "RightStickRight", "Right stick →"),
];

/// the handheld key a mapping names, none for one turned off.
pub fn key_code(key: Key) -> Option<u16> {
    KEYS.iter().find(|(named, _)| *named == key).map(|&(_, code)| code)
}

/// the mapping's name for a handheld key, none for FN, which is the menu's.
pub fn key_of(code: u16) -> Option<Key> {
    KEYS.iter().find(|&&(_, named)| named == code).map(|&(key, _)| key)
}

/// the keys a mapping can have, in the menu's order.
pub fn keys() -> impl Iterator<Item = Key> {
    KEYS.iter().map(|&(key, _)| key)
}

/// a handheld key as the menu names it, none for one it has no name for.
pub fn name(code: u16) -> Option<&'static str> {
    NAMES.iter().find(|&&(named, ..)| named == code).map(|&(.., name)| name)
}

/// a combo as the menu shows it, "FN+L1".
pub fn combo_name(combo: &[u16]) -> String {
    combo.iter().map(|&code| name(code).unwrap_or("?")).collect::<Vec<_>>().join("+")
}

/// a combo as the settings keep it, and back, none for one with a word this
/// version does not know.
pub fn combo_words(combo: &[u16]) -> String {
    combo.iter().filter_map(|&code| NAMES.iter().find(|&&(named, ..)| named == code)).map(|&(_, word, _)| word).collect::<Vec<_>>().join("+")
}

pub fn parse_combo(words: &str) -> Option<Vec<u16>> {
    let combo: Option<Vec<u16>> = words.split('+').map(|word| NAMES.iter().find(|&&(_, named, _)| named.eq_ignore_ascii_case(word.trim())).map(|&(code, ..)| code)).collect();
    combo.filter(|combo| !combo.is_empty())
}

/// what a 3DS input of a mapping does: a button, the circle pad or the
/// C-stick pushed all the way one way, a touch where the cursor is, or a
/// breath on the microphone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Press {
    Button(PadState),
    Circle(f32, f32),
    CStick(f32, f32),
    Touch,
    Blow,
}

/// the key that presses a 3DS input unless a mapping says: that one, A to Y
/// swapped under the Xbox layout, ZL and ZR's while the right stick is not
/// the touch cursor, the touch's while it is, the d-pad's while the d-pad
/// is itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum By {
    Key(u16),
    Face(u16),
    NotCursor(u16),
    Cursor(u16),
    Dpad(u16),
    Nothing,
}

/// the 3DS's inputs a mapping can bind, by the name the settings keep and
/// the menu's, the first eight as mappings have had them.
pub(crate) const MAPPED: [(&str, &str, Press, By); 24] = [
    ("A", "3DS A", Press::Button(PadState::A), By::Face(A)),
    ("B", "3DS B", Press::Button(PadState::B), By::Face(B)),
    ("X", "3DS X", Press::Button(PadState::X), By::Face(X)),
    ("Y", "3DS Y", Press::Button(PadState::Y), By::Face(Y)),
    ("L", "3DS L", Press::Button(PadState::L), By::Key(L1)),
    ("R", "3DS R", Press::Button(PadState::R), By::Key(R1)),
    ("Start", "3DS Start", Press::Button(PadState::START), By::Key(START)),
    ("Select", "3DS Select", Press::Button(PadState::SELECT), By::Key(SELECT)),
    ("ZL", "3DS ZL", Press::Button(PadState::ZL), By::NotCursor(L2)),
    ("ZR", "3DS ZR", Press::Button(PadState::ZR), By::NotCursor(R2)),
    ("Up", "D-pad ↑", Press::Button(PadState::UP), By::Dpad(UP)),
    ("Down", "D-pad ↓", Press::Button(PadState::DOWN), By::Dpad(DOWN)),
    ("Left", "D-pad ←", Press::Button(PadState::LEFT), By::Dpad(LEFT)),
    ("Right", "D-pad →", Press::Button(PadState::RIGHT), By::Dpad(RIGHT)),
    ("CircleUp", "Circle pad ↑", Press::Circle(0.0, 1.0), By::Nothing),
    ("CircleDown", "Circle pad ↓", Press::Circle(0.0, -1.0), By::Nothing),
    ("CircleLeft", "Circle pad ←", Press::Circle(-1.0, 0.0), By::Nothing),
    ("CircleRight", "Circle pad →", Press::Circle(1.0, 0.0), By::Nothing),
    ("CStickUp", "C-stick ↑", Press::CStick(0.0, 1.0), By::Nothing),
    ("CStickDown", "C-stick ↓", Press::CStick(0.0, -1.0), By::Nothing),
    ("CStickLeft", "C-stick ←", Press::CStick(-1.0, 0.0), By::Nothing),
    ("CStickRight", "C-stick →", Press::CStick(1.0, 0.0), By::Nothing),
    ("Touch", "Touch", Press::Touch, By::Cursor(R2)),
    ("Blow", "Blow", Press::Blow, By::Nothing),
];

/// the key that presses a 3DS input unless a mapping says.
pub fn default_key(index: usize, settings: &Settings, cursor: bool) -> Option<u16> {
    let xbox = settings.buttons == Buttons::Xbox;
    match MAPPED[index].3 {
        By::Key(key) => Some(key),
        By::Face(key) if xbox => Some(match key {
            A => B,
            B => A,
            X => Y,
            _ => X,
        }),
        By::Face(key) => Some(key),
        By::NotCursor(key) => (!cursor).then_some(key),
        By::Cursor(key) => cursor.then_some(key),
        By::Dpad(key) => (settings.dpad == Dpad::Dpad).then_some(key),
        By::Nothing => None,
    }
}

/// the key that presses a 3DS input: the game's own mapping's, else every
/// game's, else its default; none for one turned off.
pub fn bound(index: usize, settings: &Settings, game: &BTreeMap<String, Key>, cursor: bool) -> Option<u16> {
    match game.get(MAPPED[index].0).or_else(|| settings.mapping.get(MAPPED[index].0)) {
        Some(&key) => key_code(key),
        None => default_key(index, settings, cursor),
    }
}

/// whether the right stick is the touch cursor, L2 tilting and R2 touching,
/// rather than the C-stick with them as ZL and ZR: never while the touch
/// controls are up, whose C-stick it is.
pub fn cursor_mode(settings: &Settings) -> bool {
    settings.right_stick == RightStick::Cursor && !touch_controls_up(settings)
}

fn touch_controls_up(settings: &Settings) -> bool {
    settings.touch_controls && !crate::layout::PAD_USED.load(std::sync::atomic::Ordering::Relaxed)
}

/// what a stick moves.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Circle,
    CStick,
    Dpad,
    Touch,
    Off,
}

/// the left stick's and the right one's.
fn roles(settings: &Settings) -> [Role; 2] {
    let left = match settings.left_stick {
        Stick::CirclePad => Role::Circle,
        Stick::Dpad => Role::Dpad,
        Stick::Touch => Role::Touch,
        Stick::CStick => Role::CStick,
        Stick::Off => Role::Off,
    };
    let right = match settings.right_stick {
        _ if touch_controls_up(settings) => Role::CStick,
        RightStick::Cursor => Role::Touch,
        RightStick::CStick => Role::CStick,
        RightStick::CirclePad => Role::Circle,
        RightStick::Dpad => Role::Dpad,
        RightStick::Off => Role::Off,
    };
    [left, right]
}

/// a stick's travel, the most it reports.
pub const STICK: f32 = 1800.0;

#[derive(Default)]
pub struct Pad {
    pub keys: HashSet<u16>,
    /// keys pressed since the frontend last looked, which it takes as held
    /// once: a phone's back gesture comes down and up at once.
    pub pressed: HashSet<u16>,
    pub axes: [i32; 8],
    /// the fingers on the screen, each's id and where it is in the layout's
    /// size, from a handheld's touch screen, and those lifted since the
    /// frontend last looked, which it takes as down once.
    pub fingers: Vec<(i32, f32, f32)>,
    pub lifted: Vec<(i32, f32, f32)>,
    /// set once a gamepad is used, which hides the touch controls until a
    /// finger is on the screen again.
    pub pad_used: bool,
    /// the attached gamepad is an RG351P/M OSH PB controller.
    pub osh_pb: bool,
    /// a finger on a second window's screen, across and down it from 0 to 1.
    pub second_touch: Option<(f32, f32)>,
    /// the device's own motion sensors, as InputState's motion has them.
    pub motion: Option<([f32; 3], [f32; 3])>,
}

/// the pad a program around the frontend fills, in place of evdev's.
static SHARED: std::sync::OnceLock<Arc<Mutex<Pad>>> = std::sync::OnceLock::new();

/// set when the program around the frontend wants the game to stop, which
/// saves the settings and ends it, as quitting from the menu does.
pub static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the pad for the program around the frontend to fill, the same one each
/// call, which the frontend then reads in place of evdev.
pub fn share() -> Arc<Mutex<Pad>> {
    SHARED.get_or_init(Default::default).clone()
}

/// set while the program around the frontend is away, an Android app in the
/// background: the game holds still until it is back.
pub static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the pad shared, when there is one.
pub fn shared() -> Option<Arc<Mutex<Pad>>> {
    SHARED.get().cloned()
}

/// the handheld's gamepad device and its name.
pub fn gamepad() -> Option<(String, String)> {
    pad_among(&std::fs::read_to_string("/proc/bus/input/devices").ok()?)
}

/// the pad in /proc/bus/input/devices' text, its event device and name.
fn pad_among(devices: &str) -> Option<(String, String)> {
    // muOS hides the pad it reads behind its own, so that one goes first, and
    // a pad's keyboard and mouse halves, ROCKNIX's "OSH PB Controller
    // Keyboard" and "Mouse", last
    let mut blocks: Vec<&str> = devices.split("\n\n").collect();
    blocks.sort_by_key(|block| (!block.contains("N: Name=\"muOS-Keys\""), block.lines().any(|line| line.starts_with("N: Name=") && (line.contains("Keyboard") || line.contains("Mouse")))));
    blocks.into_iter().find_map(|block| {
        // the name comes in quotes
        let name = block.lines().find_map(|line| line.strip_prefix("N: Name="))?.trim_matches('"');
        if !name.contains("Gamepad") && !name.contains("Controller") && !name.contains("Joypad") && !name.contains("joypad") && name != "play_joystick" && !h700_pad(name) && !rk3562_pad(name) && !miyoo_pad(name) && name != "muOS-Keys" {
            return None;
        }
        let handlers = block.lines().find_map(|line| line.strip_prefix("H: Handlers="))?;
        let event = handlers.split_whitespace().find(|handler| handler.starts_with("event"))?;
        Some((format!("/dev/input/{event}"), name.to_owned()))
    })
}

/// the input devices' names, for a log to say what a pad it missed is called.
pub fn devices() -> String {
    let devices = std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
    let names: Vec<&str> = devices.lines().filter_map(|line| line.strip_prefix("N: Name=")).collect();
    names.join(", ")
}

/// Anbernic's H700 handhelds, which number their buttons another way and
/// give the d-pad as a hat.
fn h700_pad(name: &str) -> bool {
    name == "Deeplay-keys" || name == "ANBERNIC-keys" || (name.starts_with("Anbernic RG") && !name.contains("ARC"))
}

/// the RK3562 handhelds' own pad (the RG52 Mini, the RG43H Pro), from a
/// kernel driver that gives the usual gamepad codes and sticks of 32767
/// either way. /proc/bus/input/devices puts the name in quotes.
fn rk3562_pad(name: &str) -> bool {
    name.trim_matches('"') == "rk3562-joystick"
}

/// the Miyoo Flip's pad under spruceOS: the usual gamepad codes (304 to 318,
/// no 312/313), the d-pad as a hat, the triggers only as ABS_Z and ABS_RZ.
/// TrimUI's handhelds (the Smart Pro) give theirs the same way.
fn miyoo_pad(name: &str) -> bool {
    let name = name.trim_matches('"');
    name.starts_with("MIYOO Player") || name.starts_with("TRIMUI Player")
}

/// the RG351P/M's internal USB gamepad.
pub fn osh_pb_pad(name: &str) -> bool {
    name == "OpenSimHardware OSH PB Controller"
}

pub fn read_pad(path: String, name: String, pad: Arc<Mutex<Pad>>) {
    // muOS calls its pad muOS-Keys: on its release the kernel's, numbered as
    // on the H700 handhelds, and from the next one a pad muOS makes itself,
    // vendor 756d, with the usual gamepad numbers and the d-pad as a hat
    let event = path.rsplit('/').next().unwrap_or_default();
    let vendor = std::fs::read_to_string(format!("/sys/class/input/{event}/device/id/vendor")).unwrap_or_default();
    let muos = name == "muOS-Keys" && vendor.trim() == "756d";
    // they come in as the R36S's
    let h700 = h700_pad(&name) || (name == "muOS-Keys" && !muos);
    // Anbernic's RK3566 handhelds (RG353, RG503) give select, start, the
    // sticks' buttons and the right stick the usual numbers
    let rk3566 = name.starts_with("retrogame_joypad");
    // the RK3562 handhelds give them the usual numbers too, with the
    // sticks on the usual axes
    let rk3562 = rk3562_pad(&name);
    let miyoo = miyoo_pad(&name);
    RADIAL.store(miyoo, std::sync::atomic::Ordering::Relaxed);
    // any other pad numbering select and start the usual way, as ROCKNIX's
    // drivers do, its R36S's r36s_Gamepad among them
    let keys = std::fs::read_to_string(format!("/sys/class/input/{event}/device/capabilities/key")).unwrap_or_default();
    let osh_pb = osh_pb_pad(&name);
    let usual = rk3566 || !h700 && !rk3562 && !muos && !miyoo && !osh_pb && usual_numbers(&keys);
    pad.lock().unwrap().osh_pb = osh_pb;
    OSH_PB.store(osh_pb, std::sync::atomic::Ordering::Relaxed);
    // an RK3562 pad with no R2 button: its Hall triggers on ABS_Z and ABS_RZ
    // alone, maybe why R2 never touched on the RG52 Mini under AURKNIX (#131)
    let analog_triggers = rk3562 && !keys.is_empty() && !has_bit(&keys, R2);
    log::info!(
        "buttons from {name}{}",
        if h700 {
            ", numbered as on Anbernic's H700 handhelds"
        } else if rk3566 {
            ", numbered as on Anbernic's RK3566 handhelds"
        } else if rk3562 {
            ", numbered as on the RK3562 handhelds"
        } else if osh_pb {
            ", numbered as on the RG351P/M OSH PB controller"
        } else if muos {
            ", numbered as on muOS"
        } else if miyoo {
            ", numbered as on the Miyoo Flip and TrimUI's handhelds"
        } else if usual {
            ", numbered the usual way"
        } else {
            ""
        }
    );
    // the R36S's stick each of axes 0 to 5 is, scaled to its travel
    let sticks = if h700 || osh_pb {
        // left stick on ABS_Z and ABS_RX, right on ABS_RY and ABS_RZ
        Some([None, None, Some(0), Some(1), Some(3), Some(4)])
    } else if rk3566 {
        Some([Some(0), Some(1), Some(3), None, None, Some(4)])
    } else if rk3562 || muos || miyoo {
        // left stick on ABS_X and ABS_Y, right on ABS_RX and ABS_RY, the
        // triggers on ABS_Z and ABS_RZ, which are buttons here
        Some([Some(0), Some(1), None, Some(3), Some(4), None])
    } else {
        None
    };
    std::thread::spawn(move || {
        let Ok(mut device) = std::fs::File::open(&path) else {
            log::error!("could not open {path}");
            return;
        };
        let ranges: [Option<(i32, i32)>; 6] = std::array::from_fn(|axis| axis_range(&device, axis));
        log::info!("the pad's axes, least and most: {ranges:?}");
        // how far each way the left stick has gone, logged as it goes
        // further, for a stick that falls short one way
        let mut furthest = [0i32; 4];
        // how far each way the left stick has been seen to go, its full
        // push: the RG DS's under InputPlumber stops at 72 %
        // of the range down and 75 % left (#110)
        let mut reach = [0.7f32; 4];
        // InputPlumber's pad, as ROCKNIX gives the RK3566 handhelds from
        // November 2026, a DualSense with sticks from 0 to 255
        if sticks.is_none() && ranges.iter().flatten().any(|&(least, _)| least >= 0) {
            log::info!("axes from 0 up, taken about their middle: {ranges:?}");
        }
        // its triggers only on ABS_Z and ABS_RZ, from 0 up, with the right
        // stick on ABS_RX and ABS_RY: L3+R2 never opened the menu on the
        // X55 under ROCKNIX (#112)
        let triggers = miyoo || analog_triggers && ranges[2].is_some() && ranges[5].is_some() || usual && ranges[3].is_some() && ranges[4].is_some() && [2, 5].iter().all(|&axis| ranges[axis].is_some_and(|(least, _)| least >= 0));
        if triggers && !miyoo {
            log::info!("L2 and R2 from ABS_Z and ABS_RZ too");
        }
        // ROCKNIX's driver for them (the RG DS's too) gives the right stick
        // ABS_RX and ABS_RY, where ArkOS's gives it ABS_Z and ABS_RZ
        let sticks = if rk3566 && ranges[2].is_none() && ranges[5].is_none() && ranges[3].is_some() && ranges[4].is_some() {
            log::info!("the right stick on ABS_RX and ABS_RY");
            Some([Some(0), Some(1), None, Some(3), Some(4), None])
        } else {
            sticks
        };
        // an H700 pad short of one of ABS_Z to ABS_RZ, as the RG40XXV's
        // seems to be, has its sticks on the axes it has, in their order, as
        // RetroArch takes them
        let sticks = if h700 && ranges[2..].iter().any(Option::is_none) && ranges.iter().flatten().count() >= 2 {
            let ordered = sticks_in_order(ranges.map(|range| range.is_some()));
            log::info!("sticks from the axes it has, {ordered:?}");
            Some(ordered)
        } else if rk3566 && std::fs::read_to_string("/proc/device-tree/compatible").is_ok_and(|names| names.contains("anbernic,rg-ds-plus")) {
            // one stick, though its driver gives it a second one, which drifts
            log::info!("one stick, an RG DS Plus");
            Some([Some(0), Some(1), None, None, None, None])
        } else if rk3566 && ranges[3].is_some() && ranges[4].is_some() {
            // right stick on ABS_RX and ABS_RY, as on the RK3562 handhelds,
            // with ABS_Z and ABS_RZ left as the triggers
            log::info!("RK3566 right stick on ABS_RX and ABS_RY");
            Some([Some(0), Some(1), None, Some(3), Some(4), None])
        } else {
            sticks
        };
        let mut event = [0u8; 24];
        while device.read_exact(&mut event).is_ok() {
            let kind = u16::from_ne_bytes([event[16], event[17]]);
            let code = u16::from_ne_bytes([event[18], event[19]]);
            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
            let mut pad = pad.lock().unwrap();
            match (kind, sticks) {
                (1, _) => {
                    let code = if h700 {
                        h700_button(code)
                    } else if usual || miyoo {
                        rk3566_button(code)
                    } else if rk3562 {
                        rk3562_button(code)
                    } else if osh_pb {
                        osh_pb_button(code)
                    } else if muos {
                        muos_button(code)
                    } else {
                        code
                    };
                    if value == 0 {
                        pad.keys.remove(&code);
                    } else {
                        pad.keys.insert(code);
                        pad.pressed.insert(code);
                    }
                }
                (3, _) if triggers && matches!(code, 2 | 5) => {
                    let key = if code == 2 { L2 } else { R2 };
                    let half = match ranges[code as usize] {
                        Some((least, most)) => least + (most - least) / 2,
                        None => 127,
                    };
                    if value > half {
                        pad.keys.insert(key);
                    } else {
                        pad.keys.remove(&key);
                    }
                }
                (3, _) if (h700 || muos || usual || miyoo || osh_pb) && matches!(code, 16 | 17) => {
                    set_hat_dpad(&mut pad.keys, code, value);
                    if value != 0 {
                        set_hat_dpad(&mut pad.pressed, code, value);
                    }
                }
                (3, Some(sticks)) => {
                    let mapped = if osh_pb {
                        osh_pb_axis(code)
                    } else {
                        sticks.get(code as usize).copied().flatten().map(|axis| (axis, false))
                    };
                    if let Some((axis, inverted)) = mapped {
                        let value = match ranges[code as usize] {
                            Some((least, most)) => ((2 * value - least - most) as f32 / (most - least) as f32 * STICK) as i32,
                            None => value,
                        };
                        pad.axes[axis] = if inverted { value.saturating_neg() } else { value };
                        if axis < 2 {
                            let side = axis * 2 + usize::from(pad.axes[axis] > 0);
                            if pad.axes[axis].abs() >= furthest[side] + STICK as i32 / 8 {
                                furthest[side] = pad.axes[axis].abs();
                                log::info!("left stick {} as far as {:.0}%", ["left", "right", "up", "down"][side], pad.axes[axis].abs() as f32 / STICK * 100.0);
                            }
                            // the RG DS's under BananaOS goes 84-92 % of its
                            // range left and up, a run in Zelda a walk (#99)
                            if !miyoo {
                                pad.axes[axis] = (reached(&mut reach, axis, pad.axes[axis] as f32 / STICK) * STICK) as i32;
                            }
                        }
                    }
                }
                (3, None) if (code as usize) < pad.axes.len() => {
                    pad.axes[code as usize] = match ranges.get(code as usize).copied().flatten() {
                        Some((least, most)) if least >= 0 => {
                            let along = (2 * value - least - most) as f32 / (most - least) as f32;
                            (if code < 2 { reached(&mut reach, code as usize, along) } else { along } * STICK) as i32
                        }
                        _ => value,
                    }
                }
                _ => {}
            }
        }
    });
}

/// the handheld's touch screens, those giving ABS_MT_POSITION_X, and
/// whether each is the bottom panel's: on the RG DS under ROCKNIX the one on
/// fe5e0000.i2c, or where ZAKURO_TOUCH_BOTTOM says, BANANA_TOUCH under
/// BananaOS.
pub fn touchscreens() -> Vec<(String, bool)> {
    let devices = std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
    let bottom = std::env::var("ZAKURO_TOUCH_BOTTOM").or_else(|_| std::env::var("BANANA_TOUCH")).unwrap_or_else(|_| "fe5e0000.i2c".into());
    devices
        .split("\n\n")
        .filter_map(|block| {
            let axes = block.lines().find_map(|line| line.strip_prefix("B: ABS="))?;
            if !has_bit(axes, MT_X) {
                return None;
            }
            let handlers = block.lines().find_map(|line| line.strip_prefix("H: Handlers="))?;
            let event = handlers.split_whitespace().find(|handler| handler.starts_with("event"))?;
            let place = std::fs::canonicalize(format!("/sys/class/input/{event}/device")).unwrap_or_default();
            Some((format!("/dev/input/{event}"), place.to_string_lossy().contains(&bottom)))
        })
        .collect()
}

/// whether the game has a motion sensor on, the device's own read only then.
pub static MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// one of the device's motion sensors as Linux's IIO shows it, a file an axis.
struct MotionSensor {
    axes: [std::fs::File; 3],
    offset: f32,
    scale: f32,
    /// how the chip sits in the device, a row an axis of the device's.
    mount: [f32; 9],
}

impl MotionSensor {
    /// the first one of the kind, accel or anglvel, among the devices in dir.
    fn find(dir: &std::path::Path, kind: &str) -> Option<MotionSensor> {
        let mut devices: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path()).collect();
        devices.sort();
        devices.iter().find_map(|device| {
            let axis = |axis| std::fs::File::open(device.join(format!("in_{kind}_{axis}_raw"))).ok();
            let axes = [axis("x")?, axis("y")?, axis("z")?];
            let read = |names: &[String]| names.iter().find_map(|name| std::fs::read_to_string(device.join(name)).ok());
            let number = |what| read(&[format!("in_{kind}_{what}"), format!("in_{kind}_x_{what}")])?.trim().parse().ok();
            let mount = read(&[format!("in_{kind}_mount_matrix"), "in_mount_matrix".into(), "mount_matrix".into()])
                .and_then(|text| text.split([',', ';']).filter_map(|number| number.trim().parse().ok()).collect::<Vec<f32>>().try_into().ok())
                .unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
            Some(MotionSensor { axes, offset: number("offset").unwrap_or(0.0), scale: number("scale").unwrap_or(1.0), mount })
        })
    }

    /// what it measures now, on the 3DS's axes.
    fn read(&self) -> Option<[f32; 3]> {
        let mut chip = [0.0; 3];
        for (value, file) in chip.iter_mut().zip(&self.axes) {
            let mut text = [0u8; 16];
            let length = std::os::unix::fs::FileExt::read_at(file, &mut text, 0).ok()?;
            let raw: f32 = std::str::from_utf8(&text[..length]).ok()?.trim().parse().ok()?;
            *value = (raw + self.offset) * self.scale;
        }
        let device = std::array::from_fn(|row| (0..3).map(|i| self.mount[row * 3 + i] * chip[i]).sum());
        Some(to_3ds(device, 0, false))
    }
}

/// what a gyroscope reads lying still, the mean of a second of steady
/// rotations, taken off all that follow.
#[derive(Default)]
struct Rest {
    rest: [f32; 3],
    mean: [f32; 3],
    count: u32,
}

impl Rest {
    fn without(&mut self, rotation: [f32; 3]) -> [f32; 3] {
        if (0..3).any(|i| (rotation[i] - self.mean[i]).abs() > 0.5 || rotation[i].abs() > 3.0) {
            (self.mean, self.count) = (rotation, 0);
        }
        self.count += 1;
        self.mean = std::array::from_fn(|i| self.mean[i] + (rotation[i] - self.mean[i]) / self.count as f32);
        if self.count == 80 {
            (self.rest, self.count) = (self.mean, 0);
        }
        std::array::from_fn(|i| rotation[i] - self.rest[i])
    }
}

/// reads the handheld's accelerometer and gyroscope into the pad while the
/// game has one on.
pub fn read_motion(pad: Arc<Mutex<Pad>>) {
    let dir = std::path::Path::new("/sys/bus/iio/devices");
    let (accelerometer, gyroscope) = (MotionSensor::find(dir, "accel"), MotionSensor::find(dir, "anglvel"));
    if accelerometer.is_none() && gyroscope.is_none() {
        return;
    }
    log::info!("motion sensors: accelerometer {}, gyroscope {}", accelerometer.is_some(), gyroscope.is_some());
    let mut still = Rest::default();
    std::thread::spawn(move || loop {
        if MOTION.load(std::sync::atomic::Ordering::Relaxed) {
            // m/s² to g, the reaction to gravity the other way round
            let acceleration = accelerometer.as_ref().and_then(MotionSensor::read).map_or([0.0, -1.0, 0.0], |axes| axes.map(|c| c / -9.80665));
            let rotation = gyroscope.as_ref().and_then(MotionSensor::read).map_or([0.0; 3], |axes| still.without(axes.map(f32::to_degrees)));
            pad.lock().unwrap().motion = Some((acceleration, rotation));
            std::thread::sleep(std::time::Duration::from_millis(12));
        } else {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}

const MT_SLOT: u16 = 0x2f;
const MT_X: u16 = 0x35;
const MT_Y: u16 = 0x36;
const MT_TRACKING_ID: u16 = 0x39;

/// whether a pad's keys, as sysfs lists them, number select and start the
/// usual way (314, 315) rather than as the R36S's (704, 705).
fn usual_numbers(keys: &str) -> bool {
    has_bit(keys, 314) && !has_bit(keys, SELECT)
}

/// whether a bitmask as /proc/bus/input/devices gives it, words of a long
/// in hex with the highest first, has the bit.
fn has_bit(mask: &str, bit: u16) -> bool {
    let bits = 8 * std::mem::size_of::<libc::c_long>();
    let words: Vec<&str> = mask.split_whitespace().rev().collect();
    words.get(bit as usize / bits).and_then(|word| u64::from_str_radix(word, 16).ok()).is_some_and(|word| word >> (bit as usize % bits) & 1 == 1)
}

/// reads a touch screen's fingers into the pad, over all of the layout, or its
/// half when the two panels of a dual-screen handheld are stacked.
/// ZAKURO_TOUCH_FLIP=x, y or xy mirrors them.
pub fn read_touch(path: String, bottom: bool, pad: Arc<Mutex<Pad>>) {
    log::info!("touch from {path}{}", if bottom { ", the bottom panel's" } else { "" });
    let flip = std::env::var("ZAKURO_TOUCH_FLIP").unwrap_or_default();
    let (flip_x, flip_y) = (flip.contains('x'), flip.contains('y'));
    std::thread::spawn(move || {
        let Ok(mut device) = std::fs::File::open(&path) else {
            log::error!("could not open {path}");
            return;
        };
        let ranges = [axis_range(&device, MT_X as usize), axis_range(&device, MT_Y as usize)];
        // each slot's finger, whether it is down and where on the device
        let mut down = [false; 10];
        let mut at = [(0i32, 0i32); 10];
        let mut was = [false; 10];
        let mut slot = 0;
        // the fingers' ids, apart from the other panel's
        let base = if bottom { 100 } else { 0 };
        let mut event = [0u8; 24];
        while device.read_exact(&mut event).is_ok() {
            let kind = u16::from_ne_bytes([event[16], event[17]]);
            let code = u16::from_ne_bytes([event[18], event[19]]);
            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
            match (kind, code) {
                (3, MT_SLOT) => slot = (value.max(0) as usize).min(down.len() - 1),
                (3, MT_TRACKING_ID) => down[slot] = value >= 0,
                (3, MT_X) => at[slot].0 = value,
                (3, MT_Y) => at[slot].1 = value,
                (0, 0) => {
                    let (width, height) = zakuro_gpu::layout_size();
                    let (top, tall) = match (zakuro_gpu::stacked(), bottom) {
                        (true, true) => (height / 2, height / 2),
                        (true, false) => (0, height / 2),
                        (false, _) => (0, height),
                    };
                    let along = |value: i32, range: Option<(i32, i32)>, size: u32, flip: bool| {
                        let (least, most) = range.unwrap_or((0, size as i32 - 1));
                        let part = ((value - least) as f32 / (most - least + 1) as f32).clamp(0.0, 1.0);
                        (if flip { 1.0 - part } else { part }) * size as f32
                    };
                    let place = |(x, y): (i32, i32)| (along(x, ranges[0], width, flip_x), top as f32 + along(y, ranges[1], tall, flip_y));
                    let mut pad = pad.lock().unwrap();
                    pad.fingers.retain(|&(id, ..)| !(base..base + 100).contains(&id));
                    for finger in 0..down.len() {
                        let (x, y) = place(at[finger]);
                        let id = base + finger as i32;
                        if down[finger] {
                            pad.fingers.push((id, x, y));
                        } else if was[finger] {
                            pad.lifted.push((id, x, y));
                        }
                    }
                    was = down;
                }
                _ => {}
            }
        }
    });
}

fn set_hat_dpad(keys: &mut HashSet<u16>, code: u16, value: i32) {
    let (less, more) = if code == 16 { (LEFT, RIGHT) } else { (UP, DOWN) };
    keys.remove(&less);
    keys.remove(&more);
    if value != 0 {
        keys.insert(if value < 0 { less } else { more });
    }
}

/// an H700 handheld's button as the R36S numbers it.
fn h700_button(code: u16) -> u16 {
    match code {
        304 => A,
        305 => B,
        306 => Y,
        308 => L1,
        309 => R1,
        310 => SELECT,
        311 => START,
        312 => FN,
        313 => L3,
        314 => L2,
        315 => R2,
        316 => R3,
        other => other,
    }
}

/// An RG351P/M's OSH PB controller button as the R36S numbers it.
fn osh_pb_button(code: u16) -> u16 {
    match code {
        304 => A,
        305 => B,
        306 => X,
        307 => Y,
        308 => L1,
        309 => R1,
        310 => START,
        311 => SELECT,
        312 => L3,
        313 => R3,
        314 => L2,
        315 => R2,
        other => other,
    }
}

/// An RG351P/M's OSH PB controller axis as the R36S axes, and whether it is inverted.
fn osh_pb_axis(code: u16) -> Option<(usize, bool)> {
    match code {
        2 => Some((0, true)),
        3 => Some((1, true)),
        4 => Some((3, false)),
        5 => Some((4, false)),
        _ => None,
    }
}

/// an RK3566 handheld's button as the R36S numbers it.
fn rk3566_button(code: u16) -> u16 {
    match code {
        314 => SELECT,
        315 => START,
        316 => FN,
        317 => L3,
        318 => R3,
        other => other,
    }
}

/// an RK3562 handheld's button as the R36S numbers it: select, start, home and
/// the sticks' buttons have the usual gamepad codes, and the extra FN or back
/// button (704) is another FN here.
fn rk3562_button(code: u16) -> u16 {
    match code {
        314 => SELECT,
        315 => START,
        316 => FN,
        317 => L3,
        318 => R3,
        704 => FN,
        other => other,
    }
}

/// a button of muOS's pad as the R36S numbers it: A and B the other way
/// round, select, start, home and the sticks' buttons the usual gamepad
/// codes. X, Y, the shoulders and the triggers already have the R36S's.
fn muos_button(code: u16) -> u16 {
    match code {
        304 => A,
        305 => B,
        314 => SELECT,
        315 => START,
        316 => FN,
        317 => L3,
        318 => R3,
        other => other,
    }
}

/// the first two axes a pad has as the left stick and the next two as the
/// right, the R36S's stick each of axes 0 to 5 is.
fn sticks_in_order(has: [bool; 6]) -> [Option<usize>; 6] {
    let mut sticks = [None; 6];
    let mut targets = [0, 1, 3, 4].into_iter();
    for axis in (0..6).filter(|&axis| has[axis]) {
        sticks[axis] = targets.next();
    }
    sticks
}

/// an axis's least and most, as the device gives them.
fn axis_range(device: &std::fs::File, axis: usize) -> Option<(i32, i32)> {
    let mut info = [0i32; 6];
    // SAFETY: EVIOCGABS fills the six numbers of the axis's input_absinfo
    let read = unsafe { libc::ioctl(device.as_raw_fd(), (0x8018_4540 + axis) as _, info.as_mut_ptr()) };
    (read >= 0 && info[2] > info[1]).then_some((info[1], info[2]))
}

/// ZAKURO_KEYS=tick:KEY+KEY,... holds the handheld's keys by name from each
/// tick of the frontend's loop, which goes on while the game is paused, for
/// trying the menu without a gamepad.
pub fn parse_keys(spec: &str) -> Vec<(u64, HashSet<u16>)> {
    let code = |name: &str| match name {
        "A" => Some(A),
        "B" => Some(B),
        "X" => Some(X),
        "Y" => Some(Y),
        "L1" => Some(L1),
        "R1" => Some(R1),
        "L2" => Some(L2),
        "R2" => Some(R2),
        "L3" => Some(L3),
        "R3" => Some(R3),
        "SELECT" => Some(SELECT),
        "START" => Some(START),
        "FN" => Some(FN),
        "UP" => Some(UP),
        "DOWN" => Some(DOWN),
        "LEFT" => Some(LEFT),
        "RIGHT" => Some(RIGHT),
        _ => None,
    };
    spec.split(',')
        .filter_map(|entry| {
            let (tick, keys) = entry.trim().split_once(':')?;
            Some((tick.parse().ok()?, keys.split('+').filter_map(|name| code(name.trim())).collect()))
        })
        .collect()
}

/// a vector from an Android device's sensors, on its axes in its natural
/// orientation, on the 3DS's instead: the device turned by rotation quarter
/// turns, as its display reports, and held across or upright, the way
/// Azahar turns them.
pub fn to_3ds([x, y, z]: [f32; 3], rotation: u8, portrait: bool) -> [f32; 3] {
    // across and up the screen as shown, out of it
    let (across, up) = match rotation % 4 {
        0 => (x, y),
        1 => (y, -x),
        2 => (-x, -y),
        _ => (-y, x),
    };
    if portrait { [-across, z, up] } else { [across, z, -up] }
}

/// a left stick axis's position from -1 to 1 over how far that side has
/// been seen to go, from 70 %, so a stick that falls short one way still
/// gives a full push.
fn reached(reach: &mut [f32; 4], axis: usize, along: f32) -> f32 {
    let side = axis * 2 + usize::from(along > 0.0);
    reach[side] = reach[side].max(along.abs());
    along / reach[side]
}

/// a stick's position from -1 to 1, nothing inside its dead zone.
fn along(value: i32, dead: i32) -> f32 {
    if value.abs() < dead { 0.0 } else { (value as f32 / STICK).clamp(-1.0, 1.0) }
}

/// a stick's axes, the left one's 0 and the right one's 1, turned as the
/// controls say, and its dead zone.
fn axes_of(axes: &[i32; 8], settings: &Settings, which: usize) -> ((i32, i32), i32) {
    let (x, y, invert, dead) = if which == 0 { (axes[0], axes[1], settings.left_invert, settings.left_dead_zone) } else { (axes[3], axes[4], settings.right_invert, settings.right_dead_zone) };
    let turned = |value: i32, turn: bool| if turn { value.saturating_neg() } else { value };
    ((turned(x, matches!(invert, Invert::X | Invert::Both)), turned(y, matches!(invert, Invert::Y | Invert::Both))), dead.min(90) as i32 * STICK as i32 / 100)
}

/// a stick's position, across and down from -1 to 1.
pub fn position(axes: &[i32; 8], settings: &Settings, which: usize) -> (f32, f32) {
    let ((x, y), dead) = axes_of(axes, settings, which);
    (along(x, dead), along(y, dead))
}

/// the sticks pushed past halfway, as keys among those held; one held stays
/// held down to 40 %, so a stick on the edge does not flicker.
pub fn stick_keys(keys: &mut HashSet<u16>, held: &HashSet<u16>, axes: &[i32; 8], settings: &Settings) {
    for (which, codes) in [LEFT_STICK, RIGHT_STICK].into_iter().enumerate() {
        let (x, y) = position(axes, settings, which);
        for (code, along) in codes.into_iter().zip([-y, y, -x, x]) {
            if along > 0.5 || along > 0.4 && held.contains(&code) {
                keys.insert(code);
            }
        }
    }
}

/// how far along its travel a stick counts as pushed all the way: the
/// Miyoo Flip's reaches 93 % of its declared range on an easy spin and
/// games like A Link Between Worlds drop out of a run below full push.
/// Measured on a Flip (1757 samples): the gate reaches 1.0–1.2
/// to the east and north but only 0.89–0.95 to the west and south-west,
/// and a stick held there jitters down to 0.6–0.7 now and then.
const REACH: f32 = 0.78;

/// frames a full push is held for once the stick dips below the reach
/// while still clearly pushed, so a jitter on the gate does not drop a run.
const HOLD_FRAMES: u8 = 8;

/// how far a dipping stick must still be pushed for the hold to apply.
const HOLD_FLOOR: f32 = 0.6;

static HELD: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// whether the left stick goes through circle, for the Miyoo Flip's pad,
/// whose gate falls short; every other stick is read per axis as before.
static RADIAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the left stick as a circle pad position, the dead zone and the reach taken
/// on the whole vector, so that a diagonal counts as far as a cardinal.
pub fn circle(x: i32, y: i32, dead: i32) -> (f32, f32) {
    use std::sync::atomic::Ordering::Relaxed;
    let (x, y) = (x as f32 / STICK, y as f32 / STICK);
    let length = (x * x + y * y).sqrt();
    if length < dead.max(1) as f32 / STICK {
        HELD.store(0, Relaxed);
        return (0.0, 0.0);
    }
    let mut reached = length / REACH;
    if reached >= 1.0 {
        HELD.store(HOLD_FRAMES, Relaxed);
    } else if length >= HOLD_FLOOR && HELD.load(Relaxed) > 0 {
        // a dip on the gate: still the full push, for a few frames
        HELD.fetch_sub(1, Relaxed);
        reached = 1.0;
    } else {
        HELD.store(0, Relaxed);
    }
    let scale = reached.min(1.0) / length;
    (x * scale, y * scale)
}

/// whether each of a mapping's 3DS inputs is held, with what it does.
fn held_inputs<'a>(keys: &'a HashSet<u16>, settings: &'a Settings, mapping: &'a BTreeMap<String, Key>) -> impl Iterator<Item = Press> + 'a {
    let cursor = cursor_mode(settings);
    (0..MAPPED.len()).filter(move |&index| bound(index, settings, mapping, cursor).is_some_and(|key| keys.contains(&key))).map(|index| MAPPED[index].2)
}

/// the title's buttons and circle pad for the keys held and the sticks,
/// with the game's own mapping over every game's, over the defaults.
pub fn controls(keys: &HashSet<u16>, axes: &[i32; 8], settings: &Settings, mapping: &BTreeMap<String, Key>) -> (PadState, f32, f32) {
    let mut buttons = PadState::empty();
    let mut pushed = (0.0, 0.0);
    for press in held_inputs(keys, settings, mapping) {
        match press {
            Press::Button(button) => buttons |= button,
            Press::Circle(x, y) => pushed = (pushed.0 + x, pushed.1 + y),
            Press::CStick(..) | Press::Touch | Press::Blow => {}
        }
    }
    let mut circled = (0.0, 0.0);
    for (which, role) in roles(settings).into_iter().enumerate() {
        match role {
            Role::Circle => {
                let (x, y) = if which == 0 && RADIAL.load(std::sync::atomic::Ordering::Relaxed) {
                    let ((x, y), dead) = axes_of(axes, settings, 0);
                    circle(x, y, dead)
                } else {
                    position(axes, settings, which)
                };
                circled = (circled.0 + x, circled.1 - y);
            }
            Role::Dpad => {
                let (x, y) = position(axes, settings, which);
                for (pushed, button) in [(x < -0.5, PadState::LEFT), (x > 0.5, PadState::RIGHT), (y < -0.5, PadState::UP), (y > 0.5, PadState::DOWN)] {
                    if pushed {
                        buttons |= button;
                    }
                }
            }
            Role::CStick | Role::Touch | Role::Off => {}
        }
    }
    let (x, y) = match dpad(keys) {
        _ if pushed != (0.0, 0.0) => pushed,
        (across, down) if settings.dpad == Dpad::CirclePad && (across, down) != (0.0, 0.0) => (across, -down),
        _ => circled,
    };
    (buttons, x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0))
}

/// the C-stick, from the sticks that are it and the keys that push it.
pub fn c_stick(keys: &HashSet<u16>, axes: &[i32; 8], settings: &Settings, mapping: &BTreeMap<String, Key>) -> (f32, f32) {
    let mut pushed = (0.0, 0.0);
    for press in held_inputs(keys, settings, mapping) {
        if let Press::CStick(x, y) = press {
            pushed = (pushed.0 + x, pushed.1 + y);
        }
    }
    if pushed == (0.0, 0.0) {
        for (which, role) in roles(settings).into_iter().enumerate() {
            if role == Role::CStick {
                let (x, y) = position(axes, settings, which);
                pushed = (pushed.0 + x, pushed.1 - y);
            }
        }
    }
    (pushed.0.clamp(-1.0, 1.0), pushed.1.clamp(-1.0, 1.0))
}

/// whether the keys held touch where the cursor is.
pub fn touching(keys: &HashSet<u16>, settings: &Settings, mapping: &BTreeMap<String, Key>) -> bool {
    held_inputs(keys, settings, mapping).any(|press| press == Press::Touch)
}

/// whether the keys held blow into the microphone.
pub fn blowing(keys: &HashSet<u16>, settings: &Settings, mapping: &BTreeMap<String, Key>) -> bool {
    keys.contains(&BLOW) || held_inputs(keys, settings, mapping).any(|press| press == Press::Blow)
}

/// how far the touch cursor goes, across and down from -1 to 1, from the
/// sticks and the d-pad that are it, still while L2 tilts.
pub fn cursor_move(keys: &HashSet<u16>, axes: &[i32; 8], settings: &Settings) -> (f32, f32) {
    if cursor_mode(settings) && keys.contains(&L2) {
        return (0.0, 0.0);
    }
    let (mut across, mut down) = if settings.dpad == Dpad::Touch { dpad(keys) } else { (0.0, 0.0) };
    for (which, role) in roles(settings).into_iter().enumerate() {
        if role == Role::Touch {
            let (x, y) = position(axes, settings, which);
            (across, down) = (across + x, down + y);
        }
    }
    (across.clamp(-1.0, 1.0), down.clamp(-1.0, 1.0))
}

/// how far the right stick tilts the console with L2 held, while it is the
/// touch cursor.
pub fn tilt(keys: &HashSet<u16>, axes: &[i32; 8], settings: &Settings) -> (f32, f32) {
    if !cursor_mode(settings) || !keys.contains(&L2) {
        return (0.0, 0.0);
    }
    reverse_tilt(position(axes, settings, 1), settings)
}

/// a tilt the way the player has it, either way reversed or not.
pub fn reverse_tilt((x, y): (f32, f32), settings: &Settings) -> (f32, f32) {
    let reversed = |reverse: bool| if reverse { -1.0 } else { 1.0 };
    (x * reversed(settings.reverse_tilt_x), y * reversed(settings.reverse_tilt_y))
}

/// the d-pad held as a stick's position, across and down.
pub fn dpad(keys: &HashSet<u16>) -> (f32, f32) {
    let axis = |less: u16, more: u16| keys.contains(&more) as i32 as f32 - keys.contains(&less) as i32 as f32;
    (axis(LEFT, RIGHT), axis(UP, DOWN))
}

/// how far the touch cursor goes a frame with the right stick held over.
pub fn cursor_step(speed: Speed) -> f32 {
    match speed {
        Speed::Slow => 2.0,
        Speed::Normal => 4.0,
        Speed::Fast => 7.0,
    }
}

/// what a combo of the handheld's buttons does while the game runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Menu,
    Quit,
    Swap,
    OneScreen,
    Layout,
    Dpad,
    RightStick,
    Fps,
    FastForward,
}

impl Shortcut {
    pub const ALL: [Shortcut; 9] = [Shortcut::Menu, Shortcut::Quit, Shortcut::Swap, Shortcut::OneScreen, Shortcut::Layout, Shortcut::Dpad, Shortcut::RightStick, Shortcut::Fps, Shortcut::FastForward];

    /// the name the settings keep it by.
    pub fn name(self) -> &'static str {
        match self {
            Shortcut::Menu => "Menu",
            Shortcut::Quit => "Quit",
            Shortcut::Swap => "Swap",
            Shortcut::OneScreen => "OneScreen",
            Shortcut::Layout => "Layout",
            Shortcut::Dpad => "Dpad",
            Shortcut::RightStick => "RightStick",
            Shortcut::Fps => "Fps",
            Shortcut::FastForward => "FastForward",
        }
    }

    /// its combos unless changed, each the last key pressed with the ones
    /// before it held, a key alone on a tap where it is held for more; the
    /// OSH PB's Select and Start quit too.
    pub fn defaults(self, osh: bool) -> Vec<Vec<u16>> {
        match self {
            Shortcut::Menu => vec![vec![FN], vec![L3, R2]],
            Shortcut::Quit if osh => vec![vec![FN, START], vec![L3, START], vec![SELECT, START]],
            Shortcut::Quit => vec![vec![FN, START], vec![L3, START]],
            Shortcut::Swap => vec![vec![FN, L1], vec![L3, L1], vec![L2]],
            Shortcut::OneScreen => vec![vec![FN, R1], vec![L3, R1]],
            Shortcut::Dpad => vec![vec![FN, SELECT], vec![L3, SELECT]],
            Shortcut::RightStick => vec![vec![R3]],
            Shortcut::Layout | Shortcut::Fps | Shortcut::FastForward => Vec::new(),
        }
    }
}

/// whether Start with the function button, or the OSH PB's Select, exits.
pub fn exit_combo(keys: &HashSet<u16>, start_pressed: bool, osh: bool) -> bool {
    start_pressed && Shortcut::Quit.defaults(osh).iter().any(|combo| combo.ends_with(&[START]) && combo[..combo.len() - 1].iter().all(|key| keys.contains(key)))
}

/// whether the RG351P/M's OSH PB pad is the one read, whose Select and
/// Start quit.
pub static OSH_PB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn osh_pb() -> bool {
    OSH_PB.load(std::sync::atomic::Ordering::Relaxed)
}

/// a shortcut's combos, as the settings have them or else its defaults;
/// the menu's are never none.
pub fn combos(settings: &Settings, shortcut: Shortcut, osh: bool) -> Vec<Vec<u16>> {
    match settings.shortcuts.get(shortcut.name()) {
        Some(words) => {
            let combos: Vec<Vec<u16>> = words.iter().filter_map(|words| parse_combo(words)).collect();
            if combos.is_empty() && shortcut == Shortcut::Menu { shortcut.defaults(osh) } else { combos }
        }
        None => shortcut.defaults(osh),
    }
}

/// a shortcut changed to one combo, taken from any other that has it, which
/// the menu's keep: none of its combos can go.
pub fn set_shortcut(settings: &mut Settings, shortcut: Shortcut, combo: &[u16], osh: bool) -> Result<(), &'static str> {
    let same = |other: &Vec<u16>| other.len() == combo.len() && other.iter().all(|key| combo.contains(key));
    for other in Shortcut::ALL.into_iter().filter(|&other| other != shortcut) {
        let mut theirs = combos(settings, other, osh);
        if theirs.iter().any(same) {
            if other == Shortcut::Menu {
                return Err("Those buttons open the menu.");
            }
            theirs.retain(|other| !same(other));
            settings.shortcuts.insert(other.name().into(), theirs.iter().map(|combo| combo_words(combo)).collect());
        }
    }
    settings.shortcuts.insert(shortcut.name().into(), vec![combo_words(combo)]);
    Ok(())
}

/// a shortcut turned off, or back to its defaults when it was off; the
/// menu's only back to its defaults.
pub fn clear_shortcut(settings: &mut Settings, shortcut: Shortcut) {
    if shortcut == Shortcut::Menu || settings.shortcuts.get(shortcut.name()).is_some_and(Vec::is_empty) {
        settings.shortcuts.remove(shortcut.name());
    } else {
        settings.shortcuts.insert(shortcut.name().into(), Vec::new());
    }
}

/// every shortcut's combos, read once the settings change.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Combos(Vec<(Shortcut, Vec<u16>)>);

impl Combos {
    pub fn of(settings: &Settings, osh: bool) -> Combos {
        Combos(Shortcut::ALL.into_iter().flat_map(|shortcut| combos(settings, shortcut, osh).into_iter().map(move |combo| (shortcut, combo))).collect())
    }
}

/// a key let go this soon, with nothing pressed meanwhile, is a tap.
const TAP: Duration = Duration::from_millis(300);
/// keys pressed this close together go off as a combo in any order.
const TOGETHER: Duration = Duration::from_millis(150);

/// the shortcuts as the keys go down and up.
#[derive(Default)]
pub struct Hotkeys {
    last: HashSet<u16>,
    /// each key held, since when, and whether it is still alone: nothing
    /// pressed since nor the console tilted, no FN or L3 held as it went down.
    down: Vec<(u16, Instant, bool)>,
    /// the keys of a combo that went off, kept from the game until let go.
    kept: HashSet<u16>,
    /// FN or L3 held, as more than buttons of the game's, which keeps every
    /// key from it.
    holding: bool,
}

impl Hotkeys {
    /// the shortcuts the keys held set off.
    pub fn update(&mut self, keys: &HashSet<u16>, now: Instant, combos: &Combos, settings: &Settings, mapping: &BTreeMap<String, Key>, tilting: bool) -> Vec<Shortcut> {
        let cursor = cursor_mode(settings);
        let taken = |key: u16| (0..MAPPED.len()).any(|index| bound(index, settings, mapping, cursor) == Some(key));
        let modifier = |key: u16| (key == FN || key == L3) && !taken(key);
        // a key that starts a longer combo, or that L2 tilts while held, goes
        // off alone only on a tap
        let on_tap = |key: u16| key == FN || cursor && key == L2 || combos.0.iter().any(|(_, combo)| combo[..combo.len().saturating_sub(1)].contains(&key));
        let pressed: Vec<u16> = keys.iter().copied().filter(|key| !self.last.contains(key)).collect();
        let mut tapped = Vec::new();
        self.down.retain(|&(key, since, alone)| {
            let held = keys.contains(&key);
            if !held && alone {
                tapped.push((key, now - since));
            }
            held
        });
        let modified = self.down.iter().any(|&(key, ..)| modifier(key));
        if !pressed.is_empty() || tilting {
            for down in &mut self.down {
                down.2 = false;
            }
        }
        for &key in &pressed {
            self.down.push((key, now, pressed.len() == 1 && !modified && !tilting));
        }
        self.kept.retain(|key| keys.contains(key));
        let mut fired = Vec::new();
        let fire = |shortcut: Shortcut, fired: &mut Vec<Shortcut>| {
            if !fired.contains(&shortcut) {
                fired.push(shortcut);
            }
        };
        for (key, held_for) in tapped {
            // a tap of FN always opens the menu, whatever else changed
            if key == FN {
                fire(Shortcut::Menu, &mut fired);
            }
            for (shortcut, combo) in &combos.0 {
                if combo == &[key] && key != FN && on_tap(key) && held_for <= TAP && (*shortcut == Shortcut::Menu || !taken(key)) {
                    fire(*shortcut, &mut fired);
                }
            }
        }
        for (shortcut, combo) in &combos.0 {
            let goes = match combo.as_slice() {
                &[key] => key != FN && pressed.contains(&key) && !on_tap(key) && !modified && (*shortcut == Shortcut::Menu || !taken(key)),
                [.., last] => {
                    let since: Option<Vec<Instant>> = combo.iter().map(|key| self.down.iter().find(|down| down.0 == *key).map(|down| down.1)).collect();
                    let together = since.is_some_and(|since| since.iter().max().zip(since.iter().min()).is_some_and(|(newest, oldest)| *newest - *oldest <= TOGETHER));
                    combo.iter().all(|key| keys.contains(key)) && !combo.iter().all(|key| self.last.contains(key)) && (pressed.contains(last) || together)
                }
                [] => false,
            };
            if goes {
                fire(*shortcut, &mut fired);
                self.kept.extend(combo.iter().copied());
            }
        }
        self.holding = keys.iter().any(|&key| modifier(key));
        if !pressed.is_empty() || self.last.len() != keys.len() {
            self.last = keys.clone();
        }
        fired
    }

    /// the keys held taken in while the menu waits for a key to bind, which
    /// set nothing off once it is done.
    pub fn idle(&mut self, keys: &HashSet<u16>) {
        self.down.clear();
        self.last = keys.clone();
        self.kept.retain(|key| keys.contains(key));
    }

    /// the menu closed: the key that did it stays from the game until let go.
    pub fn closed(&mut self) {
        let newest = self.down.iter().map(|down| down.1).max();
        self.kept.extend(self.down.iter().filter(|down| Some(down.1) == newest).map(|down| down.0));
    }

    /// the keys that reach the game: none while FN or L3 is held, and none
    /// of a combo that went off until let go.
    pub fn for_game<'a>(&self, keys: &'a HashSet<u16>) -> Cow<'a, HashSet<u16>> {
        if self.holding {
            Cow::Owned(HashSet::new())
        } else if self.kept.is_empty() {
            Cow::Borrowed(keys)
        } else {
            Cow::Owned(keys.difference(&self.kept).copied().collect())
        }
    }

    pub fn holding(&self) -> bool {
        self.holding
    }
}

#[cfg(test)]
mod tests {
    use super::{exit_combo, osh_pb_axis, osh_pb_button, osh_pb_pad, pad_among, reached, set_hat_dpad, sticks_in_order, A, B, DOWN, FN, L1, L2, L3, LEFT, RIGHT, R1, R2, R3, SELECT, START, UP, X, Y};
    use std::collections::HashSet;

    #[test]
    fn a_trimui_pad_is_found_under_spruceos() {
        // the Smart Pro's devices under spruceOS, as a tester's log named them
        let devices = ["sunxi-keyboard", "pwm-vibrator", "axp2202-pek", "audiocodec Headphones", "TRIMUI Player1", "Microsoft X-Box 360 pad"]
            .iter()
            .enumerate()
            .map(|(i, name)| format!("I: Bus=0019 Vendor=0001 Product=0001 Version=0100\nN: Name=\"{name}\"\nH: Handlers=event{i}\n"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(pad_among(&devices), Some(("/dev/input/event4".to_owned(), "TRIMUI Player1".to_owned())));
    }

    #[test]
    fn an_r36s_clones_play_joystick_is_found() {
        // the devices an R36S clone listed in #126
        let devices = ["rk805 pwrkey", "headset-keys", "rockchip-rk817 Headset", "adc-keys", "play_joystick", "zed_keyboard"]
            .iter()
            .enumerate()
            .map(|(i, name)| format!("I: Bus=0019 Vendor=0001 Product=0001 Version=0100\nN: Name=\"{name}\"\nH: Handlers=event{i}\n"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(pad_among(&devices), Some(("/dev/input/event4".to_owned(), "play_joystick".to_owned())));
    }

    #[test]
    fn the_osh_pb_pad_wins_over_its_keyboard_and_mouse_halves() {
        // an RG351P's devices under ROCKNIX, the keyboard half listed first
        let devices = ["rk805 pwrkey", "OpenSimHardware OSH PB Controller Keyboard", "OpenSimHardware OSH PB Controller Mouse", "OpenSimHardware OSH PB Controller", "adc-keys"]
            .iter()
            .enumerate()
            .map(|(i, name)| format!("I: Bus=0003 Vendor=1209 Product=3100 Version=0111\nN: Name=\"{name}\"\nH: Handlers=event{i}\n"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(pad_among(&devices), Some(("/dev/input/event3".to_owned(), "OpenSimHardware OSH PB Controller".to_owned())));
    }

    #[test]
    fn exit_combo_keeps_existing_shortcuts_and_adds_osh_pb_select() {
        assert!(exit_combo(&HashSet::from([FN]), true, false));
        assert!(exit_combo(&HashSet::from([L3]), true, false));
        assert!(exit_combo(&HashSet::from([SELECT]), true, true));
        assert!(!exit_combo(&HashSet::from([SELECT]), true, false));
        assert!(!exit_combo(&HashSet::from([SELECT]), false, true));
    }

    #[test]
    fn osh_pb_buttons_match_the_r36s_codes() {
        assert_eq!(
            [304, 305, 306, 307, 308, 309, 310, 311, 312, 313, 314, 315].map(osh_pb_button),
            [A, B, X, Y, L1, R1, START, SELECT, L3, R3, L2, R2]
        );
        assert_eq!(osh_pb_button(316), 316);
    }

    #[test]
    fn osh_pb_axes_match_the_r36s_axes_and_inversion() {
        assert_eq!(osh_pb_axis(2), Some((0, true)));
        assert_eq!(osh_pb_axis(3), Some((1, true)));
        assert_eq!(osh_pb_axis(4), Some((3, false)));
        assert_eq!(osh_pb_axis(5), Some((4, false)));
        assert_eq!(osh_pb_axis(0), None);
    }

    #[test]
    fn recognizes_the_osh_pb_device_name() {
        assert!(osh_pb_pad("OpenSimHardware OSH PB Controller"));
        assert!(!osh_pb_pad("retrogame_joypad"));
    }

    #[test]
    fn hat_dpad_axes_update_and_release_directions() {
        let mut keys = HashSet::new();
        set_hat_dpad(&mut keys, 16, -1);
        assert!(keys.contains(&LEFT));
        set_hat_dpad(&mut keys, 16, 1);
        assert!(!keys.contains(&LEFT));
        assert!(keys.contains(&RIGHT));
        set_hat_dpad(&mut keys, 17, -1);
        assert!(keys.contains(&UP));
        set_hat_dpad(&mut keys, 17, 0);
        assert!(!keys.contains(&UP));
        assert!(!keys.contains(&DOWN));
        assert!(keys.contains(&RIGHT));
    }

    #[test]
    fn a_linux_motion_sensor_is_read_through_its_mounting() {
        // the RG DS's chip under BananaOS, lying face up and turning about
        // the axis up its screen
        let dir = std::env::temp_dir().join(format!("pn-iio-{}", std::process::id()));
        let device = dir.join("iio:device0");
        std::fs::create_dir_all(&device).unwrap();
        for (name, text) in [
            ("in_accel_x_raw", "0"), ("in_accel_y_raw", "0"), ("in_accel_z_raw", "-16384"), ("in_accel_scale", "0.000598550"),
            ("in_anglvel_x_raw", "0"), ("in_anglvel_y_raw", "1000"), ("in_anglvel_z_raw", "0"), ("in_anglvel_scale", "0.001065264"),
            ("in_mount_matrix", "-1, 0, 0; 0, 1, 0; 0, 0, -1"),
        ] {
            std::fs::write(device.join(name), format!("{text}\n")).unwrap();
        }
        let read = |kind| super::MotionSensor::find(&dir, kind).unwrap().read().unwrap();
        let [x, y, z] = read("accel").map(|c| c / -9.80665);
        assert!(x == 0.0 && (y + 1.0).abs() < 0.001 && z == 0.0, "{x} {y} {z}");
        let [x, y, z] = read("anglvel").map(f32::to_degrees);
        assert!(x == 0.0 && y == 0.0 && (z + 61.035).abs() < 0.01, "{x} {y} {z}");
        assert!(super::MotionSensor::find(&dir, "magn").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gyroscope_lying_still_reads_nothing() {
        let mut still = super::Rest::default();
        // the RG DS's on a table, a little noise around 1.3 degrees a second
        let lying = |i: usize| [-1.3 + (i % 3) as f32 * 0.1, 0.05, -0.1];
        (0..80).for_each(|i| { still.without(lying(i)); });
        assert!(still.without(lying(0)).iter().all(|c| c.abs() < 0.15));
        // turning it isn't taken for lying still, however even
        (0..200).for_each(|_| { still.without([20.0, 0.0, 0.0]); });
        assert!((still.without([20.0, 0.0, 0.0])[0] - 21.2).abs() < 0.15);
    }

    #[test]
    fn sensors_turn_to_the_3ds_axes() {
        use super::to_3ds;
        // lying on a table, screen up: out of the screen, whichever way it turned
        for rotation in 0..4 {
            assert_eq!(to_3ds([0.0, 0.0, 9.8], rotation, rotation % 2 == 0)[1], 9.8);
        }
        // held across, screen facing the player, gravity's reaction up the
        // screen whichever way the device's natural axes lie: down the 3DS's z
        assert_eq!(to_3ds([0.0, 9.8, 0.0], 0, false), [0.0, 0.0, -9.8]);
        assert_eq!(to_3ds([-9.8, 0.0, 0.0], 1, false), [0.0, 0.0, -9.8]);
        assert_eq!(to_3ds([9.8, 0.0, 0.0], 3, false), [0.0, 0.0, -9.8]);
        // as Azahar has a phone in portrait
        assert_eq!(to_3ds([1.0, 2.0, 3.0], 0, true), [-1.0, 3.0, 2.0]);
    }

    #[test]
    fn a_stick_short_one_way_reaches_a_full_push_there() {
        let mut reach = [0.7f32; 4];
        assert!((reached(&mut reach, 0, -0.35) + 0.5).abs() < 1e-6);
        assert_eq!(reached(&mut reach, 0, -0.84), -1.0);
        assert!((reached(&mut reach, 0, -0.42) + 0.5).abs() < 1e-6);
        assert_eq!(reached(&mut reach, 0, 1.0), 1.0);
        assert_eq!(reached(&mut reach, 1, 0.0), 0.0);
        assert_eq!(reach, [0.84, 1.0, 0.7, 0.7]);
    }

    #[test]
    fn sticks_follow_the_axes_a_pad_has() {
        // ABS_Z to ABS_RZ, as on the H700 handhelds the usual mapping fits
        assert_eq!(sticks_in_order([false, false, true, true, true, true]), [None, None, Some(0), Some(1), Some(3), Some(4)]);
        // no ABS_RX: the left stick on ABS_Y and ABS_Z, as muOS reads them
        assert_eq!(sticks_in_order([false, true, true, false, true, true]), [None, Some(0), Some(1), None, Some(3), Some(4)]);
        // one stick only
        assert_eq!(sticks_in_order([false, false, false, true, true, false]), [None, None, None, Some(0), Some(1), None]);
    }

    /// a pad with BTN_SELECT and none of the R36S's trigger-happy codes
    /// numbers its buttons the usual way.
    #[test]
    fn pads_numbering_select_the_usual_way_are_told_apart() {
        let mask = |bits: &[u16]| {
            let mut words = [0u64; 12];
            for &bit in bits {
                words[bit as usize / 64] |= 1 << (bit % 64);
            }
            words.iter().rev().map(|word| format!("{word:x}")).collect::<Vec<_>>().join(" ")
        };
        assert!(super::usual_numbers(&mask(&[304, 305, 314, 315, 316, 544])));
        assert!(!super::usual_numbers(&mask(&[304, 305, 314, 704, 705])));
        assert!(!super::usual_numbers(&mask(&[304, 305, 704, 705])));
    }

    #[test]
    fn touch_screens_are_told_by_their_axes() {
        // the RG DS's Goodix touch screen, ABS_MT_POSITION_X among its axes
        assert!(super::has_bit("260800000000003", super::MT_X));
        // a gamepad's sticks only
        assert!(!super::has_bit("3003b", super::MT_X));
    }

    /// a game's mapping puts one handheld button on another 3DS button and
    /// turns one off, the rest keep the controls' layout, Xbox's swap too.
    #[test]
    fn a_games_mapping_moves_its_buttons() {
        use crate::settings::{Buttons, Key, Settings};
        use zakuro_core::services::hid::PadState;
        let settings = Settings { buttons: Buttons::Xbox, ..Settings::default() };
        let mapping = std::collections::BTreeMap::from([("A".to_owned(), Key::Y), ("Start".to_owned(), Key::Off)]);
        let pressed = |keys: &[u16]| super::controls(&keys.iter().copied().collect(), &[0; 8], &settings, &mapping).0;
        // one key can press two buttons: Y stays X's as well, as Xbox has it
        assert_eq!(pressed(&[Y]), PadState::A | PadState::X);
        assert_eq!(pressed(&[START]), PadState::empty());
        // B as the controls have it, from the handheld's A under Xbox
        assert_eq!(pressed(&[A]), PadState::B);
    }

    /// the d-pad as the circle pad works whatever the left stick is set to
    #[test]
    fn the_dpad_moves_the_circle_pad_with_the_stick_elsewhere() {
        use crate::settings::{Dpad, Settings, Stick};
        use zakuro_core::services::hid::PadState;
        for left_stick in [Stick::CirclePad, Stick::Dpad, Stick::Touch] {
            let settings = Settings { dpad: Dpad::CirclePad, left_stick, ..Settings::default() };
            let (buttons, x, y) = super::controls(&[RIGHT, UP].into_iter().collect(), &[0; 8], &settings, &Default::default());
            assert_eq!((buttons, x, y), (PadState::empty(), 1.0, 1.0), "{left_stick:?}");
        }
    }

    /// keys held over time, from a start, and the shortcuts each step set off.
    fn shortcuts_over(settings: &crate::settings::Settings, mapping: &std::collections::BTreeMap<String, crate::settings::Key>, steps: &[(u64, &[u16])]) -> Vec<Vec<super::Shortcut>> {
        let (mut hotkeys, combos, start) = (super::Hotkeys::default(), super::Combos::of(settings, false), std::time::Instant::now());
        steps.iter().map(|&(at, keys)| hotkeys.update(&keys.iter().copied().collect(), start + std::time::Duration::from_millis(at), &combos, settings, mapping, false)).collect()
    }

    /// every hotkey there was still does what it did, as it did.
    #[test]
    fn the_hotkeys_there_were_stay() {
        use super::Shortcut::*;
        use crate::settings::{RightStick, Settings};
        let settings = Settings::default();
        let none = Default::default();
        let fired = |steps: &[(u64, &[u16])]| shortcuts_over(&settings, &none, steps).concat();
        // a tap of FN, however long, and FN with another key no tap
        assert_eq!(fired(&[(0, &[FN]), (2000, &[])]), [Menu]);
        assert_eq!(fired(&[(0, &[FN]), (10, &[FN, A]), (20, &[])]), []);
        // L3 and R2 in either order, the moment both are down
        assert_eq!(fired(&[(0, &[L3]), (500, &[L3, R2])]), [Menu]);
        assert_eq!(fired(&[(0, &[R2]), (40, &[R2, L3])]), [Menu]);
        assert_eq!(fired(&[(0, &[FN]), (100, &[FN, START])]), [Quit]);
        assert_eq!(fired(&[(0, &[L3]), (100, &[L3, START])]), [Quit]);
        // Start held a while, then FN: the menu, never quitting
        assert_eq!(fired(&[(0, &[START]), (800, &[START, FN]), (900, &[START])]), [Menu]);
        assert_eq!(fired(&[(0, &[FN]), (50, &[FN, L1])]), [Swap]);
        assert_eq!(fired(&[(0, &[L3]), (50, &[L3, R1])]), [OneScreen]);
        assert_eq!(fired(&[(0, &[FN]), (50, &[FN, SELECT])]), [Dpad]);
        assert_eq!(fired(&[(0, &[R3])]), [RightStick]);
        assert_eq!(fired(&[(0, &[FN]), (50, &[FN, R3])]), []);
        // a quick tap of L2 swaps, a long one or one that tilts does not
        assert_eq!(fired(&[(0, &[L2]), (200, &[])]), [Swap]);
        assert_eq!(fired(&[(0, &[L2]), (400, &[])]), []);
        let (mut hotkeys, combos, start) = (super::Hotkeys::default(), super::Combos::of(&settings, false), std::time::Instant::now());
        let keys = |held: &[u16]| held.iter().copied().collect();
        hotkeys.update(&keys(&[L2]), start, &combos, &settings, &none, false);
        hotkeys.update(&keys(&[L2]), start + std::time::Duration::from_millis(50), &combos, &settings, &none, true);
        assert_eq!(hotkeys.update(&keys(&[]), start + std::time::Duration::from_millis(100), &combos, &settings, &none, false), []);
        // L2 is ZL with the right stick the C-stick
        let settings = Settings { right_stick: RightStick::CStick, ..Settings::default() };
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[L2]), (100, &[])]).concat(), []);
        // FN or L3 held keeps every key from the game
        let mut hotkeys = super::Hotkeys::default();
        hotkeys.update(&keys(&[L3, A]), start, &combos, &settings, &none, false);
        assert!(hotkeys.holding() && hotkeys.for_game(&keys(&[L3, A])).is_empty());
    }

    /// fast forward starts off, every other shortcut's combos as they were,
    /// and goes off once given one.
    #[test]
    fn fast_forward_starts_off() {
        use super::Shortcut::*;
        use crate::settings::Settings;
        let mut settings = Settings::default();
        for osh in [false, true] {
            assert!(super::combos(&settings, FastForward, osh).is_empty());
            let combos = super::Combos::of(&settings, osh);
            assert!(combos.0.iter().all(|(shortcut, _)| *shortcut != FastForward));
            let others: Vec<_> = super::Shortcut::ALL.into_iter().filter(|&shortcut| shortcut != FastForward).flat_map(|shortcut| super::combos(&settings, shortcut, osh).into_iter().map(move |combo| (shortcut, combo))).collect();
            assert_eq!(combos.0, others);
        }
        super::set_shortcut(&mut settings, FastForward, &[FN, R2], false).unwrap();
        assert_eq!(settings.shortcuts.get("FastForward"), Some(&vec!["FN+R2".to_owned()]));
        assert_eq!(shortcuts_over(&settings, &Default::default(), &[(0, &[FN]), (50, &[FN, R2])]).concat(), [FastForward]);
    }

    /// a combo the player sets goes off instead of the ones before, its keys
    /// kept from the game until let go.
    #[test]
    fn a_shortcut_set_takes_over() {
        use super::Shortcut::*;
        use crate::settings::Settings;
        let mut settings = Settings::default();
        super::set_shortcut(&mut settings, Swap, &[SELECT, R1], false).unwrap();
        assert_eq!(settings.shortcuts.get("Swap"), Some(&vec!["Select+R1".to_owned()]));
        let none = Default::default();
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[FN]), (50, &[FN, L1])]).concat(), []);
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[L2]), (100, &[])]).concat(), []);
        let (mut hotkeys, combos, start) = (super::Hotkeys::default(), super::Combos::of(&settings, false), std::time::Instant::now());
        let keys = |held: &[u16]| held.iter().copied().collect::<HashSet<u16>>();
        assert_eq!(hotkeys.update(&keys(&[SELECT]), start, &combos, &settings, &none, false), []);
        assert_eq!(hotkeys.for_game(&keys(&[SELECT])).len(), 1);
        assert_eq!(hotkeys.update(&keys(&[SELECT, R1]), start, &combos, &settings, &none, false), [Swap]);
        assert!(hotkeys.for_game(&keys(&[SELECT, R1, A])).iter().eq([A].iter()));
        hotkeys.update(&keys(&[]), start, &combos, &settings, &none, false);
        assert_eq!(hotkeys.for_game(&keys(&[R1])).len(), 1);
        // taken from another that had it, turned off and back
        super::set_shortcut(&mut settings, Fps, &[L1, FN], false).unwrap();
        assert_eq!(super::combos(&settings, Swap, false), [vec![SELECT, R1]]);
        super::set_shortcut(&mut settings, Fps, &[FN, START], false).unwrap();
        assert_eq!(super::combos(&settings, Quit, false), [vec![L3, START]]);
        super::clear_shortcut(&mut settings, Quit);
        assert!(super::combos(&settings, Quit, false).is_empty());
        super::clear_shortcut(&mut settings, Quit);
        assert_eq!(super::combos(&settings, Quit, false), [vec![FN, START], vec![L3, START]]);
    }

    /// A on Resume isn't pressed in the game too, a trigger held all along is.
    #[test]
    fn the_key_that_closed_the_menu_stays_from_the_game() {
        let (settings, none) = (crate::settings::Settings::default(), Default::default());
        let (mut hotkeys, combos, start) = (super::Hotkeys::default(), super::Combos::of(&settings, false), std::time::Instant::now());
        let keys = |held: &[u16]| held.iter().copied().collect::<HashSet<u16>>();
        let mut reaches = |at: u64, held: &[u16], closed: bool| {
            hotkeys.update(&keys(held), start + std::time::Duration::from_millis(at), &combos, &settings, &none, false);
            if closed {
                hotkeys.closed();
            }
            hotkeys.for_game(&keys(held)).into_owned()
        };
        reaches(0, &[R1], false);
        assert_eq!(reaches(500, &[R1, A], true), keys(&[R1]));
        assert_eq!(reaches(600, &[R1, A], false), keys(&[R1]));
        reaches(700, &[R1], false);
        assert_eq!(reaches(800, &[R1, A], false), keys(&[R1, A]));
    }

    /// the menu stays in reach: never off, its combos never taken, a tap of
    /// FN opening it whatever it was set to, and a key alone opening it even
    /// when the key is a 3DS button's.
    #[test]
    fn the_menu_stays_in_reach() {
        use super::Shortcut::*;
        use crate::settings::{Key, Settings};
        let mut settings = Settings::default();
        super::clear_shortcut(&mut settings, Menu);
        assert_eq!(super::combos(&settings, Menu, false), [vec![FN], vec![L3, R2]]);
        settings.shortcuts.insert("Menu".into(), Vec::new());
        assert_eq!(super::combos(&settings, Menu, false), [vec![FN], vec![L3, R2]]);
        assert!(super::set_shortcut(&mut settings, Swap, &[R2, L3], false).is_err());
        super::set_shortcut(&mut settings, Menu, &[Y], false).unwrap();
        let none = Default::default();
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[L3]), (50, &[L3, R2])]).concat(), []);
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[Y]), (100, &[])]).concat(), [Menu]);
        assert_eq!(shortcuts_over(&settings, &none, &[(0, &[FN]), (100, &[])]).concat(), [Menu]);
        // a shortcut's key alone does nothing once a 3DS button has it
        let mapping = std::collections::BTreeMap::from([("ZL".to_owned(), Key::R3)]);
        assert_eq!(shortcuts_over(&settings, &mapping, &[(0, &[R3])]).concat(), []);
    }

    /// every 3DS input takes any key or stick push, this game's over every
    /// game's over the defaults.
    #[test]
    fn every_3ds_input_binds() {
        use crate::settings::{Key, Settings};
        use zakuro_core::services::hid::PadState;
        let settings = Settings { mapping: std::collections::BTreeMap::from([("A".to_owned(), Key::X), ("B".to_owned(), Key::L3)]), ..Settings::default() };
        let game = std::collections::BTreeMap::from([
            ("B".to_owned(), Key::R3),
            ("ZL".to_owned(), Key::LeftStickUp),
            ("CircleLeft".to_owned(), Key::Up),
            ("CStickDown".to_owned(), Key::R),
            ("Touch".to_owned(), Key::L2),
            ("Blow".to_owned(), Key::RightStickUp),
            ("Start".to_owned(), Key::Off),
        ]);
        let keys = |held: &[u16]| held.iter().copied().collect::<HashSet<u16>>();
        let pressed = |held: &[u16]| super::controls(&keys(held), &[0; 8], &settings, &game);
        assert_eq!(pressed(&[X]).0, PadState::A | PadState::X);
        assert_eq!(pressed(&[R3]).0, PadState::B);
        assert_eq!(pressed(&[L3, START]).0, PadState::empty());
        assert_eq!(pressed(&[super::LEFT_STICK[0]]).0, PadState::ZL);
        assert_eq!(pressed(&[UP]), (PadState::UP, -1.0, 0.0));
        assert_eq!(super::c_stick(&keys(&[R1]), &[0; 8], &settings, &game), (0.0, -1.0));
        assert!(super::touching(&keys(&[L2]), &settings, &game) && !super::touching(&keys(&[R2]), &settings, &game));
        assert!(super::blowing(&keys(&[super::RIGHT_STICK[0]]), &settings, &game) && super::blowing(&keys(&[super::BLOW]), &settings, &game) && !super::blowing(&keys(&[L2]), &settings, &game));
    }

    /// ZL and ZR are L2 and R2 while the right stick is the C-stick, R2
    /// touching while it is the touch cursor, as before.
    #[test]
    fn zl_zr_and_touching_follow_the_right_stick() {
        use crate::settings::{RightStick, Settings};
        use zakuro_core::services::hid::PadState;
        let keys: HashSet<u16> = [L2, R2].into_iter().collect();
        let none = Default::default();
        let cursor = Settings::default();
        assert_eq!(super::controls(&keys, &[0; 8], &cursor, &none).0, PadState::empty());
        assert!(super::touching(&keys, &cursor, &none));
        let c_stick = Settings { right_stick: RightStick::CStick, ..Settings::default() };
        assert_eq!(super::controls(&keys, &[0; 8], &c_stick, &none).0, PadState::ZL | PadState::ZR);
        assert!(!super::touching(&keys, &c_stick, &none));
        let axes = [0, 0, 0, 1800, -900, 0, 0, 0];
        assert_eq!(super::c_stick(&HashSet::new(), &axes, &c_stick, &none), (1.0, 0.5));
        assert_eq!(super::c_stick(&HashSet::new(), &axes, &cursor, &none), (0.0, 0.0));
        assert_eq!(super::cursor_move(&HashSet::new(), &axes, &cursor), (1.0, -0.5));
        assert_eq!(super::tilt(&keys, &axes, &cursor), (1.0, -0.5));
        assert_eq!(super::tilt(&keys, &axes, &c_stick), (0.0, 0.0));
    }

    /// each stick drives what it is set to, turned and with its dead zone,
    /// and its pushes are keys.
    #[test]
    fn sticks_go_where_they_are_set() {
        use crate::settings::{Invert, RightStick, Settings, Stick};
        let axes = [900, 150, 0, -1800, 0, 0, 0, 0];
        let swapped = Settings { left_stick: Stick::CStick, right_stick: RightStick::CirclePad, left_invert: Invert::X, ..Settings::default() };
        assert_eq!(super::controls(&HashSet::new(), &axes, &swapped, &Default::default()).1, -1.0);
        assert_eq!(super::c_stick(&HashSet::new(), &axes, &swapped, &Default::default()), (-0.5, 0.0));
        let tight = Settings { left_dead_zone: 0, ..Settings::default() };
        assert_eq!(super::position(&axes, &tight, 0).1, 150.0 / super::STICK);
        assert_eq!(super::position(&axes, &Settings::default(), 0).1, 0.0);
        let mut keys = HashSet::new();
        super::stick_keys(&mut keys, &HashSet::new(), &axes, &Settings::default());
        assert_eq!(keys, [super::RIGHT_STICK[2]].into_iter().collect());
        // past 40 % stays pushed, from below 50 % not yet
        let axes = [800, 0, 0, 0, 0, 0, 0, 0];
        let mut held = HashSet::new();
        super::stick_keys(&mut held, &HashSet::new(), &axes, &Settings::default());
        assert!(held.is_empty());
        let mut keys = HashSet::new();
        super::stick_keys(&mut keys, &[super::LEFT_STICK[3]].into_iter().collect(), &axes, &Settings::default());
        assert_eq!(keys, [super::LEFT_STICK[3]].into_iter().collect());
    }

    /// combos and keys go to the settings' words and back, the menu naming
    /// them by the handheld's buttons.
    #[test]
    fn combos_read_back_as_written() {
        assert_eq!(super::combo_words(&[FN, L1]), "FN+L1");
        assert_eq!(super::parse_combo("fn+l1"), Some(vec![FN, L1]));
        assert_eq!(super::parse_combo("FN+Z9"), None);
        assert_eq!(super::combo_name(&[SELECT, super::RIGHT_STICK[0]]), "Select+Right stick ↑");
        for key in super::keys() {
            assert_eq!(super::key_code(key).and_then(super::key_of), Some(key));
        }
        assert_eq!(super::key_of(FN), None);
    }
}
