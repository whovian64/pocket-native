//! how often the screens go up: the frame cap against the display's refresh
//! rate, the presents between two of the game's frames when interpolation
//! fills in above its 60, and fast forward.

use crate::settings::UNLIMITED;

/// the caps the menu steps through, the ones above 60 only where the display
/// refreshes that fast.
pub fn caps(refresh: Option<f64>) -> Vec<u32> {
    let most = most(refresh);
    [20, 30, 60, 90, 120, UNLIMITED].into_iter().filter(|&cap| cap <= 60 || if cap == UNLIMITED { most > 60.0 } else { cap as f64 <= most }).collect()
}

/// the display's rate to the nearest hertz, 60 where it isn't known.
fn most(refresh: Option<f64>) -> f64 {
    refresh.map(f64::round).filter(|&rate| rate > 0.0).unwrap_or(60.0)
}

/// the pictures a second a cap shows: one above 60 no faster than the
/// display, and no slower than 60.
pub fn shown(cap: u32, refresh: Option<f64>) -> f64 {
    match cap {
        0..=60 => cap.max(1) as f64,
        _ => (cap as f64).min(most(refresh)).max(60.0),
    }
}

/// every how many of the game's frames the screens go up, at 60 a second or
/// fewer.
pub fn every(shown: f64) -> u64 {
    (60.0 / shown).ceil().max(1.0) as u64
}

/// where in one of the game's frames each present falls, as a fraction of
/// it, with so many presents a frame evenly through the game's time.
pub fn presents(frame: u64, per_frame: f64) -> Vec<f64> {
    let first = (frame as f64 * per_frame - 1e-9).ceil() as u64;
    let last = ((frame + 1) as f64 * per_frame - 1e-9).ceil() as u64;
    (first..last).map(|present| (present as f64 / per_frame - frame as f64).max(0.0)).collect()
}

/// the game's speed while fast forward is on, none for as fast as it goes.
pub fn fast_speed(setting: u32) -> Option<f64> {
    (setting != UNLIMITED).then_some(setting.clamp(2, 4) as f64)
}

/// whether the game goes as fast as the cap: frame interpolation off and the
/// cap at 60 or more.
pub fn to_cap(cap: u32, interpolation: bool) -> bool {
    !interpolation && (60..=120).contains(&cap)
}

/// the pictures a second a game whose patch follows the cap is let make: the
/// cap where the game goes as fast as it, else no more than 60.
pub fn rate(cap: u32, interpolation: bool) -> u32 {
    if to_cap(cap, interpolation) { cap } else { cap.clamp(20, 60) }
}

/// the game's speed for its pictures to come as often as the cap shows them,
/// counted every so many frames. it goes faster once the game takes the same
/// 2 to 4 vblanks a picture twice in a row, a 30 fps game twice as fast at
/// 60, and back to its own speed as soon as that changes: a loading screen,
/// a menu at 60, or a game timing its frames by the clock. one that changes
/// at once is left at its own speed longer each time.
pub struct ToCap {
    pub speed: f64,
    from: (u64, u64),
    own: u32,
    seen: u32,
    since: u32,
    hold: u32,
    backoff: u32,
}

impl Default for ToCap {
    fn default() -> Self {
        ToCap { speed: 1.0, from: (0, 0), own: 0, seen: 0, since: 0, hold: 0, backoff: 2 }
    }
}

impl ToCap {
    pub fn window(&mut self, frame: u64, pictures: u64, cap: u32) {
        let (frames, made) = (frame.saturating_sub(self.from.0), pictures.saturating_sub(self.from.1));
        self.from = (frame, pictures);
        if made == 0 || frames == 0 {
            return;
        }
        let per = frames as f64 / made as f64;
        let whole = (per.round() as u32).max(1);
        let even = (per - whole as f64).abs() < 0.15;
        self.since += 1;
        if self.speed > 1.0 {
            if !even || whole != self.own {
                if self.since <= 1 {
                    self.backoff = (self.backoff * 2).min(64);
                    self.hold = self.backoff;
                } else if self.since > 10 {
                    self.backoff = 2;
                }
                (self.speed, self.seen) = (1.0, 0);
            }
            return;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return;
        }
        self.seen = if even && whole == self.own { self.seen + 1 } else { 1 };
        self.own = whole;
        if even && (2..=4).contains(&whole) && self.seen >= 2 {
            (self.speed, self.since) = ((cap as f64 * whole as f64 / 60.0).clamp(1.0, 4.0), 0);
        }
    }
}

/// the speeds the menu steps through.
pub const FAST_SPEEDS: [u32; 4] = [2, 3, 4, UNLIMITED];

/// every how many frames the screens go up with the game making so many a
/// second, for so many shown.
pub fn fast_every(frames: f64, shown: f64) -> u64 {
    (frames / shown - 1e-9).ceil().max(1.0) as u64
}

/// the sound of a game going faster than it plays: runs of frames' sound
/// kept as they were, and the frames between left out, so that what is kept
/// stays as long as the time that went.
#[derive(Default)]
pub struct Skipping {
    /// the seconds of sound kept, and whether a run is being kept.
    kept: f64,
    keeping: bool,
}

impl Skipping {
    /// how far the sound kept goes ahead of the time before a run ends.
    const AHEAD: f64 = 0.05;

    /// whether a frame's sound goes out, that many seconds since fast
    /// forward started.
    pub fn keep(&mut self, since: f64) -> bool {
        if self.keeping && self.kept > since + Self::AHEAD {
            self.keeping = false;
        } else if !self.keeping && self.kept <= since {
            self.keeping = true;
        }
        if self.keeping {
            self.kept += 1.0 / 60.0;
        }
        self.keeping
    }
}

/// how many quarter steps under the set resolution to draw, by how long the
/// GPU was at work: one more when it falls behind, one less once there is
/// time for it or it was a while, longer each time that brings it straight
/// back.
pub struct Smaller {
    pub steps: u32,
    /// the game's time goes on while the GPU draws, so nothing is ever late
    pub realtime: bool,
    from: Option<(f64, u64)>,
    late: u32,
    /// half seconds in a row the GPU was held up in, and had time to spare
    held: u32,
    spare: u32,
    changed: f64,
    bigger: f64,
    wait: f64,
    /// how busy the GPU was at each size left for a smaller one
    left: Vec<f64>,
    /// the last change was to a smaller one
    fell: bool,
}

impl Default for Smaller {
    fn default() -> Self {
        Smaller { steps: 0, realtime: false, from: None, late: 0, held: 0, spare: 0, changed: 0.0, bigger: f64::MIN, wait: Self::WAIT, left: Vec::new(), fell: false }
    }
}

impl Smaller {
    const WAIT: f64 = 30.0;

    /// a frame done at so many seconds, late or not, with the GPU at work
    /// for so many microseconds so far, the share of the time the game waits
    /// on it, drawing at so many quarters. a game and a GPU that wait for
    /// each other in turn run late with neither busy all the time.
    pub fn frame(&mut self, now: f64, late: bool, busy: u64, waiting: f64, quarters: u32) {
        let (start, before) = *self.from.get_or_insert((now, busy));
        self.late += u32::from(late);
        let passed = now - start;
        if passed < 0.5 {
            return;
        }
        let (load, late) = ((busy - before) as f64 / 1e6 / passed, self.late > 0);
        (self.from, self.late) = (Some((now, busy)), 0);
        // a pause, or a shader built
        if passed > 1.0 {
            return;
        }
        let bigger = ((quarters + 1) as f64 / quarters as f64).powi(2);
        self.held = if late && (load >= 0.8 || load >= 0.45 && waiting >= 0.2) || load >= 0.96 && self.realtime { self.held + 1 } else { self.held.saturating_sub(1) };
        self.spare = if !late && load * bigger <= self.left.last().map_or(0.8, |left| left * 0.9).min(0.8) { self.spare + 1 } else { 0 };
        // the steps after the first come quicker, until it keeps up
        let falling = self.fell && now < self.changed + 4.0;
        if self.held >= if falling { 2 } else { 4 } && quarters > 4 {
            self.wait = if now < self.bigger + 10.0 { (self.wait * 2.0).min(Self::WAIT * 8.0) } else { Self::WAIT };
            self.left.push(load);
            self.fell = true;
            self.change(now, self.steps + 1);
        } else if self.steps > 0 && (self.spare >= 8 && now >= self.changed + 8.0 || now >= self.changed + self.wait) {
            self.bigger = now;
            self.left.pop();
            self.fell = false;
            self.change(now, self.steps - 1);
        }
    }

    /// starts over from the next frame: nothing measured so far counts.
    pub fn forget(&mut self) {
        (self.from, self.late, self.held, self.spare) = (None, 0, 0, 0);
    }

    fn change(&mut self, now: f64, steps: u32) {
        (self.steps, self.changed) = (steps, now);
        self.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// so many seconds at 60 frames each, the GPU's work for a picture at
    /// 1x and what is left at any size given in milliseconds.
    fn play(smaller: &mut Smaller, clock: &mut (f64, f64), seconds: u32, (each, fixed): (f64, f64)) {
        for _ in 0..seconds * 60 {
            let quarters = 7 - smaller.steps;
            let work = (each * (quarters * quarters) as f64 / 16.0 + fixed) / 1000.0;
            let took = work.max(1.0 / 60.0);
            *clock = (clock.0 + took, clock.1 + work);
            smaller.frame(clock.0, work > 1.0 / 60.0, (clock.1 * 1e6) as u64, 0.0, quarters);
        }
    }

    #[test]
    fn a_game_and_a_gpu_taking_turns_draw_smaller() {
        // 13 ms of the game's own, then 5.5 ms a picture at 1x that it waits
        // for: late at 1.75x with the GPU busy for under 60% of the time
        let run = |waiting: f64| {
            let (mut smaller, mut clock) = (Smaller::default(), (0.0, 0.0));
            for _ in 0..600 {
                let quarters = 7 - smaller.steps;
                let work = 5.5 * (quarters * quarters) as f64 / 16.0 / 1000.0;
                clock = (clock.0 + 0.013 + work, clock.1 + work);
                smaller.frame(clock.0, 0.013 + work > 1.0 / 60.0, (clock.1 * 1e6) as u64, waiting, quarters);
            }
            smaller.steps
        };
        assert!(run(0.6) > 0);
        // the game busy with its own work gains nothing by it
        assert_eq!(run(0.05), 0);
    }

    #[test]
    fn a_busy_gpu_draws_smaller_and_goes_back_up() {
        let (mut smaller, mut clock) = (Smaller::default(), (0.0, 0.0));
        play(&mut smaller, &mut clock, 60, (4.0, 1.0));
        assert_eq!(smaller.steps, 0);
        // 31 ms at 1.75x, 16.6 at 1.25x, which it settles at
        play(&mut smaller, &mut clock, 10, (9.5, 1.5));
        assert_eq!(smaller.steps, 2);
        play(&mut smaller, &mut clock, 15, (9.5, 1.5));
        assert_eq!(smaller.steps, 2);
        // more than 1x takes: no smaller than that
        play(&mut smaller, &mut clock, 20, (30.0, 1.0));
        assert_eq!(smaller.steps, 3);
        // light again, back at the set size within half a minute
        play(&mut smaller, &mut clock, 30, (3.5, 1.0));
        assert_eq!(smaller.steps, 0);
        // a scene just too heavy tries less and less often
        let mut changes = [0; 2];
        for changes in &mut changes {
            for _ in 0..200 {
                let before = smaller.steps;
                play(&mut smaller, &mut clock, 1, (5.6, 1.0));
                *changes += u32::from(smaller.steps != before);
            }
        }
        assert!(changes[1] < changes[0] && changes[1] <= 4, "{changes:?}");
        // a pause counts for nothing
        let steps = smaller.steps;
        clock.0 += 100.0;
        smaller.frame(clock.0, true, (clock.1 * 1e6) as u64, 0.0, 7 - steps);
        assert_eq!(smaller.steps, steps);
        // full to the brim and on time is as it should be, but for a game
        // that is never late
        for realtime in [false, true] {
            let (mut smaller, mut clock) = (Smaller { realtime, ..Smaller::default() }, (0.0, 0.0));
            play(&mut smaller, &mut clock, 10, (4.9, 1.4));
            assert_eq!(smaller.steps, u32::from(realtime));
        }
    }

    #[test]
    fn a_game_goes_as_fast_as_the_cap_shows_its_pictures() {
        let mut to_cap = ToCap::default();
        // a 30 fps game, twice in a row
        to_cap.window(60, 30, 60);
        assert_eq!(to_cap.speed, 1.0);
        to_cap.window(120, 60, 60);
        assert_eq!(to_cap.speed, 2.0);
        to_cap.window(180, 90, 60);
        assert_eq!(to_cap.speed, 2.0);
        // a loading screen, then a menu at 60: its own speed
        to_cap.window(240, 95, 60);
        assert_eq!(to_cap.speed, 1.0);
        to_cap.window(300, 155, 60);
        to_cap.window(360, 215, 60);
        assert_eq!(to_cap.speed, 1.0);
        // a game timing its frames by the clock makes no more pictures going faster
        let mut clock = ToCap::default();
        clock.window(60, 30, 60);
        clock.window(120, 60, 60);
        assert_eq!(clock.speed, 2.0);
        clock.window(180, 75, 60);
        assert_eq!(clock.speed, 1.0);
        clock.window(240, 105, 60);
        clock.window(300, 135, 60);
        clock.window(360, 165, 60);
        assert_eq!(clock.speed, 1.0);
        // at 120 a 30 fps game four times as fast
        let mut fast = ToCap::default();
        fast.window(60, 30, 120);
        fast.window(120, 60, 120);
        assert_eq!(fast.speed, 4.0);
    }


    #[test]
    fn caps_above_60_need_the_display() {
        assert_eq!(caps(None), [20, 30, 60]);
        assert_eq!(caps(Some(60.02)), [20, 30, 60]);
        assert_eq!(caps(Some(59.94)), [20, 30, 60]);
        assert_eq!(caps(Some(90.0)), [20, 30, 60, 90, UNLIMITED]);
        assert_eq!(caps(Some(119.88)), [20, 30, 60, 90, 120, UNLIMITED]);
        assert_eq!(caps(Some(144.0)), [20, 30, 60, 90, 120, UNLIMITED]);
        assert_eq!(caps(Some(75.0)), [20, 30, 60, UNLIMITED]);
    }

    #[test]
    fn caps_show_no_faster_than_the_display() {
        assert_eq!([20, 30, 60].map(|cap| shown(cap, Some(120.0))), [20.0, 30.0, 60.0]);
        assert_eq!([90, 120, UNLIMITED].map(|cap| shown(cap, Some(120.0))), [90.0, 120.0, 120.0]);
        assert_eq!([90, 120, UNLIMITED].map(|cap| shown(cap, Some(59.94))), [60.0, 60.0, 60.0]);
        assert_eq!([90, 120, UNLIMITED].map(|cap| shown(cap, None)), [60.0, 60.0, 60.0]);
        assert_eq!(shown(UNLIMITED, Some(143.86)), 144.0);
        assert_eq!(shown(120, Some(90.0)), 90.0);
        // a cap from a file that the menu never had
        assert_eq!((shown(0, None), shown(45, None)), (1.0, 45.0));
    }

    #[test]
    fn presents_a_second_at_each_cap() {
        // up to 60 as before: every frame, every second or every third
        assert_eq!([60.0, 30.0, 20.0].map(every), [1, 2, 3]);
        // above, evenly through each of the game's frames
        for (rate, counts) in [(120.0, vec![2, 2, 2]), (90.0, vec![2, 1, 2, 1]), (144.0, vec![3, 2, 3, 2, 2])] {
            let per_frame = rate / 60.0;
            assert_eq!((0..counts.len() as u64).map(|frame| presents(frame, per_frame).len()).collect::<Vec<_>>(), counts, "{rate}");
            assert_eq!((0..60).map(|frame| presents(frame, per_frame).len()).sum::<usize>(), rate as usize);
            // a second further on, still evenly spaced
            let gaps: Vec<f64> = (6000..6060).flat_map(|frame| presents(frame, per_frame).into_iter().map(move |at| frame as f64 + at)).collect::<Vec<_>>().windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(gaps.iter().all(|gap| (gap - 1.0 / per_frame).abs() < 1e-6), "{rate} {gaps:?}");
        }
        assert_eq!(presents(0, 2.0), [0.0, 0.5]);
        assert!(matches!(presents(1, 1.5)[..], [at] if (at - 1.0 / 3.0).abs() < 1e-9));
    }

    #[test]
    fn fast_forward_goes_that_many_times_as_fast() {
        assert_eq!(FAST_SPEEDS.map(fast_speed), [Some(2.0), Some(3.0), Some(4.0), None]);
        // the screens no faster than shown, the frames between left unshown
        assert_eq!(fast_every(120.0, 60.0), 2);
        assert_eq!(fast_every(180.0, 60.0), 3);
        assert_eq!(fast_every(240.0, 120.0), 2);
        assert_eq!(fast_every(120.0, 30.0), 4);
        assert_eq!(fast_every(60.0, 120.0), 1);
        assert_eq!(fast_every(500.0, 60.0), 9);
    }

    #[test]
    fn fast_forward_keeps_sound_as_long_as_the_time() {
        for speed in [2.0, 3.0, 4.0, 10.0] {
            let mut skipping = Skipping::default();
            let frames = (60.0 * speed * 10.0) as usize;
            let kept = (0..frames).filter(|&frame| skipping.keep(frame as f64 / 60.0 / speed)).count();
            // ten seconds of time, as near ten seconds of sound
            assert!((kept as f64 / 60.0 - 10.0).abs() < 0.1, "{speed} {kept}");
        }
        // kept in runs, not frame by frame
        let mut skipping = Skipping::default();
        let pattern: Vec<bool> = (0..48).map(|frame| skipping.keep(frame as f64 / 120.0)).collect();
        assert!(pattern.windows(2).filter(|pair| pair[0] != pair[1]).count() <= 8, "{pattern:?}");
    }
}
