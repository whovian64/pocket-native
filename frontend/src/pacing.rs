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

/// the game's speed for its pictures to come as often as the cap shows them,
/// from the vblanks it takes a picture, counted every so many frames: a 30
/// fps game twice as fast at 60, a 60 fps one as it is. it goes faster only
/// from its own speed, where what it takes a picture is its own.
pub struct ToCap {
    pub speed: f64,
    from: (u64, u64),
}

impl Default for ToCap {
    fn default() -> Self {
        ToCap { speed: 1.0, from: (0, 0) }
    }
}

impl ToCap {
    pub fn window(&mut self, frame: u64, pictures: u64, cap: u32) {
        let (frames, made) = (frame.saturating_sub(self.from.0), pictures.saturating_sub(self.from.1));
        self.from = (frame, pictures);
        if made == 0 || frames == 0 {
            return;
        }
        let speed = (cap as f64 * (frames as f64 / made as f64).round().max(1.0) / 60.0).clamp(1.0, 4.0);
        if speed < self.speed || self.speed == 1.0 {
            self.speed = speed;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_goes_as_fast_as_the_cap_shows_its_pictures() {
        let mut to_cap = ToCap::default();
        to_cap.window(60, 30, 60);
        assert_eq!(to_cap.speed, 2.0);
        // a loading screen going faster doesn't make it faster still
        to_cap.window(120, 33, 60);
        assert_eq!(to_cap.speed, 2.0);
        // a menu at 60 fps at its own speed
        to_cap.window(180, 93, 60);
        assert_eq!(to_cap.speed, 1.0);
        to_cap.window(240, 113, 60);
        assert_eq!(to_cap.speed, 3.0);
        to_cap.window(300, 143, 120);
        assert_eq!(to_cap.speed, 3.0);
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
