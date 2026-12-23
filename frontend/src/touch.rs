//! buttons and a circle pad drawn over the screens for a touch screen with
//! no gamepad, a phone's: where they go around the screens, or which ones
//! the player put where and how big, which of them the fingers hold, and
//! the overlay they are drawn in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zakuro_gpu::Overlay;

use crate::font::{rgba, Canvas, Font};
use crate::input::{A, B, BLOW, DOWN, FN, L1, L2, LEFT, R1, R2, RIGHT, SELECT, START, UP, X, Y};

/// the font's faces, the menu's list and its small one.
const BIG: usize = 0;
const SMALL: usize = 1;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Round(u16, &'static str),
    /// a small flat one, select, start and the menu's.
    Flat(u16, &'static str),
    Dpad,
    Stick,
    /// the New 3DS's C-stick, for its games.
    CStick,
    /// tilts the console the way it's pushed, for phones without a gyroscope.
    Tilt,
}

/// a part of a control: how far from its middle, and its radius, in units,
/// see [unit]. a flat one's goes by its name.
type Part = (Kind, f32, f32, f32);

/// the controls there are to place, by the names the player's file and the
/// list to add them from have.
const CONTROLS: [(&str, &[Part]); 17] = [
    ("Circle pad", &[(Kind::Stick, 0.0, 0.0, 1.7)]),
    ("D-pad", &[(Kind::Dpad, 0.0, 0.0, 1.45)]),
    ("C-stick", &[(Kind::CStick, 0.0, 0.0, 1.1)]),
    (FACE, &[(Kind::Round(A, "A"), 1.2, 0.0, 0.78), (Kind::Round(B, "B"), 0.0, 1.2, 0.78), (Kind::Round(X, "X"), 0.0, -1.2, 0.78), (Kind::Round(Y, "Y"), -1.2, 0.0, 0.78)]),
    ("A", &[(Kind::Round(A, "A"), 0.0, 0.0, 0.78)]),
    ("B", &[(Kind::Round(B, "B"), 0.0, 0.0, 0.78)]),
    ("X", &[(Kind::Round(X, "X"), 0.0, 0.0, 0.78)]),
    ("Y", &[(Kind::Round(Y, "Y"), 0.0, 0.0, 0.78)]),
    ("L", &[(Kind::Round(L1, "L"), 0.0, 0.0, 0.75)]),
    ("R", &[(Kind::Round(R1, "R"), 0.0, 0.0, 0.75)]),
    ("ZL", &[(Kind::Round(L2, "ZL"), 0.0, 0.0, 0.75)]),
    ("ZR", &[(Kind::Round(R2, "ZR"), 0.0, 0.0, 0.75)]),
    ("Start", &[(Kind::Flat(START, "Start"), 0.0, 0.0, 0.0)]),
    ("Select", &[(Kind::Flat(SELECT, "Select"), 0.0, 0.0, 0.0)]),
    ("Menu", &[(Kind::Flat(FN, "Menu"), 0.0, 0.0, 0.0)]),
    ("Tilt", &[(Kind::Tilt, 0.0, 0.0, 1.0)]),
    ("Blow", &[(Kind::Flat(BLOW, "Blow"), 0.0, 0.0, 0.0)]),
];

/// the four face buttons as one control.
const FACE: &str = "ABXY";

fn parts(name: &str) -> &'static [Part] {
    CONTROLS.iter().find(|(control, _)| *control == name).map_or(&[], |(_, parts)| parts)
}

/// what the controls are sized by, in a layout that size.
fn unit((width, height): (u32, u32)) -> f32 {
    width.min(height) as f32 * 0.075
}

/// a part where it is drawn.
#[derive(Clone, Copy)]
struct Control {
    kind: Kind,
    /// the placed control it is of.
    of: usize,
    at: [f32; 2],
    /// a flat one's half width, and its half height.
    radius: f32,
    tall: f32,
}

/// a control where the player put it: its middle across and down the layout
/// from 0 to 1, and how many times its size.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Placed {
    control: String,
    x: f32,
    y: f32,
    size: f32,
}

/// what a finger does from when it came down: holds the circle pad or the
/// d-pad wherever it goes, presses the buttons it slides over, or touches
/// the screens.
#[derive(Clone, Copy)]
enum Grip {
    Control(usize),
    Buttons,
    Free,
}

/// what the fingers hold: keys, the circle pad and the C-stick from -1 to 1
/// across and down, and the fingers on none of them, which touch the
/// screens.
pub struct Held {
    pub keys: HashSet<u16>,
    pub stick: Option<(f32, f32)>,
    pub c_stick: Option<(f32, f32)>,
    pub tilt: Option<(f32, f32)>,
    pub free: Vec<(f32, f32)>,
}

impl Held {
    fn of(&mut self, kind: Kind) -> &mut Option<(f32, f32)> {
        match kind {
            Kind::Stick => &mut self.stick,
            Kind::CStick => &mut self.c_stick,
            _ => &mut self.tilt,
        }
    }
}

/// the player's own controls, held upright and sideways, none where they go
/// around the screens by themselves.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Custom {
    upright: Option<Vec<Placed>>,
    sideways: Option<Vec<Placed>>,
    /// what 0.6.6 and before moved, by its names for them: middle and size.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    portrait: BTreeMap<String, [f32; 3]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    landscape: BTreeMap<String, [f32; 3]>,
}

/// the sizes a control can have.
const SIZES: std::ops::RangeInclusive<f32> = 0.5..=2.5;

struct Editing {
    picked: Option<usize>,
    /// the finger on the one picked, and what it does.
    drag: Option<(i32, Drag)>,
    /// the list of controls to add is up.
    adding: bool,
    /// the fingers down the frame before, none on the first frame, whose
    /// fingers were down already.
    down: Option<HashSet<i32>>,
    before: Custom,
}

#[derive(Clone, Copy)]
enum Drag {
    /// where the control's middle is from the finger.
    Move([f32; 2]),
    /// the size for each pixel the finger is from the middle.
    Size(f32),
}

/// a button of the editor, its middle and half width.
type Tool = (&'static str, [f32; 2], f32);

#[derive(Default)]
pub struct Controls {
    placed: Vec<Control>,
    /// the layout's size and the screens' areas they were placed around.
    around: Option<((u32, u32), [Option<[i32; 4]>; 2])>,
    /// the keys, circle pad and C-stick the overlay last drawn shows held.
    drawn: Option<(Vec<u16>, [Option<(i8, i8)>; 3], Arc<Overlay>)>,
    /// how solid they are drawn, in percent.
    solid: u32,
    grips: HashMap<i32, Grip>,
    custom: Custom,
    editing: Option<Editing>,
}

fn path() -> std::path::PathBuf {
    crate::settings::config_dir().join("touch.toml")
}

/// the control nearest a point, within its reach, of those which takes.
fn nearest(placed: &[Control], (x, y): (f32, f32), which: impl Fn(&Control) -> bool) -> Option<usize> {
    let reach = |control: &Control| control.radius * if matches!(control.kind, Kind::Stick | Kind::CStick | Kind::Tilt) { 1.6 } else { 1.3 };
    (0..placed.len())
        .filter(|&index| which(&placed[index]))
        .map(|index| ((x - placed[index].at[0]).hypot(y - placed[index].at[1]) / reach(&placed[index]), index))
        .filter(|(distance, _)| *distance < 1.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, index)| index)
}

/// where the screens end down the layout.
fn below(screens: [Option<[i32; 4]>; 2]) -> f32 {
    screens.iter().flatten().map(|area| (area[1] + area[3]) as f32).fold(0.0, f32::max)
}

/// the controls under the screens of a portrait window, else beside them,
/// out of their way where there is room.
fn usual(size: (u32, u32), screens: [Option<[i32; 4]>; 2]) -> Vec<Placed> {
    let (w, h, u) = (size.0 as f32, size.1 as f32, unit(size));
    let places = if h > w {
        let band = below(screens);
        let row = |fraction: f32| band + (h - band) * fraction;
        let top = band + 1.1 * u;
        [
            ("ZL", 1.3 * u, top, 1.0),
            ("L", 3.2 * u, top, 1.0),
            ("R", w - 3.2 * u, top, 1.0),
            ("ZR", w - 1.3 * u, top, 1.0),
            ("Menu", w / 2.0, top, 1.0),
            ("Circle pad", 2.6 * u, row(0.42), 1.0),
            ("D-pad", 2.6 * u, row(0.78), 1.0),
            ("C-stick", w - 2.7 * u, row(0.88), 1.0),
            ("Select", w / 2.0 - 1.3 * u, h - 0.9 * u, 1.0),
            ("Start", w / 2.0 + 1.3 * u, h - 0.9 * u, 1.0),
            (FACE, w - 2.7 * u, row(0.58), 1.0),
        ]
    } else {
        // the middle of the room left and right of the screens, or near
        // the edge over them when there is little
        let placed = || screens.iter().flatten();
        let (left, right) = (placed().map(|a| a[0] as f32).fold(w, f32::min), placed().map(|a| (a[0] + a[2]) as f32).fold(0.0, f32::max));
        let left = if left >= 5.0 * u { left / 2.0 } else { 2.5 * u };
        let right = if w - right >= 5.0 * u { (right + w) / 2.0 } else { w - 2.5 * u };
        [
            ("ZL", 1.3 * u, 1.0 * u, 1.0),
            ("L", 3.3 * u, 1.0 * u, 1.0),
            ("R", w - 3.3 * u, 1.0 * u, 1.0),
            ("ZR", w - 1.3 * u, 1.0 * u, 1.0),
            ("Menu", left, h - 0.75 * u, 1.0),
            ("Circle pad", left, 0.40 * h, 0.94),
            ("D-pad", left, 0.74 * h, 0.965),
            ("C-stick", right, 0.78 * h, 0.865),
            ("Select", right - 1.2 * u, h - 0.75 * u, 1.0),
            ("Start", right + 1.2 * u, h - 0.75 * u, 1.0),
            (FACE, right, 0.48 * h, 1.0),
        ]
    };
    places.into_iter().map(|(control, x, y, size)| Placed { control: control.to_owned(), x: x / w, y: y / h, size }).collect()
}

impl Controls {
    /// the controls, as the player last edited them.
    pub fn load() -> Controls {
        Controls { custom: crate::settings::load(&path()), ..Default::default() }
    }

    /// the controls of a layout that size: the player's own, or the usual
    /// ones with what an older version moved.
    fn list(&self, size: (u32, u32), screens: [Option<[i32; 4]>; 2]) -> Vec<Placed> {
        let (own, moved) = if size.1 > size.0 { (&self.custom.upright, &self.custom.portrait) } else { (&self.custom.sideways, &self.custom.landscape) };
        own.clone().unwrap_or_else(|| {
            let mut list = usual(size, screens);
            for placed in &mut list {
                let before = match placed.control.as_str() {
                    "Circle pad" => "Stick",
                    "D-pad" => "Dpad",
                    FACE => "Face",
                    "ZL" => "L2",
                    "ZR" => "R2",
                    name => name,
                };
                if let Some(&[x, y, scale]) = moved.get(before) {
                    (placed.x, placed.y, placed.size) = (x, y, placed.size * scale);
                }
            }
            list
        })
    }

    /// the same as the player's own, to change.
    fn own(&mut self, size: (u32, u32), screens: [Option<[i32; 4]>; 2]) -> &mut Vec<Placed> {
        let list = self.list(size, screens);
        self.around = None;
        let (own, moved) = if size.1 > size.0 { (&mut self.custom.upright, &mut self.custom.portrait) } else { (&mut self.custom.sideways, &mut self.custom.landscape) };
        moved.clear();
        own.get_or_insert(list)
    }

    /// puts each part of the controls where it is drawn.
    fn place(&mut self, font: &Font, size: (u32, u32), screens: [Option<[i32; 4]>; 2]) {
        if self.around == Some((size, screens)) {
            return;
        }
        (self.around, self.drawn) = (Some((size, screens)), None);
        // the fingers take hold anew, other controls may be there
        self.grips.clear();
        let (w, h, u) = (size.0 as f32, size.1 as f32, unit(size));
        let list = self.list(size, screens);
        self.placed = list
            .iter()
            .enumerate()
            .flat_map(|(of, placed)| {
                let scale = placed.size.clamp(*SIZES.start(), *SIZES.end()) * u;
                parts(&placed.control).iter().map(move |&(kind, dx, dy, radius)| {
                    let (radius, tall) = match kind {
                        Kind::Flat(_, name) => (((font.faces[SMALL].width(name) / 2.0 / u + 0.3).max(0.8)) * scale, 0.42 * scale),
                        _ => (radius * scale, radius * scale),
                    };
                    Control { kind, of, at: [placed.x * w + dx * scale, placed.y * h + dy * scale], radius, tall }
                })
            })
            .collect();
    }

    /// what fingers at these places in the layout hold, by their ids: each
    /// keeps to what it came down on.
    pub fn hold(&mut self, font: &Font, size: (u32, u32), screens: [Option<[i32; 4]>; 2], fingers: &[(i32, f32, f32)]) -> Held {
        self.place(font, size, screens);
        self.grips.retain(|id, _| fingers.iter().any(|finger| finger.0 == *id));
        let mut held = Held { keys: HashSet::new(), stick: None, c_stick: None, tilt: None, free: Vec::new() };
        let button = |control: &Control| matches!(control.kind, Kind::Round(..) | Kind::Flat(..));
        for &(id, x, y) in fingers {
            let grip = *self.grips.entry(id).or_insert_with(|| match nearest(&self.placed, (x, y), |_| true) {
                Some(index) if !button(&self.placed[index]) => Grip::Control(index),
                Some(_) => Grip::Buttons,
                None => Grip::Free,
            });
            let index = match grip {
                Grip::Free => {
                    held.free.push((x, y));
                    continue;
                }
                Grip::Buttons => match nearest(&self.placed, (x, y), button) {
                    Some(index) => index,
                    None => continue,
                },
                Grip::Control(index) => index,
            };
            let control = self.placed[index];
            let (dx, dy) = (x - control.at[0], y - control.at[1]);
            match control.kind {
                Kind::Round(key, _) | Kind::Flat(key, _) => {
                    held.keys.insert(key);
                }
                Kind::Dpad => {
                    // eight ways, the diagonals between
                    let distance = dx.hypot(dy);
                    if distance > control.radius * 0.15 {
                        if dx.abs() > distance * 0.38 {
                            held.keys.insert(if dx < 0.0 { LEFT } else { RIGHT });
                        }
                        if dy.abs() > distance * 0.38 {
                            held.keys.insert(if dy < 0.0 { UP } else { DOWN });
                        }
                    }
                }
                Kind::Stick | Kind::CStick | Kind::Tilt => {
                    let (across, down) = (dx / control.radius, dy / control.radius);
                    let length = across.hypot(down).max(1.0);
                    *held.of(control.kind) = Some((across / length, down / length));
                }
            }
        }
        held
    }

    /// how solid the controls are drawn from now on, in percent.
    pub fn solid(&mut self, percent: u32) {
        if std::mem::replace(&mut self.solid, percent) != percent {
            self.drawn = None;
        }
    }

    /// the controls drawn over the whole layout, the ones held lit, the
    /// same overlay again while nothing changed.
    pub fn overlay(&mut self, font: &Font, held: &Held) -> Arc<Overlay> {
        let mut keys: Vec<u16> = held.keys.iter().copied().collect();
        keys.sort_unstable();
        let stick = [held.stick, held.c_stick, held.tilt].map(|at| at.map(|(x, y)| ((x * 8.0) as i8, (y * 8.0) as i8)));
        if let Some((drawn_keys, drawn_stick, overlay)) = &self.drawn {
            if *drawn_keys == keys && *drawn_stick == stick {
                return overlay.clone();
            }
        }
        let mut canvas = Canvas::new(font, self.size());
        self.draw(&mut canvas, |control| match control.kind {
            Kind::Round(key, _) | Kind::Flat(key, _) => held.keys.contains(&key),
            Kind::Dpad => false,
            Kind::Stick => held.stick.is_some(),
            Kind::CStick => held.c_stick.is_some(),
            Kind::Tilt => held.tilt.is_some(),
        }, held);
        let overlay = finish(canvas);
        self.drawn = Some((keys, stick, overlay.clone()));
        overlay
    }

    fn size(&self) -> (u32, u32) {
        self.around.map_or((640, 480), |(size, _)| size)
    }

    fn draw(&self, canvas: &mut Canvas, lit: impl Fn(&Control) -> bool, held: &Held) {
        let shade = |on| shade(on, self.solid);
        let label = |canvas: &mut Canvas, face, name: &str, at| label(canvas, face, name, at, if self.solid >= DARK_LABELS { [24; 3] } else { [255; 3] });
        for control in &self.placed {
            let ([x, y], r) = (control.at, control.radius);
            let on = lit(control);
            match control.kind {
                Kind::Round(_, name) => {
                    canvas.disc([x, y], r, shade(on));
                    label(canvas, BIG, name, [x, y]);
                }
                Kind::Flat(_, name) => {
                    canvas.fill([x - r, y - control.tall, x + r, y + control.tall], shade(on));
                    label(canvas, SMALL, name, [x, y]);
                }
                Kind::Dpad => {
                    let arm = r * 0.36;
                    for (key, area) in [
                        (LEFT, [x - r, y - arm, x - arm, y + arm]),
                        (RIGHT, [x + arm, y - arm, x + r, y + arm]),
                        (UP, [x - arm, y - r, x + arm, y - arm]),
                        (DOWN, [x - arm, y + arm, x + arm, y + r]),
                    ] {
                        canvas.fill(area, shade(on || held.keys.contains(&key)));
                    }
                    canvas.fill([x - arm, y - arm, x + arm, y + arm], shade(on));
                }
                Kind::Stick | Kind::CStick | Kind::Tilt => {
                    canvas.disc([x, y], r, rgba([255, 255, 255], alpha(35, self.solid)));
                    let (across, down) = match control.kind {
                        Kind::Stick => held.stick,
                        Kind::CStick => held.c_stick,
                        _ => held.tilt,
                    }
                    .unwrap_or_default();
                    let knob = [x + across * r * 0.55, y + down * r * 0.55];
                    canvas.disc(knob, r * 0.5, shade(on));
                    match control.kind {
                        Kind::CStick => label(canvas, SMALL, "C", knob),
                        Kind::Tilt => label(canvas, SMALL, "Tilt", knob),
                        _ => {}
                    }
                }
            }
        }
    }

    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }

    pub fn start_editing(&mut self) {
        self.editing = Some(Editing { picked: None, drag: None, adding: false, down: None, before: self.custom.clone() });
    }

    /// the area a placed control's parts are in.
    fn bounds(&self, of: usize) -> [f32; 4] {
        self.placed.iter().filter(|control| control.of == of).fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[l, t, r, b], c| {
            [l.min(c.at[0] - c.radius), t.min(c.at[1] - c.tall), r.max(c.at[0] + c.radius), b.max(c.at[1] + c.tall)]
        })
    }

    /// the corner of the picked control a finger sizes it by, the one
    /// nearest the layout's middle.
    fn corner(&self, of: usize) -> [f32; 2] {
        let ((w, h), [left, top, right, bottom]) = (self.size(), self.bounds(of));
        [if left + right < w as f32 { right } else { left }, if top + bottom < h as f32 { bottom } else { top }]
    }

    /// the editor's buttons in rows over the middle of the screens, or
    /// above or below that where no control is under them.
    fn tools(&self, font: &Font) -> Vec<Tool> {
        let Some(editing) = self.editing.as_ref().filter(|editing| editing.drag.is_none()) else { return Vec::new() };
        let face = editing.picked.is_some_and(|picked| self.placed.iter().filter(|control| control.of == picked).count() > 1);
        let names: Vec<&'static str> = match editing.picked {
            _ if editing.adding => CONTROLS.iter().map(|(name, _)| *name).chain(["Back"]).collect(),
            Some(_) if face => vec!["Split", "Remove", "Done"],
            Some(_) => vec!["Remove", "Done"],
            None => vec!["Add", "Smaller", "Bigger", "Reset", "Cancel", "Done"],
        };
        let (size, screens) = self.around.unwrap_or(((640, 480), [None, None]));
        let (w, h, u) = (size.0 as f32, size.1 as f32, unit(size));
        let mut rows: Vec<(f32, Vec<Tool>)> = vec![(0.0, Vec::new())];
        for name in names {
            let wide = font.faces[BIG].width(name) + 1.2 * u;
            if rows.last().is_some_and(|(used, row)| !row.is_empty() && used + wide > w * 0.9) {
                rows.push((0.0, Vec::new()));
            }
            let (used, row) = rows.last_mut().expect("a row");
            row.push((name, [*used + wide / 2.0, 0.0], wide / 2.0));
            *used += wide + 0.4 * u;
        }
        let half = rows.len() as f32 * 0.8 * u;
        let wide = rows.iter().map(|(used, _)| *used).fold(0.0, f32::max) / 2.0;
        let middle = if h > w { below(screens) / 2.0 } else { h / 2.0 };
        let clear = |y: &f32| {
            !self.placed.iter().any(|control| (control.at[0] - w / 2.0).abs() < wide && (control.at[1] - y).abs() < half + 0.3 * u)
        };
        let y = [middle, h * 0.3, h * 0.7, h * 0.15, h * 0.85].into_iter().filter(|_| !editing.adding).find(clear).unwrap_or(middle);
        rows.iter()
            .enumerate()
            .flat_map(|(index, (used, row))| {
                let (left, y) = ((w - used + 0.4 * u) / 2.0, y - half + (index as f32 * 1.6 + 0.8) * u);
                row.iter().map(move |&(name, [x, _], half)| (name, [left + x, y], half))
            })
            .collect()
    }

    /// a frame of editing with these fingers: one coming down on a control
    /// picks and drags it, on the corner of the one picked sizes it, on a
    /// tool uses it. True once Done or Cancel, or when done anyway.
    pub fn edit(&mut self, font: &Font, size: (u32, u32), screens: [Option<[i32; 4]>; 2], fingers: &[(i32, f32, f32)], mut done: bool) -> bool {
        let turned = self.around.is_some_and(|((w, h), _)| (h > w) != (size.1 > size.0));
        self.place(font, size, screens);
        let tools = self.tools(font);
        let Some(mut editing) = self.editing.take() else { return true };
        if turned {
            // the other way up has controls of its own
            (editing.picked, editing.drag) = (None, None);
        }
        let (w, h, u) = (size.0 as f32, size.1 as f32, unit(size));
        let down = editing.down.replace(fingers.iter().map(|finger| finger.0).collect());
        let fresh = |id: &i32| down.as_ref().is_some_and(|down| !down.contains(id));
        if let Some(&(id, x, y)) = fingers.iter().find(|finger| fresh(&finger.0)).filter(|_| editing.drag.is_none()) {
            let middle = |list: &[Placed], of: usize| [list[of].x * w, list[of].y * h];
            let tool = tools.iter().find(|(_, [tx, ty], half)| (x - tx).abs() < *half && (y - ty).abs() < 0.8 * u).map(|tool| tool.0);
            let corner = editing.picked.filter(|_| !editing.adding).filter(|&of| {
                let [cx, cy] = self.corner(of);
                (x - cx).hypot(y - cy) < 0.7 * u
            });
            match tool {
                _ if corner.is_some() => {
                    let of = corner.unwrap_or_default();
                    let list = self.list(size, screens);
                    let [mx, my] = middle(&list, of);
                    editing.drag = Some((id, Drag::Size(list[of].size / (x - mx).hypot(y - my).max(1.0))));
                }
                Some("Add") => editing.adding = true,
                Some("Back") => editing.adding = false,
                Some(name) if editing.adding => {
                    // in the open, picked to be dragged where it goes
                    let y = if h > w { (below(screens) + h) / 2.0 / h } else { 0.75 };
                    let list = self.own(size, screens);
                    list.push(Placed { control: name.to_owned(), x: 0.5, y, size: 1.0 });
                    (editing.picked, editing.adding) = (Some(list.len() - 1), false);
                }
                Some("Remove") => {
                    if let Some(of) = editing.picked.take() {
                        self.own(size, screens).remove(of);
                    }
                }
                Some("Split") => {
                    if let Some(of) = editing.picked.take() {
                        let apart: Vec<[f32; 2]> = self.placed.iter().filter(|control| control.of == of).map(|control| control.at).collect();
                        let list = self.own(size, screens);
                        let whole = list.remove(of);
                        let names = parts(&whole.control).iter().filter_map(|part| if let Kind::Round(_, name) = part.0 { Some(name) } else { None });
                        list.extend(names.zip(apart).map(|(name, [x, y])| Placed { control: name.to_owned(), x: x / w, y: y / h, size: whole.size }));
                    }
                }
                Some(name @ ("Smaller" | "Bigger")) => {
                    let by = if name == "Smaller" { 1.0 / 1.15 } else { 1.15 };
                    for placed in self.own(size, screens) {
                        placed.size = (placed.size * by).clamp(*SIZES.start(), *SIZES.end());
                    }
                }
                Some("Reset") => {
                    if h > w {
                        (self.custom.upright, self.custom.portrait) = Default::default();
                    } else {
                        (self.custom.sideways, self.custom.landscape) = Default::default();
                    }
                    self.around = None;
                }
                Some("Cancel") => {
                    self.custom = editing.before;
                    (self.around, self.drawn) = (None, None);
                    return true;
                }
                Some(_) => done = true,
                None if editing.adding => {}
                None => {
                    let inside = editing.picked.filter(|&of| {
                        let [left, top, right, bottom] = self.bounds(of);
                        (left..right).contains(&x) && (top..bottom).contains(&y)
                    });
                    editing.picked = nearest(&self.placed, (x, y), |_| true).map(|index| self.placed[index].of).or(inside);
                    editing.drag = editing.picked.map(|of| {
                        let [mx, my] = middle(&self.list(size, screens), of);
                        (id, Drag::Move([mx - x, my - y]))
                    });
                }
            }
        }
        if let (Some((id, drag)), Some(of)) = (editing.drag, editing.picked) {
            match fingers.iter().find(|finger| finger.0 == id) {
                Some(&(_, x, y)) => {
                    let placed = &mut self.own(size, screens)[of];
                    match drag {
                        Drag::Move([dx, dy]) => (placed.x, placed.y) = (((x + dx) / w).clamp(0.0, 1.0), ((y + dy) / h).clamp(0.0, 1.0)),
                        Drag::Size(each) => placed.size = ((x - placed.x * w).hypot(y - placed.y * h) * each).clamp(*SIZES.start(), *SIZES.end()),
                    }
                }
                None => editing.drag = None,
            }
        }
        self.place(font, size, screens);
        if done {
            crate::settings::save(&path(), &self.custom);
            self.drawn = None;
        } else {
            self.editing = Some(editing);
        }
        done
    }

    /// the controls as they are edited, the one picked lit and framed, the
    /// tools and a word on what to do over the screens, darkened.
    pub fn edit_overlay(&self, font: &Font) -> Arc<Overlay> {
        let (w, h) = self.size();
        let u = unit((w, h));
        let mut canvas = Canvas::new(font, (w, h));
        canvas.fill([0.0, 0.0, w as f32, h as f32], rgba([0, 0, 0], 120));
        let (picked, adding, dragging) = self.editing.as_ref().map_or((None, false, false), |editing| (editing.picked, editing.adding, editing.drag.is_some()));
        if !adding {
            let held = Held { keys: HashSet::new(), stick: None, c_stick: None, tilt: None, free: Vec::new() };
            self.draw(&mut canvas, |control| Some(control.of) == picked, &held);
            if let Some(of) = picked {
                canvas.outline(self.bounds(of), (u * 0.06).max(1.0), rgba([255, 255, 255], 200));
                canvas.disc(self.corner(of), 0.32 * u, rgba(TOOL, 255));
            }
        }
        let tools = self.tools(font);
        for &(name, [x, y], half) in &tools {
            canvas.fill([x - half, y - 0.6 * u, x + half, y + 0.6 * u], rgba(TOOL, 230));
            label(&mut canvas, BIG, name, [x, y], [255; 3]);
        }
        let hint = match picked {
            _ if adding => "Add a control",
            Some(_) => "Drag to move. Drag the corner to resize.",
            None => "Tap a control to edit it.",
        };
        if let Some((_, [_, y], _)) = tools.first().filter(|_| !dragging) {
            label(&mut canvas, SMALL, hint, [w as f32 / 2.0, y - 1.2 * u], [255; 3]);
        }
        finish(canvas)
    }
}

/// the editor's blue.
const TOOL: [u8; 3] = [47, 111, 224];

/// white letters are lost on buttons this solid.
const DARK_LABELS: u32 = 40;

/// an alpha as it is at the usual 20 percent, at the one set.
fn alpha(usual: u32, solid: u32) -> u8 {
    (usual * solid.max(10) / 20).min(255) as u8
}

/// a button, lit while it is held: whiter, or gray where white is what the
/// others are.
fn shade(on: bool, solid: u32) -> [u8; 4] {
    match on {
        false => rgba([255; 3], alpha(50, solid)),
        true if solid > DARK_LABELS => rgba([140; 3], alpha(50, solid)),
        true => rgba([255; 3], alpha(130, solid)),
    }
}

/// text centred on a point.
fn label(canvas: &mut Canvas, face: usize, name: &str, [x, y]: [f32; 2], color: [u8; 3]) {
    let width = canvas.measure(face, name);
    let top = y - canvas.ascent(face) * 0.6;
    canvas.text(face, name, x - width / 2.0, top, rgba(color, 220), false);
}

fn finish(canvas: Canvas) -> Arc<Overlay> {
    let mut overlay = canvas.finish();
    overlay.whole = true;
    Arc::new(overlay)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a phone held upright, the top screen over the bottom one.
    const UPRIGHT: ((u32, u32), [Option<[i32; 4]>; 2]) = ((1080, 2340), [Some([0, 0, 1080, 648]), Some([135, 648, 810, 607])]);

    /// a finger down at one place and up at another.
    fn slide(controls: &mut Controls, font: &Font, from: [f32; 2], to: [f32; 2]) -> bool {
        let (size, screens) = UPRIGHT;
        let done = [[(1, from[0], from[1])].as_slice(), &[(1, to[0], to[1])], &[]].map(|fingers| controls.edit(font, size, screens, fingers, false));
        done.contains(&true)
    }

    fn tap(controls: &mut Controls, font: &Font, tool: &str) -> bool {
        let at = controls.tools(font).into_iter().find(|(name, ..)| *name == tool).unwrap_or_else(|| panic!("no {tool}")).1;
        slide(controls, font, at, at)
    }

    /// controls added, moved, sized, split and removed one by one, the
    /// layout the other way up left alone, and all of it back on Cancel
    #[test]
    fn the_usual_opacity_is_the_look_there_always_was() {
        let usual = crate::settings::Settings::default().touch_solid;
        assert_eq!([shade(false, usual), shade(true, usual)], [rgba([255; 3], 50), rgba([255; 3], 130)]);
        assert_eq!(alpha(35, usual), 35);
        assert!(usual < DARK_LABELS);
        for solid in [10, 20, 40, 60, 80, 100] {
            assert_ne!(shade(false, solid), shade(true, solid));
        }
    }

    #[test]
    fn the_player_adds_moves_sizes_and_removes_controls() {
        let font = Font::load();
        let mut controls = Controls::default();
        let (size, screens) = UPRIGHT;
        controls.start_editing();
        controls.edit(&font, size, screens, &[], false);
        let usual = controls.list(size, screens);
        let names = |controls: &Controls| controls.list(size, screens).iter().map(|placed| placed.control.clone()).collect::<Vec<_>>();

        tap(&mut controls, &font, "Add");
        tap(&mut controls, &font, "Tilt");
        assert_eq!(names(&controls).len(), usual.len() + 1);
        let tilt = usual.len();
        let middle = |controls: &Controls, of: usize| { let p = &controls.list(size, screens)[of]; [p.x * 1080.0, p.y * 2340.0] };
        let from = middle(&controls, tilt);
        slide(&mut controls, &font, from, [300.0, 1400.0]);
        let at = middle(&controls, tilt);
        assert!((at[0] - 300.0).hypot(at[1] - 1400.0) < 1.0, "{at:?}");
        // the corner pulled twice as far out doubles it
        let corner = controls.corner(tilt);
        slide(&mut controls, &font, corner, [2.0 * corner[0] - at[0], 2.0 * corner[1] - at[1]]);
        assert!((controls.list(size, screens)[tilt].size - 2.0).abs() < 0.01);
        tap(&mut controls, &font, "Remove");
        assert_eq!(names(&controls), usual.iter().map(|placed| placed.control.clone()).collect::<Vec<_>>());

        // the face buttons picked by one of them, then each on its own
        let face = controls.placed.iter().find(|control| control.kind == Kind::Round(Y, "Y")).unwrap().at;
        slide(&mut controls, &font, face, face);
        tap(&mut controls, &font, "Split");
        assert_eq!(names(&controls)[10..], ["A", "B", "X", "Y"]);
        let split = controls.placed.iter().find(|control| control.kind == Kind::Round(Y, "Y")).unwrap().at;
        assert!((split[0] - face[0]).hypot(split[1] - face[1]) < 0.1, "{split:?} {face:?}");
        slide(&mut controls, &font, split, split);
        tap(&mut controls, &font, "Remove");
        assert_eq!(names(&controls)[10..], ["A", "B", "X"]);
        assert!(controls.custom.sideways.is_none());
        let held = controls.hold(&font, size, screens, &[(1, split[0], split[1])]);
        assert!(!held.keys.contains(&Y));

        // nothing picked any more: Cancel is there
        assert!(tap(&mut controls, &font, "Cancel"));
        assert!(!controls.editing() && controls.custom.upright.is_none());
        assert_eq!(controls.list(size, screens), usual);
    }

    /// a layout with every control removed, one from a newer version's
    /// list, and what 0.6.6 kept
    #[test]
    fn files_keep_what_the_player_placed() {
        let (size, screens) = UPRIGHT;
        let old: Custom = toml::from_str("[portrait]\nFace = [0.25, 0.75, 1.5]\nStick = [0.5, 0.5, 1.0]\n[landscape]\n").unwrap();
        let mut controls = Controls { custom: old, ..Default::default() };
        let list = controls.list(size, screens);
        assert_eq!(list[10], Placed { control: "ABXY".into(), x: 0.25, y: 0.75, size: 1.5 });
        assert_eq!((list[5].control.as_str(), list[5].x), ("Circle pad", 0.5));
        controls.own(size, screens);
        controls.custom.sideways = Some(Vec::new());
        let again: Custom = toml::from_str(&toml::to_string(&controls.custom).unwrap()).unwrap();
        assert_eq!((again.upright, again.sideways), (Some(list), Some(Vec::new())));
        assert!(again.portrait.is_empty());
        let newer: Custom = toml::from_str("[[upright]]\ncontrol = \"Home\"\nx = 0.5\ny = 0.5\nsize = 1.0\n").unwrap();
        let mut controls = Controls { custom: newer, ..Default::default() };
        controls.place(&Font::load(), size, screens);
        assert!(controls.placed.is_empty());
    }

    /// a phone held upright: a finger on each stick keeps it however far it
    /// slides off, the C-stick as the circle pad, both pushed all the way
    /// that way, while a third finger holds A
    #[test]
    fn both_sticks_keep_their_fingers_off_them() {
        let font = Font::load();
        let (size, screens) = UPRIGHT;
        let mut controls = Controls::default();
        controls.own(size, screens).push(Placed { control: "Tilt".into(), x: 0.5, y: 0.8, size: 1.0 });
        controls.place(&font, size, screens);
        let where_is = |kind: Kind| controls.placed.iter().find(|control| control.kind == kind).unwrap().at;
        let (stick, c_stick, a, tilt) = (where_is(Kind::Stick), where_is(Kind::CStick), where_is(Kind::Round(A, "A")), where_is(Kind::Tilt));
        let held = controls.hold(&font, size, screens, &[(1, stick[0], stick[1]), (2, c_stick[0], c_stick[1]), (3, a[0], a[1])]);
        assert_eq!((held.stick, held.c_stick), (Some((0.0, 0.0)), Some((0.0, 0.0))));
        assert!(held.keys.contains(&A));
        let held = controls.hold(&font, size, screens, &[(1, stick[0] - 900.0, stick[1]), (2, c_stick[0], c_stick[1] - 1500.0), (3, a[0], a[1])]);
        let near = |at: Option<(f32, f32)>, want: (f32, f32)| at.is_some_and(|(x, y)| (x - want.0).abs() < 1e-5 && (y - want.1).abs() < 1e-5);
        assert!(near(held.stick, (-1.0, 0.0)), "{:?}", held.stick);
        assert!(near(held.c_stick, (0.0, -1.0)), "{:?}", held.c_stick);
        assert!(held.keys.contains(&A) && held.free.is_empty());
        // the C-stick's finger lifted, the circle pad's still held
        let held = controls.hold(&font, size, screens, &[(1, stick[0] - 900.0, stick[1])]);
        assert!(held.c_stick.is_none() && near(held.stick, (-1.0, 0.0)));
        // the Tilt pad, pushed right, tilts and holds nothing else
        controls.hold(&font, size, screens, &[(4, tilt[0], tilt[1])]);
        let held = controls.hold(&font, size, screens, &[(4, tilt[0] + 500.0, tilt[1])]);
        assert!(near(held.tilt, (1.0, 0.0)) && held.stick.is_none() && held.keys.is_empty(), "{:?}", held.tilt);
    }
}
