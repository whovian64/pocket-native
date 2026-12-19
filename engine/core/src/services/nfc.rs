//! nfc:u, the reader amiibo are read with. the menu puts a dump on it: the
//! parts of it that aren't encrypted, its UID and which figure it is, are
//! read, and it shows as registered to the player under its file's name.
//! the game data a game keeps on it goes in a file of its own, the dump is
//! never written.

use serde::{Deserialize, Serialize};

use std::path::{Path, PathBuf};

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::object::{KObject, ObjectId};
use crate::kernel::sync::ResetType;
use crate::System;

/// the reader's states as GetTagState reports them.
const NOT_INITIALIZED: u32 = 0;
const NOT_SCANNING: u32 = 1;
const SCANNING: u32 = 2;
const IN_RANGE: u32 = 3;
/// taken off, which scanning again starts over from.
const OUT_OF_RANGE: u32 = 4;
/// LoadAmiiboData read it.
const LOADED: u32 = 5;

/// what CommunicationGetStatus reports once the reader is up.
const COMMUNICATION_READY: u32 = 2;

/// a command the reader's state is wrong for, OpenAppData on an amiibo no
/// game set up, and on one another game did.
const INVALID_STATE: u32 = 0xC8A1_7600;
const NO_APP_DATA: u32 = 0xC8A1_7620;
const OTHER_APP: u32 = 0xC8A1_7638;

/// the sizes NTAG215 dumps come in: the tag's 540 bytes, without its two
/// password pages, or with a signature after them.
pub const DUMP_SIZES: [usize; 3] = [532, 540, 572];
/// the game data an amiibo has room for.
const APP_DATA_SIZE: usize = 0xD8;

/// an amiibo on the reader.
#[derive(Serialize, Deserialize)]
pub struct Amiibo {
    uid: [u8; 7],
    /// the identification block: character, variant, figure type, model
    /// number, series and format, as the tag has them.
    id: [u8; 8],
    /// how many times the tag was written, and its figure version.
    writes: u16,
    version: u8,
    nickname: String,
    /// amiibo/data/<UID>.bin, beside the dumps.
    data_file: PathBuf,
    /// the game data's app id and the data, as LoadAmiiboData read them and
    /// writes changed them since.
    app: Option<(u32, Vec<u8>)>,
}

impl Amiibo {
    /// a dump, named after its file, None when it isn't the size of one.
    pub fn open(dump: &Path) -> Option<Amiibo> {
        let bytes = std::fs::read(dump).ok()?;
        let nickname = dump.file_stem()?.to_string_lossy().into_owned();
        Amiibo::parse(&bytes, nickname, &dump.parent()?.join("data"))
    }

    fn parse(bytes: &[u8], nickname: String, data_dir: &Path) -> Option<Amiibo> {
        if !DUMP_SIZES.contains(&bytes.len()) {
            return None;
        }
        // the serial's first three bytes and the four after their check byte
        let mut uid = [0; 7];
        uid[..3].copy_from_slice(&bytes[..3]);
        uid[3..].copy_from_slice(&bytes[4..8]);
        let hex: String = uid.iter().map(|byte| format!("{byte:02X}")).collect();
        Some(Amiibo {
            uid,
            id: bytes[0x54..0x5C].try_into().ok()?,
            writes: u16::from_be_bytes([bytes[0x11], bytes[0x12]]),
            version: bytes[0x13],
            nickname,
            data_file: data_dir.join(format!("{hex}.bin")),
            app: None,
        })
    }

    /// the game data kept for it, none before a game made some: the app id
    /// big endian, as the tag has it, then the data.
    fn read_app(&self) -> Option<(u32, Vec<u8>)> {
        let file = std::fs::read(&self.data_file).ok()?;
        if file.len() != 4 + APP_DATA_SIZE {
            log::warn!("nfc: {} is not an amiibo's game data, left out", self.data_file.display());
            return None;
        }
        Some((u32::from_be_bytes([file[0], file[1], file[2], file[3]]), file[4..].to_vec()))
    }

    fn write_app(&self) {
        let Some((id, data)) = &self.app else { return };
        let mut file = id.to_be_bytes().to_vec();
        file.extend_from_slice(data);
        let part = self.data_file.with_extension("part");
        let written = self.data_file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&part, file)).and_then(|_| std::fs::rename(&part, &self.data_file));
        if let Err(error) = written {
            log::warn!("nfc: could not keep the amiibo's game data in {}, {error}", self.data_file.display());
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct NfcState {
    tag_state: u32,
    /// the tag in range and out of range events.
    events: Option<[ObjectId; 2]>,
    amiibo: Option<Amiibo>,
    /// OpenAppData or InitializeWriteAppData opened its game data.
    app_open: bool,
}

/// puts an amiibo on the reader, or with None takes the one there off. one
/// taken off while the reader saw it leaves it out of range until the title
/// scans again, the next one too, as on a console.
pub fn place(system: &mut System, amiibo: Option<Amiibo>) {
    let nfc = &mut system.services.nfc;
    if let Some(off) = nfc.amiibo.take() {
        log::info!("nfc: {} off the reader", off.nickname);
        if matches!(nfc.tag_state, IN_RANGE | LOADED) {
            (nfc.tag_state, nfc.app_open) = (OUT_OF_RANGE, false);
            signal(system, false);
        }
    }
    let nfc = &mut system.services.nfc;
    if let Some(on) = &amiibo {
        let id: String = on.id.iter().map(|byte| format!("{byte:02x}")).collect();
        log::info!("nfc: {} on the reader, amiibo {id}", on.nickname);
    }
    nfc.amiibo = amiibo;
    if nfc.amiibo.is_some() && nfc.tag_state == SCANNING {
        nfc.tag_state = IN_RANGE;
        signal(system, true);
    }
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    let reply = |system: &mut System, values: &[u32]| buffer.reply(&mut system.memory, command, values);
    let state = system.services.nfc.tag_state;
    // the commands about the tag the reader sees, and about what it read
    let seen = matches!(state, IN_RANGE | LOADED) && system.services.nfc.amiibo.is_some();
    let loaded = state == LOADED && system.services.nfc.amiibo.is_some();
    let open = loaded && system.services.nfc.app_open;
    match command {
        // Initialize
        0x0001 => {
            system.services.nfc.tag_state = NOT_SCANNING;
            reply(system, &[]);
        }
        // Shutdown
        0x0002 => {
            (system.services.nfc.tag_state, system.services.nfc.app_open) = (NOT_INITIALIZED, false);
            reply(system, &[]);
        }
        // StartCommunication and StopCommunication
        0x0003 | 0x0004 => reply(system, &[]),
        // StartTagScanning, which sees an amiibo already there at once
        0x0005 => {
            (system.services.nfc.tag_state, system.services.nfc.app_open) = (SCANNING, false);
            if system.services.nfc.amiibo.is_some() {
                system.services.nfc.tag_state = IN_RANGE;
                signal(system, true);
            }
            reply(system, &[]);
        }
        // StopTagScanning
        0x0006 => {
            (system.services.nfc.tag_state, system.services.nfc.app_open) = (NOT_SCANNING, false);
            for event in events(system) {
                if let Some(KObject::Event(event)) = system.kernel.objects.get_mut(event) {
                    event.signaled = false;
                }
            }
            reply(system, &[]);
        }
        // LoadAmiiboData, the game data as last kept
        0x0007 if seen => {
            let nfc = &mut system.services.nfc;
            if let Some(amiibo) = nfc.amiibo.as_mut() {
                amiibo.app = amiibo.read_app();
            }
            (nfc.tag_state, nfc.app_open) = (LOADED, false);
            reply(system, &[]);
        }
        // ResetTagScanState, back to before LoadAmiiboData
        0x0008 if loaded => {
            (system.services.nfc.tag_state, system.services.nfc.app_open) = (IN_RANGE, false);
            reply(system, &[]);
        }
        // UpdateStoredAmiiboData, what WriteAppData changed onto the tag
        0x0009 if loaded => {
            if let Some(amiibo) = &system.services.nfc.amiibo {
                amiibo.write_app();
            }
            reply(system, &[]);
        }
        // GetTagInRangeEvent and GetTagOutOfRangeEvent
        0x000B | 0x000C => {
            let object = events(system)[command as usize - 0x000B];
            let handle = system.kernel.handles.create(&mut system.kernel.objects, object, "nfc:u event");
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::handles(1));
            buffer.set(&mut system.memory, 3, handle);
        }
        // GetTagState
        0x000D => reply(system, &[state]),
        // CommunicationGetStatus
        0x000F => reply(system, &[COMMUNICATION_READY]),
        // GetTagInfo2 and GetTagInfo, the UID's size, then the UID
        0x0010 | 0x0011 if seen => {
            let uid = system.services.nfc.amiibo.as_ref().map_or([0; 7], |amiibo| amiibo.uid);
            let mut info = vec![0u8; if command == 0x0010 { 0x64 } else { 0x2C }];
            info[..4].copy_from_slice(&[7, 0, 0, 2]);
            info[4..11].copy_from_slice(&uid);
            reply(system, &words(&info));
        }
        // CommunicationGetResult, how the last attempt to talk to the
        // reader went
        0x0012 => reply(system, &[0]),
        // OpenAppData(app id)
        0x0013 if loaded => {
            let wanted = buffer.get(&mut system.memory, 1);
            let nfc = &mut system.services.nfc;
            match nfc.amiibo.as_ref().and_then(|amiibo| amiibo.app.as_ref()) {
                None => buffer.reply_error(&mut system.memory, command, NO_APP_DATA),
                Some(&(id, _)) if id != wanted => buffer.reply_error(&mut system.memory, command, OTHER_APP),
                Some(_) => {
                    nfc.app_open = true;
                    reply(system, &[]);
                }
            }
        }
        // InitializeWriteAppData(app id, size, 0x30 bytes, process id, data),
        // kept at once
        0x0014 if loaded => {
            let (id, size) = (buffer.get(&mut system.memory, 1), buffer.get(&mut system.memory, 2) as usize);
            let address = buffer.get(&mut system.memory, 18);
            let nfc = &mut system.services.nfc;
            if nfc.amiibo.as_ref().is_some_and(|amiibo| amiibo.app.is_some()) {
                buffer.reply_error(&mut system.memory, command, INVALID_STATE);
                return true;
            }
            let mut data = vec![0u8; APP_DATA_SIZE];
            system.memory.read_bytes(address, &mut data[..size.min(APP_DATA_SIZE)]);
            let nfc = &mut system.services.nfc;
            if let Some(amiibo) = nfc.amiibo.as_mut() {
                amiibo.app = Some((id, data));
                amiibo.write_app();
            }
            nfc.app_open = true;
            reply(system, &[]);
        }
        // ReadAppData(size), into the caller's static buffer
        0x0015 if open => {
            let tls = system.kernel.current().map_or(0, |thread| thread.tls);
            let (destination, capacity) = buffer.static_buffer(&mut system.memory, tls, 0);
            let data = system.services.nfc.amiibo.as_ref().and_then(|amiibo| amiibo.app.as_ref()).map_or_else(Vec::new, |(_, data)| data.clone());
            let count = data.len().min(capacity as usize).min(buffer.get(&mut system.memory, 1) as usize);
            if destination != 0 {
                system.memory.write_bytes(destination, &data[..count]);
            }
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::static_buffer(count as u32, 0));
            buffer.set(&mut system.memory, 3, destination);
        }
        // WriteAppData(size, the tag's UID as GetTagInfo gave it, data), on
        // the tag once UpdateStoredAmiiboData comes
        0x0016 if open => {
            let size = buffer.get(&mut system.memory, 1) as usize;
            let tag: Vec<u8> = (2..10).flat_map(|i| buffer.get(&mut system.memory, i).to_le_bytes()).collect();
            let address = buffer.get(&mut system.memory, 11);
            let mut data = vec![0u8; APP_DATA_SIZE];
            system.memory.read_bytes(address, &mut data[..size.min(APP_DATA_SIZE)]);
            let Some(amiibo) = system.services.nfc.amiibo.as_mut().filter(|amiibo| tag[..7] == amiibo.uid && tag[0xA] == 7) else {
                buffer.reply_error(&mut system.memory, command, INVALID_STATE);
                return true;
            };
            if let Some((_, app)) = amiibo.app.as_mut() {
                *app = data;
            }
            reply(system, &[]);
        }
        // GetAmiiboSettings, registered to the player under the file's name
        0x0017 if loaded => {
            let info = system.services.nfc.amiibo.as_ref().map(|amiibo| register_info(system, amiibo)).unwrap_or_default();
            reply(system, &words(&info));
        }
        // GetAmiiboConfig
        0x0018 if loaded => {
            let info = system.services.nfc.amiibo.as_ref().map(|amiibo| common_info(system, amiibo)).unwrap_or_default();
            reply(system, &words(&info));
        }
        // GetAppDataInitStruct, cleared
        0x0019 => reply(system, &[0; 15]),
        // GetModelInfo, the common info's part about the figure
        0x001B if loaded => {
            let mut info = vec![0u8; 0x38];
            if let Some(amiibo) = &system.services.nfc.amiibo {
                info[..8].copy_from_slice(&common_info(system, amiibo)[6..0xE]);
            }
            reply(system, &words(&info));
        }
        // the rest of the tag's commands without a tag, or before it was read
        0x0007..=0x0009 | 0x0010 | 0x0011 | 0x0013..=0x0018 | 0x001B => buffer.reply_error(&mut system.memory, command, INVALID_STATE),
        _ => return false,
    }
    true
}

/// the 0xA8 bytes of GetAmiiboSettings: the owner's Mii, the player's, the
/// nickname, set up in amiibo Settings and with game data once a game made
/// some, set up today.
fn register_info(system: &System, amiibo: &Amiibo) -> Vec<u8> {
    let mut info = vec![0u8; 0xA8];
    info[..0x60].copy_from_slice(&super::mii_selector::console_mii(&system.config.user_name));
    for (i, unit) in amiibo.nickname.encode_utf16().take(10).enumerate() {
        info[0x60 + i * 2..0x62 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    info[0x76] = 1 | (amiibo.app.is_some() as u8) << 1;
    info[0x78..0x7C].copy_from_slice(&today(system));
    info
}

/// the 0x40 bytes of GetAmiiboConfig: written last today, the times the tag
/// was, which figure it is, and the room for game data.
fn common_info(system: &System, amiibo: &Amiibo) -> Vec<u8> {
    let id = &amiibo.id;
    let mut info = vec![0u8; 0x40];
    info[..4].copy_from_slice(&today(system));
    info[4..6].copy_from_slice(&amiibo.writes.to_le_bytes());
    // the character's series, the character and the variant, bytes as the
    // tag has them, then the series, the model number, the figure type
    info[6..9].copy_from_slice(&id[..3]);
    info[9] = id[6];
    info[0xA..0xC].copy_from_slice(&u16::from_be_bytes([id[4], id[5]]).to_le_bytes());
    info[0xC] = id[3];
    info[0xD] = amiibo.version;
    info[0xE..0x10].copy_from_slice(&(APP_DATA_SIZE as u16).to_le_bytes());
    info
}

/// the console's date, the year, month and day.
fn today(system: &System) -> [u8; 4] {
    use chrono::Datelike;
    let millis = system.boot_clock + crate::kernel::thread::ticks_to_nanos(system.cpu.cycles) / 1_000_000;
    let date = chrono::NaiveDate::from_ymd_opt(1900, 1, 1).unwrap_or_default() + chrono::Days::new(millis / 86_400_000);
    let year = (date.year() as u16).to_le_bytes();
    [year[0], year[1], date.month() as u8, date.day() as u8]
}

/// bytes as the words of a reply.
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4).map(|chunk| chunk.iter().rev().fold(0, |word, &byte| word << 8 | byte as u32)).collect()
}

/// the tag came into range or went out of it: that event signals, the
/// other's signal from before goes.
fn signal(system: &mut System, in_range: bool) {
    let [came, went] = events(system);
    let (signaled, cleared) = if in_range { (came, went) } else { (went, came) };
    if let Some(KObject::Event(event)) = system.kernel.objects.get_mut(cleared) {
        event.signaled = false;
    }
    system.kernel.signal_event(signaled);
}

/// the events, made the first time a title asks for one, or a tag comes.
fn events(system: &mut System) -> [ObjectId; 2] {
    if let Some(events) = system.services.nfc.events {
        return events;
    }
    let events = ["nfc:u:TagInRange", "nfc:u:TagOutOfRange"].map(|name| {
        let object = system.kernel.objects.insert(KObject::Event(crate::kernel::sync::Event::new(ResetType::OneShot, name)));
        // the service keeps them, a title closing its handles must not take
        // them away
        system.kernel.objects.add_ref(object);
        object
    });
    system.services.nfc.events = Some(events);
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};
    use zakuro_common::memory_map::TLS_IPC_STATIC_BUFFERS;

    const UID: [u8; 7] = [0x04, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
    /// a made up figure: series 0x01, character 0x23, variant 0x45, a card,
    /// model 0x0678, amiibo series 0x09, format 2.
    const ID: [u8; 8] = [0x01, 0x23, 0x45, 0x01, 0x06, 0x78, 0x09, 0x02];

    /// a dump with nothing but its plain parts, which is all that is read.
    fn dump(folder: &Path, name: &str) -> PathBuf {
        let mut bytes = vec![0u8; 540];
        bytes[..3].copy_from_slice(&UID[..3]);
        bytes[3] = 0x88 ^ UID[0] ^ UID[1] ^ UID[2];
        bytes[4..8].copy_from_slice(&UID[3..]);
        bytes[0x10..0x14].copy_from_slice(&[0xA5, 0x00, 0x07, 0x00]);
        bytes[0x54..0x5C].copy_from_slice(&ID);
        let path = folder.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("pn-nfc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// sends a command, the reply's words after the header.
    fn send(system: &mut System, buffer: &CommandBuffer, command: u16, params: &[u32]) -> Vec<u32> {
        buffer.set(&mut system.memory, 0, Header::new(command, params.len() as u32, 0).0);
        for (i, &param) in params.iter().enumerate() {
            buffer.set(&mut system.memory, i as u32 + 1, param);
        }
        handle_request(system, Target::service("nfc:u".into(), 0));
        let header = buffer.header(&mut system.memory);
        (1..=header.normal_params() + header.translate_params()).map(|i| buffer.get(&mut system.memory, i)).collect()
    }

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn signaled(system: &System, event: ObjectId) -> bool {
        matches!(system.kernel.objects.get(event), Some(KObject::Event(event)) if event.signaled)
    }

    /// only dumps the size of one go on, named after the file, their game
    /// data beside them by UID.
    #[test]
    fn dumps_are_read_for_their_plain_parts() {
        let folder = folder("open");
        let amiibo = Amiibo::open(&dump(&folder, "Mario.bin")).unwrap();
        assert_eq!((amiibo.uid, amiibo.id, amiibo.writes, amiibo.nickname.as_str()), (UID, ID, 7, "Mario"));
        assert_eq!(amiibo.data_file, folder.join("data").join("04112233445566.bin"));
        std::fs::write(folder.join("short.bin"), [0u8; 500]).unwrap();
        assert!(Amiibo::open(&folder.join("short.bin")).is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// an amiibo put on while scanning comes into range, reads as the
    /// figure it is, registered to the player, takes game data a title
    /// makes, keeps what it writes once stored, and goes out of range when
    /// taken off. the dump stays as it was.
    #[test]
    fn an_amiibo_on_the_reader_reads_and_keeps_game_data() {
        let (mut system, buffer) = system_with_thread();
        system.config.user_name = "Player".into();
        let folder = folder("reader");
        let path = dump(&folder, "Mario.bin");
        let before = std::fs::read(&path).unwrap();
        let tls = system.kernel.current().unwrap().tls;
        let page = tls & !0xFFF;

        assert_eq!(send(&mut system, &buffer, 0x0001, &[2]), [0]);
        let in_range = send(&mut system, &buffer, 0x000B, &[])[2];
        assert_ne!(in_range, 0);
        let [came, went] = system.services.nfc.events.unwrap();
        assert_eq!(send(&mut system, &buffer, 0x0005, &[0]), [0]);
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, SCANNING]);
        // nothing there yet, nothing to read
        assert_eq!(send(&mut system, &buffer, 0x0007, &[]), [INVALID_STATE]);

        place(&mut system, Amiibo::open(&path));
        assert!(signaled(&system, came));
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, IN_RANGE]);
        let info = bytes(&send(&mut system, &buffer, 0x0011, &[])[1..]);
        assert_eq!((info.len(), &info[..4], &info[4..11]), (0x2C, &[7, 0, 0, 2][..], &UID[..]));
        assert_eq!(send(&mut system, &buffer, 0x0018, &[]), [INVALID_STATE]);

        assert_eq!(send(&mut system, &buffer, 0x0007, &[]), [0]);
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, LOADED]);
        let config = bytes(&send(&mut system, &buffer, 0x0018, &[])[1..]);
        assert_eq!(config.len(), 0x40);
        assert_eq!(&config[4..0x10], &[7, 0, 0x01, 0x23, 0x45, 0x09, 0x78, 0x06, 0x01, 0x00, 0xD8, 0x00]);
        assert!(u16::from_le_bytes([config[0], config[1]]) >= 2000 && (1..=12).contains(&config[2]) && (1..=31).contains(&config[3]));
        let model = bytes(&send(&mut system, &buffer, 0x001B, &[])[1..]);
        assert_eq!(&model[..8], &config[6..0xE]);
        let settings = bytes(&send(&mut system, &buffer, 0x0017, &[])[1..]);
        assert_eq!(settings.len(), 0xA8);
        let name: Vec<u16> = settings[0x60..0x76].chunks(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        assert_eq!(String::from_utf16_lossy(&name).trim_end_matches('\0'), "Mario");
        assert_eq!(settings[0x76], 1);
        let owner: Vec<u16> = settings[0x1A..0x2E].chunks(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        assert_eq!(String::from_utf16_lossy(&owner).trim_end_matches('\0'), "Player");

        // no game data until a title makes some, then only for its app id
        const APP: u32 = 0x0014_F000;
        assert_eq!(send(&mut system, &buffer, 0x0013, &[APP]), [NO_APP_DATA]);
        assert_eq!(send(&mut system, &buffer, 0x0015, &[0xD8]), [INVALID_STATE]);
        system.memory.write_bytes(page + 0x800, b"MILLION");
        let mut init = vec![APP, 7];
        init.extend([0; 12]);
        init.extend([0x20, 0, Descriptor::static_buffer(7, 0), page + 0x800]);
        assert_eq!(send(&mut system, &buffer, 0x0014, &init)[0], 0);
        let data = folder.join("data").join("04112233445566.bin");
        let kept = std::fs::read(&data).unwrap();
        assert_eq!((&kept[..4], &kept[4..11], kept.len()), (&APP.to_be_bytes()[..], &b"MILLION"[..], 4 + 0xD8));
        assert_eq!(send(&mut system, &buffer, 0x0013, &[APP + 1]), [OTHER_APP]);
        assert_eq!(send(&mut system, &buffer, 0x0013, &[APP]), [0]);

        system.memory.write_bytes(tls + TLS_IPC_STATIC_BUFFERS, &Descriptor::static_buffer(0x100, 0).to_le_bytes());
        system.memory.write_bytes(tls + TLS_IPC_STATIC_BUFFERS + 4, &(page + 0xC00).to_le_bytes());
        assert_eq!(send(&mut system, &buffer, 0x0015, &[0xD8]), [0, Descriptor::static_buffer(0xD8, 0), page + 0xC00]);
        let mut read = [0u8; 0xD8];
        system.memory.read_bytes(page + 0xC00, &mut read);
        assert_eq!(&read[..7], b"MILLION");

        // a write names the tag, and is kept once stored
        system.memory.write_bytes(page + 0x800, b"WRITTEN");
        let mut tag = [0u8; 0x20];
        tag[..7].copy_from_slice(&UID);
        tag[0xA] = 7;
        let mut write = vec![7];
        write.extend(tag.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())));
        write.extend([Descriptor::static_buffer(7, 0), page + 0x800]);
        let mut other = write.clone();
        other[1] ^= 1;
        assert_eq!(send(&mut system, &buffer, 0x0016, &other)[0], INVALID_STATE);
        assert_eq!(send(&mut system, &buffer, 0x0016, &write)[0], 0);
        assert_eq!(&std::fs::read(&data).unwrap()[4..11], b"MILLION");
        assert_eq!(send(&mut system, &buffer, 0x0009, &[0x20, 0])[0], 0);
        assert_eq!(&std::fs::read(&data).unwrap()[4..11], b"WRITTEN");
        assert_eq!(bytes(&send(&mut system, &buffer, 0x0017, &[])[1..])[0x76], 3);

        // taken off, out of range until scanning again
        place(&mut system, None);
        assert!(signaled(&system, went) && !signaled(&system, came));
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, OUT_OF_RANGE]);
        place(&mut system, Amiibo::open(&path));
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, OUT_OF_RANGE]);
        send(&mut system, &buffer, 0x0006, &[]);
        send(&mut system, &buffer, 0x0005, &[0]);
        assert_eq!(send(&mut system, &buffer, 0x000D, &[]), [0, IN_RANGE]);
        assert!(signaled(&system, came));
        send(&mut system, &buffer, 0x0007, &[]);
        assert_eq!(send(&mut system, &buffer, 0x0013, &[APP]), [0]);

        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
