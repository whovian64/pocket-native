//! mic:u, the microphone, which hears silence, or the player blowing into it
//! while a button says so: the samples go into the title's shared block as
//! the console's would, the offset in its last word moving on, and gain,
//! power and clamp are kept as the title sets them.

use serde::{Deserialize, Serialize};

use crate::kernel::ipc::{CommandBuffer, Header};
use crate::kernel::object::{KObject, ObjectId};
use crate::kernel::sync::{Event, ResetType};
use crate::System;

#[derive(Default, Serialize, Deserialize)]
pub struct MicState {
    /// the event a full buffer would signal, the service's to keep.
    event: Option<ObjectId>,
    /// the shared block and its size, as the title mapped it.
    memory: Option<(ObjectId, u32)>,
    sampling: bool,
    /// encoding, sample rate, the samples' start and size in the block,
    /// looped, how far in, and the bytes of a frame not written yet.
    encoding: u32,
    rate: u32,
    start: u32,
    size: u32,
    looped: bool,
    offset: u32,
    owed: f64,
    gain: u32,
    power: u32,
    clamp: u32,
    /// the last random number, and the breath's rumble made out of them.
    noise: u32,
    rumble: f32,
}

impl MicState {
    /// a sample at a rate, signed: a breath on the microphone, loud noise
    /// with most of it under 300 Hz, or silence.
    fn sample(&mut self, blow: bool, hz: f64) -> i16 {
        if !blow {
            return 0;
        }
        self.noise ^= if self.noise == 0 { 0x2545_F491 } else { self.noise << 13 };
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        let white = self.noise as i32 as f32 / i32::MAX as f32;
        let kept = 1.0 - (-std::f32::consts::TAU * 300.0 / hz as f32).exp();
        self.rumble += (white - self.rumble) * kept;
        // as loud as before the high part was cut
        (self.rumble / (kept / (2.0 - kept)).sqrt() * i16::MAX as f32) as i16
    }
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    let argument = buffer.get(&mut system.memory, 1) & 0xFF;
    let mic = &mut system.services.mic;
    let value = match command {
        // MapSharedMemory(size, handle)
        0x0001 => {
            let (size, handle) = (buffer.get(&mut system.memory, 1), buffer.get(&mut system.memory, 3));
            // the service holds on to the block, a title closing its handle
            // must not hand it to another
            let memory = system.kernel.resolve(handle).map(|object| (object, size));
            if let Some((object, _)) = memory {
                system.kernel.objects.add_ref(object);
            }
            if let Some((old, _)) = std::mem::replace(&mut system.services.mic.memory, memory) {
                system.kernel.objects.release(old);
            }
            None
        }
        0x0002 => {
            if let Some((old, _)) = mic.memory.take() {
                system.kernel.objects.release(old);
            }
            None
        }
        // StartSampling(encoding, rate, offset, size, loop)
        0x0003 => {
            let words: Vec<u32> = (1..=5).map(|i| buffer.get(&mut system.memory, i)).collect();
            let mic = &mut system.services.mic;
            (mic.encoding, mic.rate, mic.start, mic.size, mic.looped) = (words[0] & 0xFF, words[1] & 0xFF, words[2], words[3], words[4] & 0xFF != 0);
            (mic.sampling, mic.offset, mic.owed) = (true, 0, 0.0);
            log::info!("microphone: listening, encoding {}, rate {}, {:#X} bytes", mic.encoding, mic.rate, mic.size);
            None
        }
        0x0004 => {
            mic.rate = argument;
            None
        }
        0x0005 => {
            mic.sampling = false;
            None
        }
        // SetIirFilterMic, SetAllowShellClosed and SetClientVersion
        0x000C | 0x000F | 0x0010 => None,
        0x0006 => Some(mic.sampling as u32),
        0x0008 => {
            mic.gain = argument;
            None
        }
        0x0009 => Some(mic.gain),
        0x000A => {
            mic.power = argument;
            None
        }
        0x000B => Some(mic.power),
        0x000D => {
            mic.clamp = argument;
            None
        }
        0x000E => Some(mic.clamp),
        // GetBufferFullEvent, a handle of its own each time
        0x0007 => {
            let kernel = &mut system.kernel;
            let event = *mic.event.get_or_insert_with(|| {
                let event = kernel.objects.insert(KObject::Event(Event::new(ResetType::OneShot, "MIC:BufferFull")));
                kernel.objects.add_ref(event);
                event
            });
            let handle = kernel.handles.create(&mut kernel.objects, event, "mic:u buffer full");
            buffer.reply_with_handle(&mut system.memory, command, handle);
            return true;
        }
        _ => return false,
    };
    buffer.reply(&mut system.memory, command, value.as_slice());
    true
}

/// a frame's samples into the shared block while sampling: the console
/// writes every 15 samples, a frame's worth at once does for a title.
pub fn update(system: &mut System) {
    let blow = system.services.hid.input.blow;
    let mic = &mut system.services.mic;
    let Some((object, block)) = mic.memory.filter(|_| mic.sampling) else { return };
    let Some((paddr, block)) = (match system.kernel.objects.get(object) {
        Some(KObject::SharedMemory(memory)) => Some((memory.paddr, block.min(memory.size))),
        _ => None,
    }) else {
        return;
    };
    let room = mic.size.min(block.saturating_sub(mic.start).saturating_sub(4));
    let wide = mic.encoding & 1 == 1;
    let hz = [32728.0, 16364.0, 10909.0, 8182.0][mic.rate as usize & 3];
    mic.owed += hz * if wide { 2.0 } else { 1.0 } / 60.0;
    let mut bytes = mic.owed as u32 & !(wide as u32);
    mic.owed -= bytes as f64;
    // unsigned samples have silence at the middle value
    let middle: u16 = if mic.encoding < 2 { 0x8000 } else { 0 };
    while bytes > 0 && room > 0 {
        if mic.offset >= room {
            if !mic.looped {
                break;
            }
            mic.offset = 0;
        }
        let run = bytes.min(room - mic.offset);
        let fill: Vec<u8> = if wide {
            (0..run / 2).flat_map(|_| (mic.sample(blow, hz) as u16 ^ middle).to_le_bytes()).collect()
        } else {
            (0..run).map(|_| ((mic.sample(blow, hz) as u16 ^ middle) >> 8) as u8).collect()
        };
        system.memory.write_physical(paddr + mic.start + mic.offset, &fill);
        (mic.offset, bytes) = (mic.offset + run, bytes - run);
    }
    if mic.looped && mic.offset >= room {
        mic.offset = 0;
    }
    if block >= 4 {
        system.memory.write_physical(paddr + block - 4, &mic.offset.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};

    /// a title asking for the event gets one it can wait on, not handle
    /// zero, and sampling reads back as it set it.
    #[test]
    fn the_event_is_a_live_handle_and_sampling_reads_back() {
        let (mut system, buffer) = system_with_thread();
        let request = |system: &mut System, command: u16, args: &[u32]| {
            buffer.set(&mut system.memory, 0, Header::new(command, args.len() as u32, 0).0);
            for (i, &arg) in args.iter().enumerate() {
                buffer.set(&mut system.memory, i as u32 + 1, arg);
            }
            handle_request(system, Target::service("mic:u".into(), 0));
        };
        request(&mut system, 0x0007, &[]);
        let handle = buffer.get(&mut system.memory, 3);
        assert!(system.kernel.resolve(handle).is_some());
        request(&mut system, 0x0003, &[0, 3, 0, 0x1000, 1]);
        request(&mut system, 0x0006, &[]);
        assert_eq!((buffer.get(&mut system.memory, 1), buffer.get(&mut system.memory, 2)), (0, 1));
    }

    /// a title polling the offset in the block's last word sees it move on
    /// while sampling, round its buffer when looped, and stop at its end
    /// when not.
    #[test]
    fn sampling_moves_the_offset_on() {
        use crate::kernel::object::SharedMemory;
        let (mut system, buffer) = system_with_thread();
        let block = system.memory.phys.allocate(crate::memory::MemoryRegion::Base, 0x1000).unwrap();
        let object = system.kernel.objects.insert(KObject::SharedMemory(SharedMemory { name: "mic".into(), address: 0, size: 0x1000, paddr: block.addr, mapped_at: None }));
        let handle = system.kernel.handles.create(&mut system.kernel.objects, object, "mic");
        let request = |system: &mut System, words: &[u32]| {
            for (i, word) in words.iter().enumerate() {
                buffer.set(&mut system.memory, i as u32, *word);
            }
            handle_request(system, Target::service("mic:u".into(), 0));
        };
        let offset = |system: &mut System| {
            let mut word = [0u8; 4];
            system.memory.read_physical(block.addr + 0x1000 - 4, &mut word);
            u32::from_le_bytes(word)
        };
        request(&mut system, &[0x0001_0042, 0x1000, 0, handle]);
        // StartSampling(signed 16-bit, 8182 Hz, at 0, 0x800 bytes, looped)
        request(&mut system, &[0x0003_0140, 3, 3, 0, 0x800, 1]);
        update(&mut system);
        assert_eq!(offset(&mut system), 272);
        for _ in 0..7 {
            update(&mut system);
        }
        assert_eq!(offset(&mut system), 2180 - 0x800);
        // not looped, at 32728 Hz unsigned 8-bit it stops at the buffer's end
        request(&mut system, &[0x0003_0140, 0, 0, 0x10, 0x800, 0]);
        for _ in 0..10 {
            update(&mut system);
        }
        assert_eq!(offset(&mut system), 0x800);
        let mut sample = [0u8; 1];
        system.memory.read_physical(block.addr + 0x10, &mut sample);
        assert_eq!(sample[0], 0x80);
        // blowing is loud, both ways from the middle, and stops with the button
        let heard = |system: &mut System| {
            request(system, &[0x0003_0140, 0, 0, 0, 0x200, 1]);
            update(system);
            let mut samples = [0u8; 0x200];
            system.memory.read_physical(block.addr, &mut samples);
            (samples.iter().copied().min().unwrap(), samples.iter().copied().max().unwrap())
        };
        system.services.hid.input.blow = true;
        let (low, high) = heard(&mut system);
        assert!(low < 0x30 && high > 0xD0, "{low:X} to {high:X}");
        system.services.hid.input.blow = false;
        assert_eq!(heard(&mut system), (0x80, 0x80));
    }
}
