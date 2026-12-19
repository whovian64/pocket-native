//! the title's sound through ALSA, or AAudio on Android, stretched in time
//! to keep it a twentieth to a tenth of a second behind the picture whatever
//! the frame rate, counting all of it not yet heard, and leaving some out to
//! catch up at once when it falls far behind.

use std::sync::mpsc;

use zakuro_core::AUDIO_SAMPLE_RATE;

/// where the sound goes: how many frames it holds that have not played yet,
/// and taking more, all of them before it returns.
trait Device {
    /// frames queued, at the title's rate.
    fn queued(&mut self) -> i64;
    fn write(&mut self, frames: &[[i16; 2]]);
    /// how much to keep queued, in seconds, which is about how far the
    /// sound lags the picture.
    fn target(&self) -> f64 {
        0.1
    }
    /// times the device ran dry so far, where it counts them.
    fn underruns(&self) -> i32 {
        0
    }
    /// past how far behind, in seconds, the oldest sound is left out, and
    /// down to how far.
    fn catch_up(&self) -> (f64, f64) {
        (self.target() * 4.0, self.target())
    }
    /// stops while no sound comes, the game paused, or starts again.
    fn idle(&mut self, _idle: bool) {}
}

pub fn play(samples: mpsc::Receiver<Vec<[i16; 2]>>) {
    std::thread::spawn(move || {
        // the device opens once the game's sound comes, after its shaders
        // are prepared: one left open and silent through minutes of that
        // came up mute on some systems
        let Ok(start) = samples.recv() else { return };
        let Some(mut device) = open() else {
            for _ in samples {}
            return;
        };
        let mut start = Some(start);
        let mut pacer = Pacer::new(device.target(), device.catch_up());
        let mut since_log = std::time::Instant::now();
        loop {
            // half a second with nothing, the game paused or the app away,
            // and the device stops until sound comes again
            let first = match start.take().map(Ok).unwrap_or_else(|| samples.recv_timeout(std::time::Duration::from_millis(500))) {
                Ok(first) => first,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    device.idle(true);
                    match samples.recv() {
                        Ok(first) => {
                            device.idle(false);
                            first
                        }
                        Err(_) => break,
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            // everything waiting, taken at once, so that how far the sound is
            // behind counts it: left in the channel it would pile up unseen
            let mut input = first;
            for more in samples.try_iter() {
                input.extend_from_slice(&more);
            }
            let behind = pacer.take(device.as_mut(), &input);
            if since_log.elapsed() >= std::time::Duration::from_secs(30) {
                log::info!(
                    "sound {:.0} ms behind, stretched {:.2} times (aiming at {:.2}), {} ms left out to catch up, {} underruns so far",
                    behind / AUDIO_SAMPLE_RATE * 1000.0,
                    pacer.applied,
                    pacer.ratio,
                    (std::mem::take(&mut pacer.dropped) as f64 / AUDIO_SAMPLE_RATE * 1000.0) as u64,
                    device.underruns()
                );
                since_log = std::time::Instant::now();
            }
        }
    });
}

/// keeps the sound target seconds behind: stretches it longer while less is
/// queued and shorter while more is, and far behind leaves the oldest out.
struct Pacer {
    stretch: Stretch,
    target: f64,
    /// past how many frames behind the oldest is left out, and down to how
    /// many.
    over: f64,
    to: f64,
    ratio: f64,
    /// the ratio last applied, 1 when the sound went out as it came.
    applied: f64,
    chunk: Vec<[i16; 2]>,
    /// frames left out since the last look.
    dropped: usize,
}

impl Pacer {
    fn new(target_seconds: f64, (over, to): (f64, f64)) -> Pacer {
        let frames = |seconds: f64| AUDIO_SAMPLE_RATE * seconds;
        Pacer { stretch: Stretch::default(), target: frames(target_seconds), over: frames(over), to: frames(to), ratio: 1.0, applied: 1.0, chunk: Vec::new(), dropped: 0 }
    }

    /// takes the title's newest sound to the device, and says how many of
    /// the title's frames were not yet heard before it went.
    fn take(&mut self, device: &mut dyn Device, input: &[[i16; 2]]) -> f64 {
        self.stretch.feed(input);
        // the sound not yet heard: in the device, and here, not stretched yet
        let queued = device.queued() as f64;
        let behind = queued + self.stretch.pending() as f64;
        // far behind, after a stall or with a device that holds less than it
        // should, the oldest is left out to catch up at once rather than be
        // stretched away over minutes
        if behind > self.over {
            self.dropped += self.stretch.skip((behind - self.to) as usize);
        }
        // short, by what the device holds, harder the emptier it is: a title
        // kept slow, a video, settles at a steady ratio with the device over
        // half full. over, by all that's behind, what the stretcher holds
        // back too. between, the sound goes out as it came: every stretched
        // segment is a splice, and a steady one every 23 ms made a game's
        // square waves choppy
        let (low, high) = (self.target * 0.6, self.target * 1.5 + (SEGMENT + SEEK) as f64);
        let wanted = if queued < low {
            1.0 + 4.0 * (low - queued) / self.target
        } else if behind > high {
            1.0 - (behind - high) / self.target
        } else {
            1.0
        };
        self.ratio += (wanted.clamp(0.75, 2.5) - self.ratio) * 0.1;
        // applied once well off one and left once back near it: switched by
        // the device's level, a title at 75% went from one to the other 15
        // times a second
        let off = (self.ratio - 1.0).abs();
        let ratio = if off > 0.05 || (self.applied != 1.0 && off > 0.01) { self.ratio } else { 1.0 };
        self.applied = ratio;
        self.chunk.clear();
        self.stretch.stretch(ratio, &mut self.chunk);
        device.write(&self.chunk);
        behind
    }
}

#[cfg(not(target_os = "android"))]
fn open() -> Option<Box<dyn Device>> {
    Alsa::open().map(|alsa| Box::new(alsa) as Box<dyn Device>)
}

#[cfg(target_os = "android")]
fn open() -> Option<Box<dyn Device>> {
    AAudio::open().map(|aaudio| Box::new(aaudio) as Box<dyn Device>)
}

/// the sound through ALSA's default device, from libasound when the system
/// has it.
#[cfg(not(target_os = "android"))]
struct Alsa {
    _library: libloading::Library,
    pcm: *mut u8,
    write: unsafe extern "C" fn(*mut u8, *const u8, u64) -> i64,
    recover: unsafe extern "C" fn(*mut u8, i32, i32) -> i32,
    delay: unsafe extern "C" fn(*mut u8, *mut i64) -> i32,
    start: unsafe extern "C" fn(*mut u8) -> i32,
    /// whether the device was found broken past recovering, said once.
    broken: bool,
    /// times it ran dry while sound came.
    dry: i32,
    /// no sound coming, the game paused: running dry then is no underrun.
    idle: bool,
    /// recovered and not started again: set_params starts the device only
    /// once its whole buffer is full, 150 ms of silence after every dry run.
    stopped: bool,
    target: f64,
}

/// a bit more than a tenth of a second, which the RG52 Mini's device needs to
/// play without gaps, as upstream found, or all that the device holds.
#[cfg(not(target_os = "android"))]
fn alsa_target(buffer: u64) -> f64 {
    (buffer as f64 / AUDIO_SAMPLE_RATE).min(0.15)
}

#[cfg(not(target_os = "android"))]
impl Alsa {
    fn open() -> Option<Alsa> {
        // SAFETY: plain ALSA calls on the device this opens, with buffers
        // that live as long as each call, and functions kept no longer than
        // the library they came from
        unsafe {
            let Ok(alsa) = libloading::Library::new("libasound.so.2") else {
                log::warn!("no libasound, playing without sound");
                return None;
            };
            let open: libloading::Symbol<unsafe extern "C" fn(*mut *mut u8, *const u8, i32, i32) -> i32> = alsa.get(b"snd_pcm_open\0").ok()?;
            let set: libloading::Symbol<unsafe extern "C" fn(*mut u8, i32, i32, u32, u32, i32, u32) -> i32> = alsa.get(b"snd_pcm_set_params\0").ok()?;
            let write = *alsa.get::<unsafe extern "C" fn(*mut u8, *const u8, u64) -> i64>(b"snd_pcm_writei\0").ok()?;
            let recover = *alsa.get::<unsafe extern "C" fn(*mut u8, i32, i32) -> i32>(b"snd_pcm_recover\0").ok()?;
            let delay = *alsa.get::<unsafe extern "C" fn(*mut u8, *mut i64) -> i32>(b"snd_pcm_delay\0").ok()?;
            let start = *alsa.get::<unsafe extern "C" fn(*mut u8) -> i32>(b"snd_pcm_start\0").ok()?;
            let mut pcm = std::ptr::null_mut();
            if open(&mut pcm, c"default".as_ptr().cast(), 0, 0) < 0 || set(pcm, 2, 3, 2, AUDIO_SAMPLE_RATE.round() as u32, 1, 150_000) < 0 {
                log::warn!("could not open the sound device, playing without sound");
                return None;
            }
            let mut target = 0.15;
            if let Ok(get) = alsa.get::<unsafe extern "C" fn(*mut u8, *mut u64, *mut u64) -> i32>(b"snd_pcm_get_params\0") {
                let (mut buffer, mut period) = (0, 0);
                get(pcm, &mut buffer, &mut period);
                if buffer > 0 {
                    target = alsa_target(buffer);
                }
                log::info!("sound at {} Hz, the device buffering {buffer} samples in periods of {period}", AUDIO_SAMPLE_RATE.round());
            }
            Some(Alsa { _library: alsa, pcm, write, recover, delay, start, broken: false, dry: 0, idle: false, stopped: false, target })
        }
    }
}

#[cfg(not(target_os = "android"))]
impl Device for Alsa {
    fn target(&self) -> f64 {
        self.target
    }

    /// past a second behind, and down to a second, as the RG52 Mini's lag
    /// was fixed with
    fn catch_up(&self) -> (f64, f64) {
        (1.0, 1.0)
    }

    fn underruns(&self) -> i32 {
        self.dry
    }

    /// kept until sound is written again, the first write after a pause
    /// finding the device dry
    fn idle(&mut self, idle: bool) {
        self.idle |= idle;
    }

    fn queued(&mut self) -> i64 {
        let mut queued = 0i64;
        // SAFETY: the device open made, and a number for ALSA to fill
        if unsafe { (self.delay)(self.pcm, &mut queued) } < 0 {
            queued = 0;
        }
        queued
    }

    fn write(&mut self, frames: &[[i16; 2]]) {
        let mut done = 0;
        while done < frames.len() {
            // SAFETY: the frames left, interleaved stereo as the device was set up
            let written = unsafe { (self.write)(self.pcm, frames[done..].as_ptr().cast(), (frames.len() - done) as u64) };
            if written < 0 {
                // -EPIPE, nothing left to play
                self.dry += i32::from(written == -32 && !self.idle);
                // SAFETY: as above
                let recovered = unsafe { (self.recover)(self.pcm, written as i32, 1) };
                self.stopped = true;
                if recovered < 0 {
                    if !self.broken {
                        log::warn!("the sound device failed ({written}) and did not recover ({recovered}), sound stops");
                        self.broken = true;
                    }
                    break;
                }
            } else {
                done += written as usize;
            }
        }
        if done > 0 {
            self.idle = false;
        }
        // half the target in, rather than a few ms that run dry again
        if self.stopped && self.queued() as f64 >= AUDIO_SAMPLE_RATE * self.target() / 2.0 {
            self.stopped = false;
            // SAFETY: the device open made; one already running says so and
            // goes on
            unsafe { (self.start)(self.pcm) };
        }
    }
}

/// how much sound AAudio keeps queued, in seconds: a phone's scheduler
/// holds a thread up longer than a handheld's, and less ran the device dry.
#[cfg(target_os = "android")]
const AAUDIO_TARGET: f64 = 0.1;

/// the sound through AAudio at the device's own rate, which the title's is
/// resampled to here: a stream at the title's rate would have the system
/// resample it, and lose the low-latency path for it.
#[cfg(target_os = "android")]
struct AAudio {
    stream: ndk::audio::AudioStream,
    /// the device's frames to one of the title's.
    step: f64,
    /// where the resampler is between the last frame and the next.
    at: f64,
    last: [f32; 2],
    out: Vec<[i16; 2]>,
    /// when a stream last ended for good, a new one tried at most once a
    /// second after.
    lost: Option<std::time::Instant>,
}

#[cfg(target_os = "android")]
impl AAudio {
    fn open() -> Option<AAudio> {
        use ndk::audio::{AudioDirection, AudioFormat, AudioPerformanceMode, AudioSharingMode, AudioStreamBuilder};
        let opened = AudioStreamBuilder::new().and_then(|builder| {
            builder
                .direction(AudioDirection::Output)
                .format(AudioFormat::PCM_I16)
                .channel_count(2)
                .sharing_mode(AudioSharingMode::Shared)
                .performance_mode(AudioPerformanceMode::None)
                // room for twice the target at the usual 48 kHz
                .buffer_capacity_in_frames((AAUDIO_TARGET * 2.0 * 48_000.0) as i32)
                .open_stream()
        });
        let stream = match opened {
            Ok(stream) => stream,
            Err(error) => {
                log::warn!("could not open AAudio, playing without sound, {error:?}");
                return None;
            }
        };
        // room for twice what play keeps queued, in whole bursts: a buffer
        // smaller than that never holds the target, and play would stretch
        // the sound to fill it for ever
        let burst = stream.frames_per_burst().max(64);
        let rate = stream.sample_rate().max(1) as f64;
        let wanted = ((AAUDIO_TARGET * 2.0 * rate) as u32).div_ceil(burst as u32).max(2) as i32 * burst;
        // the size set comes back as an error from the ndk crate, which takes
        // any result but 0 for one, so it is read back instead
        let _ = stream.set_buffer_size_in_frames(wanted);
        let size = stream.buffer_size_in_frames();
        if let Err(error) = stream.request_start() {
            log::warn!("could not start AAudio, playing without sound, {error:?}");
            return None;
        }
        log::info!("sound through AAudio at {rate} Hz, {burst} frames a burst, a buffer of {size} of {} frames, {:?}", stream.buffer_capacity_in_frames(), stream.performance_mode());
        Some(AAudio { step: AUDIO_SAMPLE_RATE / rate as f64, stream, at: 0.0, last: [0.0; 2], out: Vec::new(), lost: None })
    }
}

#[cfg(target_os = "android")]
impl Device for AAudio {
    fn queued(&mut self) -> i64 {
        let device = (self.stream.frames_written() - self.stream.frames_read()).max(0);
        (device as f64 * self.step) as i64
    }

    fn target(&self) -> f64 {
        AAUDIO_TARGET
    }

    fn underruns(&self) -> i32 {
        self.stream.x_run_count()
    }

    fn idle(&mut self, idle: bool) {
        let _ = if idle { self.stream.request_pause() } else { self.stream.request_start() };
    }

    fn write(&mut self, frames: &[[i16; 2]]) {
        // linear between the title's frames, at the device's rate
        self.out.clear();
        for frame in frames {
            let next = frame.map(f32::from);
            while self.at < 1.0 {
                let t = self.at as f32;
                self.out.push([0, 1].map(|channel| (self.last[channel] + (next[channel] - self.last[channel]) * t) as i16));
                self.at += self.step;
            }
            self.at -= 1.0;
            self.last = next;
        }
        let mut done = 0;
        while done < self.out.len() {
            // SAFETY: the frames left, interleaved stereo 16-bit as the stream
            // was opened, waiting at most a tenth of a second for room
            match unsafe { self.stream.write(self.out[done..].as_ptr().cast(), (self.out.len() - done) as i32, 100_000_000) } {
                // a Bluetooth headset gone or back ends the stream for good,
                // a new one plays on whatever is there now
                Err(ndk::audio::AudioError::Disconnected) => {
                    if self.lost.is_none_or(|lost| lost.elapsed().as_secs() >= 1) {
                        match AAudio::open() {
                            Some(fresh) => *self = fresh,
                            None => self.lost = Some(std::time::Instant::now()),
                        }
                    }
                    break;
                }
                Ok(0) | Err(_) => break,
                Ok(written) => done += written as usize,
            }
        }
    }
}

const SEGMENT: usize = 1024;
const OVERLAP: usize = 256;
const SEEK: usize = 192;
const HOP: usize = SEGMENT - OVERLAP;

/// stretches sound in time without changing its pitch, WSOLA: segments of
/// the input are laid one after another, each moved within a small window to
/// where it best continues the last and crossfaded into it.
#[derive(Default)]
struct Stretch {
    input: Vec<[f32; 2]>,
    at: f64,
    tail: Vec<[f32; 2]>,
    /// the last segment moved off where it was due, stretched or after a
    /// skip, so the next one looks for where it continues it.
    moved: bool,
}

impl Stretch {
    /// takes more of the title's sound in.
    fn feed(&mut self, samples: &[[i16; 2]]) {
        self.input.extend(samples.iter().map(|&[l, r]| [l as f32, r as f32]));
    }

    /// frames taken in and not yet stretched out.
    fn pending(&self) -> usize {
        self.input.len().saturating_sub(self.at as usize)
    }

    /// leaves out up to frames of the oldest sound not yet stretched, and
    /// says how many it left out; the next segment crossfades over the gap.
    fn skip(&mut self, frames: usize) -> usize {
        let frames = frames.min(self.pending());
        self.at += frames as f64;
        self.moved |= frames > 0;
        frames
    }

    /// stretches what was taken in by ratio, longer above one, into out.
    fn stretch(&mut self, ratio: f64, out: &mut Vec<[i16; 2]>) {
        let step = HOP as f64 / ratio;
        loop {
            let base = self.at.round() as usize;
            if base + SEEK + SEGMENT > self.input.len() {
                break;
            }
            let mut best = (f32::MIN, base);
            if self.tail.is_empty() || (ratio == 1.0 && !self.moved) {
                best.1 = base;
            } else {
                for start in (base.saturating_sub(SEEK)..=base + SEEK).step_by(4) {
                    let score: f32 = (0..OVERLAP)
                        .step_by(2)
                        .map(|i| {
                            let (a, b) = (self.tail[i], self.input[start + i]);
                            (a[0] + a[1]) * (b[0] + b[1])
                        })
                        .sum();
                    if score > best.0 {
                        best = (score, start);
                    }
                }
            }
            let start = best.1;
            for i in 0..HOP {
                let sample = self.input[start + i];
                let mixed = if i < OVERLAP && !self.tail.is_empty() {
                    let w = i as f32 / OVERLAP as f32;
                    [self.tail[i][0] * (1.0 - w) + sample[0] * w, self.tail[i][1] * (1.0 - w) + sample[1] * w]
                } else {
                    sample
                };
                out.push(mixed.map(|value| value.clamp(-32768.0, 32767.0) as i16));
            }
            self.tail = self.input[start + HOP..start + SEGMENT].to_vec();
            // one to one, on from where the segment really began, so the next
            // lines up with it exactly
            self.at = if ratio == 1.0 { (start + HOP) as f64 } else { self.at + step };
            self.moved = ratio != 1.0;
        }
        let used = (self.at as usize).saturating_sub(SEEK);
        if used > 0 {
            self.input.drain(..used);
            self.at -= used as f64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a device that plays at the title's rate in real time and holds at
    /// most capacity frames, its writes waiting for room as a real one's do,
    /// the clock moving only as it plays.
    struct Simulated {
        capacity: usize,
        /// frames it plays at once, ALSA's period.
        period: usize,
        target: f64,
        queued: usize,
        /// frames played, which is the clock.
        played: usize,
        /// times it ran dry after the first second.
        dry: usize,
    }

    impl Device for Simulated {
        fn queued(&mut self) -> i64 {
            self.queued as i64
        }

        fn write(&mut self, frames: &[[i16; 2]]) {
            let mut left = frames.len();
            while left > 0 {
                let room = self.capacity - self.queued;
                if room == 0 {
                    // full: wait while a period plays
                    let burst = self.period.min(self.queued);
                    self.queued -= burst;
                    self.played += burst;
                    continue;
                }
                let taken = room.min(left);
                self.queued += taken;
                left -= taken;
            }
        }

        fn target(&self) -> f64 {
            self.target
        }
    }

    /// minutes of a title making its sound on its own thread at speed
    /// times real time, a frame's worth at a time into a channel, while play
    /// takes it to a device of capacity frames: how far behind the sound
    /// ends, in seconds, counting what waits in the channel, in the pacer and
    /// in the device.
    fn run((capacity, period, target): (usize, usize, f64), speed: f64, minutes: f64, all_at_once: bool) -> (f64, usize) {
        let (behind, dry, _) = run_counted((capacity, period, target), speed, minutes, all_at_once);
        (behind, dry)
    }

    /// run, and how many times the pacer went from leaving the sound as it
    /// came to stretching it or back.
    fn run_counted((capacity, period, target): (usize, usize, f64), speed: f64, minutes: f64, all_at_once: bool) -> (f64, usize, usize) {
        let mut device = Simulated { capacity, period, target, queued: 0, played: 0, dry: 0 };
        let mut pacer = Pacer::new(device.target(), device.catch_up());
        let per_frame = (AUDIO_SAMPLE_RATE / 60.0) as usize;
        let tone: Vec<[i16; 2]> = (0..per_frame).map(|i| [((i as f32 * 0.07).sin() * 8000.0) as i16; 2]).collect();
        let mut channel: std::collections::VecDeque<Vec<[i16; 2]>> = Default::default();
        let mut made = 0usize;
        // the title, which makes each frame's sound when the clock, the
        // frames the device played, comes to it
        let mut catch_up = |played: usize, channel: &mut std::collections::VecDeque<Vec<[i16; 2]>>| {
            while ((made + per_frame) as f64) <= played as f64 * speed + per_frame as f64 {
                channel.push_back(tone.clone());
                made += per_frame;
            }
        };
        let end = (AUDIO_SAMPLE_RATE * 60.0 * minutes) as usize;
        let mut flips = 0;
        while device.played < end {
            catch_up(device.played, &mut channel);
            let Some(first) = channel.pop_front() else {
                // nothing waiting: the device plays a period meanwhile, dry
                // when it hasn't one
                device.dry += usize::from(device.queued < device.period && device.played > AUDIO_SAMPLE_RATE as usize);
                let burst = device.period.min(device.queued).max(1);
                device.queued = device.queued.saturating_sub(burst);
                device.played += burst;
                continue;
            };
            let mut input = first;
            if all_at_once {
                input.extend(channel.drain(..).flatten());
            }
            // the write waits for room, and the title goes on meanwhile
            let was = pacer.applied == 1.0;
            pacer.take(&mut device, &input);
            flips += usize::from(was != (pacer.applied == 1.0));
        }
        let waiting: usize = channel.iter().map(Vec::len).sum();
        ((waiting as f64 + pacer.stretch.pending() as f64 + device.queued as f64 / pacer.ratio) / AUDIO_SAMPLE_RATE, device.dry, flips)
    }

    /// a title kept slow is stretched steadily, not stretched and let
    /// through by turns: every turn back is a splice
    #[test]
    fn a_slow_title_is_stretched_steadily() {
        for speed in [0.9, 0.75, 0.6, 0.5] {
            let (_, dry, turns) = run_counted((4909, 1227, 0.15), speed, 2.0, true);
            assert!(turns <= 10 && dry == 0, "at {speed}, {turns} turns in two minutes, {dry} times dry");
        }
    }

    /// a buffer too small to hold the target, as AAudio's was, must not
    /// leave the sound further and further behind.
    #[test]
    fn a_small_buffer_does_not_drift() {
        let behind = run((192, 96, 0.05), 1.0, 5.0, true).0;
        assert!(behind < 0.2, "{:.0} ms behind after five minutes", behind * 1000.0);
    }

    /// a device with a clock of its own, which plays on a period at a time
    /// while the title makes its next sound, as the real ones do.
    struct Timed {
        capacity: f64,
        period: f64,
        now: f64,
        written: f64,
        started: Option<f64>,
        dry: usize,
    }

    impl Timed {
        fn played(&self) -> f64 {
            self.started.map_or(0.0, |at| ((self.now - at) / self.period).floor() * self.period)
        }
    }

    impl Device for Timed {
        fn queued(&mut self) -> i64 {
            if self.played() > self.written {
                self.dry += 1;
                (self.started, self.written) = (None, 0.0);
            }
            (self.written - self.played()) as i64
        }

        fn write(&mut self, frames: &[[i16; 2]]) {
            let mut left = frames.len() as f64;
            while left > 0.0 {
                let taken = (self.capacity - self.queued() as f64).min(left);
                self.written += taken;
                left -= taken;
                if self.queued() as f64 >= self.capacity {
                    let at = *self.started.get_or_insert(self.now);
                    if left > 0.0 {
                        self.now = at + (((self.now - at) / self.period).floor() + 1.0) * self.period + 0.01;
                    }
                }
            }
        }
    }

    /// a device that holds less than the target, 3039 frames on dArkOS's
    /// RK3566 handhelds, is not taken for a short one: stretched all the
    /// time, the sound ran over a second late and a sixth of it was left out
    #[test]
    fn a_device_under_the_target_keeps_up() {
        for (capacity, period) in [(3039, 759), (4909, 1227), (2048, 512)] {
            for speed in [1.0, 0.97, 0.9, 0.75, 0.6] {
                let mut device = Timed { capacity: capacity as f64, period: period as f64, now: 0.0, written: 0.0, started: None, dry: 0 };
                let mut pacer = Pacer::new(alsa_target(capacity), (1.0, 1.0));
                let (mut made, mut worst) = (0, 0.0f64);
                while device.now < AUDIO_SAMPLE_RATE * 120.0 {
                    let due = |made: usize| made as f64 * 547.0 / speed;
                    device.now = device.now.max(due(made));
                    let mut input = Vec::new();
                    while due(made) <= device.now {
                        input.extend([[1000; 2]; 547]);
                        made += 1;
                    }
                    let behind = pacer.take(&mut device, &input) / AUDIO_SAMPLE_RATE;
                    // settled, the device having filled from empty
                    if device.now > AUDIO_SAMPLE_RATE * 10.0 {
                        worst = worst.max(behind);
                    }
                }
                assert!(worst < 0.3 && pacer.dropped == 0, "{capacity} at {speed}: {:.0} ms behind, {} frames left out", worst * 1000.0, pacer.dropped);
                assert!(speed < 1.0 || pacer.applied == 1.0, "{capacity}: stretched {:.2} at full speed", pacer.applied);
            }
        }
    }

    #[test]
    fn a_roomy_buffer_stays_near_the_target() {
        let behind = run((4096, 96, 0.05), 1.0, 5.0, true).0;
        assert!(behind < 0.2, "{:.0} ms behind after five minutes", behind * 1000.0);
    }

    /// a title running a little fast makes sound faster than it plays, which
    /// is squeezed or left out rather than piled up.
    #[test]
    fn a_fast_title_does_not_drift() {
        let behind = run((4096, 96, 0.05), 1.05, 5.0, true).0;
        assert!(behind < 0.25, "{:.0} ms behind after five minutes", behind * 1000.0);
    }

    /// a title kept slow, as in a video, is stretched before the device
    /// runs dry, not let through as it came until then: ALSA's buffer,
    /// period and target as a Mali handheld has them
    #[test]
    fn a_slow_title_keeps_the_device_playing() {
        for speed in [0.75, 0.6, 0.5] {
            let (_, dry) = run((4909, 1227, 0.15), speed, 2.0, false);
            assert_eq!(dry, 0, "at {speed} the device ran dry {dry} times");
        }
    }

    /// at one to one the sound goes out as it came, a square wave of a
    /// game's music with no splice in it
    #[test]
    fn unstretched_sound_goes_out_as_it_came() {
        let square: Vec<[i16; 2]> = (0..48_000).map(|i| if (i / 37) % 2 == 0 { [6000; 2] } else { [-6000; 2] }).collect();
        let mut stretch = Stretch::default();
        let mut out = Vec::new();
        for chunk in square.chunks(547) {
            stretch.feed(chunk);
            stretch.stretch(1.0, &mut out);
        }
        assert!(out.len() > 40_000);
        assert!(out == square[..out.len()], "spliced at {:?}", out.iter().zip(&square).position(|(a, b)| a != b));
    }

    /// a device that keeps the sound at the target hears it as it came,
    /// a square wave of a game's music with no splice in it
    #[test]
    fn sound_near_the_target_goes_out_as_it_came() {
        struct Steady(Vec<[i16; 2]>);
        impl Device for Steady {
            fn queued(&mut self) -> i64 {
                (AUDIO_SAMPLE_RATE * 0.1) as i64
            }
            fn write(&mut self, frames: &[[i16; 2]]) {
                self.0.extend_from_slice(frames);
            }
        }
        let square: Vec<[i16; 2]> = (0..96_000).map(|i| if (i / 37) % 2 == 0 { [6000; 2] } else { [-6000; 2] }).collect();
        let (mut device, mut pacer) = (Steady(Vec::new()), Pacer::new(0.1, (0.4, 0.1)));
        for chunk in square.chunks(545) {
            pacer.take(&mut device, chunk);
        }
        assert!(device.0.len() > 80_000);
        assert!(device.0 == square[..device.0.len()], "spliced at {:?}", device.0.iter().zip(&square).position(|(a, b)| a != b));
    }

    /// back to one to one after stretching, the sound goes on from where
    /// the last stretched segment left it: a square wave's crossfade there
    /// mixes it with itself, not with its opposite
    #[test]
    fn stretching_then_not_leaves_no_splice() {
        let square: Vec<[i16; 2]> = (0..96_000).map(|i| if (i / 37) % 2 == 0 { [6000; 2] } else { [-6000; 2] }).collect();
        for chunks in [547, 1000, 2000] {
            let (mut stretch, mut out, mut turn) = (Stretch::default(), Vec::new(), 0);
            for (index, chunk) in square.chunks(chunks).enumerate() {
                if index == 40_000 / chunks {
                    turn = out.len();
                }
                stretch.feed(chunk);
                stretch.stretch(if turn == 0 { 1.3 } else { 1.0 }, &mut out);
            }
            let mixed = out[turn..].iter().filter(|sample| sample[0].abs() < 4000).count();
            assert!(out.len() - turn > 40_000 && mixed <= 8, "{mixed} samples mixed down after the turn, chunks of {chunks}");
        }
    }

    #[test]
    fn skipping_leaves_out_only_what_is_pending() {
        let mut stretch = Stretch::default();
        stretch.feed(&[[0; 2]; 1000]);
        assert_eq!(stretch.pending(), 1000);
        assert_eq!(stretch.skip(400), 400);
        assert_eq!(stretch.pending(), 600);
        assert_eq!(stretch.skip(10_000), 600);
        assert_eq!(stretch.pending(), 0);
    }
}
