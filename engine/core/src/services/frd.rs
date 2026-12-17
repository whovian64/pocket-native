//! frd:u, the friend list and this console's own friend details. the
//! console keeps them itself and answers offline too, as one that never
//! logged in and has no friends. Online, logging in and a game's own
//! login go to NASC (see [crate::nasc]).

use std::sync::mpsc::Receiver;

use zakuro_common::result::errors;

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::object::ObjectId;
use crate::nasc::Answer;
use crate::services::cfg::REGION_USA;
use crate::System;

/// what GetGameAuthenticationData hands back: result, HTTP status, the
/// server's address (32), its port, padding, a word, the token (256) and
/// the server's time.
const AUTHENTICATION_SIZE: usize = 0x138;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct FrdState {
    logged_in: bool,
    last: u32,
    authentication: Vec<u8>,
    /// a login on its way, the event to signal and whether it is the game's
    #[serde(skip)]
    pending: Option<(Receiver<Result<Answer, String>>, ObjectId, bool)>,
}

/// starts a login with NASC, which signals event once answered.
fn login(system: &mut System, event: Option<ObjectId>, fields: Vec<(&'static str, Vec<u8>)>, game: bool) {
    let url = std::env::var("ZAKURO_NASC").ok().filter(|_| system.services.ac.connected);
    let Some(event) = event else { return };
    let (sender, receiver) = std::sync::mpsc::channel();
    match url {
        Some(url) => {
            std::thread::spawn(move || sender.send(crate::nasc::login(&url, &fields)));
        }
        None => {
            let _ = sender.send(Err("no server".into()));
        }
    }
    system.services.frd.pending = Some((receiver, event, game));
}

/// the console's own details NASC asks for, none of them unique to it.
fn fields(system: &System, game: &str, title: u64, sdk: String, name: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mac = system.config.identity.unwrap_or_default();
    let time = chrono::Utc::now().format("%y%m%d%H%M%S").to_string();
    [
        ("gameid", game.to_owned()),
        ("sdkver", sdk),
        ("titleid", format!("{title:016X}")),
        ("gamever", "0000".into()),
        ("mediatype", "0".into()),
        ("makercd", "00".into()),
        ("unitcd", "2".into()),
        ("macadr", mac.iter().map(|byte| format!("{byte:02x}")).collect()),
        ("bssid", "000000000000".into()),
        ("apinfo", "01:0000000000".into()),
        ("servertype", "L1".into()),
        ("fpdver", "000B".into()),
        ("devtime", time),
        ("lang", format!("{:02X}", system.config.language)),
        ("region", format!("{:02X}", system.config.region)),
        ("action", "LOGIN".into()),
    ]
    .into_iter()
    .map(|(name, value)| (name, value.into_bytes()))
    .chain((!name.is_empty()).then(|| ("ingamesn", name.to_vec())))
    .collect()
}

/// an answered login: logged in, or the game's server to go to.
pub fn tick(system: &mut System) {
    let Some((receiver, event, game)) = &system.services.frd.pending else { return };
    let (event, game) = (*event, *game);
    let Ok(answer) = receiver.try_recv() else { return };
    system.services.frd.pending = None;
    let frd = &mut system.services.frd;
    match answer {
        Ok(answer) => {
            log::info!("frd: NASC answered {} with {:?}", answer.returncd, answer.locator);
            frd.last = if answer.returncd == 1 { 0 } else { errors::NOT_CONNECTED.0 };
            if game {
                let mut data = vec![0u8; AUTHENTICATION_SIZE];
                let (host, port) = answer.locator.clone().unwrap_or_default();
                data[0..4].copy_from_slice(&answer.returncd.to_le_bytes());
                data[4..8].copy_from_slice(&200u32.to_le_bytes());
                data[8..8 + host.len().min(31)].copy_from_slice(&host.as_bytes()[..host.len().min(31)]);
                data[40..42].copy_from_slice(&port.to_le_bytes());
                data[48..48 + answer.token.len().min(255)].copy_from_slice(&answer.token.as_bytes()[..answer.token.len().min(255)]);
                frd.authentication = data;
            } else {
                frd.logged_in = answer.returncd == 1;
            }
        }
        Err(error) => {
            log::warn!("frd: no login, {error}");
            frd.last = errors::NOT_CONNECTED.0;
        }
    }
    system.kernel.signal_event(event);
}

/// the platform a profile names, the 3DS.
const PLATFORM_CTR: u32 = 2;

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    let (region, language) = (system.config.region, system.config.language);
    let user_name = system.config.user_name.clone();
    let tls = system.kernel.current().map_or(0, |thread| thread.tls);
    match command {
        // Login(event), as the friends module, with its own id
        0x0003 if system.services.ac.connected => {
            let event = system.kernel.resolve(buffer.get(&mut system.memory, 2));
            let title = 0x0004_0130_0000_3202;
            let fields = fields(system, "00003200", title, "000000".into(), &[]);
            login(system, event, fields, false);
            buffer.reply(&mut system.memory, command, &[]);
            return true;
        }
        // RequestGameAuthentication(game id, screen name, sdk major, minor,
        // process, event)
        0x0028 if system.services.ac.connected => {
            let words: Vec<u32> = (0..14).map(|index| buffer.get(&mut system.memory, index)).collect();
            log::debug!("frd: RequestGameAuthentication {words:08X?}");
            let name: Vec<u8> = words[2..8].iter().flat_map(|word| word.to_le_bytes()).collect();
            let event = system.kernel.resolve(words[1 + header.normal_params() as usize + 3]);
            let title = system.kernel.program_id;
            let fields = fields(system, &format!("{:08X}", words[1]), title, "000000".into(), &name);
            login(system, event, fields, true);
            buffer.reply(&mut system.memory, command, &[]);
            return true;
        }
        // GetGameAuthenticationData, to static buffer 0
        0x0029 if !system.services.frd.authentication.is_empty() => {
            let data = system.services.frd.authentication.clone();
            let (destination, capacity) = buffer.static_buffer(&mut system.memory, tls, 0);
            let size = data.len().min(capacity as usize);
            system.memory.write_bytes(destination, &data[..size]);
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::static_buffer(size as u32, 0));
            buffer.set(&mut system.memory, 3, destination);
            return true;
        }
        _ => {}
    }
    let logged_in = system.services.frd.logged_in as u32;
    let last = system.services.frd.last;
    let memory = &mut system.memory;
    match command {
        // HasLoggedIn and IsOnline
        0x0001 | 0x0002 => buffer.reply(memory, command, &[logged_in]),
        // Logout, AttachToEventNotification, SetNotificationMask and
        // SetClientSdkVersion
        0x0004 | 0x0020 | 0x0021 | 0x0032 => buffer.reply(memory, command, &[]),
        // GetMyFriendKey, a principal id, padding and a friend code seed,
        // none of which a console that never logged in has
        0x0005 => buffer.reply(memory, command, &[0; 4]),
        // GetMyPreference, private, showing neither game
        0x0006 => buffer.reply(memory, command, &[0; 3]),
        // GetMyProfile, region, country, area and language, then platform
        0x0007 => {
            let country: u32 = if region == REGION_USA { 49 } else { 110 };
            let first = region as u32 | country << 8 | (language as u32) << 24;
            buffer.reply(memory, command, &[first, PLATFORM_CTR]);
        }
        // GetMyPresence, into a static buffer that stays as it is
        0x0008 => buffer.reply(memory, command, &[]),
        // GetMyScreenName, the user's name in eleven UTF-16 units
        0x0009 => {
            let mut name = [0u8; 24];
            for (i, unit) in user_name.encode_utf16().take(10).enumerate() {
                name[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
            }
            let words: Vec<u32> = name.as_chunks::<4>().0.iter().map(|&w| u32::from_le_bytes(w)).collect();
            buffer.reply(memory, command, &words);
        }
        // GetMyMii, the console's own Mii, the one the Mii selector picks
        0x000A => {
            let mii = crate::services::mii_selector::console_mii(&user_name);
            let words: Vec<u32> = mii.as_chunks::<4>().0.iter().map(|&w| u32::from_le_bytes(w)).collect();
            buffer.reply(memory, command, &words);
        }
        // GetMyLocalAccountId
        0x000B => buffer.reply(memory, command, &[1]),
        // GetMyPlayingGame and GetMyFavoriteGame, a title id, its version
        // and a word more
        0x000C | 0x000D => buffer.reply(memory, command, &[0; 4]),
        // GetMyNcPrincipalId
        0x000E => buffer.reply(memory, command, &[0]),
        // GetMyComment
        0x000F => buffer.reply(memory, command, &[0; 9]),
        // GetMyPassword(size), the friend account's password, which a
        // console with no account data has none of
        0x0010 => {
            let size = buffer.get(memory, 1).min(0x100);
            let (destination, capacity) = buffer.static_buffer(memory, tls, 0);
            let size = size.min(capacity);
            memory.write_bytes(destination, &vec![0; size as usize]);
            buffer.set(memory, 0, Header::new(command, 1, 2).0);
            buffer.set(memory, 1, 0);
            buffer.set(memory, 2, Descriptor::static_buffer(size, 0));
            buffer.set(memory, 3, destination);
        }
        // GetFriendKeyList and GetEventNotification, none
        0x0011 | 0x0022 => buffer.reply(memory, command, &[0]),
        // lookups on friends the title names, of which it has none to name
        0x0012..=0x001A => buffer.reply(memory, command, &[]),
        // IsIncludedInFriendList
        0x001B => buffer.reply(memory, command, &[0]),
        // UnscrambleLocalFriendCode(count, codes), each code of a player met
        // in local play, or zero for one not on the list, which is all
        0x001C => {
            let count = buffer.get(memory, 1).min(0x100);
            let (destination, capacity) = buffer.static_buffer(memory, tls, 0);
            let size = (count * 8).min(capacity);
            memory.write_bytes(destination, &vec![0; size as usize]);
            buffer.set(memory, 0, Header::new(command, 1, 2).0);
            buffer.set(memory, 1, 0);
            buffer.set(memory, 2, Descriptor::static_buffer(size, 0));
            buffer.set(memory, 3, destination);
        }
        // UpdateGameModeDescription and UpdateGameMode, presence that goes
        // nowhere offline
        0x001D | 0x001E => buffer.reply(memory, command, &[]),
        // GetLastResponseResult, what the last request to the servers got
        0x0023 if logged_in == 1 => buffer.reply(memory, command, &[last]),
        0x0023 => buffer.reply(memory, command, &[errors::NOT_CONNECTED.0]),
        // ResultToErrorCode, no code to show
        0x0027 => buffer.reply(memory, command, &[0]),
        _ => return false,
    }
    true
}
