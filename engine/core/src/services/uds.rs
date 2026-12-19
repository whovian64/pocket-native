// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! nwm::UDS, local wireless: a title hosts a network or finds one and joins
//! it, then trades data with the consoles in it. the frames go through
//! wireless's link, to other Pocket Native devices on the LAN, laid out as
//! Azahar lays them out. nothing here knows any game.

use serde::{Deserialize, Serialize};

use std::collections::{BTreeMap, VecDeque};

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::object::{KObject, ObjectId};
use crate::kernel::sync::{Event, ResetType};
use crate::kernel::thread::{nanos_to_ticks, ThreadId, ThreadStatus};
use crate::services::uds_frames::{self as frames, network, Logoff, NodeInfo, SecureData};
use crate::wireless::{self, Frame, FrameKind, Mac, BROADCAST};
use crate::System;
use zakuro_common::result::{Level, Module, ResultCode, Summary};

const NOT_CONNECTED: u32 = 3;
pub(crate) const HOST: u32 = 6;
pub(crate) const CONNECTING: u32 = 7;
pub(crate) const CLIENT: u32 = 9;
const SPECTATOR: u32 = 10;
const ESTABLISHED: u32 = 1;
const LOST: u32 = 4;

pub(crate) const CLIENT_CONNECTION: u8 = 1;
const SPECTATOR_CONNECTION: u8 = 2;
pub(crate) const HOST_NODE: u16 = 1;
pub(crate) const EVERY_NODE: u16 = 0xFFFF;
const DEFAULT_CHANNEL: u8 = 11;
const MAX_SEND: usize = 0x5C6;
const MAX_BEACONS: usize = 15;
const MAX_BINDS: usize = 16;
const MIN_RECEIVE: u32 = 0x5F4;
/// the packets a bind holds back past its queue before the rest are lost.
const WAITING: usize = 64;

/// a beacon every 102.4 ms, a scan takes about 0.3 s, a title waits up to
/// five for a host to take it in, and a host unheard that long is gone.
const BEACON_TICKS: u64 = nanos_to_ticks(102_400_000);
const SCAN_TICKS: u64 = nanos_to_ticks(300_000_000);
/// how often the link is heard while no title uses it.
const IDLE_TICKS: u64 = nanos_to_ticks(50_000_000);
const CONNECT_TICKS: u64 = nanos_to_ticks(5_000_000_000);
const LOST_TICKS: u64 = nanos_to_ticks(5_000_000_000);
const REPORT_TICKS: u64 = nanos_to_ticks(10_000_000_000);

const fn uds(level: Level, summary: Summary, description: u32) -> u32 {
    ResultCode::new(level, summary, Module::Uds, description).0
}
const TOO_LARGE: u32 = uds(Level::Usage, Summary::WrongArgument, 1001);
const BAD_ARGUMENT: u32 = uds(Level::Usage, Summary::WrongArgument, 1002);
const NOT_AUTHORIZED: u32 = uds(Level::Status, Summary::InvalidState, 1002);
const OUT_OF_MEMORY: u32 = uds(Level::Status, Summary::OutOfResource, 1011);
const NOT_INITIALIZED: u32 = uds(Level::Status, Summary::StatusChanged, 1016);
const NOT_FOUND: u32 = uds(Level::Status, Summary::WrongArgument, 1018);
const TIMEOUT: u32 = uds(Level::Status, Summary::Canceled, 1022);
const WRONG_STATUS: u32 = uds(Level::Status, Summary::InvalidState, 490);

/// what GetConnectionStatus answers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct ConnectionStatus {
    status: u32,
    reason: u32,
    node_id: u16,
    changed: u16,
    nodes: [u16; 16],
    total: u8,
    max: u8,
    bitmask: u16,
}

impl ConnectionStatus {
    fn words(&self) -> [u32; 12] {
        let mut words = [0u32; 12];
        words[0] = self.status;
        words[1] = self.reason;
        words[2] = self.node_id as u32 | (self.changed as u32) << 16;
        for (i, pair) in self.nodes.chunks(2).enumerate() {
            words[3 + i] = pair[0] as u32 | (pair[1] as u32) << 16;
        }
        words[11] = self.total as u32 | (self.max as u32) << 8 | (self.bitmask as u32) << 16;
        words
    }
}

/// a console the host knows, by its address.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Station {
    connected: bool,
    spectator: bool,
    id: u16,
}

/// where a title takes the data of a channel from.
#[derive(Serialize, Deserialize)]
struct Bind {
    id: u32,
    channel: u8,
    node: u16,
    event: ObjectId,
    capacity: usize,
    queue: VecDeque<(u16, Vec<u8>)>,
    /// what came in a burst the queue had no room for yet, which the air
    /// would have spread out, going in as the title takes the queue's.
    waiting: VecDeque<(u16, Vec<u8>)>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct UdsState {
    #[serde(skip)]
    link: Option<Box<dyn wireless::Link>>,
    initialized: bool,
    memory: Option<ObjectId>,
    status_event: Option<ObjectId>,
    me: NodeInfo,
    status: ConnectionStatus,
    network: Vec<u8>,
    nodes: Vec<NodeInfo>,
    #[serde(with = "zakuro_common::serial::pairs")]
    stations: BTreeMap<Mac, Station>,
    binds: Vec<Bind>,
    beacons: VecDeque<Frame>,
    next_beacon: u64,
    spectator: bool,
    /// the thread in ConnectToNetwork, the command to answer it for, and
    /// when it stops waiting.
    connecting: Option<(ThreadId, u16, u64)>,
    host_heard: u64,
    channel: u8,
    sequence: u16,
    /// data frames sent and taken in, told every so often.
    traffic: (u64, u64),
    next_report: u64,
    /// the data Download Play takes in for itself, by who sent it, on any
    /// channel, a host's broadcasts heard before joining as well.
    pub(crate) tap: Option<VecDeque<(Mac, u8, u16, Vec<u8>)>>,
}

impl UdsState {
    /// a link of the caller's own instead of the LAN, for tests.
    pub fn set_link(&mut self, link: Box<dyn wireless::Link>) {
        self.link = Some(link);
    }

    /// the link before's.
    pub(crate) fn take_host(&mut self, before: &mut UdsState) {
        self.link = before.link.take();
    }

    fn connected(&self) -> bool {
        matches!(self.status.status, HOST | CLIENT | SPECTATOR)
    }

    fn mac(&self) -> Mac {
        self.link.as_ref().map_or([0; 6], |link| link.mac())
    }

    fn host_mac(&self) -> Mac {
        self.network.get(..6).and_then(|mac| mac.try_into().ok()).unwrap_or([0; 6])
    }

    fn send(&mut self, kind: FrameKind, to: Mac, data: Vec<u8>) {
        let channel = self.channel;
        if let Some(link) = &mut self.link {
            let frame = Frame { kind, channel, from: link.mac(), to, data };
            link.send(&frame);
        }
    }
}

/// what local wireless is doing, for the menu, with the players in the
/// network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Off,
    Idle,
    Searching,
    Hosting(u8),
    Connected(u8),
}

/// hellos out and in while the game is paused.
pub fn listen(system: &mut System) {
    if let Some(link) = &mut system.services.uds.link {
        link.listen();
    }
}

/// asks a device's owner to play this game.
pub fn invite(system: &mut System, to: Mac) {
    if let Some(link) = &mut system.services.uds.link {
        link.invite(to);
    }
}

/// the invitations that came since the last call.
pub fn invites(system: &mut System) -> Vec<wireless::Invite> {
    system.services.uds.link.as_mut().map(|link| link.invites()).unwrap_or_default()
}

/// the consoles in this one's network: the ones it hosts, or its host.
pub fn room(system: &System) -> Vec<Mac> {
    let uds = &system.services.uds;
    match uds.status.status {
        HOST => uds.stations.iter().filter(|(_, station)| station.connected).map(|(&mac, _)| mac).collect(),
        CLIENT | SPECTATOR => vec![uds.host_mac()],
        _ => Vec::new(),
    }
}

/// sends a console out of the network this one hosts.
pub fn kick(system: &mut System, mac: Mac) {
    let station = system.services.uds.stations.get(&mac).filter(|station| station.connected && !station.spectator).map(|station| station.id);
    if let (HOST, Some(node)) = (system.services.uds.status.status, station) {
        eject(system, node);
    }
}

/// the devices local wireless heard from lately.
pub fn found(system: &System) -> Vec<wireless::Found> {
    system.services.uds.link.as_ref().map(|link| link.found()).unwrap_or_default()
}

/// how this device stands with an Azahar room, none off one.
pub fn room_status(system: &System) -> Option<String> {
    system.services.uds.link.as_ref().and_then(|link| link.status())
}

/// the port local wireless is on, where a host hands its Download Play child out too.
pub fn port(system: &System) -> Option<u16> {
    system.services.uds.link.as_ref().map(|link| link.port()).filter(|&port| port != 0)
}

pub fn activity(system: &System) -> Activity {
    let uds = &system.services.uds;
    if system.config.wireless.is_none() {
        return Activity::Off;
    }
    if uds.link.is_none() || !uds.initialized {
        return Activity::Idle;
    }
    match uds.status.status {
        HOST => Activity::Hosting(uds.status.total),
        CLIENT | SPECTATOR => Activity::Connected(uds.status.total),
        _ => Activity::Searching,
    }
}

/// local wireless switched or set up anew while a title runs: a link on
/// other settings leaves its network and closes, and the title's next
/// command opens one on the new, or finds wireless off.
pub fn configure(system: &mut System, wireless: Option<wireless::Settings>) {
    if system.config.wireless == wireless {
        return;
    }
    // names, players and blocks change with the link up, the network kept
    if let (Some(old), Some(new), Some(link)) = (&system.config.wireless, &wireless, &mut system.services.uds.link) {
        if (old.port, old.mac, &old.room) == (new.port, new.mac, &new.room) {
            link.update(new);
            let blocked = new.blocked.clone();
            system.config.wireless = wireless;
            for mac in blocked {
                kick(system, mac);
            }
            return;
        }
    }
    system.config.wireless = wireless;
    if system.services.uds.link.is_some() {
        leave(system, false);
        system.services.uds.link = None;
    }
}

/// opens the link the first time a title asks for local wireless, none
/// with it off or when the device has no network to open one on.
pub(crate) fn open_link(system: &mut System) -> bool {
    if system.services.uds.link.is_some() {
        return true;
    }
    let Some(settings) = system.config.wireless.clone() else { return false };
    let mac = settings.mac.unwrap_or_else(wireless::new_mac);
    let link: std::io::Result<Box<dyn wireless::Link>> = match &settings.room {
        Some(wireless::Room::Join { address, password }) => crate::room::RoomLink::join(&settings, mac, address, password).map(|room| Box::new(room) as _),
        Some(wireless::Room::Host { port, password }) => crate::room::RoomLink::host(&settings, mac, *port, password).map(|room| Box::new(room) as _),
        None => wireless::Lan::open(&settings, mac).map(|lan| Box::new(lan) as _),
    };
    match link {
        Ok(link) => {
            system.services.uds.link = Some(link);
            true
        }
        Err(error) => {
            log::warn!("nwm::UDS: no local wireless, {} ({error})", if settings.room.is_some() { "no room" } else { "the LAN can't be listened on" });
            system.config.wireless = None;
            false
        }
    }
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    let command = header.command_id();
    let get = |system: &mut System, index: u32| buffer.get(&mut system.memory, index);
    let initialize = matches!(command, 0x0001 | 0x001B);
    let open = if initialize || system.services.uds.initialized { open_link(system) } else { system.services.uds.link.is_some() };
    if !open {
        // wireless switched off, which the offline reply says
        return false;
    }
    match command {
        // InitializeDeprecated / InitializeWithVersion(size, node, [version],
        // shared memory)
        0x0001 | 0x001B => {
            let mut node = [0u8; frames::NODE_INFO_SIZE];
            for i in 0..10 {
                node[i * 4..i * 4 + 4].copy_from_slice(&get(system, 2 + i as u32).to_le_bytes());
            }
            let memory = get(system, header.normal_params() + 2);
            initialize_state(system, NodeInfo::read(&node), memory);
            let handle = status_event_handle(system);
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, Descriptor::handles(1));
            buffer.set(&mut system.memory, 3, handle);
        }
        // Shutdown
        0x0003 => {
            shutdown(system);
            buffer.reply(&mut system.memory, command, &[]);
        }
        // BeginHostingNetwork(passphrase size, network, passphrase) and the
        // deprecated one, the network's first 0x3C bytes in the request
        0x001D | 0x0004 => {
            let network = if command == 0x001D { read_static(system, buffer, 2) } else { read_words(system, buffer, 1, 15) };
            begin_hosting(system, &network);
            buffer.reply(&mut system.memory, command, &[]);
        }
        // EjectClient(node)
        0x0005 => {
            let node = get(system, 1) as u16;
            let result = if system.services.uds.status.status != HOST { NOT_AUTHORIZED } else { eject(system, node) };
            reply_result(system, buffer, command, result);
        }
        // EjectSpectators / UpdateNetworkAttribute(bitmask, flag) /
        // SetMaxSendDelay / Flush / SetProbeResponseParam / ScanOnConnection
        0x0006 | 0x0007 | 0x0015 | 0x0020..=0x0022 => {
            log::debug!("nwm::UDS: command 0x{command:04X}, nothing to do");
            buffer.reply(&mut system.memory, command, &[]);
        }
        // DestroyNetwork
        0x0008 => {
            let result = if system.services.uds.status.status == HOST {
                leave(system, false);
                0
            } else {
                WRONG_STATUS
            };
            reply_result(system, buffer, command, result);
        }
        // ConnectToNetwork(type, passphrase size, network, passphrase) and
        // the deprecated one
        0x001E | 0x0009 => {
            let (network, connection) = if command == 0x001E {
                (read_static(system, buffer, 3), get(system, 1) as u8)
            } else {
                (read_words(system, buffer, 1, 15), get(system, 16) as u8)
            };
            connect(system, buffer, command, &network, connection);
        }
        // DisconnectNetwork
        0x000A => {
            let result = match system.services.uds.status.status {
                HOST => WRONG_STATUS,
                _ => {
                    leave(system, false);
                    0
                }
            };
            reply_result(system, buffer, command, result);
        }
        // GetConnectionStatus, the nodes that changed told once
        0x000B => {
            let words = system.services.uds.status.words();
            system.services.uds.status.changed = 0;
            buffer.reply(&mut system.memory, command, &words);
        }
        // GetNodeInformation(node)
        0x000D => {
            let id = get(system, 1) as u16;
            let uds = &system.services.uds;
            let node = uds.nodes.iter().find(|node| node.id == id && id != 0).copied();
            match (uds.initialized, node) {
                (false, _) => buffer.reply_error(&mut system.memory, command, NOT_INITIALIZED),
                (true, None) => buffer.reply_error(&mut system.memory, command, NOT_FOUND),
                (true, Some(node)) => {
                    let bytes = node.bytes();
                    let words: Vec<u32> = bytes.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
                    buffer.reply(&mut system.memory, command, &words);
                }
            }
        }
        // DecryptBeaconData(network, first tag, second tag), the nodes in
        // the beacon of a network a scan found
        0x000E | 0x001F => {
            let network = read_static(system, buffer, 1);
            let first = read_static(system, buffer, 3);
            let second = read_static(system, buffer, 5);
            let mut network = network;
            network.resize(frames::NETWORK_INFO_SIZE, 0);
            let nodes = frames::beacon_nodes(&network, &first, &second);
            let mut out = vec![0u8; frames::NODE_INFO_SIZE * frames::MAX_NODES];
            for (i, node) in nodes.iter().enumerate() {
                out[i * frames::NODE_INFO_SIZE..(i + 1) * frames::NODE_INFO_SIZE].copy_from_slice(&node.bytes());
            }
            reply_static(system, buffer, command, &[], &out);
        }
        // RecvBeaconBroadcastData(size, scan filter, wlan comm id, id, event,
        // buffer), the beacons heard since the last scan, then a scan's time
        0x000F => {
            let size = get(system, 1) as usize;
            let mac = [get(system, 4).to_le_bytes(), get(system, 5).to_le_bytes()].concat();
            let mac: Mac = mac[..6].try_into().unwrap();
            let comm = get(system, 15);
            let (descriptor, out) = (get(system, 19), get(system, 20));
            let data = scan(system, size, mac, comm);
            system.memory.write_bytes(out, &data);
            buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, descriptor);
            buffer.set(&mut system.memory, 3, out);
            let tick = system.cpu.cycles;
            system.kernel.sleep_current(SCAN_TICKS, tick);
        }
        // SetApplicationData(size, data)
        0x0010 => {
            let size = get(system, 1) as usize;
            if size > frames::APPLICATION_DATA_SIZE {
                buffer.reply_error(&mut system.memory, command, TOO_LARGE);
                return true;
            }
            let data = read_static(system, buffer, 2);
            let uds = &mut system.services.uds;
            uds.network.resize(frames::NETWORK_INFO_SIZE, 0);
            uds.network[network::APPLICATION_DATA_SIZE] = size as u8;
            let at = network::APPLICATION_DATA;
            uds.network[at..at + frames::APPLICATION_DATA_SIZE].fill(0);
            uds.network[at..at + size.min(data.len())].copy_from_slice(&data[..size.min(data.len())]);
            buffer.reply(&mut system.memory, command, &[]);
        }
        // GetApplicationData(size)
        0x0011 => {
            let room = get(system, 1) as usize;
            let uds = &system.services.uds;
            let size = uds.network.get(network::APPLICATION_DATA_SIZE).copied().unwrap_or(0) as usize;
            let data = if room < size { Vec::new() } else { uds.network[network::APPLICATION_DATA..network::APPLICATION_DATA + size].to_vec() };
            reply_static(system, buffer, command, &[data.len() as u32], &data);
        }
        // Bind(bind node, receive buffer size, channel, network node)
        0x0012 => {
            let (id, capacity, channel, node) = (get(system, 1), get(system, 2), get(system, 3) as u8, get(system, 4) as u16);
            if channel == 0 || id == 0 {
                buffer.reply_error(&mut system.memory, command, BAD_ARGUMENT);
            } else if system.services.uds.binds.len() >= MAX_BINDS {
                buffer.reply_error(&mut system.memory, command, OUT_OF_MEMORY);
            } else if capacity < MIN_RECEIVE {
                buffer.reply_error(&mut system.memory, command, TOO_LARGE);
            } else {
                unbind(system, id);
                let event = system.kernel.objects.insert(KObject::Event(Event::new(ResetType::OneShot, "nwm::UDS:Bind")));
                system.kernel.objects.add_ref(event);
                let handle = system.kernel.handles.create(&mut system.kernel.objects, event, "nwm::UDS bind event");
                system.services.uds.binds.push(Bind { id, channel, node, event, capacity: capacity as usize, queue: VecDeque::new(), waiting: VecDeque::new() });
                buffer.set(&mut system.memory, 0, Header::new(command, 1, 2).0);
                buffer.set(&mut system.memory, 1, 0);
                buffer.set(&mut system.memory, 2, Descriptor::handles(1));
                buffer.set(&mut system.memory, 3, handle);
            }
        }
        // Unbind(bind node)
        0x0013 => {
            let id = get(system, 1);
            if id == 0 {
                buffer.reply_error(&mut system.memory, command, BAD_ARGUMENT);
            } else {
                unbind(system, id);
                buffer.reply(&mut system.memory, command, &[id, 0, 0, 0]);
            }
        }
        // PullPacket(bind node, room in words, room in bytes)
        0x0014 => {
            let (id, words, room) = (get(system, 1), get(system, 2), get(system, 3) as usize);
            let uds = &mut system.services.uds;
            let connected = uds.connected();
            let Some(bind) = uds.binds.iter_mut().find(|bind| bind.id == id).filter(|_| connected) else {
                buffer.reply_error(&mut system.memory, command, NOT_AUTHORIZED);
                return true;
            };
            if bind.queue.front().is_some_and(|(_, data)| data.len() > room) {
                buffer.reply_error(&mut system.memory, command, TOO_LARGE);
                return true;
            }
            let (src, data) = bind.queue.pop_front().unwrap_or_default();
            let (mut held, waited) = (bind.queue.iter().map(|(_, data)| data.len()).sum::<usize>(), bind.waiting.len());
            while let Some((_, next)) = bind.waiting.front().filter(|(_, next)| held + next.len() <= bind.capacity) {
                held += next.len();
                bind.queue.extend(bind.waiting.pop_front());
            }
            let (moved, event) = (bind.waiting.len() < waited, bind.event);
            let size = data.len() as u32;
            let (destination, capacity) = static_destination(system, buffer);
            system.memory.write_bytes(destination, &data[..data.len().min(capacity as usize)]);
            let span = (words.min(0x172) << 2).min(capacity);
            buffer.set(&mut system.memory, 0, Header::new(command, 3, 2).0);
            buffer.set(&mut system.memory, 1, 0);
            buffer.set(&mut system.memory, 2, size);
            buffer.set(&mut system.memory, 3, src as u32);
            buffer.set(&mut system.memory, 4, Descriptor::static_buffer(span, 0));
            buffer.set(&mut system.memory, 5, destination);
            if moved {
                system.kernel.signal_event(event);
            }
        }
        // SendTo(?, node, channel, ?, size, flags, data)
        0x0017 => {
            let (dest, channel, size, flags) = (get(system, 2) as u16, get(system, 3) as u8, get(system, 5) as usize, get(system, 6) as u8);
            let data = read_static(system, buffer, 7);
            let result = send_to(system, dest, channel, &data[..size.min(data.len())], size, flags);
            reply_result(system, buffer, command, result);
        }
        // GetChannel
        0x001A => {
            let uds = &system.services.uds;
            let channel = if uds.status.status == NOT_CONNECTED || !uds.initialized { 0 } else { uds.channel };
            buffer.reply(&mut system.memory, command, &[channel as u32]);
        }
        _ => crate::services::unimplemented(system, buffer, header, "nwm::UDS"),
    }
    true
}

fn reply_result(system: &mut System, buffer: &CommandBuffer, command: u16, result: u32) {
    if result == 0 {
        buffer.reply(&mut system.memory, command, &[]);
    } else {
        buffer.reply_error(&mut system.memory, command, result);
    }
}

/// a static buffer the request carries, its descriptor at index.
fn read_static(system: &mut System, buffer: &CommandBuffer, index: u32) -> Vec<u8> {
    let descriptor = buffer.get(&mut system.memory, index);
    let address = buffer.get(&mut system.memory, index + 1);
    let size = ((descriptor >> 14) as usize).min(0x1000);
    let mut data = vec![0u8; size];
    system.memory.read_bytes(address, &mut data);
    data
}

/// words of the request as bytes, a struct it carries in them.
fn read_words(system: &mut System, buffer: &CommandBuffer, first: u32, count: u32) -> Vec<u8> {
    (first..first + count).flat_map(|index| buffer.get(&mut system.memory, index).to_le_bytes()).collect()
}

/// where the caller takes a static buffer back.
fn static_destination(system: &mut System, buffer: &CommandBuffer) -> (u32, u32) {
    let tls = system.kernel.current().map_or(0, |thread| thread.tls);
    buffer.static_buffer(&mut system.memory, tls, 0)
}

/// a reply of values, then the data in the caller's first static buffer.
fn reply_static(system: &mut System, buffer: &CommandBuffer, command: u16, values: &[u32], data: &[u8]) {
    let (destination, capacity) = static_destination(system, buffer);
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

fn status_event_handle(system: &mut System) -> u32 {
    let kernel = &mut system.kernel;
    kernel.service_handle(&mut system.services.uds.status_event, "nwm::UDS status event", || {
        KObject::Event(Event::new(ResetType::OneShot, "nwm::UDS:ConnectionStatus"))
    })
}

fn signal_status(system: &mut System) {
    if let Some(event) = system.services.uds.status_event {
        system.kernel.signal_event(event);
    }
}

pub(crate) fn initialize_state(system: &mut System, mut me: NodeInfo, memory: u32) {
    // a console that never set up friends has no seed, and titles that
    // tell their players apart by it would take two such for one. its
    // address stands in, as Azahar does for Luigi's Mansion
    let mac = system.services.uds.mac();
    if me.seed == 0 {
        me.seed = u64::from_le_bytes([mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0, 0]);
    }
    leave(system, false);
    let memory = system.kernel.resolve(memory);
    let uds = &mut system.services.uds;
    uds.initialized = true;
    uds.memory = memory;
    uds.me = me;
    uds.status = ConnectionStatus { status: NOT_CONNECTED, ..ConnectionStatus::default() };
    uds.nodes = vec![me];
    uds.channel = DEFAULT_CHANNEL;
    log::info!("nwm::UDS: local wireless on as {}", wireless::mac_string(&mac));
}

pub(crate) fn shutdown(system: &mut System) {
    leave(system, false);
    let uds = &mut system.services.uds;
    uds.initialized = false;
    uds.status = ConnectionStatus::default();
    uds.memory = None;
    uds.beacons.clear();
}

pub(crate) fn begin_hosting(system: &mut System, info: &[u8]) {
    let mac = system.services.uds.mac();
    let now = system.cpu.cycles;
    let uds = &mut system.services.uds;
    let mut network = vec![0u8; frames::NETWORK_INFO_SIZE];
    network[..info.len().min(frames::NETWORK_INFO_SIZE)].copy_from_slice(&info[..info.len().min(frames::NETWORK_INFO_SIZE)]);
    network[network::OUI..network::OUI + 3].copy_from_slice(&frames::NINTENDO_OUI);
    network[network::OUI_TYPE] = frames::OUI_NETWORK_INFO;
    network[network::HOST_MAC..network::HOST_MAC + 6].copy_from_slice(&mac);
    if network[network::CHANNEL] == 0 {
        network[network::CHANNEL] = DEFAULT_CHANNEL;
    }
    let max = network[network::MAX_NODES].clamp(1, frames::MAX_NODES as u8);
    network[network::MAX_NODES] = max;
    network[network::TOTAL_NODES] = 1;
    uds.channel = network[network::CHANNEL];
    uds.me.id = HOST_NODE;
    uds.nodes = vec![NodeInfo::default(); max as usize];
    uds.nodes[0] = uds.me;
    uds.stations.clear();
    let mut status = ConnectionStatus { status: HOST, reason: ESTABLISHED, node_id: HOST_NODE, total: 1, max, ..ConnectionStatus::default() };
    status.nodes[0] = HOST_NODE;
    status.bitmask = 1;
    status.changed = 1;
    uds.status = status;
    uds.network = network;
    uds.next_beacon = now;
    log::info!("nwm::UDS: hosting a network of up to {max} for wlan comm id {:08X}", u32::from_be_bytes(uds.network[network::WLAN_COMM_ID..network::WLAN_COMM_ID + 4].try_into().unwrap()));
    signal_status(system);
    beacon(system);
}

pub(crate) fn connect(system: &mut System, buffer: &CommandBuffer, command: u16, info: &[u8], connection: u8) {
    join(system, info, connection);
    // a title waits until the host has taken it in, or for nothing
    buffer.reply_error(&mut system.memory, command, TIMEOUT);
    let now = system.cpu.cycles;
    if let Some(thread) = system.kernel.current_thread {
        system.services.uds.connecting = Some((thread, command, now + CONNECT_TICKS));
        system.kernel.sleep_current(CONNECT_TICKS, now);
    }
}

/// asks the network's host to take this one in.
pub(crate) fn join(system: &mut System, info: &[u8], connection: u8) {
    let now = system.cpu.cycles;
    let uds = &mut system.services.uds;
    let mut network = vec![0u8; frames::NETWORK_INFO_SIZE];
    network[..info.len().min(frames::NETWORK_INFO_SIZE)].copy_from_slice(&info[..info.len().min(frames::NETWORK_INFO_SIZE)]);
    if network[network::CHANNEL] != 0 {
        uds.channel = network[network::CHANNEL];
    }
    uds.network = network;
    uds.spectator = connection == SPECTATOR_CONNECTION;
    uds.status.status = CONNECTING;
    uds.host_heard = now;
    let host = uds.host_mac();
    log::info!("nwm::UDS: joining the network of {}", wireless::mac_string(&host));
    uds.send(FrameKind::Authentication, host, frames::authentication(1));
}

/// answers the title waiting in ConnectToNetwork, at once.
fn finish_connecting(system: &mut System, result: u32) {
    let Some((thread, command, until)) = system.services.uds.connecting.take() else { return };
    let tick = system.cpu.cycles;
    let waiting = system.kernel.thread(thread);
    if waiting.status != ThreadStatus::Sleeping || waiting.wakeup_at != Some(until) || tick >= until {
        return;
    }
    let reply = CommandBuffer::new(waiting.tls);
    reply_result(system, &reply, command, result);
    system.kernel.wake_early(thread, tick);
}

/// leaves the network, a client telling its host, a host its clients;
/// lost for one whose host went away.
pub(crate) fn leave(system: &mut System, lost: bool) {
    let uds = &mut system.services.uds;
    let was = uds.status.status;
    match was {
        HOST => {
            let clients: Vec<Mac> = uds.stations.keys().copied().collect();
            for client in clients {
                uds.send(FrameKind::Deauthentication, client, Vec::new());
            }
        }
        CLIENT | SPECTATOR | CONNECTING if !lost => {
            let host = uds.host_mac();
            uds.send(FrameKind::Deauthentication, host, Vec::new());
        }
        _ => {}
    }
    uds.stations.clear();
    let node_id = uds.status.node_id;
    let reason = if lost && was != NOT_CONNECTED { LOST } else { 0 };
    uds.status = ConnectionStatus { status: if uds.initialized { NOT_CONNECTED } else { 0 }, reason, node_id, ..ConnectionStatus::default() };
    if was == CONNECTING {
        finish_connecting(system, TIMEOUT);
    }
    let binds = std::mem::take(&mut system.services.uds.binds);
    for bind in binds {
        system.kernel.signal_event(bind.event);
        system.kernel.objects.release(bind.event);
    }
    if was != NOT_CONNECTED && was != 0 {
        if lost {
            log::info!("nwm::UDS: the connection to the host was lost");
        }
        signal_status(system);
    }
}

fn unbind(system: &mut System, id: u32) {
    let binds = &mut system.services.uds.binds;
    if let Some(index) = binds.iter().position(|bind| bind.id == id) {
        let bind = binds.remove(index);
        system.kernel.signal_event(bind.event);
        system.kernel.objects.release(bind.event);
    }
}

pub(crate) fn eject(system: &mut System, node: u16) -> u32 {
    let uds = &mut system.services.uds;
    let Some((&mac, _)) = uds.stations.iter().find(|(_, station)| station.connected && station.id == node && !station.spectator) else {
        return NOT_FOUND;
    };
    uds.send(FrameKind::Deauthentication, mac, Vec::new());
    station_left(system, mac);
    0
}

pub(crate) fn send_to(system: &mut System, dest: u16, channel: u8, data: &[u8], size: usize, flags: u8) -> u32 {
    let uds = &mut system.services.uds;
    if !matches!(uds.status.status, HOST | CLIENT) {
        return NOT_AUTHORIZED;
    }
    if dest == 0 || dest == uds.status.node_id {
        return NOT_FOUND;
    }
    if size > MAX_SEND {
        return TOO_LARGE;
    }
    let to = if flags & 2 != 0 || dest == EVERY_NODE {
        BROADCAST
    } else if dest == HOST_NODE {
        uds.host_mac()
    } else {
        match uds.stations.iter().find(|(_, station)| station.connected && station.id == dest) {
            Some((mac, _)) => *mac,
            None => return NOT_FOUND,
        }
    };
    uds.sequence = uds.sequence.wrapping_add(1);
    uds.traffic.0 += 1;
    let header = SecureData { channel, sequence: uds.sequence, dest, src: uds.status.node_id, management: false };
    uds.send(FrameKind::Data, to, frames::data(data, &header));
    0
}

/// the beacons for a scan, in the layout RecvBeaconBroadcastData gives
/// them: a header, then each with one of its own.
fn scan(system: &mut System, size: usize, only: Mac, comm: u32) -> Vec<u8> {
    poll(system);
    let uds = &mut system.services.uds;
    let mut beacons: Vec<Frame> = uds.beacons.drain(..).collect();
    if only != BROADCAST {
        beacons.retain(|beacon| beacon.from == only);
    }
    if comm != 0 {
        beacons.retain(|beacon| frames::beacon_wlan_comm_id(&beacon.data) == Some(comm));
    }
    let mut out = vec![0u8; 12];
    let mut count = 0u32;
    for beacon in beacons {
        let total = 0x1C + beacon.data.len();
        if out.len() + total > size {
            break;
        }
        let mut entry = (total as u32).to_le_bytes().to_vec();
        entry.extend_from_slice(&[0, beacon.channel, 0, 0]);
        entry.extend_from_slice(&beacon.from);
        entry.extend_from_slice(&[0; 6]);
        entry.extend_from_slice(&(total as u32).to_le_bytes());
        entry.extend_from_slice(&0x1Cu32.to_le_bytes());
        out.extend_from_slice(&entry);
        out.extend_from_slice(&beacon.data);
        count += 1;
    }
    if count > 0 {
        log::debug!("nwm::UDS: a scan heard {count} network(s)");
    }
    let total = out.len() as u32;
    out[..4].copy_from_slice(&(size as u32).to_le_bytes());
    out[4..8].copy_from_slice(&total.to_le_bytes());
    out[8..12].copy_from_slice(&count.to_le_bytes());
    out
}

/// the beacons heard since the last look, for Download Play's own scan.
pub(crate) fn take_beacons(system: &mut System) -> Vec<Frame> {
    poll(system);
    system.services.uds.beacons.drain(..).collect()
}

/// the status, this console's node and the nodes in the network, a bit
/// each.
pub(crate) fn membership(system: &System) -> (u32, u16, u16) {
    let status = &system.services.uds.status;
    (status.status, status.node_id, status.bitmask)
}

pub(crate) fn node(system: &System, id: u16) -> Option<NodeInfo> {
    system.services.uds.nodes.iter().find(|node| node.id == id && id != 0).copied()
}

fn beacon(system: &mut System) {
    let uds = &mut system.services.uds;
    let frame = frames::beacon(&uds.network, &uds.nodes, uds.status.bitmask);
    uds.send(FrameKind::Beacon, BROADCAST, frame);
}

/// the frames that came in, and a beacon when one is due, every audio frame.
pub fn tick(system: &mut System) {
    // the link is up while wireless is on, for the devices nearby to be
    // found before a title opens local play
    if system.config.wireless.is_none() || !open_link(system) {
        return;
    }
    let now = system.cpu.cycles;
    let uds = &mut system.services.uds;
    if !uds.initialized {
        if now >= uds.next_beacon {
            uds.next_beacon = now + IDLE_TICKS;
            if let Some(link) = &mut uds.link {
                link.receive();
            }
        }
        return;
    }
    if uds.status.status == HOST && now >= uds.next_beacon {
        system.services.uds.next_beacon = now + BEACON_TICKS;
        beacon(system);
    }
    poll(system);
    let uds = &mut system.services.uds;
    if now >= uds.next_report {
        uds.next_report = now + REPORT_TICKS;
        if uds.connected() && uds.traffic != (0, 0) {
            log::debug!("nwm::UDS: node {} of {}, {} data frames sent, {} taken in", uds.status.node_id, uds.status.total, uds.traffic.0, uds.traffic.1);
        }
    }
    if uds.connecting.is_some_and(|(_, _, until)| now >= until) {
        // the title stopped waiting, its answer the timeout
        uds.connecting = None;
        if uds.status.status == CONNECTING {
            uds.status.status = NOT_CONNECTED;
        }
    }
    if matches!(uds.status.status, CLIENT | SPECTATOR | CONNECTING) && now.saturating_sub(uds.host_heard) > LOST_TICKS {
        leave(system, true);
    }
}

fn poll(system: &mut System) {
    let Some(link) = &mut system.services.uds.link else { return };
    for frame in link.receive() {
        receive(system, frame);
    }
}

fn receive(system: &mut System, frame: Frame) {
    let now = system.cpu.cycles;
    let uds = &mut system.services.uds;
    if !uds.initialized {
        return;
    }
    if frame.from == uds.host_mac() && uds.status.status != HOST {
        uds.host_heard = now;
    }
    match frame.kind {
        FrameKind::Beacon => {
            uds.beacons.retain(|beacon| beacon.from != frame.from);
            uds.beacons.push_back(frame);
            if uds.beacons.len() > MAX_BEACONS {
                uds.beacons.pop_front();
            }
        }
        FrameKind::Authentication => {
            if uds.status.status != HOST || frames::authentication_sequence(&frame.data) != Some(1) {
                return;
            }
            if uds.status.total >= uds.status.max {
                log::info!("nwm::UDS: {} wants in, the network is full", wireless::mac_string(&frame.from));
                return;
            }
            if uds.stations.get(&frame.from).is_some_and(|station| station.connected) {
                return;
            }
            uds.stations.insert(frame.from, Station { connected: false, spectator: false, id: 0 });
            let network_id = u32::from_be_bytes(uds.network[network::NETWORK_ID..network::NETWORK_ID + 4].try_into().unwrap());
            uds.send(FrameKind::Authentication, frame.from, frames::authentication(2));
            uds.send(FrameKind::AssociationResponse, frame.from, frames::association_response(1, network_id));
        }
        FrameKind::AssociationResponse => {
            if uds.status.status != CONNECTING || frame.from != uds.host_mac() {
                return;
            }
            match frames::association_result(&frame.data) {
                Some((0, association)) => {
                    let connection = if uds.spectator { SPECTATOR_CONNECTION } else { CLIENT_CONNECTION };
                    let start = frames::eapol_start(association, connection, &uds.me);
                    uds.send(FrameKind::Data, frame.from, start);
                }
                _ => log::warn!("nwm::UDS: the host turned us away"),
            }
        }
        FrameKind::Data => match frames::ether_type(&frame.data) {
            Some(frames::ETHER_EAPOL) => eapol(system, &frame),
            Some(frames::ETHER_SECURE_DATA) => secure_data(system, &frame),
            _ => {}
        },
        FrameKind::Deauthentication => {
            if uds.status.status == HOST {
                station_left(system, frame.from);
            } else if frame.from == uds.host_mac() && matches!(uds.status.status, CLIENT | SPECTATOR | CONNECTING) {
                leave(system, true);
            }
        }
        FrameKind::NodeMap => {
            if uds.status.status != HOST && frame.from == uds.host_mac() {
                uds.stations = frames::parse_node_map(&frame.data).into_iter().map(|(mac, id)| (mac, Station { connected: true, spectator: false, id })).collect();
            }
        }
    }
}

fn eapol(system: &mut System, frame: &Frame) {
    let mac = system.services.uds.mac();
    let uds = &mut system.services.uds;
    match frames::eapol_kind(&frame.data) {
        Some(frames::EAPOL_START) if uds.status.status == HOST => {
            let Some((connection, mut node)) = frames::parse_eapol_start(&frame.data) else { return };
            match uds.stations.get(&frame.from) {
                Some(station) if !station.connected => {}
                _ => return,
            }
            if connection == SPECTATOR_CONNECTION {
                uds.stations.insert(frame.from, Station { connected: true, spectator: true, id: 0 });
            } else {
                let Some(index) = (0..uds.status.max as usize).find(|index| uds.status.bitmask & 1 << index == 0) else { return };
                let id = index as u16 + 1;
                node.id = id;
                uds.status.bitmask |= 1 << index;
                uds.status.changed |= 1 << index;
                uds.status.nodes[index] = id;
                uds.status.total += 1;
                uds.nodes[index] = node;
                uds.network[network::TOTAL_NODES] = uds.status.total;
                uds.stations.insert(frame.from, Station { connected: true, spectator: false, id });
                log::info!("nwm::UDS: {} joined as node {id}", wireless::mac_string(&frame.from));
                let map: Vec<(Mac, u16)> = uds.stations.iter().filter(|(_, station)| station.connected && !station.spectator).map(|(mac, station)| (*mac, station.id)).collect();
                uds.send(FrameKind::NodeMap, BROADCAST, frames::node_map(&map));
            }
            let assigned = uds.stations[&frame.from].id;
            send_node_list(system, frame.from, assigned);
            signal_status(system);
        }
        Some(frames::EAPOL_LOGOFF) if frame.from == uds.host_mac() => {
            let Some(logoff) = frames::parse_eapol_logoff(&frame.data) else { return };
            if uds.status.status == CONNECTING {
                // Azahar's hosts leave the address out
                if logoff.client != mac && logoff.client != [0; 6] {
                    return;
                }
                uds.status = ConnectionStatus {
                    status: if uds.spectator { SPECTATOR } else { CLIENT },
                    reason: ESTABLISHED,
                    node_id: logoff.assigned,
                    max: logoff.max,
                    ..ConnectionStatus::default()
                };
                uds.me.id = logoff.assigned;
                uds.network[network::MAX_NODES] = logoff.max;
                take_node_list(uds, &logoff);
                uds.status.changed = uds.status.bitmask;
                log::info!("nwm::UDS: joined as node {}", logoff.assigned);
                signal_status(system);
                finish_connecting(system, 0);
            } else if matches!(uds.status.status, CLIENT | SPECTATOR) {
                let before = uds.status.bitmask;
                take_node_list(uds, &logoff);
                uds.status.changed |= before ^ uds.status.bitmask;
                signal_status(system);
            }
        }
        _ => {}
    }
}

/// the host's list of the network's nodes, everyone told, the one that
/// just joined by its address.
fn send_node_list(system: &mut System, client: Mac, assigned: u16) {
    let uds = &mut system.services.uds;
    let logoff = Logoff { assigned, client, connected: uds.status.total, max: uds.status.max, nodes: uds.nodes.clone() };
    uds.send(FrameKind::Data, BROADCAST, frames::eapol_logoff(&logoff));
}

fn take_node_list(uds: &mut UdsState, logoff: &Logoff) {
    uds.status.total = logoff.connected;
    uds.status.nodes = [0; 16];
    uds.status.bitmask = 0;
    uds.nodes = vec![NodeInfo::default(); logoff.max as usize];
    for node in &logoff.nodes {
        let index = node.id as usize;
        if index == 0 || index > frames::MAX_NODES || index > uds.nodes.len() {
            continue;
        }
        uds.status.bitmask |= 1 << (index - 1);
        uds.status.nodes[index - 1] = node.id;
        uds.nodes[index - 1] = *node;
    }
}

fn station_left(system: &mut System, mac: Mac) {
    let uds = &mut system.services.uds;
    let Some(station) = uds.stations.remove(&mac) else { return };
    if !station.connected || station.spectator {
        return;
    }
    let index = station.id as usize - 1;
    uds.status.bitmask &= !(1 << index);
    uds.status.changed |= 1 << index;
    uds.status.nodes[index] = 0;
    uds.status.total = uds.status.total.saturating_sub(1);
    uds.network[network::TOTAL_NODES] = uds.status.total;
    if let Some(node) = uds.nodes.get_mut(index) {
        *node = NodeInfo::default();
    }
    log::info!("nwm::UDS: node {} left", station.id);
    // the others hear who is left, which Azahar's clients take as well
    send_node_list(system, [0; 6], 0);
    signal_status(system);
}

fn secure_data(system: &mut System, frame: &Frame) {
    let uds = &mut system.services.uds;
    if let (Some(tap), Some((header, payload))) = (&mut uds.tap, frames::parse_data(&frame.data)) {
        let me = uds.status.node_id;
        let connected = matches!(uds.status.status, HOST | CLIENT | SPECTATOR);
        if !header.management && (header.dest == EVERY_NODE || connected && header.dest == me) && (!connected || header.src != me) {
            tap.push_back((frame.from, header.channel, header.src, payload.to_vec()));
            if tap.len() > 256 {
                tap.pop_front();
            }
        }
    }
    if !uds.connected() {
        return;
    }
    let Some((header, payload)) = frames::parse_data(&frame.data) else { return };
    let me = uds.status.node_id;
    if header.src == me || header.management {
        return;
    }
    if header.dest != me && header.dest != EVERY_NODE {
        // a host passes on what came to it for another
        if uds.status.status == HOST && frame.to != BROADCAST {
            uds.send(FrameKind::Data, BROADCAST, frame.data.clone());
        }
        return;
    }
    let mut events = Vec::new();
    for bind in uds.binds.iter_mut().filter(|bind| bind.channel == header.channel && (matches!(bind.node, 0 | EVERY_NODE) || bind.node == header.src)) {
        let held: usize = bind.queue.iter().map(|(_, data)| data.len()).sum();
        if !bind.waiting.is_empty() || held + payload.len() > bind.capacity {
            if bind.waiting.len() < WAITING {
                bind.waiting.push_back((header.src, payload.to_vec()));
                continue;
            }
            log::debug!("nwm::UDS: bind {} is full, a packet is lost", bind.id);
            continue;
        }
        bind.queue.push_back((header.src, payload.to_vec()));
        events.push(bind.event);
    }
    uds.traffic.1 += 1;
    for event in events {
        system.kernel.signal_event(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};
    use crate::wireless::Air;

    const MK: u32 = 0x0012_3400;

    struct Console {
        system: System,
        buffer: CommandBuffer,
    }

    impl Console {
        fn new(air: &Air, mac: u8, name: &str) -> Console {
            let (mut system, buffer) = system_with_thread();
            system.config.wireless = Some(wireless::Settings::default());
            system.services.uds.set_link(air.link([0x40, 0xF4, 0x07, 0, 0, mac]));
            let mut console = Console { system, buffer };
            let shared = console.system.kernel.objects.insert(KObject::Event(Event::new(ResetType::OneShot, "stand-in")));
            let handle = console.system.kernel.handles.create(&mut console.system.kernel.objects, shared, "memory");
            let mut words = vec![0x3000u32];
            let mut node = NodeInfo::default();
            for (i, unit) in name.encode_utf16().take(10).enumerate() {
                node.name[i] = unit;
            }
            words.extend(node.bytes().chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())));
            words.extend([0x0400, Descriptor::handles(1), handle]);
            assert_eq!(console.request(0x001B, &words, 2)[0], 0);
            console
        }

        fn request(&mut self, command: u16, words: &[u32], translate: u32) -> Vec<u32> {
            let normal = words.len() as u32 - translate;
            self.buffer.set(&mut self.system.memory, 0, Header::new(command, normal, translate).0);
            for (i, word) in words.iter().enumerate() {
                self.buffer.set(&mut self.system.memory, i as u32 + 1, *word);
            }
            handle_request(&mut self.system, Target::service("nwm::UDS".into(), 0));
            let header = self.buffer.header(&mut self.system.memory);
            (1..=header.normal_params() + header.translate_params()).map(|i| self.buffer.get(&mut self.system.memory, i)).collect()
        }

        /// guest memory for a request's buffers, in the TLS page past the
        /// thread's block.
        fn put(&mut self, offset: u32, bytes: &[u8]) -> u32 {
            let address = self.system.kernel.current().unwrap().tls + offset;
            self.system.memory.write_bytes(address, bytes);
            address
        }

        /// where a reply's static buffer goes.
        fn take(&mut self) -> u32 {
            let address = self.system.kernel.current().unwrap().tls + 0xC00;
            self.buffer.set(&mut self.system.memory, 0x40, Descriptor::static_buffer(0x400, 0));
            self.buffer.set(&mut self.system.memory, 0x41, address);
            address
        }

        fn status(&mut self) -> ConnectionStatus {
            assert_eq!(self.request(0x000B, &[], 0)[0], 0);
            self.system.services.uds.status
        }

        fn tick(&mut self) {
            self.system.cpu.cycles += nanos_to_ticks(5_000_000);
            tick(&mut self.system);
        }

        fn wake(&mut self) {
            let id = self.system.kernel.current_thread.unwrap();
            let thread = self.system.kernel.thread_mut(id);
            thread.status = ThreadStatus::Running;
            thread.wakeup_at = None;
        }
    }

    fn network_info(max: u8) -> Vec<u8> {
        let mut network = vec![0u8; frames::NETWORK_INFO_SIZE];
        network[network::WLAN_COMM_ID..network::WLAN_COMM_ID + 4].copy_from_slice(&MK.to_be_bytes());
        network[network::NETWORK_ID..network::NETWORK_ID + 4].copy_from_slice(&0x1234_5678u32.to_be_bytes());
        network[network::MAX_NODES] = max;
        network
    }

    fn host(console: &mut Console, max: u8) {
        let network = network_info(max);
        let address = console.put(0x400, &network);
        let words = [0, Descriptor::static_buffer(network.len() as u32, 0), address, Descriptor::static_buffer(0, 1), 0];
        assert_eq!(console.request(0x001D, &words, 4)[0], 0);
    }

    /// a scan as a title does it, the network info it builds from the
    /// beacon: the host's address and the info tag's fields.
    fn scan_for(console: &mut Console) -> Vec<u8> {
        let out = console.put(0x800, &[0; 0x400]);
        let mut words = vec![0x400, 0, 0];
        words.extend([0xFFFF_FFFF, 0xFFFF, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        words.extend([MK, 0, Descriptor::handles(1), 0, (0x400 << 4) | 0xC, out]);
        assert_eq!(console.request(0x000F, &words, 4)[0], 0);
        console.wake();
        let mut data = vec![0u8; 0x400];
        console.system.memory.read_bytes(out, &mut data);
        assert_eq!(u32::from_le_bytes(data[8..12].try_into().unwrap()), 1, "one beacon heard");
        let entry = &data[12..];
        let beacon = &entry[0x1C..u32::from_le_bytes(entry[..4].try_into().unwrap()) as usize];
        let mut network = vec![0u8; frames::NETWORK_INFO_SIZE];
        network[..6].copy_from_slice(&entry[8..14]);
        network[network::CHANNEL] = entry[5];
        let mut at = 12;
        while at < beacon.len() {
            let length = beacon[at + 1] as usize;
            let body = &beacon[at + 2..at + 2 + length];
            if body.len() > 4 && body[3] == frames::OUI_NETWORK_INFO {
                network[network::OUI..network::OUI + 0x1F].copy_from_slice(&body[..0x1F]);
            }
            at += 2 + length;
        }
        network
    }

    fn join(console: &mut Console, network: &[u8]) {
        let address = console.put(0x400, network);
        let words = [CLIENT_CONNECTION as u32, 0, Descriptor::static_buffer(network.len() as u32, 0), address, Descriptor::static_buffer(0, 1), 0];
        console.request(0x001E, &words, 4);
    }

    fn bind(console: &mut Console, id: u32, channel: u32) {
        assert_eq!(console.request(0x0012, &[id, 0x2000, channel, EVERY_NODE as u32], 0)[0], 0);
    }

    fn send(console: &mut Console, dest: u16, channel: u8, data: &[u8]) -> u32 {
        let address = console.put(0x600, data);
        let words = [0, dest as u32, channel as u32, 0, data.len() as u32, 0, Descriptor::static_buffer(data.len() as u32, 0), address];
        console.request(0x0017, &words, 2)[0]
    }

    fn pull(console: &mut Console, id: u32) -> (u16, Vec<u8>) {
        let out = console.take();
        let reply = console.request(0x0014, &[id, 0x100, 0x400], 0);
        assert_eq!(reply[0], 0);
        let mut data = vec![0u8; reply[1] as usize];
        console.system.memory.read_bytes(out, &mut data);
        (reply[2] as u16, data)
    }

    /// two consoles in one process: one hosts, the other finds it, joins it
    /// and they trade data both ways, then the guest leaves.
    #[test]
    fn a_guest_finds_a_host_joins_and_they_talk() {
        let air = Air::default();
        let mut a = Console::new(&air, 1, "Host");
        let mut b = Console::new(&air, 2, "Guest");
        host(&mut a, 4);
        assert_eq!(a.status().status, HOST);
        b.tick();
        let network = scan_for(&mut b);
        assert_eq!(&network[..6], &[0x40, 0xF4, 0x07, 0, 0, 1]);
        join(&mut b, &network);
        assert_eq!(b.system.services.uds.status.status, CONNECTING);
        let guest_thread = b.system.kernel.current_thread.unwrap();
        assert_eq!(b.system.kernel.thread(guest_thread).status, ThreadStatus::Sleeping);
        for _ in 0..4 {
            a.tick();
            b.tick();
        }
        // the guest's ConnectToNetwork answered success, its thread woken
        assert_eq!(b.buffer.get(&mut b.system.memory, 1), 0);
        assert!(b.system.kernel.thread(guest_thread).wakeup_at <= Some(b.system.cpu.cycles));
        b.wake();
        let status = b.status();
        assert_eq!((status.status, status.node_id, status.total, status.bitmask), (CLIENT, 2, 2, 0b11));
        let status = a.status();
        assert_eq!((status.status, status.total, status.bitmask), (HOST, 2, 0b11));
        // the host knows the guest's name
        let info = a.request(0x000D, &[2], 0);
        assert_eq!(info[0], 0);
        assert_eq!(info[3] & 0xFFFF, u32::from(b'G'));

        bind(&mut a, 1, 3);
        bind(&mut b, 1, 3);
        assert_eq!(send(&mut b, HOST_NODE, 3, b"to host"), 0);
        assert_eq!(send(&mut a, EVERY_NODE, 3, b"to all"), 0);
        assert_eq!(send(&mut a, 2, 3, b"to guest"), 0);
        a.tick();
        b.tick();
        assert_eq!(pull(&mut a, 1), (2, b"to host".to_vec()));
        assert_eq!(pull(&mut b, 1), (1, b"to all".to_vec()));
        assert_eq!(pull(&mut b, 1), (1, b"to guest".to_vec()));
        assert_eq!(pull(&mut b, 1), (0, Vec::new()));

        assert_eq!(b.request(0x000A, &[], 0)[0], 0);
        a.tick();
        let status = a.status();
        assert_eq!((status.total, status.bitmask), (1, 0b1));
    }

    /// a burst bigger than a bind's buffer waits and goes in as the title
    /// takes, where the air would have spread it out, none of it lost.
    #[test]
    fn a_burst_waits_for_room() {
        let air = Air::default();
        let mut a = Console::new(&air, 1, "Host");
        let mut b = Console::new(&air, 2, "Guest");
        host(&mut a, 4);
        b.tick();
        let network = scan_for(&mut b);
        join(&mut b, &network);
        for _ in 0..4 {
            a.tick();
            b.tick();
        }
        b.wake();
        assert_eq!(b.request(0x0012, &[1, MIN_RECEIVE, 3, EVERY_NODE as u32], 0)[0], 0);
        let burst: Vec<Vec<u8>> = (0..5u8).map(|n| vec![n; 0x300]).collect();
        for data in &burst {
            assert_eq!(send(&mut a, 2, 3, data), 0);
        }
        b.tick();
        for data in &burst {
            assert_eq!(pull(&mut b, 1), (1, data.clone()));
        }
        assert_eq!(pull(&mut b, 1), (0, Vec::new()));
    }

    /// a host kicks a guest out from the menu, the way EjectClient does.
    #[test]
    fn a_host_kicks_a_guest() {
        let air = Air::default();
        let mut a = Console::new(&air, 1, "Host");
        let mut b = Console::new(&air, 2, "Guest");
        host(&mut a, 4);
        b.tick();
        let network = scan_for(&mut b);
        join(&mut b, &network);
        for _ in 0..4 {
            a.tick();
            b.tick();
        }
        b.wake();
        let guest = b.system.services.uds.link.as_ref().unwrap().mac();
        assert_eq!(room(&a.system), [guest]);
        kick(&mut a.system, guest);
        assert!(room(&a.system).is_empty());
        b.tick();
        assert_eq!(b.system.services.uds.status.status, NOT_CONNECTED);
    }

    /// with no host answering, ConnectToNetwork times out, and a guest
    /// whose host went quiet is told it lost the connection.
    #[test]
    fn a_silent_host_times_out() {
        let air = Air::default();
        let mut b = Console::new(&air, 2, "Guest");
        let mut network = network_info(4);
        network[..6].copy_from_slice(&[0x40, 0xF4, 0x07, 0, 0, 9]);
        join(&mut b, &network);
        assert_eq!(b.buffer.get(&mut b.system.memory, 1), TIMEOUT);
        b.system.cpu.cycles += LOST_TICKS;
        b.tick();
        assert_eq!(b.system.services.uds.status.status, NOT_CONNECTED);
    }

    /// wireless switched off from the menu mid-game: the guest hears its
    /// host go, and the host's title finds wireless off.
    #[test]
    fn switching_wireless_off_leaves_the_network() {
        let air = Air::default();
        let mut a = Console::new(&air, 1, "Host");
        let mut b = Console::new(&air, 2, "Guest");
        host(&mut a, 4);
        b.tick();
        let network = scan_for(&mut b);
        join(&mut b, &network);
        for _ in 0..4 {
            a.tick();
            b.tick();
        }
        b.wake();
        assert_eq!((activity(&a.system), activity(&b.system)), (Activity::Hosting(2), Activity::Connected(2)));
        configure(&mut a.system, None);
        b.tick();
        assert_eq!((activity(&a.system), b.system.services.uds.status.status), (Activity::Off, NOT_CONNECTED));
        assert_eq!(a.request(0x000B, &[], 0)[0], zakuro_common::result::errors::UDS_WIRELESS_OFF.0);
        // and on again, the next command opens a link
        configure(&mut a.system, Some(wireless::Settings { port: 25010, ..wireless::Settings::default() }));
        let reply = a.request(0x000B, &[], 0)[0];
        assert!(reply == 0 || a.system.services.uds.link.is_none(), "{reply:08X}");
    }

    /// wireless off, the old reply.
    #[test]
    fn wireless_off_says_so() {
        let (mut system, buffer) = system_with_thread();
        buffer.set(&mut system.memory, 0, Header::new(0x001B, 12, 2).0);
        handle_request(&mut system, Target::service("nwm::UDS".into(), 0));
        assert_eq!(buffer.get(&mut system.memory, 1), zakuro_common::result::errors::UDS_WIRELESS_OFF.0);
    }
}
