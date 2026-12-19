//! the audio DSP's final mixer, which brings the voices' intermediate mixes
//! together into what the speakers play.

use serde::{Deserialize, Serialize};

use zakuro_cpu::Bus;

use super::dsp_voices::{mix, Frame, QuadFrame, VoiceMix, FRAME_SAMPLES, REGION_STRIDE};
use crate::memory::Memory;

/// bits of the configuration's dirty word.
mod dirty {
    /// one bit per aux bus from here up.
    pub const AUX_BUS_ENABLE: u32 = 1 << 8;
    pub const MASTER_VOLUME: u32 = 1 << 16;
    /// one bit per aux bus from here up.
    pub const AUX_RETURN_VOLUME: u32 = 1 << 24;
    pub const OUTPUT_FORMAT: u32 = 1 << 26;
    pub const LIMITER: u32 = 1 << 27;
}

/// offsets into the configuration.
mod config {
    pub const DIRTY: u32 = 0x00;
    pub const MASTER_VOLUME: u32 = 0x04;
    pub const AUX_RETURN_VOLUME: u32 = 0x08;
    pub const OUTPUT_FORMAT: u32 = 0x16;
    pub const LIMITER: u32 = 0x18;
    pub const AUX_BUS_ENABLE: u32 = 0x28;
}

/// bytes of one intermediate mix a title can process, 4 channels of 32-bit
/// samples.
const AUX_MIX_SIZE: u32 = 4 * FRAME_SAMPLES as u32 * 4;

/// addresses of the structures the mixer uses, in region 0.
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub configuration: u32,
    pub final_samples: u32,
    pub intermediate_samples: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Output {
    Mono,
    Stereo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mixer {
    /// how loud each intermediate mix comes out, the first being the master
    /// volume and the others the aux returns.
    volume: [f32; 3],
    /// whether mixes 1 and 2 go through the title first, for its effects.
    aux: [bool; 2],
    output: Output,
    limiter: bool,
}

impl Default for Mixer {
    fn default() -> Self {
        Mixer { volume: [0.0; 3], aux: [false; 2], output: Output::Stereo, limiter: false }
    }
}

impl Mixer {
    /// reads the configuration the title wrote last, in region read.
    pub fn read_config(&mut self, memory: &mut Memory, layout: Layout, read: u32) {
        self.parse_config(memory, layout.configuration + read * REGION_STRIDE);
    }

    /// whether the title processes mix 1 or 2 itself, which then passes
    /// through its memory every frame.
    pub fn uses_aux(&self) -> bool {
        self.aux.contains(&true)
    }

    /// the volumes and output, for a final mix made away from the mixer.
    pub fn levels(&self) -> Levels {
        Levels { volume: self.volume, output: self.output, limiter: self.limiter }
    }

    /// mixes 1 and 2 go out to the title when it processes them, made from
    /// the voices into region write, and what it made of the last ones comes
    /// back from region read: None for a mix it leaves alone.
    pub fn exchange(&self, memory: &mut Memory, layout: Layout, read: u32, voices: &[VoiceMix]) -> [Option<QuadFrame>; 2] {
        if !self.uses_aux() {
            return [None, None];
        }
        let write = 1 - read;
        let (from, to) = (layout.intermediate_samples + read * REGION_STRIDE, layout.intermediate_samples + write * REGION_STRIDE);
        let mixes = mix(voices, [false, self.aux[0], self.aux[1]]);
        std::array::from_fn(|aux| {
            let offset = aux as u32 * AUX_MIX_SIZE;
            self.aux[aux].then(|| {
                // a block each way, rather than a page lookup a sample
                let mut bytes = [0u8; AUX_MIX_SIZE as usize];
                memory.read_bytes(from + offset, &mut bytes);
                let processed = std::array::from_fn(|sample| {
                    std::array::from_fn(|channel| {
                        let at = sample_at(channel, sample) as usize;
                        i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
                    })
                });
                for (sample, values) in mixes[aux + 1].iter().enumerate() {
                    for (channel, &value) in values.iter().enumerate() {
                        let at = sample_at(channel, sample) as usize;
                        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
                    }
                }
                memory.write_bytes(to + offset, &bytes);
                processed
            })
        })
    }

    fn parse_config(&mut self, memory: &mut Memory, base: u32) {
        let flags = memory.read32(base + config::DIRTY);
        if flags == 0 {
            return;
        }
        let before = (self.volume, self.aux, self.output, self.limiter);
        let volume = |memory: &mut Memory, offset: u32| {
            let volume = f32::from_bits(memory.read32(base + offset));
            if volume.is_finite() { volume } else { 0.0 }
        };
        if flags & dirty::MASTER_VOLUME != 0 {
            self.volume[0] = volume(memory, config::MASTER_VOLUME);
        }
        for aux in 0..2 {
            if flags & (dirty::AUX_RETURN_VOLUME << aux) != 0 {
                self.volume[aux + 1] = volume(memory, config::AUX_RETURN_VOLUME + aux as u32 * 4);
            }
            if flags & (dirty::AUX_BUS_ENABLE << aux) != 0 {
                self.aux[aux] = memory.read16(base + config::AUX_BUS_ENABLE + aux as u32 * 2) != 0;
            }
        }
        if flags & dirty::OUTPUT_FORMAT != 0 {
            // surround comes out as stereo
            self.output = if memory.read16(base + config::OUTPUT_FORMAT) == 0 { Output::Mono } else { Output::Stereo };
        }
        if flags & dirty::LIMITER != 0 {
            self.limiter = memory.read16(base + config::LIMITER) != 0;
        }
        if before != (self.volume, self.aux, self.output, self.limiter) {
            log::debug!(
                "dsp: mixer volumes {:?}, aux buses {:?}, {:?} output, limiter {}",
                self.volume, self.aux, self.output, if self.limiter { "on" } else { "off" }
            );
        }
        memory.write32(base + config::DIRTY, 0);
    }
}

/// where a sample of a channel sits in a mix the title processes, channel
/// by channel.
fn sample_at(channel: usize, sample: usize) -> u32 {
    ((channel * FRAME_SAMPLES + sample) * 4) as u32
}

/// the mixer's volumes, output format and limiter.
#[derive(Debug, Clone, Copy)]
pub struct Levels {
    volume: [f32; 3],
    output: Output,
    limiter: bool,
}

/// the DSP's soft clipping, on while the title has it on: a sample past
/// three quarters of full scale bends towards full scale instead of being cut
/// off there, each on its own, so nothing quieter changes.
fn soft_clip(sample: f32) -> f32 {
    const KNEE: f32 = 24576.0;
    const ROOM: f32 = 32767.0 - KNEE;
    let over = sample.abs() - KNEE;
    if over <= 0.0 { sample } else { (KNEE + ROOM * (over / ROOM).tanh()).copysign(sample) }
}

/// what the speakers play of the voices' mixes, with what the title made
/// of those it processes in their place.
pub fn final_from(voices: &[VoiceMix], processed: [Option<QuadFrame>; 2], levels: Levels) -> Frame {
    let mut mixes = mix(voices, [true, processed[0].is_none(), processed[1].is_none()]);
    for (mix, processed) in mixes[1..].iter_mut().zip(processed) {
        if let Some(processed) = processed {
            *mix = processed;
        }
    }
    final_mix(&mixes, levels)
}

/// what the speakers play of the three intermediate mixes.
fn final_mix(mixes: &[QuadFrame; 3], levels: Levels) -> Frame {
    let mut sums = [[0.0f32; 2]; FRAME_SAMPLES];
    for (volume, mix) in levels.volume.iter().zip(mixes) {
        downmix(&mut sums, mix, *volume, levels.output);
    }
    sums.map(|pair| pair.map(|sample| (if levels.limiter { soft_clip(sample) } else { sample } as i32).clamp(-32768, 32767) as i16))
}

/// puts what was played where the title can read it, in region write.
pub fn write_final(memory: &mut Memory, layout: Layout, write: u32, frame: &Frame) {
    let mut bytes = [0u8; FRAME_SAMPLES * 4];
    for (to, pair) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(frame) {
        let ([a, b], [c, d]) = (pair[0].to_le_bytes(), pair[1].to_le_bytes());
        *to = [a, b, c, d];
    }
    memory.write_bytes(layout.final_samples + write * REGION_STRIDE, &bytes);
}

/// adds a four channel mix to the stereo sums at a volume.
fn downmix(sums: &mut [[f32; 2]; FRAME_SAMPLES], mix: &QuadFrame, volume: f32, output: Output) {
    for (out, sample) in sums.iter_mut().zip(mix) {
        let [a, b, c, d] = sample.map(|s| s as f32 * volume);
        let (left, right) = match output {
            Output::Mono => ((a + b + c + d) / 2.0, (a + b + c + d) / 2.0),
            Output::Stereo => (a + c, b + d),
        };
        out[0] += left;
        out[1] += right;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_come_down_to_stereo_at_their_volume() {
        let mut sums = [[0.0f32; 2]; FRAME_SAMPLES];
        let mix = [[1000, 2000, 300, 400]; FRAME_SAMPLES];
        downmix(&mut sums, &mix, 0.5, Output::Stereo);
        assert_eq!(sums[0], [650.0, 1200.0]);
        downmix(&mut sums, &mix, 0.5, Output::Mono);
        assert_eq!(sums[0], [650.0 + 925.0, 1200.0 + 925.0]);
    }

    #[test]
    fn the_output_clips_instead_of_wrapping() {
        let mixes = [[[30000, -30000, 0, 0]; FRAME_SAMPLES], [[10000, -10000, 0, 0]; FRAME_SAMPLES], [[0; 4]; FRAME_SAMPLES]];
        let levels = Levels { volume: [1.0, 1.0, 0.0], output: Output::Stereo, limiter: false };
        assert_eq!(final_mix(&mixes, levels)[0], [32767, -32768]);
    }

    #[test]
    fn soft_clipping_bends_only_what_is_loud() {
        let loud = std::array::from_fn(|i| [[40000, 30000, 20000][i % 3], -40000, 0, 0]);
        let mixes = [loud, [[0; 4]; FRAME_SAMPLES], [[0; 4]; FRAME_SAMPLES]];
        let mut levels = Levels { volume: [1.0, 0.0, 0.0], output: Output::Stereo, limiter: false };
        assert_eq!(final_mix(&mixes, levels)[..3].iter().map(|pair| pair[0]).collect::<Vec<_>>(), [32767, 30000, 20000]);
        levels.limiter = true;
        let soft = final_mix(&mixes, levels);
        // under full scale, louder still louder, the quiet one as it was
        assert!(soft[0][0] < 32767 && soft[0][0] > soft[1][0] && soft[1][0] > 24576 && soft[1][0] < 30000, "{:?}", &soft[..3]);
        assert_eq!((soft[2][0], soft[0][1]), (20000, -soft[0][0]));
    }
}
