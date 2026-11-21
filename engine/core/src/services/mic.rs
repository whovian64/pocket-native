//! mic:u, the microphone, which hears nothing: sampling starts and stops, the
//! title's buffer stays the silence it made it with, and gain, power and
//! clamp are kept as the title sets them.

use crate::kernel::ipc::{CommandBuffer, Header};
use crate::kernel::object::{KObject, ObjectId};
use crate::kernel::sync::{Event, ResetType};
use crate::System;

#[derive(Default)]
pub struct MicState {
    /// the event a full buffer would signal, the service's to keep.
    event: Option<ObjectId>,
    sampling: bool,
    gain: u32,
    power: u32,
    clamp: u32,
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    let argument = buffer.get(&mut system.memory, 1) & 0xFF;
    let mic = &mut system.services.mic;
    let value = match command {
        // MapSharedMemory, UnmapSharedMemory, AdjustSampling, SetIirFilterMic,
        // SetAllowShellClosed and SetClientVersion
        0x0001 | 0x0002 | 0x0004 | 0x000C | 0x000F | 0x0010 => None,
        0x0003 | 0x0005 => {
            mic.sampling = command == 0x0003;
            None
        }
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
        let mut request = |system: &mut System, command: u16, args: &[u32]| {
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
}
