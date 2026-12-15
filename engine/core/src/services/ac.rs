//! ac:u, the internet connection a title asks for, which there is none of:
//! wireless is on, local play works, and no access point ever answers.
//! what a title needs set up to ask, and the events it waits on, still
//! work.

use zakuro_common::result::errors;

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::System;

/// the configuration a title fills in and hands back.
const CONFIG_SIZE: usize = 0x200;

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    match command {
        // CreateDefaultConfig
        0x0001 => {
            let tls = system.kernel.current().map_or(0, |thread| thread.tls);
            let (destination, capacity) = buffer.static_buffer(&mut system.memory, tls, 0);
            let size = CONFIG_SIZE.min(capacity as usize);
            system.memory.write_bytes(destination, &vec![0; size]);
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::static_buffer(size as u32, 0));
            buffer.set(&mut system.memory, 3, destination);
        }
        // ConnectAsync(process, event, config) / CloseAsync(process, event),
        // both over at once
        0x0004 | 0x0008 => {
            let handle = buffer.get(&mut system.memory, 4);
            if let Some(event) = system.kernel.resolve(handle) {
                system.kernel.signal_event(event);
            }
            buffer.reply(&mut system.memory, command, &[]);
        }
        // GetConnectResult, no access point
        0x0005 => buffer.reply_error(&mut system.memory, command, errors::NOT_CONNECTED.0),
        // CancelConnectAsync / GetCloseResult / GetNZoneBeaconNotFoundEvent
        // / RegisterDisconnectEvent / SetClientVersion
        0x0007 | 0x0009 | 0x002F | 0x0030 | 0x0040 => buffer.reply(&mut system.memory, command, &[]),
        // GetLastErrorCode / GetStatus (none) / GetWifiStatus (not
        // connected) / GetInfraPriority / GetConnectingProxyEnable /
        // IsConnected
        0x000A | 0x000C | 0x000D | 0x0027 | 0x0036 | 0x003E => buffer.reply(&mut system.memory, command, &[0]),
        // SetRequestEulaVersion(major, minor, config), the config back
        0x002D => {
            let (descriptor, source) = (buffer.get(&mut system.memory, 4), buffer.get(&mut system.memory, 5));
            let size = ((descriptor >> 14) as usize).min(CONFIG_SIZE);
            let mut config = vec![0u8; size];
            system.memory.read_bytes(source, &mut config);
            let tls = system.kernel.current().map_or(0, |thread| thread.tls);
            let (destination, capacity) = buffer.static_buffer(&mut system.memory, tls, 0);
            let size = size.min(capacity as usize);
            system.memory.write_bytes(destination, &config[..size]);
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::static_buffer(size as u32, 0));
            buffer.set(&mut system.memory, 3, destination);
        }
        // the access point's details, of which there is none
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::kernel::ipc::Header;
    use crate::kernel::object::KObject;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};

    /// a title that asks to connect hears back at once, and that no
    /// access point took it.
    #[test]
    fn connecting_ends_at_once_without_a_connection() {
        let (mut system, buffer) = system_with_thread();
        let (event, handle) = system.kernel.create_event(crate::kernel::sync::ResetType::OneShot, "connect");
        for (index, word) in [Header::new(0x0004, 0, 6).0, 0x20, 0, 0, handle, 0, 0].into_iter().enumerate() {
            buffer.set(&mut system.memory, index as u32, word);
        }
        handle_request(&mut system, Target::service("ac:u".into(), 0));
        assert_eq!(buffer.get(&mut system.memory, 1), 0);
        assert!(matches!(system.kernel.objects.get(event), Some(KObject::Event(event)) if event.signaled));
        buffer.set(&mut system.memory, 0, Header::new(0x0005, 0, 2).0);
        handle_request(&mut system, Target::service("ac:u".into(), 0));
        assert_eq!(buffer.get(&mut system.memory, 1), zakuro_common::result::errors::NOT_CONNECTED.0);
    }
}
