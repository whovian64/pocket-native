//! where the screens go, left, top, width and height, in the size the GPU
//! lays them out in: 640x480 on the R36S, the panel's shape on others.

use std::collections::HashSet;
use std::sync::Arc;

use crate::font::{rgba, Canvas, Font};
use crate::input;
use crate::settings::{Aspect, Corner, Layout, Screens, Settings, Spot, Stretch, Widescreen};
use zakuro_gpu::Look;

/// whether a gamepad has been used, which hides the touch controls.
pub static PAD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const TOP: [f32; 2] = [400.0, 240.0];
const BOTTOM: [f32; 2] = [320.0, 240.0];

/// which screens fill their own display when each has one, the aspect's
/// Stretch counting as both, as it fills the one panel otherwise.
fn stretch(settings: &crate::settings::Settings) -> Stretch {
    if settings.aspect == Aspect::Stretch { Stretch::Both } else { settings.stretched }
}

/// where the two screens go, and how solid and whether again.
type Places = ([Option<[i32; 4]>; 2], Look);

/// the areas for the screens as the settings have them, or with a second
/// window to show one by itself, the other filling the panel and the one
/// there the whole of its own size, which the second window fills.
pub fn shown(settings: &crate::settings::Settings) -> [Option<[i32; 4]>; 2] {
    let (shown, look) = places(settings, zakuro_gpu::layout_size());
    // once, the panel's thread reads it at any time
    zakuro_gpu::set_look(look);
    zakuro_gpu::set_wide(match shown[0] {
        Some([_, _, width, height]) if widescreen(settings) && width * 3 > height * 5 => ((5 * height) as f32 / (3 * width) as f32, 1.0),
        Some([_, _, width, height]) if widescreen(settings) && width * 3 < height * 5 && settings.aspect != Aspect::Crop => (1.0, (3 * width) as f32 / (5 * height) as f32),
        _ => (1.0, 1.0),
    });
    shown
}

/// a 2D game, which Auto leaves at 5:3.
static FLAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_flat(flat: bool) {
    FLAT.store(flat, std::sync::atomic::Ordering::Relaxed);
}

/// widescreen as the game started with it, which its programs were made
/// for, and since then only turned off. Auto has it on a panel wider than
/// 5:3, once there is one, for a game not 2D.
fn widescreen(settings: &Settings) -> bool {
    static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let (width, height) = zakuro_gpu::layout_size();
    let on = match settings.widescreen {
        Widescreen::Auto if !zakuro_gpu::laid_out() => return false,
        Widescreen::Auto => width * 3 > height * 5 && !FLAT.load(std::sync::atomic::Ordering::Relaxed),
        Widescreen::On => true,
        Widescreen::Off => false,
    };
    *STARTED.get_or_init(|| on) && on
}

/// the aspect with widescreen where it would keep the 3DS's: 16:9, or 4:3
/// on a display that shape, as the R36S's and each of the RG DS's.
fn aspect(settings: &Settings) -> Aspect {
    let (width, height) = zakuro_gpu::layout_size();
    let height = if zakuro_gpu::stacked() { height / 2 } else { height };
    match settings.aspect {
        Aspect::Original | Aspect::Integer if widescreen(settings) && width >= height && width * 3 < height * 5 => Aspect::FourThree,
        Aspect::Original | Aspect::Integer if widescreen(settings) => Aspect::SixteenNine,
        aspect => aspect,
    }
}

fn places(settings: &crate::settings::Settings, size: (u32, u32)) -> Places {
    // the second window's screens keep the 3DS's shapes
    zakuro_gpu::set_top_crop(if zakuro_gpu::second_window() && !zakuro_gpu::stacked() { 0.0 } else { settings.aspect.crop() });
    if zakuro_gpu::stacked() {
        return (stacked(settings, size), Look::default());
    }
    if !zakuro_gpu::second_window() {
        // a portrait window with the touch controls under the screens keeps
        // them to its top part, until a gamepad hides the controls
        let portrait = settings.touch_controls && !PAD_USED.load(std::sync::atomic::Ordering::Relaxed) && size.1 > size.0;
        return on_one(settings, size, portrait);
    }
    zakuro_gpu::set_second_shows_top(settings.screens.swapped);
    let (width, height) = (size.0 as f32, size.1 as f32);
    let (here, there) = if settings.screens.swapped { (BOTTOM, TOP) } else { (TOP, BOTTOM) };
    let scale = (width / here[0]).min(height / here[1]);
    let (a, b) = ((here[0] * scale).round() as i32, (here[1] * scale).round() as i32);
    // the screen on the panel is the top one unless they are swapped, and
    // the second window stretches the other as the settings say
    let filled = if stretch(settings).stretches(!settings.screens.swapped) {
        Some([0, 0, size.0 as i32, size.1 as i32])
    } else {
        Some([(size.0 as i32 - a) / 2, (size.1 as i32 - b) / 2, a, b])
    };
    zakuro_gpu::set_second_stretched(stretch(settings).stretches(settings.screens.swapped));
    let alone = Some([0, 0, there[0] as i32, there[1] as i32]);
    (if settings.screens.swapped { [alone, filled] } else { [filled, alone] }, Look::default())
}

/// both screens on the one panel, at its top with the touch controls under
/// them.
fn on_one(settings: &Settings, size: (u32, u32), controls: bool) -> Places {
    let room = if controls { (size.0, size.1 * 11 / 20) } else { size };
    let (mut shown, mut look) = match settings.screens.layout {
        Layout::Overlay => overlaid(settings, room),
        Layout::Hybrid => hybrid(settings, room),
        Layout::Custom => {
            let spots = spots(settings, size);
            return placed(&if settings.screens.swapped { traded(spots, size) } else { spots }, size);
        }
        layout => (areas(layout, settings.screens.swapped, aspect(settings), room), Look::default()),
    };
    if controls {
        let top = shown.iter().flatten().map(|area| area[1]).min().unwrap_or(0);
        shown.iter_mut().chain(&mut look.again).flatten().for_each(|area| area[1] -= top);
    }
    (shown, look)
}

/// the areas while the keyboard is up over the bottom screen: as shown when
/// that screen has a display of its own or the panel's pixels for the
/// keyboard's 640 across, else by itself.
pub fn typing(settings: &crate::settings::Settings) -> [Option<[i32; 4]>; 2] {
    let shown = shown(settings);
    if zakuro_gpu::second_window() || zakuro_gpu::stacked() || shown[1].is_some_and(|area| area[2] as f32 * zakuro_gpu::layout_scale() >= 600.0) {
        return shown;
    }
    zakuro_gpu::set_look(Look::default());
    areas(Layout::TopOnly, true, aspect(settings), zakuro_gpu::layout_size())
}

/// both panels of a dual-screen handheld as one window, stacked: a screen
/// on each half, the top one above unless swapped, each in the shape the
/// aspect ratio gives it, or stretched over its half as the settings say.
fn stacked(settings: &crate::settings::Settings, (width, height): (u32, u32)) -> [Option<[i32; 4]>; 2] {
    let (width, half) = (width as i32, height as i32 / 2);
    let aspect = aspect(settings);
    // a whole number of the panel's pixels to each of the screen's
    let pixels = zakuro_gpu::layout_scale();
    let place = |screen: [f32; 2], top: bool, stretched: bool| {
        let y = if top { 0 } else { half };
        if stretched || aspect == Aspect::Stretch {
            return Some([0, y, width, half]);
        }
        let scale = match ((width as f32 / screen[0]).min(half as f32 / screen[1]) * pixels).floor() {
            whole if aspect == Aspect::Integer && whole >= 1.0 => whole / pixels,
            _ => (width as f32 / screen[0]).min(half as f32 / screen[1]),
        };
        let (a, b) = ((screen[0] * scale).round() as i32, (screen[1] * scale).round() as i32);
        Some([(width - a) / 2, y + (half - b) / 2, a, b])
    };
    // the 3DS's top screen, then its bottom one
    let top_above = !settings.screens.swapped;
    let top = [TOP[1] * aspect.ratio(), TOP[1]];
    [place(top, top_above, stretch(settings).stretches(true)), place(BOTTOM, !top_above, stretch(settings).stretches(false))]
}

pub fn areas(layout: Layout, swapped: bool, aspect: Aspect, (width, height): (u32, u32)) -> [Option<[i32; 4]>; 2] {
    let (width, height) = (width as i32, height as i32);
    let top = [TOP[1] * aspect.ratio(), TOP[1]];
    let (first, second) = if swapped { (BOTTOM, top) } else { (top, BOTTOM) };
    // a whole number of the panel's pixels to each of the screen's
    let pixels = zakuro_gpu::layout_scale();
    let snap = |scale: f32| match (scale * pixels).floor() {
        whole if aspect == Aspect::Integer && whole >= 1.0 => whole / pixels,
        _ => scale,
    };
    let size = |screen: [f32; 2], scale: f32| [(screen[0] * snap(scale)).round() as i32, (screen[1] * snap(scale)).round() as i32];
    // as big as fits across and down
    let fit = |across: f32, down: f32| (width as f32 / across).min(height as f32 / down);
    let [first, second] = match layout {
        // the first screen 1.3 times over, the second 0.7 times under it,
        // or both as they are
        Layout::BigTop | Layout::Original => {
            let (big, small) = if layout == Layout::BigTop { (1.3, 0.7) } else { (1.0, 1.0) };
            let (across, down) = ((first[0] * big).max(second[0] * small), 240.0 * (big + small));
            let scale = fit(across, down);
            // and in a window too narrow for them, tall or square, the
            // second grows into the room left under the first, up to the
            // first's size
            let [a, b] = size(first, big * scale);
            let narrow = width as f32 / across < height as f32 / down;
            let grown = if narrow { (big * scale).min((height - b) as f32 / second[1]).min(width as f32 / second[0]).max(small * scale) } else { small * scale };
            let [c, d] = size(second, grown);
            let top = (height - b - d) / 2;
            [Some([(width - a) / 2, top, a, b]), Some([(width - c) / 2, top + b, c, d])]
        }
        Layout::TopOnly | Layout::Overlay | Layout::Hybrid | Layout::Custom => {
            let [a, b] = size(first, fit(first[0], first[1]));
            [Some([(width - a) / 2, (height - b) / 2, a, b]), None]
        }
        // both across the panel
        Layout::SideBySide => {
            let scale = fit(first[0] + second[0], 240.0);
            let ([a, b], [c, d]) = (size(first, scale), size(second, scale));
            let left = (width - a - c) / 2;
            [Some([left, (height - b) / 2, a, b]), Some([left + a, (height - d) / 2, c, d])]
        }
        // the first screen big, the second half its size beside it, level
        // with its top
        Layout::BigBeside => {
            let scale = fit(first[0] + second[0] / 2.0, first[1]);
            let ([a, b], [c, d]) = (size(first, scale), size(second, scale / 2.0));
            let (left, top) = ((width - a - c) / 2, (height - b) / 2);
            [Some([left, top, a, b]), Some([left + a, top, c, d])]
        }
    };
    let shown = if swapped { [second, first] } else { [first, second] };
    if aspect == Aspect::Stretch { stretched(shown, (width, height)) } else { shown }
}

/// the big screen as big as fits, the small one in a corner of the display,
/// the big one over on the other side, where it covers the least of it.
fn overlaid(settings: &Settings, room: (u32, u32)) -> Places {
    let mut shown = areas(Layout::TopOnly, settings.screens.swapped, aspect(settings), room);
    let (big, small) = if settings.screens.swapped { (1, 0) } else { (0, 1) };
    let shape = if small == 0 { TOP[0] / TOP[1] } else { BOTTOM[0] / BOTTOM[1] };
    let (width, height) = (room.0 as i32, room.1 as i32);
    let [_, _, wide, tall] = shown[big].unwrap_or_default();
    let h = tall * settings.screens.small_size as i32 / 100;
    let w = (h as f32 * shape).round() as i32;
    let (right, low) = (matches!(settings.screens.small_corner, Corner::TopRight | Corner::BottomRight), matches!(settings.screens.small_corner, Corner::BottomRight | Corner::BottomLeft));
    shown[small] = Some([if right { width - w } else { 0 }, if low { height - h } else { 0 }, w, h]);
    shown[big] = Some([if right { 0 } else { width - wide }, if low { 0 } else { height - tall }, wide, tall]);
    let mut look = Look::default();
    look.solid[small] = settings.screens.small_solid as f32 / 100.0;
    (shown, look)
}

/// the big screen, and beside it both at half its size, one over the other.
fn hybrid(settings: &Settings, (width, height): (u32, u32)) -> Places {
    let top = [TOP[1] * aspect(settings).ratio(), TOP[1]];
    let (first, second) = if settings.screens.swapped { (BOTTOM, top) } else { (top, BOTTOM) };
    let column = first[0].max(second[0]) / 2.0;
    let scale = (width as f32 / (first[0] + column)).min(height as f32 / first[1]);
    let at = |x: f32, y: f32, [w, h]: [f32; 2], by: f32| [(x * scale).round() as i32, (y * scale).round() as i32, (w * by * scale).round() as i32, (h * by * scale).round() as i32];
    let (left, above) = ((width as f32 / scale - first[0] - column) / 2.0, (height as f32 / scale - first[1]) / 2.0);
    let beside = |screen: [f32; 2]| left + first[0] + (column - screen[0] / 2.0) / 2.0;
    let (big, again) = (at(left, above, first, 1.0), at(beside(first), above, first, 0.5));
    let small = at(beside(second), above + first[1] / 2.0, second, 0.5);
    let mut look = Look::default();
    look.again[settings.screens.swapped as usize] = Some(again);
    (if settings.screens.swapped { [Some(small), Some(big)] } else { [Some(big), Some(small)] }, look)
}

/// Custom's screens on a display of this shape, Big top's until moved.
pub fn spots(settings: &Settings, size: (u32, u32)) -> [Spot; 2] {
    let kept = if size.1 > size.0 { settings.screens.custom_upright } else { settings.screens.custom_sideways };
    kept.unwrap_or_else(|| {
        let places = areas(Layout::BigTop, false, Aspect::Original, size);
        [0, 1].map(|index| {
            let [x, y, w, h] = places[index].unwrap_or_default().map(|side| side as f32);
            Spot { x: (x + w / 2.0) / size.0 as f32, y: (y + h / 2.0) / size.1 as f32, size: w / biggest(index, size), solid: 100 }
        })
    })
}

/// how wide a screen is at its biggest on a display of this size.
fn biggest(index: usize, (width, height): (u32, u32)) -> f32 {
    let [w, h] = [TOP, BOTTOM][index];
    (width as f32 / w).min(height as f32 / h) * w
}

/// each screen in the other's spot, as big as it fits there.
fn traded(spots: [Spot; 2], size: (u32, u32)) -> [Spot; 2] {
    [0, 1].map(|index| {
        let (spot, other) = (spots[1 - index], 1 - index);
        let ([w, h], [across, down]) = ([TOP, BOTTOM][index], [TOP, BOTTOM][other]);
        let wide = spot.size * biggest(other, size) * (down / across * w / h).min(1.0);
        Spot { size: wide / biggest(index, size), ..spot }
    })
}

fn placed(spots: &[Spot; 2], size: (u32, u32)) -> Places {
    let shown = [0, 1].map(|index| {
        let (spot, shape) = (spots[index], [TOP, BOTTOM][index]);
        let w = spot.size * biggest(index, size);
        let h = w * shape[1] / shape[0];
        let (x, y) = (spot.x * size.0 as f32 - w / 2.0, spot.y * size.1 as f32 - h / 2.0);
        (spot.solid > 0).then(|| [x, y, w, h].map(|side| side.round() as i32))
    });
    (shown, Look { solid: spots.map(|spot| spot.solid as f32 / 100.0), again: [None; 2] })
}

/// the player placing Custom's screens, with buttons alone or with a finger.
pub struct Editor {
    picked: usize,
    before: Screens,
    /// frames the d-pad has been held, which moves faster after a while.
    held: u32,
    /// the finger dragging and how far off the screen's middle it is.
    drag: Option<(i32, [f32; 2])>,
}

pub enum Editing {
    Going,
    Done,
}

impl Editor {
    pub fn new(settings: &mut Settings) -> Editor {
        let before = settings.screens.clone();
        settings.screens.swapped = false;
        Editor { picked: 1, before, held: 0, drag: None }
    }

    /// a frame of the buttons held, pressed the ones not held the frame
    /// before, and the fingers down.
    pub fn step(&mut self, settings: &mut Settings, size: (u32, u32), held: &HashSet<u16>, pressed: &HashSet<u16>, fingers: &[(i32, f32, f32)]) -> Editing {
        let mut spots = spots(settings, size);
        let (w, h) = (size.0 as f32, size.1 as f32);
        if pressed.contains(&input::B) {
            settings.screens = self.before.clone();
            return Editing::Done;
        }
        if pressed.contains(&input::A) {
            return Editing::Done;
        }
        if pressed.contains(&input::Y) {
            self.picked = 1 - self.picked;
        }
        let touched = |spots: &[Spot; 2], x: f32, y: f32| {
            let (places, _) = placed(spots, size);
            let mut on: Vec<usize> = (0..2).filter(|&index| places[index].is_some_and(|[l, t, w, h]| (l as f32..(l + w) as f32).contains(&x) && (t as f32..(t + h) as f32).contains(&y))).collect();
            on.sort_by_key(|&index| places[index].map(|area| area[2]));
            on.first().copied()
        };
        match self.drag {
            Some((id, off)) => match fingers.iter().find(|finger| finger.0 == id) {
                Some(&(_, x, y)) => (spots[self.picked].x, spots[self.picked].y) = ((x + off[0]) / w, (y + off[1]) / h),
                None => self.drag = None,
            },
            None => {
                if let Some((&(id, x, y), on)) = fingers.first().and_then(|finger| Some((finger, touched(&spots, finger.1, finger.2)?))) {
                    self.picked = on;
                    self.drag = Some((id, [spots[on].x * w - x, spots[on].y * h - y]));
                }
            }
        }
        let other = spots[1 - self.picked].solid;
        let spot = &mut spots[self.picked];
        let way = |keys: [u16; 2]| held.contains(&keys[1]) as i32 as f32 - held.contains(&keys[0]) as i32 as f32;
        let (across, down) = (way([input::LEFT, input::RIGHT]) + way([input::LEFT_STICK[2], input::LEFT_STICK[3]]), way([input::UP, input::DOWN]) + way([input::LEFT_STICK[0], input::LEFT_STICK[1]]));
        let grow = way([input::L1, input::R1]);
        self.held = if (across, down, grow) == (0.0, 0.0, 0.0) { 0 } else { self.held + 1 };
        // a press goes a pixel of the R36S's, held it speeds up
        let step = match self.held {
            1 => 1.0,
            2..=15 => 0.0,
            16..=45 => 2.0,
            _ => 6.0,
        } / 480.0;
        spot.x += across * step * h / w;
        spot.y += down * step;
        spot.size = (spot.size + grow * step).clamp(0.15, 1.0);
        if pressed.contains(&input::X) {
            // the other one stays, or this one does
            let steps: &[u32] = if other > 0 { &[100, 75, 50, 25, 0] } else { &[100, 75, 50, 25] };
            spot.solid = steps[(steps.iter().position(|&solid| solid == spot.solid).unwrap_or(0) + 1) % steps.len()];
        }
        // all of it stays on the display
        let shape = [TOP, BOTTOM][self.picked];
        let half = spot.size * biggest(self.picked, size) / 2.0;
        let (across, down) = (half / w, half * shape[1] / shape[0] / h);
        spot.x = if across >= 0.5 { 0.5 } else { spot.x.clamp(across, 1.0 - across) };
        spot.y = if down >= 0.5 { 0.5 } else { spot.y.clamp(down, 1.0 - down) };
        let kept = if pressed.contains(&input::SELECT) { None } else { Some(spots) };
        if h > w { settings.screens.custom_upright = kept } else { settings.screens.custom_sideways = kept }
        Editing::Going
    }

    /// the picked screen framed, and what the buttons do.
    pub fn overlay(&self, font: &Font, settings: &Settings, size: (u32, u32)) -> Arc<zakuro_gpu::Overlay> {
        let mut canvas = Canvas::new(font, size);
        let (w, h) = (size.0 as f32, size.1 as f32);
        let spots = spots(settings, size);
        let (places, _) = placed(&spots.map(|spot| Spot { solid: 100, ..spot }), size);
        for index in [1 - self.picked, self.picked] {
            let [l, t, w, h] = places[index].unwrap_or_default().map(|side| side as f32);
            let picked = index == self.picked;
            canvas.outline([l, t, l + w, t + h], if picked { 4.0 } else { 2.0 }, rgba(if picked { [47, 111, 224] } else { [255, 255, 255] }, if picked { 255 } else { 110 }));
        }
        let spot = spots[self.picked];
        let solid = if spot.solid == 0 { "Hidden".to_owned() } else { format!("Opacity {}%", spot.solid) };
        let lines = [
            format!("{}   Size {}%   {solid}", ["Top screen", "Bottom screen"][self.picked], (spot.size * 100.0).round()),
            "D-pad  Move     L / R  Size     X  Opacity".to_owned(),
            "Y  Other screen     Select  Reset     A  Save     B  Cancel".to_owned(),
        ];
        let face = 1;
        let wide = lines.iter().map(|line| canvas.measure(face, line)).fold(0.0, f32::max) + 24.0;
        let tall = lines.len() as f32 * 22.0 + 12.0;
        // away from the picked screen's middle
        let top = if spot.y > 0.5 { 10.0 } else { h - tall - 10.0 };
        canvas.fill([(w - wide) / 2.0, top, (w + wide) / 2.0, top + tall], rgba([20, 20, 24], 225));
        for (index, line) in lines.iter().enumerate() {
            let x = (w - canvas.measure(face, line)) / 2.0;
            canvas.text(face, line, x, top + 8.0 + index as f32 * 22.0, rgba([255, 255, 255], if index == 0 { 255 } else { 200 }), false);
        }
        let mut overlay = canvas.finish();
        overlay.whole = true;
        Arc::new(overlay)
    }
}

/// the screens stretched together, out of shape, over all of the room.
fn stretched(shown: [Option<[i32; 4]>; 2], (width, height): (i32, i32)) -> [Option<[i32; 4]>; 2] {
    let placed = || shown.iter().flatten();
    let (left, top) = (placed().map(|a| a[0]).min().unwrap_or(0), placed().map(|a| a[1]).min().unwrap_or(0));
    let (right, bottom) = (placed().map(|a| a[0] + a[2]).max().unwrap_or(width), placed().map(|a| a[1] + a[3]).max().unwrap_or(height));
    let across = |x: i32| ((x - left) as f32 * width as f32 / (right - left).max(1) as f32).round() as i32;
    let down = |y: i32| ((y - top) as f32 * height as f32 / (bottom - top).max(1) as f32).round() as i32;
    shown.map(|area| area.map(|[x, y, w, h]| [across(x), down(y), across(x + w) - across(x), down(y + h) - down(y)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the R36S's 640x480 keeps the places the layouts always had.
    #[test]
    fn r36s_places_stay() {
        let r36s = (640, 480);
        let cases = [
            (Layout::BigTop, false, [Some([60, 0, 520, 312]), Some([208, 312, 224, 168])]),
            (Layout::BigTop, true, [Some([180, 312, 280, 168]), Some([112, 0, 416, 312])]),
            (Layout::TopOnly, false, [Some([0, 48, 640, 384]), None]),
            (Layout::TopOnly, true, [None, Some([0, 0, 640, 480])]),
            (Layout::SideBySide, false, [Some([0, 133, 356, 213]), Some([356, 133, 284, 213])]),
            (Layout::SideBySide, true, [Some([284, 133, 356, 213]), Some([0, 133, 284, 213])]),
            (Layout::Original, false, [Some([120, 0, 400, 240]), Some([160, 240, 320, 240])]),
            (Layout::Original, true, [Some([120, 240, 400, 240]), Some([160, 0, 320, 240])]),
            (Layout::BigBeside, false, [Some([0, 103, 457, 274]), Some([457, 103, 183, 137])]),
        ];
        for (layout, swapped, expected) in cases {
            assert_eq!(areas(layout, swapped, Aspect::Original, r36s), expected, "{layout:?} swapped {swapped}");
        }
    }

    /// every layout keeps its screens, Hybrid's third too, in the room there
    /// is, at the top of it over the touch controls, and but for Overlay
    /// and Custom none over another.
    #[test]
    fn screens_stay_off_each_other() {
        for (size, controls) in [((640, 480), false), ((960, 540), false), ((1080, 2340), true), ((1080, 1440), true), ((1080, 2340), false)] {
            for (layout, swapped) in [Layout::BigTop, Layout::SideBySide, Layout::Original, Layout::BigBeside, Layout::Hybrid, Layout::Overlay].into_iter().flat_map(|layout| [(layout, false), (layout, true)]) {
                let settings = Settings { screens: crate::settings::Screens { layout, swapped, ..Default::default() }, ..Settings::default() };
                let (shown, look) = on_one(&settings, size, controls);
                let all: Vec<[i32; 4]> = shown.into_iter().chain(look.again).flatten().collect();
                assert_eq!(all.len(), if layout == Layout::Hybrid { 3 } else { 2 });
                let room = if controls { size.1 as i32 * 11 / 20 } else { size.1 as i32 };
                assert!(all.iter().all(|[x, y, w, h]| *x >= 0 && *y >= 0 && x + w <= size.0 as i32 + 1 && y + h <= room + 1), "{layout:?} {size:?} {all:?}");
                assert!(!controls || all.iter().any(|area| area[1] == 0), "{layout:?} {size:?} {all:?}");
                // a pixel over from rounding is fine
                let over = |a: &[i32; 4], b: &[i32; 4]| (0..2).all(|side| a[side] + a[side + 2] > b[side] + 1 && b[side] + b[side + 2] > a[side] + 1);
                assert!(layout == Layout::Overlay || all.iter().enumerate().all(|(index, a)| all[index + 1..].iter().all(|b| !over(a, b))), "{layout:?} {swapped} {size:?} {all:?}");
            }
        }
    }

    /// the aspect ratios on the R36S: the top screen wider, whole pixels
    /// only, or both stretched over the panel together.
    #[test]
    fn aspect_ratios_reshape_the_screens() {
        let r36s = (640, 480);
        assert_eq!(areas(Layout::Original, false, Aspect::SixteenNine, r36s), [Some([106, 0, 427, 240]), Some([160, 240, 320, 240])]);
        assert_eq!(areas(Layout::BigTop, false, Aspect::Integer, r36s), [Some([120, 36, 400, 240]), Some([208, 276, 224, 168])]);
        assert_eq!(areas(Layout::BigTop, false, Aspect::Stretch, r36s), [Some([0, 0, 640, 312]), Some([182, 312, 276, 168])]);
    }

    /// a portrait or square panel, as the MagicX Zero 40's: Big top's
    /// bottom screen grows into the room under the top one, up to its size.
    #[test]
    fn tall_windows_fill_under_big_top() {
        assert_eq!(areas(Layout::BigTop, false, Aspect::Original, (720, 960)), [Some([0, 48, 720, 432]), Some([72, 480, 576, 432])]);
        assert_eq!(areas(Layout::BigTop, false, Aspect::Original, (720, 720)), [Some([0, 0, 720, 432]), Some([168, 432, 384, 288])]);
    }

    /// DualStack's 640x960 window, both RG DS panels: the top screen as big
    /// as it fits on the top panel, the bottom one exactly twice its size on
    /// the bottom panel, which the swap and stretching move and fill.
    #[test]
    fn stacked_panels_get_a_screen_each() {
        use crate::settings::{Settings, Stretch};
        let rg_ds = (640, 960);
        let mut settings = Settings::default();
        assert_eq!(stacked(&settings, rg_ds), [Some([0, 48, 640, 384]), Some([0, 480, 640, 480])]);
        // the RG DS Plus's 1024x768 panels
        assert_eq!(stacked(&settings, (1024, 1536)), [Some([0, 77, 1024, 614]), Some([0, 768, 1024, 768])]);
        settings.screens.swapped = true;
        assert_eq!(stacked(&settings, rg_ds), [Some([0, 528, 640, 384]), Some([0, 0, 640, 480])]);
        settings.screens.swapped = false;
        settings.stretched = Stretch::Top;
        assert_eq!(stacked(&settings, rg_ds), [Some([0, 0, 640, 480]), Some([0, 480, 640, 480])]);
        // the aspect's Stretch, the one the Android app's Device page sets,
        // fills both panels too
        settings.stretched = Stretch::Off;
        settings.aspect = Aspect::Stretch;
        assert_eq!(stacked(&settings, rg_ds), [Some([0, 0, 640, 480]), Some([0, 480, 640, 480])]);
    }

    /// the aspect ratios on the RG DS's stacked panels: the top screen's
    /// shape as on one panel, its 4:3 middle cropped filling the top panel.
    #[test]
    fn stacked_panels_take_the_aspect_ratio() {
        let rg_ds = (640, 960);
        let mut settings = crate::settings::Settings::default();
        let with = |settings: &mut crate::settings::Settings, aspect| {
            settings.aspect = aspect;
            stacked(settings, rg_ds)
        };
        assert_eq!(with(&mut settings, Aspect::Crop), [Some([0, 0, 640, 480]), Some([0, 480, 640, 480])]);
        assert_eq!(with(&mut settings, Aspect::FourThree), [Some([0, 0, 640, 480]), Some([0, 480, 640, 480])]);
        assert_eq!(with(&mut settings, Aspect::SixteenNine), [Some([0, 60, 640, 360]), Some([0, 480, 640, 480])]);
        assert_eq!(with(&mut settings, Aspect::Integer), [Some([120, 120, 400, 240]), Some([0, 480, 640, 480])]);
        assert_eq!(with(&mut settings, Aspect::Stretch), [Some([0, 0, 640, 480]), Some([0, 480, 640, 480])]);
        assert_eq!(Aspect::Crop.crop(), 0.1);
    }

    #[test]
    fn custom_screens_swap_spots() {
        let r36s = (640, 480);
        let mut settings = crate::settings::Settings::default();
        settings.screens.layout = Layout::Custom;
        let shown = |settings: &crate::settings::Settings| on_one(settings, r36s, false).0.map(Option::unwrap);
        let before = shown(&settings);
        settings.screens.swapped = true;
        let after = shown(&settings);
        for (index, shape) in [TOP, BOTTOM].into_iter().enumerate() {
            let ([l, t, w, h], [x, y, across, down]) = (after[index], before[1 - index]);
            assert!(l >= x - 1 && t >= y - 1 && l + w <= x + across + 1 && t + h <= y + down + 1, "{:?} in {:?}", after[index], before[1 - index]);
            assert!((w - across).abs() <= 1 || (h - down).abs() <= 1);
            assert!((w as f32 * shape[1] / shape[0] - h as f32).abs() <= 1.0);
        }
        // placed anew they're seen in their own spots, and put back with B
        let mut editor = Editor::new(&mut settings);
        assert_eq!(shown(&settings), before);
        editor.step(&mut settings, r36s, &HashSet::new(), &HashSet::from([input::B]), &[]);
        assert_eq!(shown(&settings), after);
    }

    #[test]
    fn widescreen_fills_a_4_3_panel_taller() {
        let mut settings = crate::settings::Settings::default();
        settings.widescreen = Widescreen::On;
        assert_eq!(stacked(&settings, (640, 960))[0], Some([0, 0, 640, 480]));
    }
}