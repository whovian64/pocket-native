// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! dlp:SRVR and dlp:FKCL, Download Play's session: a title hosts it, others
//! find it in a scan and join, those with a card of their own as fake
//! clients that download nothing, and the host then tells them all the
//! passphrase of the network it plays on. it runs on nwm::UDS, its packets
//! laid out as Azahar's. nothing here knows any game.

use serde::{Deserialize, Serialize};

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::thread::nanos_to_ticks;
use crate::services::uds::{self, CLIENT, CLIENT_CONNECTION, CONNECTING, EVERY_NODE, HOST, HOST_NODE};
use crate::services::uds_frames::{self as frames, network, NodeInfo};
use crate::wireless::{self, Mac};
use crate::System;
use zakuro_common::result::{Level, Module, ResultCode, Summary};

const COMM_ID: u32 = 0x2810;
const BROADCAST_CHANNEL: u8 = 1;
const CLIENT_CHANNEL: u8 = 2;
const CHANNEL_HANDLE: u32 = 0x0421;
const CHILD_HIGH: u64 = 0x0004_0001_0000_0000;
const BLOCK_SIZE: u32 = 1440 * 182;
const TITLE_INFO_SIZE: usize = 0x13A8;
const SERVER_INFO_SIZE: usize = 0x298;
const BROADCAST_SIZES: [usize; 5] = [768, 1448, 1448, 1448, 1464];
const ICON_PARTS: [(usize, usize); 4] = [(448, 0x9C), (16, 0x2CC), (16, 0x2CC), (16, 0x2CC)];

/// the title's broadcast every half second, the rest again every tenth
/// until answered.
const BROADCAST_TICKS: u64 = nanos_to_ticks(500_000_000);
const RESEND_TICKS: u64 = nanos_to_ticks(100_000_000);

const BROADCAST: u8 = 1;
const AUTH: u8 = 2;
const START_DISTRIBUTION: u8 = 3;
const FINISH_DISTRIBUTION: u8 = 5;
const START_GAME: u8 = 6;

const SERVER_INITIALIZED: u32 = 1;
const ACCEPTING: u32 = 2;
const WAITING_FOR_DISTRIBUTION: u32 = 6;
const NEED_PASSPHRASE: u32 = 8;
const COMPLETE: u32 = 9;

const CLIENT_INITIALIZED: u32 = 1;
const SCANNING: u32 = 2;
const JOINED: u32 = 5;
const DOWNLOADING: u32 = 6;
const WAITING_FOR_SERVER: u32 = 7;
const WAITING_FOR_ACCEPT: u32 = 64;

const fn dlp(level: Level, summary: Summary, description: u32) -> u32 {
    ResultCode::new(level, summary, Module::Dlp, description).0
}
const WRONG_STATE: u32 = dlp(Level::Usage, Summary::InvalidState, 1);
const NO_DATA: u32 = dlp(Level::Status, Summary::NotFound, 1007);
const OUT_OF_RANGE: u32 = dlp(Level::Permanent, Summary::InvalidArgument, 1021);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Guest {
    #[default]
    Absent,
    NeedsAuth,
    NeedsAuthAck,
    Accepted,
    NeedsDistributeAck,
    NoContent,
    DistributeDone,
    SentPassphrase,
}

/// a client of the session, as its host sees it.
#[derive(Default, Clone, Copy, Serialize, Deserialize)]
struct GuestState {
    phase: Guest,
    sequence: u8,
    reply: [u8; 2],
    next_send: u64,
}

impl GuestState {
    fn status(&self, node: u16) -> u32 {
        let state = match self.phase {
            Guest::Absent => CLIENT_INITIALIZED,
            Guest::NeedsAuth | Guest::NeedsAuthAck => WAITING_FOR_ACCEPT,
            Guest::Accepted => JOINED,
            Guest::NeedsDistributeAck | Guest::NoContent => DOWNLOADING,
            Guest::DistributeDone => WAITING_FOR_SERVER,
            Guest::SentPassphrase => COMPLETE,
        };
        let joined = !matches!(self.phase, Guest::Absent | Guest::NeedsAuth | Guest::NeedsAuthAck);
        state << 24 | (joined as u32) << 16 | node as u32
    }
}

/// a session a scan found, its title known once its broadcast is all in.
#[derive(Serialize, Deserialize)]
struct Found {
    mac: Mac,
    network: Vec<u8>,
    nodes: Vec<NodeInfo>,
    packets: [Option<Vec<u8>>; 5],
    title: Option<Vec<u8>>,
    ignored: bool,
    /// the console's tick at its last beacon.
    heard: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct DlpState {
    server: bool,
    client: bool,
    event: Option<u32>,
    state: u32,
    max_clients: u8,
    manual_accept: bool,
    broadcasting: bool,
    next_broadcast: u64,
    guests: Vec<GuestState>,
    scanning: bool,
    filter: u64,
    only: Mac,
    max_found: usize,
    found: Vec<Found>,
    order: usize,
    host: Option<Mac>,
    /// the host Download Play's own client joined.
    joined: Mac,
    passphrase: [u8; 9],
    /// the title's SMDH, for the name and icon its session shows.
    pub smdh: Vec<u8>,
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header, service: &str) -> bool {
    // whether the title is a child and whether an update is due need no
    // radio, the console answers them with wireless off too
    let radio = service != "dlp:SRVR" || !matches!(header.command_id(), 0x000E | 0x0010);
    if radio && !uds::open_link(system) {
        // wireless switched off, which the offline reply says
        return false;
    }
    match service {
        "dlp:SRVR" => server(system, buffer, header),
        _ => client(system, buffer, header),
    }
    true
}

fn server(system: &mut System, buffer: &CommandBuffer, header: Header) {
    let command = header.command_id();
    let get = |system: &mut System, index: u32| buffer.get(&mut system.memory, index);
    match command {
        // Initialize(memory size, clients, process, ?, ?, ?, memory, event)
        // and InitializeWithName with the player's name after them
        0x0001 | 0x000F => {
            let max = get(system, 2) as u8;
            let name = if command == 0x000F { read_name(system, buffer, 7) } else { config_name(system) };
            let event = get(system, header.normal_params() + 3);
            begin(system, name, event);
            let dlp = &mut system.services.dlp;
            dlp.server = true;
            dlp.max_clients = max.clamp(1, frames::MAX_NODES as u8 - 1);
            dlp.guests = vec![GuestState::default(); dlp.max_clients as usize];
            dlp.state = SERVER_INITIALIZED;
            log::info!("dlp:SRVR: up for {max} clients");
            buffer.reply(&mut system.memory, command, &[]);
        }
        0x0002 => {
            finish(system);
            buffer.reply(&mut system.memory, command, &[]);
        }
        // GetServerState
        0x0003 => {
            let state = system.services.dlp.state;
            buffer.reply(&mut system.memory, command, &[state]);
        }
        0x0004 => event_description(system, buffer, command),
        // StartHosting(accept by hand, channel)
        0x0005 => {
            let (manual, channel) = (get(system, 1) & 1 != 0, get(system, 2) as u8);
            if !matches!(channel, 0 | 1 | 6 | 11) {
                buffer.reply_error(&mut system.memory, command, OUT_OF_RANGE);
                return;
            }
            let mut info = vec![0u8; frames::NETWORK_INFO_SIZE];
            info[network::CHANNEL] = channel;
            info[network::WLAN_COMM_ID..network::WLAN_COMM_ID + 4].copy_from_slice(&COMM_ID.to_be_bytes());
            info[network::MAX_NODES] = system.services.dlp.max_clients + 1;
            uds::begin_hosting(system, &info);
            let now = system.cpu.cycles;
            let dlp = &mut system.services.dlp;
            dlp.manual_accept = manual;
            dlp.broadcasting = true;
            dlp.next_broadcast = now;
            dlp.guests.fill(GuestState::default());
            dlp.state = ACCEPTING;
            buffer.reply(&mut system.memory, command, &[]);
        }
        // EndHosting
        0x0006 => {
            let dlp = &mut system.services.dlp;
            dlp.broadcasting = false;
            dlp.state = SERVER_INITIALIZED;
            buffer.reply(&mut system.memory, command, &[]);
        }
        // StartDistribution, which those with a card of their own just
        // answer
        0x0007 => {
            let dlp = &mut system.services.dlp;
            dlp.broadcasting = false;
            dlp.state = WAITING_FOR_DISTRIBUTION;
            for index in 0..dlp.guests.len() {
                let guest = &mut system.services.dlp.guests[index];
                if guest.phase == Guest::Absent {
                    continue;
                }
                guest.phase = Guest::NeedsDistributeAck;
                let mut packet = packet(START_DISTRIBUTION, 1, respond(guest), 0x14);
                packet[16] = 1;
                uds::send_to(system, index as u16 + 2, CLIENT_CHANNEL, &packet, packet.len(), 0);
            }
            buffer.reply(&mut system.memory, command, &[]);
        }
        // BeginGame(passphrase), told every client
        0x0008 => {
            let mut passphrase = [0u8; 9];
            let words: Vec<u8> = (1..=3).flat_map(|index| get(system, index).to_le_bytes()).collect();
            passphrase.copy_from_slice(&words[..9]);
            let guests = &system.services.dlp.guests;
            if guests.iter().any(|guest| !matches!(guest.phase, Guest::Absent | Guest::DistributeDone)) {
                buffer.reply_error(&mut system.memory, command, WRONG_STATE);
                return;
            }
            for index in 0..guests.len() {
                let guest = &mut system.services.dlp.guests[index];
                if guest.phase == Guest::Absent {
                    continue;
                }
                guest.phase = Guest::SentPassphrase;
                let mut packet = packet(START_GAME, 1, respond(guest), 0x20);
                packet[16] = 1;
                packet[20..29].copy_from_slice(&passphrase);
                packet[29] = 9;
                uds::send_to(system, index as u16 + 2, CLIENT_CHANNEL, &packet, packet.len(), 0);
            }
            let dlp = &mut system.services.dlp;
            dlp.passphrase = passphrase;
            dlp.state = COMPLETE;
            // told, they are on their way to the title's network
            dlp.guests.fill(GuestState::default());
            system.services.uds.tap = None;
            log::info!("dlp:SRVR: the game begins");
            // its clients go on to the title's own network, this one ends
            uds::leave(system, false);
            buffer.reply(&mut system.memory, command, &[]);
        }
        // AcceptClient(node)
        0x0009 => {
            let node = get(system, 1) as u16;
            match guest_index(system, node) {
                Some(index) => {
                    send_auth(system, index);
                    buffer.reply(&mut system.memory, command, &[]);
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // DisconnectClient(node)
        0x000A => {
            let node = get(system, 1) as u16;
            let result = if guest_index(system, node).is_some() { uds::eject(system, node) } else { NO_DATA };
            if result == 0 {
                buffer.reply(&mut system.memory, command, &[]);
            } else {
                buffer.reply_error(&mut system.memory, command, result);
            }
        }
        // GetConnectingClients(room, buffer)
        0x000B => {
            let (room, descriptor, address) = (get(system, 1) as usize, get(system, 2), get(system, 3));
            let nodes: Vec<u16> = system.services.dlp.guests.iter().enumerate().filter(|(_, guest)| guest.phase != Guest::Absent).map(|(index, _)| index as u16 + 2).collect();
            for (i, node) in nodes.iter().take(room).enumerate() {
                system.memory.write_bytes(address + i as u32 * 2, &node.to_le_bytes());
            }
            buffer.set(&mut system.memory, 0, Header::new(command, 2, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, nodes.len() as u32);
            buffer.set(&mut system.memory, 3, descriptor);
            buffer.set(&mut system.memory, 4, address);
        }
        // GetClientInfo(node)
        0x000C => {
            let node = get(system, 1) as u16;
            match uds::node(system, node) {
                Some(info) => {
                    let words = node_words(&info);
                    buffer.reply(&mut system.memory, command, &words);
                    if node == HOST_NODE {
                        buffer.set(&mut system.memory, 1, NO_DATA);
                    }
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // GetClientState(node)
        0x000D => {
            let node = get(system, 1) as u16;
            match guest_index(system, node) {
                Some(index) => {
                    let status = system.services.dlp.guests[index].status(node);
                    buffer.reply(&mut system.memory, command, &[status, 0, 0, 0, 0]);
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // IsChild(process), a title whose id says it was downloaded
        0x000E => {
            let high = (system.kernel.program_id >> 32) as u32;
            let child = high & 0xFFFF_C000 == 0x40000 && high & 0xFFFF == 1;
            buffer.reply(&mut system.memory, command, &[child as u32]);
        }
        // GetDupNoticeNeed, no system update to tell of
        0x0010 => buffer.reply(&mut system.memory, command, &[0]),
        _ => crate::services::unimplemented(system, buffer, header, "dlp:SRVR"),
    }
}

fn client(system: &mut System, buffer: &CommandBuffer, header: Header) {
    let command = header.command_id();
    let get = |system: &mut System, index: u32| buffer.get(&mut system.memory, index);
    match command {
        // Initialize(memory size, titles, memory, event) and
        // InitializeWithName with the player's name after them
        0x0001 | 0x0011 => {
            let max = get(system, 2) as usize;
            let name = if command == 0x0011 { read_name(system, buffer, 3) } else { config_name(system) };
            let event = get(system, header.normal_params() + 3);
            begin(system, name, event);
            let dlp = &mut system.services.dlp;
            dlp.client = true;
            dlp.max_found = max.max(1);
            dlp.state = CLIENT_INITIALIZED;
            buffer.reply(&mut system.memory, command, &[]);
        }
        0x0002 => {
            finish(system);
            buffer.reply(&mut system.memory, command, &[]);
        }
        0x0003 => event_description(system, buffer, command),
        // GetChannels
        0x0004 => buffer.reply(&mut system.memory, command, &[CHANNEL_HANDLE]),
        // StartScan(channel, title id, address, ?)
        0x0005 => {
            let filter = get(system, 2) as u64 | (get(system, 3) as u64) << 32;
            let mac = [get(system, 4).to_le_bytes(), get(system, 5).to_le_bytes()].concat();
            if !idle(system) {
                buffer.reply_error(&mut system.memory, command, WRONG_STATE);
                return;
            }
            uds::take_beacons(system);
            let dlp = &mut system.services.dlp;
            dlp.filter = filter;
            dlp.only = mac[..6].try_into().unwrap();
            dlp.found.clear();
            dlp.order = 0;
            dlp.scanning = true;
            dlp.state = SCANNING;
            log::info!("dlp: looking for sessions of {filter:016X}");
            buffer.reply(&mut system.memory, command, &[]);
        }
        // StopScan
        0x0006 => {
            let dlp = &mut system.services.dlp;
            dlp.scanning = false;
            if dlp.state == SCANNING {
                dlp.state = CLIENT_INITIALIZED;
            }
            buffer.reply(&mut system.memory, command, &[]);
        }
        // GetServerInfo(address)
        0x0007 => {
            let mac = read_mac(system, buffer, 1);
            match system.services.dlp.found.iter().find(|found| found.mac == mac && found.title.is_some()) {
                Some(found) => {
                    let info = server_info(found);
                    reply_static(system, buffer, command, &[], &info);
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // GetTitleInfo(address, title id)
        0x0008 => {
            let mac = read_mac(system, buffer, 1);
            match system.services.dlp.found.iter().find(|found| found.mac == mac).and_then(|found| found.title.clone()) {
                Some(title) => reply_static(system, buffer, command, &[], &title),
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // GetTitleInfoInOrder(start over), the next session found
        0x0009 => {
            if get(system, 1) & 0xFF == 1 {
                system.services.dlp.order = 0;
            }
            let dlp = &mut system.services.dlp;
            match dlp.found.iter().filter_map(|found| found.title.clone()).nth(dlp.order) {
                Some(title) => {
                    dlp.order += 1;
                    reply_static(system, buffer, command, &[], &title);
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // DeleteScanInfo(address)
        0x000A => {
            let mac = read_mac(system, buffer, 1);
            let found = &mut system.services.dlp.found;
            match found.iter().position(|found| found.mac == mac && found.title.is_some()) {
                Some(index) => {
                    found.remove(index);
                    buffer.reply(&mut system.memory, command, &[]);
                }
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // StartFakeSession(address), joining as one that has the title
        0x000B => {
            let mac = read_mac(system, buffer, 1);
            if !idle(system) {
                buffer.reply_error(&mut system.memory, command, WRONG_STATE);
                return;
            }
            let Some(network) = system.services.dlp.found.iter().find(|found| found.mac == mac && found.title.is_some()).map(|found| found.network.clone()) else {
                buffer.reply_error(&mut system.memory, command, NO_DATA);
                return;
            };
            let dlp = &mut system.services.dlp;
            dlp.scanning = false;
            dlp.host = Some(mac);
            dlp.state = JOINED;
            log::info!("dlp: joining the session of {}", wireless::mac_string(&mac));
            uds::connect(system, buffer, command, &network, CLIENT_CONNECTION);
        }
        // GetMyStatus
        0x000C => {
            let (status, node, _) = uds::membership(system);
            let dlp = &system.services.dlp;
            let connected = dlp.host.is_some() && status == CLIENT;
            let word = dlp.state << 24 | (connected as u32) << 16 | if connected { node as u32 } else { 0 };
            buffer.reply(&mut system.memory, command, &[word, 0, 0, 0, 0]);
        }
        // GetConnectingNodes(room)
        0x000D => {
            let room = get(system, 1) as usize & 0xFFFF;
            let (_, _, bitmask) = uds::membership(system);
            let nodes: Vec<u16> = (0..16).filter(|bit| bitmask & 1 << bit != 0).map(|bit| bit + 1).collect();
            let data: Vec<u8> = nodes.iter().take(room).flat_map(|node| node.to_le_bytes()).collect();
            reply_static(system, buffer, command, &[nodes.len() as u32], &data);
        }
        // GetNodeInfo(node)
        0x000E => {
            let node = get(system, 1) as u16;
            match uds::node(system, node) {
                Some(info) => buffer.reply(&mut system.memory, command, &node_words(&info)),
                None => buffer.reply_error(&mut system.memory, command, NO_DATA),
            }
        }
        // GetWirelessRebootPassphrase
        0x000F => {
            let mut bytes = [0u8; 12];
            bytes[..9].copy_from_slice(&system.services.dlp.passphrase);
            let words: Vec<u32> = bytes.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
            buffer.reply(&mut system.memory, command, &words);
        }
        // StopSession
        0x0010 => {
            if system.services.dlp.host.take().is_some() {
                uds::leave(system, false);
            }
            let dlp = &mut system.services.dlp;
            if dlp.state != COMPLETE {
                dlp.state = CLIENT_INITIALIZED;
            }
            buffer.reply(&mut system.memory, command, &[]);
        }
        _ => crate::services::unimplemented(system, buffer, header, "dlp:FKCL"),
    }
}

/// the first word of a node's info, 0x28 bytes as dlp lays it out.
fn node_words(node: &NodeInfo) -> Vec<u32> {
    let mut bytes = [0u8; 0x28];
    bytes[..8].copy_from_slice(&node.seed.to_le_bytes());
    for (i, unit) in node.name.iter().enumerate() {
        bytes[0xC + i * 2..0xE + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    bytes[0x24..0x26].copy_from_slice(&node.id.to_le_bytes());
    bytes.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect()
}

fn read_name(system: &mut System, buffer: &CommandBuffer, first: u32) -> [u16; 10] {
    let mut name = [0u16; 10];
    for i in 0..5 {
        let word = buffer.get(&mut system.memory, first + i as u32);
        name[i * 2] = word as u16;
        name[i * 2 + 1] = (word >> 16) as u16;
    }
    // what follows the name's end is whatever the title's buffer held
    if let Some(end) = name.iter().position(|&unit| unit == 0) {
        name[end..].fill(0);
    }
    name
}

fn config_name(system: &System) -> [u16; 10] {
    let mut name = [0u16; 10];
    for (unit, value) in name.iter_mut().zip(system.config.user_name.encode_utf16()) {
        *unit = value;
    }
    name
}

fn read_mac(system: &mut System, buffer: &CommandBuffer, first: u32) -> Mac {
    let bytes = [buffer.get(&mut system.memory, first).to_le_bytes(), buffer.get(&mut system.memory, first + 1).to_le_bytes()].concat();
    bytes[..6].try_into().unwrap()
}

/// a reply of values, then the data in the caller's first static buffer.
pub(crate) fn reply_static(system: &mut System, buffer: &CommandBuffer, command: u16, values: &[u32], data: &[u8]) {
    let tls = system.kernel.current().map_or(0, |thread| thread.tls);
    let (destination, capacity) = buffer.static_buffer(&mut system.memory, tls, 0);
    let size = data.len().min(capacity as usize);
    system.memory.write_bytes(destination, &data[..size]);
    let count = values.len() as u32;
    buffer.set(&mut system.memory, 0, Header::new(command, 1 + count, 2).0);
    buffer.set(&mut system.memory, 1, 0);
    for (i, value) in values.iter().enumerate() {
        buffer.set(&mut system.memory, 2 + i as u32, *value);
    }
    buffer.set(&mut system.memory, 2 + count, Descriptor::static_buffer(size as u32, 0));
    buffer.set(&mut system.memory, 3 + count, destination);
}

fn event_description(system: &mut System, buffer: &CommandBuffer, command: u16) {
    buffer.reply(&mut system.memory, command, &[0; 7]);
}

/// local wireless taken up for a session, as the dlp module does it.
fn begin(system: &mut System, name: [u16; 10], event: u32) {
    finish(system);
    uds::initialize_state(system, NodeInfo { seed: 0, name, id: 0 }, 0);
    system.services.uds.tap = Some(Default::default());
    let smdh = std::mem::take(&mut system.services.dlp.smdh);
    system.services.dlp = DlpState { event: Some(event), smdh, ..DlpState::default() };
}

fn finish(system: &mut System) {
    let dlp = &mut system.services.dlp;
    if !dlp.server && !dlp.client {
        return;
    }
    let smdh = std::mem::take(&mut dlp.smdh);
    system.services.dlp = DlpState { smdh, ..DlpState::default() };
    system.services.uds.tap = None;
    uds::shutdown(system);
}

fn idle(system: &System) -> bool {
    let dlp = &system.services.dlp;
    !dlp.scanning && dlp.host.is_none()
}

fn signal(system: &mut System) {
    let Some(handle) = system.services.dlp.event else { return };
    if let Some(event) = system.kernel.resolve(handle) {
        system.kernel.signal_event(event);
    }
}

fn guest_index(system: &System, node: u16) -> Option<usize> {
    let index = (node as usize).checked_sub(2)?;
    (index < system.services.dlp.guests.len()).then_some(index)
}

/// a session Download Play found: its host, the child it hands out, the
/// title's name and its host player's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub host: Mac,
    pub child: u64,
    pub title: String,
    pub player: String,
}

/// where Download Play's own client is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Download {
    Searching,
    Joining,
    Joined,
    /// the host began, its address and passphrase as a child takes them.
    Begun([u8; 16]),
    Lost,
}

/// Download Play's own client, the system's in place of a title's: it
/// looks for every session around.
pub fn search(system: &mut System) {
    // its node is the console's, as its child's will be, so the radio is up
    // before it takes part
    uds::open_link(system);
    let name = config_name(system);
    begin(system, name, 0);
    uds::take_beacons(system);
    let dlp = &mut system.services.dlp;
    (dlp.event, dlp.client, dlp.max_found, dlp.scanning, dlp.state) = (None, true, 16, true, SCANNING);
}

pub fn sessions(system: &System) -> Vec<Session> {
    let text = |units: &[u16]| String::from_utf16_lossy(&units[..units.iter().position(|&unit| unit == 0).unwrap_or(units.len())]);
    let found = system.services.dlp.found.iter().filter(|found| found.title.is_some());
    found
        .filter_map(|found| {
            let first = found.packets[0].as_ref()?;
            let units: Vec<u16> = (0..0x40).map(|i| u16::from_be_bytes([first[64 + i * 2], first[65 + i * 2]])).collect();
            let player = found.nodes.iter().find(|node| node.id == HOST_NODE).map_or(String::new(), |node| text(&node.name));
            Some(Session { host: found.mac, child: u64::from_be_bytes(first[16..24].try_into().ok()?), title: text(&units), player })
        })
        .collect()
}

/// whether Download Play hosts or takes part.
pub fn busy(system: &System) -> bool {
    system.services.dlp.server || system.services.dlp.client
}

/// the child of the title hosting Download Play, while it hosts.
pub fn hosting(system: &System) -> Option<u64> {
    system.services.dlp.server.then_some(system.kernel.program_id & 0xFFFF_FFFF | CHILD_HIGH)
}

/// joins a session found, as one that has the child already.
pub fn join(system: &mut System, host: Mac) -> bool {
    let Some(network) = system.services.dlp.found.iter().find(|found| found.mac == host && found.title.is_some()).map(|found| found.network.clone()) else {
        return false;
    };
    let dlp = &mut system.services.dlp;
    (dlp.scanning, dlp.host, dlp.state, dlp.joined) = (false, Some(host), JOINED, host);
    log::info!("dlp: Download Play joins the session of {}", wireless::mac_string(&host));
    uds::join(system, &network, CLIENT_CONNECTION);
    true
}

pub fn download(system: &System) -> Download {
    let dlp = &system.services.dlp;
    let (status, _, _) = uds::membership(system);
    match dlp.state {
        COMPLETE => {
            let mut info = [0u8; 16];
            info[..6].copy_from_slice(&dlp.joined);
            info[6..15].copy_from_slice(&dlp.passphrase);
            Download::Begun(info)
        }
        _ if dlp.scanning => Download::Searching,
        _ if dlp.host.is_some() && status == CLIENT => Download::Joined,
        _ if dlp.host.is_some() => Download::Joining,
        _ => Download::Lost,
    }
}

/// a packet's header: its type, size, and which of a kind it is.
fn packet(kind: u8, index: u8, reply: [u8; 3], size: usize) -> Vec<u8> {
    let mut out = vec![0u8; size];
    out[0] = kind;
    out[1] = 2;
    out[4..6].copy_from_slice(&(size as u16).to_be_bytes());
    out[6..8].copy_from_slice(&2u16.to_le_bytes());
    out[12] = index;
    out[13..16].copy_from_slice(&reply);
    out
}

fn respond(guest: &GuestState) -> [u8; 3] {
    [guest.sequence, guest.reply[0], guest.reply[1]]
}

fn send_auth(system: &mut System, index: usize) {
    let guest = &mut system.services.dlp.guests[index];
    if guest.phase == Guest::NeedsAuth {
        guest.phase = Guest::NeedsAuthAck;
    }
    let packet = packet(AUTH, 1, [0; 3], 0x14);
    uds::send_to(system, index as u16 + 2, CLIENT_CHANNEL, &packet, packet.len(), 0);
}

/// the session's title, as the five broadcast packets carry it: the
/// child's id, then the name and icon of the title's own SMDH.
fn broadcast(system: &mut System) {
    let child = system.kernel.program_id & 0xFFFF_FFFF | CHILD_HIGH;
    let dlp = &system.services.dlp;
    let smdh = &dlp.smdh;
    let named = |language: usize| smdh.get(0x8 + language * 0x200..0x88 + language * 0x200).is_some_and(|name| name.iter().any(|&byte| byte != 0));
    let language = Some(system.config.language.min(15) as usize).filter(|&language| named(language)).unwrap_or(1);
    let units = |at: usize, count: usize| -> Vec<u16> { (0..count).map(|i| smdh.get(at + i * 2..at + i * 2 + 2).map_or(0, |unit| u16::from_le_bytes([unit[0], unit[1]]))).collect() };
    let (short, long, icon) = (units(0x8 + language * 0x200, 0x40), units(0x88 + language * 0x200, 0x80), units(0x24C0, 0x900));
    let mut packets: Vec<Vec<u8>> = BROADCAST_SIZES.iter().enumerate().map(|(index, &size)| packet(BROADCAST, index as u8, [5, 0, 0], size)).collect();
    let first = &mut packets[0];
    first[16..24].copy_from_slice(&child.to_be_bytes());
    first[24..28].copy_from_slice(&[0, 0x10, 1, 1]);
    first[28..32].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
    first[32] = dlp.max_clients + 1;
    for (i, unit) in short.iter().chain(&long).enumerate() {
        first[64 + i * 2..66 + i * 2].copy_from_slice(&unit.to_be_bytes());
    }
    let mut icon = icon.iter();
    for (packet, (at, count)) in packets.iter_mut().zip(ICON_PARTS) {
        for (i, unit) in icon.by_ref().take(count).enumerate() {
            packet[at + i * 2..at + i * 2 + 2].copy_from_slice(&unit.to_be_bytes());
        }
    }
    for packet in packets {
        uds::send_to(system, EVERY_NODE, BROADCAST_CHANNEL, &packet, packet.len(), 0);
    }
}

/// what a scan tells of a session from its broadcast.
fn title_info(found: &Found) -> Vec<u8> {
    let packets: Vec<&Vec<u8>> = found.packets.iter().flatten().collect();
    let first = packets[0];
    let child = u64::from_be_bytes(first[16..24].try_into().unwrap());
    let mut out = vec![0u8; TITLE_INFO_SIZE];
    out[..4].copy_from_slice(&((child as u32) >> 8).to_le_bytes());
    out[8..14].copy_from_slice(&found.mac);
    for i in 0..0xC0 {
        out[0x20 + i * 2..0x22 + i * 2].copy_from_slice(&u16::from_be_bytes([first[64 + i * 2], first[65 + i * 2]]).to_le_bytes());
    }
    let mut at = 0x1A0;
    for (packet, (from, count)) in packets.iter().zip(ICON_PARTS) {
        for i in 0..count {
            out[at..at + 2].copy_from_slice(&u16::from_be_bytes([packet[from + i * 2], packet[from + i * 2 + 1]]).to_le_bytes());
            at += 2;
        }
    }
    out[0x13A0..0x13A4].copy_from_slice(&first[56..60].iter().rev().copied().collect::<Vec<u8>>());
    out
}

fn server_info(found: &Found) -> Vec<u8> {
    let mut out = vec![0u8; SERVER_INFO_SIZE];
    out[..6].copy_from_slice(&found.mac);
    out[7] = 3;
    out[8] = found.network[network::MAX_NODES];
    out[9] = found.network[network::TOTAL_NODES];
    for (i, node) in found.nodes.iter().filter(|node| node.id != 0).take(16).enumerate() {
        let words = node_words(node);
        for (j, word) in words.iter().enumerate() {
            out[0x10 + i * 0x28 + j * 4..0x14 + i * 0x28 + j * 4].copy_from_slice(&word.to_le_bytes());
        }
    }
    // titles drop a session not heard of for 5 seconds
    out[0x290..0x298].copy_from_slice(&found.heard.to_le_bytes());
    out
}

/// the session's packets in and out, every audio frame.
pub fn tick(system: &mut System) {
    let dlp = &system.services.dlp;
    if dlp.server {
        serve(system);
    } else if dlp.client {
        take_part(system);
    }
}

fn serve(system: &mut System) {
    let (status, _, bitmask) = uds::membership(system);
    if status != HOST || system.services.dlp.state == COMPLETE {
        return;
    }
    let now = system.cpu.cycles;
    let dlp = &mut system.services.dlp;
    if dlp.broadcasting && now >= dlp.next_broadcast {
        dlp.next_broadcast = now + BROADCAST_TICKS;
        broadcast(system);
    }
    let heard: Vec<(Mac, u8, u16, Vec<u8>)> = system.services.uds.tap.as_mut().map(|tap| tap.drain(..).collect()).unwrap_or_default();
    let mut changed = false;
    for (_, channel, src, data) in heard {
        let Some(index) = guest_index(system, src).filter(|_| channel == CLIENT_CHANNEL && data.len() >= 0x10) else { continue };
        let guest = &mut system.services.dlp.guests[index];
        match (data[0], guest.phase) {
            (AUTH, Guest::NeedsAuthAck) if data.len() >= 0x18 => {
                guest.phase = Guest::Accepted;
                guest.reply = [data[22], data[23]];
                guest.sequence = guest.sequence.wrapping_add(1);
                log::info!("dlp:SRVR: node {src} is in");
            }
            (START_DISTRIBUTION, Guest::NeedsDistributeAck) => {
                if data.get(20..22) == Some(&[0, 0x20]) {
                    log::warn!("dlp:SRVR: node {src} wants the title downloaded, which isn't done");
                }
                guest.phase = Guest::NoContent;
                guest.next_send = 0;
                guest.sequence = guest.sequence.wrapping_add(1);
            }
            (FINISH_DISTRIBUTION, Guest::NoContent) if data.len() >= 0x1C => {
                if data[21] == 0 {
                    guest.phase = Guest::DistributeDone;
                    guest.next_send = 0;
                }
                guest.sequence = guest.sequence.wrapping_add(1);
            }
            (START_GAME, Guest::DistributeDone | Guest::SentPassphrase) => {
                guest.sequence = guest.sequence.wrapping_add(1);
            }
            _ => continue,
        }
        changed = true;
    }
    for index in 0..system.services.dlp.guests.len() {
        let node = index as u16 + 2;
        let present = bitmask & 1 << (node - 1) != 0;
        let dlp = &mut system.services.dlp;
        let manual = dlp.manual_accept;
        let guest = &mut dlp.guests[index];
        if guest.phase != Guest::Absent && !present {
            *guest = GuestState::default();
            changed = true;
            log::info!("dlp:SRVR: node {node} left");
            continue;
        }
        if guest.phase == Guest::Absent && present {
            *guest = GuestState { phase: Guest::NeedsAuth, ..GuestState::default() };
            changed = true;
        }
        if now < guest.next_send {
            continue;
        }
        guest.next_send = now + RESEND_TICKS;
        match guest.phase {
            Guest::NeedsAuth if !manual => send_auth(system, index),
            Guest::NeedsAuthAck => send_auth(system, index),
            Guest::NoContent => {
                let mut packet = packet(FINISH_DISTRIBUTION, 1, respond(guest), 0x18);
                packet[16] = 1;
                uds::send_to(system, node, CLIENT_CHANNEL, &packet, packet.len(), 0);
            }
            Guest::DistributeDone => {
                let mut packet = packet(START_GAME, 0, respond(guest), 0x18);
                packet[16] = 1;
                packet[20] = 9;
                uds::send_to(system, node, CLIENT_CHANNEL, &packet, packet.len(), 0);
            }
            _ => {}
        }
    }
    let dlp = &mut system.services.dlp;
    if dlp.state == WAITING_FOR_DISTRIBUTION && !dlp.guests.iter().any(|guest| matches!(guest.phase, Guest::NeedsDistributeAck | Guest::NoContent)) {
        dlp.state = NEED_PASSPHRASE;
        changed = true;
    }
    if changed {
        signal(system);
    }
}

fn take_part(system: &mut System) {
    if system.services.dlp.state == COMPLETE {
        return;
    }
    let mut changed = false;
    let now = system.cpu.cycles;
    if system.services.dlp.scanning {
        for beacon in uds::take_beacons(system) {
            if frames::beacon_wlan_comm_id(&beacon.data) != Some(COMM_ID) {
                continue;
            }
            let Some((network, nodes)) = frames::beacon_network(beacon.from, beacon.channel, &beacon.data) else { continue };
            let dlp = &mut system.services.dlp;
            if dlp.only != [0; 6] && dlp.only != wireless::BROADCAST && dlp.only != beacon.from {
                continue;
            }
            if let Some(found) = dlp.found.iter_mut().find(|found| found.mac == beacon.from) {
                changed |= found.title.is_some() && found.network[network::TOTAL_NODES] != network[network::TOTAL_NODES];
                found.network = network;
                found.nodes = nodes;
                found.heard = now;
            } else if dlp.found.iter().filter(|found| found.title.is_some()).count() < dlp.max_found {
                dlp.found.push(Found { mac: beacon.from, network, nodes, packets: Default::default(), title: None, ignored: false, heard: now });
            }
        }
    }
    let heard: Vec<(Mac, u8, u16, Vec<u8>)> = system.services.uds.tap.as_mut().map(|tap| tap.drain(..).collect()).unwrap_or_default();
    for (from, channel, src, data) in heard {
        if src != HOST_NODE || data.len() < 0x10 || u16::from_be_bytes([data[4], data[5]]) as usize != data.len() {
            continue;
        }
        let (kind, index) = (data[0], data[12]);
        let dlp = &mut system.services.dlp;
        if channel == BROADCAST_CHANNEL && kind == BROADCAST && dlp.scanning {
            let filter = dlp.filter;
            let Some(found) = dlp.found.iter_mut().find(|found| found.mac == from && found.title.is_none() && !found.ignored) else { continue };
            if (index as usize) >= 5 || data.len() != BROADCAST_SIZES[index as usize] {
                continue;
            }
            found.packets[index as usize] = Some(data);
            if found.packets.iter().all(Option::is_some) {
                let child = u64::from_be_bytes(found.packets[0].as_ref().unwrap()[16..24].try_into().unwrap());
                if filter != 0 && child != filter {
                    found.ignored = true;
                    continue;
                }
                found.title = Some(title_info(found));
                log::info!("dlp: found the session of {} for {child:016X}", wireless::mac_string(&from));
                changed = true;
            }
            continue;
        }
        if channel != CLIENT_CHANNEL || dlp.host != Some(from) {
            continue;
        }
        let reply = [data[13], data[14], data[15]];
        let answer = match (kind, index) {
            (AUTH, _) => {
                let mut packet = packet(AUTH, 0, reply, 0x18);
                packet[16] = 1;
                packet[22..24].copy_from_slice(&[1, 2]);
                Some(packet)
            }
            (START_DISTRIBUTION, _) => {
                dlp.state = WAITING_FOR_SERVER;
                changed = true;
                let mut packet = packet(START_DISTRIBUTION, 0, reply, 0x18);
                packet[16] = 1;
                Some(packet)
            }
            (FINISH_DISTRIBUTION, 1) => {
                let mut packet = packet(FINISH_DISTRIBUTION, 0, reply, 0x1C);
                packet[16] = 1;
                packet[20] = 1;
                Some(packet)
            }
            (START_GAME, 0) => {
                let mut packet = packet(START_GAME, 0, reply, 0x18);
                packet[16] = 1;
                packet[20] = 9;
                Some(packet)
            }
            (START_GAME, 1) if data.len() >= 0x20 => {
                dlp.passphrase.copy_from_slice(&data[20..29]);
                dlp.state = COMPLETE;
                dlp.host = None;
                changed = true;
                log::info!("dlp: the host begins the game");
                None
            }
            _ => None,
        };
        if let Some(packet) = answer {
            uds::send_to(system, HOST_NODE, CLIENT_CHANNEL, &packet, packet.len(), 0);
        }
    }
    let (status, _, _) = uds::membership(system);
    let dlp = &mut system.services.dlp;
    if dlp.host.is_some() && !matches!(status, CLIENT | CONNECTING) && dlp.state != COMPLETE {
        dlp.host = None;
        dlp.state = CLIENT_INITIALIZED;
        changed = true;
        log::info!("dlp: out of the session");
    }
    if changed {
        signal(system);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::object::KObject;
    use crate::kernel::sync::{Event, ResetType};
    use crate::kernel::thread::ThreadStatus;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};
    use crate::wireless::Air;

    const TITLE: u64 = 0x0004_0000_0012_3400;

    struct Console {
        system: System,
        buffer: CommandBuffer,
        service: &'static str,
    }

    impl Console {
        fn new(air: &Air, mac: u8, service: &'static str) -> Console {
            let (mut system, buffer) = system_with_thread();
            system.config.wireless = Some(wireless::Settings::default());
            system.services.uds.set_link(air.link([0x40, 0xF4, 0x07, 0, 0, mac]));
            system.kernel.program_id = TITLE;
            let mut console = Console { system, buffer, service };
            let event = console.system.kernel.objects.insert(KObject::Event(Event::new(ResetType::OneShot, "dlp")));
            let handle = console.system.kernel.handles.create(&mut console.system.kernel.objects, event, "dlp event");
            let words: Vec<u32> = if service == "dlp:SRVR" { vec![0x1000, 3, 0, 0, 0, 0, Descriptor::handles(2), 0, handle] } else { vec![0x1000, 4, Descriptor::handles(2), 0, handle] };
            assert_eq!(console.request(0x0001, &words, 3)[0], 0);
            console
        }

        fn request(&mut self, command: u16, words: &[u32], translate: u32) -> Vec<u32> {
            let normal = words.len() as u32 - translate;
            self.buffer.set(&mut self.system.memory, 0, Header::new(command, normal, translate).0);
            for (i, word) in words.iter().enumerate() {
                self.buffer.set(&mut self.system.memory, i as u32 + 1, *word);
            }
            handle_request(&mut self.system, Target::service(self.service.into(), 0));
            let header = self.buffer.header(&mut self.system.memory);
            (1..=header.normal_params() + header.translate_params()).map(|i| self.buffer.get(&mut self.system.memory, i)).collect()
        }

        /// where a reply's static buffer goes.
        fn take(&mut self) -> u32 {
            let address = self.system.kernel.current().unwrap().tls + 0x400;
            self.buffer.set(&mut self.system.memory, 0x40, Descriptor::static_buffer(0x2000, 0));
            self.buffer.set(&mut self.system.memory, 0x41, address);
            address
        }

        fn tick(&mut self) {
            self.system.cpu.cycles += nanos_to_ticks(5_000_000);
            uds::tick(&mut self.system);
            tick(&mut self.system);
        }

        fn wake(&mut self) {
            let id = self.system.kernel.current_thread.unwrap();
            let thread = self.system.kernel.thread_mut(id);
            thread.status = ThreadStatus::Running;
            thread.wakeup_at = None;
        }
    }

    fn run(host: &mut Console, guest: &mut Console, ticks: usize) {
        for _ in 0..ticks {
            host.tick();
            guest.tick();
        }
    }

    /// a console with the card of its own finds the session, joins it as a
    /// fake client and is told the passphrase of the title's own network.
    #[test]
    fn a_fake_client_finds_the_session_joins_and_hears_the_passphrase() {
        let air = Air::default();
        let mut host = Console::new(&air, 1, "dlp:SRVR");
        let mut guest = Console::new(&air, 2, "dlp:FKCL");
        let child = TITLE & 0xFFFF_FFFF | CHILD_HIGH;
        assert_eq!(host.request(0x0005, &[0, 0], 0)[0], 0);
        assert_eq!(guest.request(0x0005, &[CHANNEL_HANDLE, child as u32, (child >> 32) as u32, 0, 0, 0], 0)[0], 0);
        run(&mut host, &mut guest, 100);

        let out = guest.take();
        assert_eq!(guest.request(0x0009, &[1], 0)[0], 0, "the session is found");
        let mut title = vec![0u8; TITLE_INFO_SIZE];
        guest.system.memory.read_bytes(out, &mut title);
        assert_eq!(u32::from_le_bytes(title[..4].try_into().unwrap()), (child as u32) >> 8);
        assert_eq!(title[8..14], [0x40, 0xF4, 0x07, 0, 0, 1]);
        assert_ne!(guest.request(0x0009, &[0], 0)[0], 0, "and only the one");

        let mac = [u32::from_le_bytes([0x40, 0xF4, 0x07, 0]), u32::from_le_bytes([0, 1, 0, 0])];
        assert_eq!(guest.request(0x0006, &[], 0)[0], 0);
        guest.request(0x000B, &mac, 0);
        run(&mut host, &mut guest, 100);
        guest.wake();
        let status = guest.request(0x000C, &[], 0);
        assert_eq!(status[1] >> 16, JOINED << 8 | 1, "joined, connected");
        assert_eq!(host.request(0x000D, &[2], 0)[1] >> 24, JOINED, "the host took it in");

        assert_eq!(host.request(0x0007, &[], 0)[0], 0);
        run(&mut host, &mut guest, 100);
        assert_eq!(host.request(0x0003, &[], 0)[1], NEED_PASSPHRASE);
        assert_eq!(host.request(0x0008, &[0x6867_6665, 0x6C6B_6A69, 0x6D], 0)[0], 0);
        run(&mut host, &mut guest, 10);
        assert_eq!(guest.request(0x000C, &[], 0)[1] >> 24, COMPLETE);
        assert_eq!(guest.request(0x000F, &[], 0)[1..4], [0x6867_6665, 0x6C6B_6A69, 0x6D]);
        assert_eq!(host.request(0x000B, &[16, 0, 0], 0)[1], 0, "the clients went on to the title's network");
    }

    /// Mario Kart 7 deletes a session last heard of over 5 seconds ago, going
    /// by the tick at the end of its info.
    #[test]
    fn a_session_still_there_was_just_heard_of() {
        let air = Air::default();
        let mut host = Console::new(&air, 1, "dlp:SRVR");
        let mut guest = Console::new(&air, 2, "dlp:FKCL");
        // well into the title
        guest.system.cpu.cycles = nanos_to_ticks(600_000_000_000);
        assert_eq!(host.request(0x0005, &[0, 0], 0)[0], 0);
        assert_eq!(guest.request(0x0005, &[CHANNEL_HANDLE, (TITLE & 0xFFFF_FFFF) as u32, (CHILD_HIGH >> 32) as u32, 0, 0, 0], 0)[0], 0);
        let mac = [u32::from_le_bytes([0x40, 0xF4, 0x07, 0]), u32::from_le_bytes([0, 1, 0, 0])];
        for _ in 0..3 {
            run(&mut host, &mut guest, 2000);
            let out = guest.take();
            assert_eq!(guest.request(0x0007, &mac, 0)[0], 0);
            let mut heard = [0u8; 8];
            guest.system.memory.read_bytes(out + 0x290, &mut heard);
            let ago = guest.system.cpu.cycles - u64::from_le_bytes(heard);
            assert!(ago < nanos_to_ticks(1_000_000_000), "heard of {ago} ticks ago");
        }
    }

    /// Download Play, with no title of its own, finds the session, joins it
    /// and hears the host begin: the child it starts asks APT for the host.
    #[test]
    fn download_play_joins_and_hands_its_child_the_host() {
        fn run(host: &mut Console, guest: &mut Console, ticks: usize) {
            for _ in 0..ticks {
                host.tick();
                guest.system.cpu.cycles += nanos_to_ticks(5_000_000);
                uds::tick(&mut guest.system);
                tick(&mut guest.system);
            }
        }
        let air = Air::default();
        let mut host = Console::new(&air, 1, "dlp:SRVR");
        let (mut system, buffer) = system_with_thread();
        system.config.wireless = Some(wireless::Settings::default());
        system.services.uds.set_link(air.link([0x40, 0xF4, 0x07, 0, 0, 2]));
        let mut guest = Console { system, buffer, service: "APT:U" };
        assert_eq!(host.request(0x0005, &[0, 0], 0)[0], 0);
        search(&mut guest.system);
        run(&mut host, &mut guest, 100);
        let found = sessions(&guest.system);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].host, found[0].child), ([0x40, 0xF4, 0x07, 0, 0, 1], TITLE & 0xFFFF_FFFF | CHILD_HIGH));
        assert_eq!(download(&guest.system), Download::Searching);

        assert!(join(&mut guest.system, found[0].host));
        run(&mut host, &mut guest, 100);
        assert_eq!(download(&guest.system), Download::Joined);
        assert_eq!(host.request(0x000D, &[2], 0)[1] >> 24, JOINED, "the host took it in");

        assert_eq!(host.request(0x0007, &[], 0)[0], 0);
        run(&mut host, &mut guest, 100);
        assert_eq!(host.request(0x0008, &[0x6867_6665, 0x6C6B_6A69, 0x6D], 0)[0], 0);
        run(&mut host, &mut guest, 10);
        let Download::Begun(info) = download(&guest.system) else { panic!("the host began, {:?}", download(&guest.system)) };
        assert_eq!(info[..15], *b"\x40\xF4\x07\0\0\x01efghijklm");

        guest.system.services.apt.wireless_reboot = info;
        let out = guest.take();
        assert_eq!(guest.request(0x0045, &[0x10], 0)[0], 0);
        let mut told = [0u8; 16];
        guest.system.memory.read_bytes(out, &mut told);
        assert_eq!(told, info);
    }

    /// Download Play takes part with the console's own address, the one its
    /// child joins the title's network with.
    #[test]
    fn download_play_takes_part_as_its_console() {
        let (mut system, _) = system_with_thread();
        system.config.wireless = Some(wireless::Settings { port: 24930, mac: Some([0x40, 0xF4, 0x07, 1, 2, 3]), ..wireless::Settings::default() });
        if wireless::Lan::open(&wireless::Settings { port: 24930, ..wireless::Settings::default() }, [9; 6]).is_err() {
            eprintln!("no UDP sockets here, skipped");
            return;
        }
        search(&mut system);
        assert!(uds::port(&system).is_some(), "the radio is up before it takes part");
    }

    #[test]
    fn a_title_learns_it_is_no_child_with_wireless_off() {
        let (mut system, buffer) = system_with_thread();
        system.kernel.program_id = TITLE;
        buffer.set(&mut system.memory, 0, Header::new(0x000E, 0, 0).0);
        handle_request(&mut system, Target::service("dlp:SRVR".into(), 0));
        assert_eq!((buffer.get(&mut system.memory, 1), buffer.get(&mut system.memory, 2)), (0, 0));
    }

    #[test]
    fn a_scan_for_another_title_finds_nothing() {
        let air = Air::default();
        let mut host = Console::new(&air, 1, "dlp:SRVR");
        let mut guest = Console::new(&air, 2, "dlp:FKCL");
        assert_eq!(host.request(0x0005, &[0, 0], 0)[0], 0);
        assert_eq!(guest.request(0x0005, &[CHANNEL_HANDLE, 0x0004_5600, 0x0004_0001, 0, 0, 0], 0)[0], 0);
        run(&mut host, &mut guest, 100);
        guest.take();
        assert_eq!(guest.request(0x0009, &[1], 0)[0], NO_DATA);
    }
}
