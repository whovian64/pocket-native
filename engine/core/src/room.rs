// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! Azahar's rooms: a server consoles join over ENet, which passes each
//! one's frames on to the others as the air between consoles would. this
//! device joins one, or is one, its own console a member of it then.

use crate::enet::{self, Event};
use crate::wireless::{mac_string, Found, Frame, FrameKind, Invite, Link, Mac, Settings, BROADCAST};

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const PORT: u16 = 24872;
const VERSION: u32 = 4;
const NO_PREFERRED_MAC: Mac = [0xFF; 6];
/// the first half of the addresses a room hands out.
const NINTENDO: [u8; 3] = [0x00, 0x1F, 0x32];
const SLOTS: u32 = 16;
const MAX_CHAT: usize = 500;

const JOIN_REQUEST: u8 = 1;
const JOIN_SUCCESS: u8 = 2;
const ROOM_INFORMATION: u8 = 3;
const SET_GAME_INFO: u8 = 4;
const WIFI_PACKET: u8 = 5;
const CHAT: u8 = 6;
const NAME_COLLISION: u8 = 7;
const MAC_COLLISION: u8 = 8;
const VERSION_MISMATCH: u8 = 9;
const WRONG_PASSWORD: u8 = 10;
const CLOSE_ROOM: u8 = 11;
const ROOM_IS_FULL: u8 = 12;
const CONSOLE_ID_COLLISION: u8 = 13;
const STATUS: u8 = 14;
const HOST_KICKED: u8 = 15;
const HOST_BANNED: u8 = 16;
const MOD_KICK: u8 = 17;
const MOD_GET_BAN_LIST: u8 = 20;
const MOD_PERMISSION_DENIED: u8 = 22;
const JOIN_SUCCESS_AS_MOD: u8 = 24;

const STATUS_JOIN: u8 = 1;
const STATUS_LEAVE: u8 = 2;

// -- the messages --------------------------------------------------------------

/// a message as rooms write them: numbers big-endian, texts and lists
/// their length first.
struct Writer(Vec<u8>);

impl Writer {
    fn new(id: u8) -> Writer {
        Writer(vec![id])
    }

    fn u8(mut self, value: u8) -> Self {
        self.0.push(value);
        self
    }

    fn u16(mut self, value: u16) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    fn bytes(mut self, value: &[u8]) -> Self {
        self.0.extend_from_slice(value);
        self
    }

    fn text(self, value: &str) -> Self {
        self.u32(value.len() as u32).bytes(value.as_bytes())
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    /// past the message's id.
    fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 1 }
    }

    fn take(&mut self, size: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(size)?)?;
        self.at += size;
        Some(bytes)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    fn mac(&mut self) -> Option<Mac> {
        self.take(6)?.try_into().ok()
    }

    fn text(&mut self) -> Option<String> {
        let length = self.u32()? as usize;
        Some(String::from_utf8_lossy(self.take(length)?).into_owned())
    }

    fn list(&mut self) -> Option<Vec<u8>> {
        let length = self.u32()? as usize;
        Some(self.take(length)?.to_vec())
    }
}

fn wifi_packet(frame: &Frame) -> Vec<u8> {
    Writer::new(WIFI_PACKET).u8(frame.kind as u8).u8(frame.channel).bytes(&frame.from).bytes(&frame.to).u32(frame.data.len() as u32).bytes(&frame.data).0
}

fn read_wifi_packet(data: &[u8]) -> Option<Frame> {
    let mut reader = Reader::new(data);
    let kind = reader.u8()?;
    let kind = [FrameKind::Beacon, FrameKind::Data, FrameKind::Authentication, FrameKind::AssociationResponse, FrameKind::Deauthentication, FrameKind::NodeMap].get(kind as usize).copied()?;
    Some(Frame { kind, channel: reader.u8()?, from: reader.mac()?, to: reader.mac()?, data: reader.list()? })
}

/// a member as a room lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub nickname: String,
    pub mac: Mac,
    pub game: String,
    pub title: u64,
}

struct Information {
    name: String,
    description: String,
    slots: u32,
    port: u16,
    game: String,
    host: String,
}

fn room_information(information: &Information, members: &[Member]) -> Vec<u8> {
    let mut writer = Writer::new(ROOM_INFORMATION)
        .text(&information.name)
        .text(&information.description)
        .u32(information.slots)
        .u16(information.port)
        .text(&information.game)
        .text(&information.host)
        .u32(members.len() as u32);
    for member in members {
        writer = writer.text(&member.nickname).bytes(&member.mac).text(&member.game).u64(member.title).text("").text("").text("");
    }
    writer.0
}

fn read_room_information(data: &[u8]) -> Option<(String, Vec<Member>)> {
    let mut reader = Reader::new(data);
    let name = reader.text()?;
    (reader.text()?, reader.u32()?, reader.u16()?, reader.text()?, reader.text()?);
    let count = reader.u32()?;
    let mut members = Vec::new();
    for _ in 0..count.min(256) {
        let member = Member { nickname: reader.text()?, mac: reader.mac()?, game: reader.text()?, title: reader.u64()? };
        // username, display name and avatar, from Citra's web service
        (reader.text()?, reader.text()?, reader.text()?);
        members.push(member);
    }
    Some((name, members))
}

/// a name a room takes: 4 to 20 of letters, digits, spaces and ". _ -".
pub fn nickname(name: &str, mac: &Mac) -> String {
    let mut nickname: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || " ._-".contains(*c)).take(20).collect();
    nickname = nickname.trim().to_owned();
    if nickname.len() < 4 {
        nickname = format!("{}{}{:02X}{:02X}", if nickname.is_empty() { "Player" } else { &nickname }, if nickname.is_empty() { " " } else { "-" }, mac[4], mac[5]);
    }
    nickname
}

fn valid_nickname(nickname: &str) -> bool {
    (4..=20).contains(&nickname.len()) && nickname.chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c))
}

/// a name taken already, another try.
fn renamed(nickname: &str, attempt: u32) -> String {
    let tail = format!("-{attempt}");
    let mut base: String = nickname.chars().take(20 - tail.len()).collect();
    base = base.trim_end().to_owned();
    format!("{base}{tail}")
}

/// what tells consoles apart in a room, from the address asked with.
fn console_id(mac: &Mac) -> String {
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    for byte in mac.iter().chain(b"pocket native") {
        hash = (hash ^ *byte as u64).wrapping_mul(0x100_0000_01B3);
    }
    format!("{hash:016X}")
}

/// this device's address on its network, the one others join its room at:
/// where a datagram toward the internet would leave from, though none is
/// sent.
pub fn local_address() -> Option<std::net::IpAddr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", PORT)).ok()?;
    Some(socket.local_addr().ok()?.ip()).filter(|ip| !ip.is_unspecified())
}

// -- joining and being a room -------------------------------------------------

/// what a room link is doing, for the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    Connecting,
    Joined,
    Hosting,
    /// turned away; tried again after a while when it may pass.
    Refused(&'static str, bool),
}

struct Joining {
    server: SocketAddr,
    peer: Option<usize>,
    preferred: Mac,
    nickname: String,
    attempt: u32,
    retry: Instant,
}

/// a console in a room this device is, and the peer it's on.
struct Guest {
    peer: usize,
    member: Member,
    console: String,
}

struct Hosting {
    information: Information,
    guests: Vec<Guest>,
    me: Member,
    seed: u64,
}

enum Role {
    Join(Joining),
    Host(Hosting),
}

struct Shared {
    host: enet::Host,
    role: Role,
    mac: Mac,
    game: (String, u64),
    password: String,
    blocked: Vec<Mac>,
    /// the members, this console's own left out.
    members: Vec<Member>,
    frames: VecDeque<Frame>,
    standing: Standing,
    invites: Vec<Invite>,
}

/// an invitation as a room's chat carries it, which Azahar's players read
/// as it is.
fn invitation(to: &str, game: &str) -> String {
    format!("{to}, come play {game}!")
}

impl Shared {
    fn nickname(&self) -> &str {
        match &self.role {
            Role::Join(joining) => &joining.nickname,
            Role::Host(hosting) => &hosting.me.nickname,
        }
    }

    /// a line of the room's chat, an invitation when it asks this console.
    fn chat(&mut self, from: &str, text: &str) {
        log::info!("rooms: {from}: {text}");
        let asked = format!("{}, come play ", self.nickname());
        if let Some(game) = text.strip_prefix(&asked).and_then(|rest| rest.strip_suffix('!')) {
            self.invites.push(Invite { name: from.to_owned(), game: game.to_owned() });
        }
    }

    fn send(&mut self, peer: usize, message: &[u8], now: Instant) {
        self.host.send(peer, message, now);
    }

    fn take(&mut self, frame: Frame) {
        if self.blocked.contains(&frame.from) || !(frame.to == self.mac || frame.to == BROADCAST) {
            return;
        }
        self.frames.push_back(frame);
        // a long pause keeps the newest
        while self.frames.len() > 512 {
            self.frames.pop_front();
        }
    }

    fn handle(&mut self, now: Instant) {
        for event in self.host.events() {
            if matches!(self.role, Role::Join(_)) {
                self.joining(event, now);
            } else {
                self.hosting(event, now);
            }
        }
        if let Role::Join(joining) = &mut self.role {
            let retry = match self.standing {
                Standing::Connecting => true,
                Standing::Refused(_, again) => again,
                _ => false,
            };
            if joining.peer.is_none() && retry && now >= joining.retry {
                joining.retry = now + Duration::from_secs(5);
                joining.peer = self.host.connect(joining.server, now);
            }
        }
    }

    fn join_request(&mut self, now: Instant) {
        let Role::Join(joining) = &self.role else { return };
        let Some(peer) = joining.peer else { return };
        let request = Writer::new(JOIN_REQUEST).text(&joining.nickname).text(&console_id(&joining.preferred)).bytes(&joining.preferred).u32(VERSION).text(&self.password).text("").0;
        let game = Writer::new(SET_GAME_INFO).text(&self.game.0).u64(self.game.1).0;
        self.send(peer, &request, now);
        self.send(peer, &game, now);
    }

    fn joining(&mut self, event: Event, now: Instant) {
        let Role::Join(joining) = &mut self.role else { return };
        match event {
            Event::Connected(_) => {
                log::info!("rooms: connected to {}, joining as {}", joining.server, joining.nickname);
                self.join_request(now);
            }
            Event::Disconnected(_) => {
                if joining.peer.take().is_some() && self.standing != Standing::Connecting {
                    log::info!("rooms: left the room at {}", joining.server);
                }
                if matches!(self.standing, Standing::Joined) {
                    self.standing = Standing::Connecting;
                }
                self.members.clear();
                joining.retry = joining.retry.max(now + Duration::from_secs(3));
            }
            Event::Received(peer, message) => {
                let Some(&id) = message.first() else { return };
                match id {
                    WIFI_PACKET if self.standing == Standing::Joined => {
                        if let Some(frame) = read_wifi_packet(&message) {
                            self.take(frame);
                        }
                    }
                    ROOM_INFORMATION => {
                        if let Some((_, members)) = read_room_information(&message) {
                            self.members = members.into_iter().filter(|member| member.nickname != joining.nickname).collect();
                        }
                    }
                    JOIN_SUCCESS | JOIN_SUCCESS_AS_MOD => {
                        if let Some(mac) = Reader::new(&message).mac() {
                            self.mac = mac;
                        }
                        self.members.retain(|member| member.mac != self.mac);
                        self.standing = Standing::Joined;
                        log::info!("rooms: joined the room at {} as {} ({})", joining.server, joining.nickname, mac_string(&self.mac));
                    }
                    NAME_COLLISION | MAC_COLLISION | CONSOLE_ID_COLLISION => {
                        joining.attempt += 1;
                        if joining.attempt > 8 {
                            self.standing = Standing::Refused("Name taken", false);
                            self.host.disconnect(peer, now);
                            return;
                        }
                        if id == NAME_COLLISION {
                            log::info!("rooms: the name {} is taken", joining.nickname);
                            joining.nickname = renamed(&joining.nickname, joining.attempt + 1);
                        } else {
                            joining.preferred[5] ^= joining.attempt as u8;
                            self.mac = joining.preferred;
                        }
                        self.join_request(now);
                    }
                    WRONG_PASSWORD | VERSION_MISMATCH | ROOM_IS_FULL | CLOSE_ROOM | HOST_KICKED | HOST_BANNED => {
                        let standing = match id {
                            WRONG_PASSWORD => Standing::Refused("Wrong password", false),
                            VERSION_MISMATCH => Standing::Refused("Other version", false),
                            ROOM_IS_FULL => Standing::Refused("Room full", true),
                            CLOSE_ROOM => Standing::Refused("Room closed", true),
                            HOST_KICKED => Standing::Refused("Kicked", false),
                            _ => Standing::Refused("Banned", false),
                        };
                        log::info!("rooms: {:?} by the room at {}", standing, joining.server);
                        self.standing = standing;
                        joining.retry = now + Duration::from_secs(10);
                        self.host.disconnect(peer, now);
                    }
                    STATUS => {
                        let mut reader = Reader::new(&message);
                        if let (Some(kind), Some(nickname)) = (reader.u8(), reader.text()) {
                            log::info!("rooms: {nickname} {}", if kind == STATUS_JOIN { "joined" } else { "left" });
                        }
                    }
                    CHAT => {
                        let mut reader = Reader::new(&message);
                        if let (Some(nickname), Some(_), Some(text)) = (reader.text(), reader.text(), reader.text()) {
                            self.chat(&nickname, &text);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn broadcast(&mut self, message: &[u8], skip: Option<usize>, now: Instant) {
        let Role::Host(hosting) = &self.role else { return };
        let peers: Vec<usize> = hosting.guests.iter().map(|guest| guest.peer).filter(|&peer| Some(peer) != skip).collect();
        for peer in peers {
            self.send(peer, message, now);
        }
    }

    fn information(&mut self, now: Instant) {
        let Role::Host(hosting) = &mut self.role else { return };
        hosting.me.game = self.game.0.clone();
        hosting.me.title = self.game.1;
        let members: Vec<Member> = std::iter::once(hosting.me.clone()).chain(hosting.guests.iter().map(|guest| guest.member.clone())).collect();
        self.members = members[1..].to_vec();
        let message = room_information(&hosting.information, &members);
        self.broadcast(&message, None, now);
    }

    fn status(&mut self, kind: u8, nickname: &str, now: Instant) {
        self.broadcast(&Writer::new(STATUS).u8(kind).text(nickname).text("").0, None, now);
    }

    fn hosting(&mut self, event: Event, now: Instant) {
        match event {
            Event::Connected(_) => {}
            Event::Disconnected(peer) => {
                let Role::Host(hosting) = &mut self.role else { return };
                let Some(index) = hosting.guests.iter().position(|guest| guest.peer == peer) else { return };
                let guest = hosting.guests.remove(index);
                log::info!("rooms: {} left", guest.member.nickname);
                self.status(STATUS_LEAVE, &guest.member.nickname, now);
                self.information(now);
            }
            Event::Received(peer, message) => {
                let Role::Host(hosting) = &mut self.role else { return };
                let guest = hosting.guests.iter().position(|guest| guest.peer == peer);
                match (message.first().copied(), guest) {
                    (Some(JOIN_REQUEST), None) => self.join(peer, &message, now),
                    (Some(SET_GAME_INFO), Some(index)) => {
                        let mut reader = Reader::new(&message);
                        if let (Some(game), Some(title)) = (reader.text(), reader.u64()) {
                            (hosting.guests[index].member.game, hosting.guests[index].member.title) = (game, title);
                            self.information(now);
                        }
                    }
                    (Some(WIFI_PACKET), Some(_)) => {
                        let Some(to) = message.get(9..15).and_then(|to| <Mac>::try_from(to).ok()) else { return };
                        if to == BROADCAST {
                            self.broadcast(&message, Some(peer), now);
                        } else if let Some(guest) = hosting.guests.iter().find(|guest| guest.member.mac == to) {
                            let target = guest.peer;
                            self.send(target, &message, now);
                        }
                        if to == BROADCAST || to == self.mac {
                            if let Some(frame) = read_wifi_packet(&message) {
                                self.take(frame);
                            }
                        }
                    }
                    (Some(CHAT), Some(index)) => {
                        let Some(mut text) = Reader::new(&message).text() else { return };
                        let end = (0..=text.len().min(MAX_CHAT)).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
                        text.truncate(end);
                        let nickname = hosting.guests[index].member.nickname.clone();
                        self.chat(&nickname, &text);
                        self.broadcast(&Writer::new(CHAT).text(&nickname).text("").text(&text).0, Some(peer), now);
                    }
                    (Some(MOD_KICK..=MOD_GET_BAN_LIST), Some(_)) => self.send(peer, &[MOD_PERMISSION_DENIED], now),
                    _ => {}
                }
            }
        }
    }

    /// a console asking in, let in as an Azahar room lets one in.
    fn join(&mut self, peer: usize, message: &[u8], now: Instant) {
        let Role::Host(hosting) = &mut self.role else { return };
        let mut reader = Reader::new(message);
        let (Some(nickname), Some(console), Some(mut mac), Some(version), Some(password)) = (reader.text(), reader.text(), reader.mac(), reader.u32(), reader.text()) else { return };
        let taken = |hosting: &Hosting, mac: &Mac| hosting.me.mac == *mac || hosting.guests.iter().any(|guest| guest.member.mac == *mac);
        let refusal = if hosting.guests.len() + 1 >= hosting.information.slots as usize {
            Some(ROOM_IS_FULL)
        } else if password != self.password {
            Some(WRONG_PASSWORD)
        } else if !valid_nickname(&nickname) || hosting.me.nickname == nickname || hosting.guests.iter().any(|guest| guest.member.nickname == nickname) {
            Some(NAME_COLLISION)
        } else if mac != NO_PREFERRED_MAC && taken(hosting, &mac) {
            Some(MAC_COLLISION)
        } else if console == console_id(&hosting.me.mac) || hosting.guests.iter().any(|guest| guest.console == console) {
            Some(CONSOLE_ID_COLLISION)
        } else if version != VERSION {
            Some(VERSION_MISMATCH)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            log::info!("rooms: {nickname} turned away ({refusal})");
            self.send(peer, &[refusal], now);
            return;
        }
        if mac == NO_PREFERRED_MAC {
            loop {
                hosting.seed = hosting.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let random = (hosting.seed >> 24).to_le_bytes();
                mac = [NINTENDO[0], NINTENDO[1], NINTENDO[2], random[0], random[1], random[2]];
                if !taken(hosting, &mac) {
                    break;
                }
            }
        }
        log::info!("rooms: {nickname} joined as {}", mac_string(&mac));
        self.status(STATUS_JOIN, &nickname, now);
        let Role::Host(hosting) = &mut self.role else { return };
        hosting.guests.push(Guest { peer, member: Member { nickname, mac, game: String::new(), title: 0 }, console });
        self.information(now);
        self.send(peer, &Writer::new(JOIN_SUCCESS).bytes(&mac).0, now);
    }

    fn send_frame(&mut self, frame: &Frame, now: Instant) {
        let message = wifi_packet(frame);
        match &self.role {
            Role::Join(joining) => {
                if let (Some(peer), Standing::Joined) = (joining.peer, &self.standing) {
                    self.send(peer, &message, now);
                }
            }
            Role::Host(hosting) => {
                if frame.to == BROADCAST {
                    self.broadcast(&message, None, now);
                } else if let Some(peer) = hosting.guests.iter().find(|guest| guest.member.mac == frame.to).map(|guest| guest.peer) {
                    self.send(peer, &message, now);
                }
            }
        }
    }

    fn standing(&self) -> String {
        let count = self.members.len() + 1;
        match self.standing {
            Standing::Connecting => "Connecting".into(),
            Standing::Joined => format!("In room ({count})"),
            Standing::Hosting => format!("Room open ({count})"),
            Standing::Refused(why, _) => why.into(),
        }
    }
}

/// a room joined or open, its socket served by a thread of its own, so
/// that acknowledgements and pings go out while the game is busy.
pub struct RoomLink {
    shared: Arc<Mutex<Shared>>,
    socket: UdpSocket,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RoomLink {
    /// joins the room at an address, "host" or "host:port".
    pub fn join(settings: &Settings, mac: Mac, address: &str, password: &str) -> std::io::Result<RoomLink> {
        use std::net::ToSocketAddrs;
        let with_port = if address.contains(':') { address.to_owned() } else { format!("{address}:{PORT}") };
        let server = with_port.to_socket_addrs().ok().and_then(|mut found| found.find(SocketAddr::is_ipv4));
        let socket = UdpSocket::bind(("0.0.0.0", 0))?;
        let now = Instant::now();
        let nickname = nickname(&settings.name, &mac);
        // an address that names nothing stays a room not found, wireless on
        let standing = if server.is_some() { Standing::Connecting } else { Standing::Refused("Not found", false) };
        let server = server.unwrap_or_else(|| {
            log::warn!("rooms: no room at {address}");
            SocketAddr::from(([0, 0, 0, 0], 0))
        });
        let joining = Joining { server, peer: None, preferred: mac, nickname, attempt: 0, retry: now };
        log::info!("rooms: joining the room at {server}");
        Self::start(socket, settings, mac, password, Role::Join(joining), standing, enet::Host::new(1, false))
    }

    /// opens a room on a port, this device's console its first member.
    pub fn host(settings: &Settings, mac: Mac, port: u16, password: &str) -> std::io::Result<RoomLink> {
        let socket = UdpSocket::bind(("0.0.0.0", port))?;
        let nickname = nickname(&settings.name, &mac);
        let information = Information { name: format!("{nickname}'s room"), description: String::new(), slots: SLOTS, port, game: settings.game.clone(), host: String::new() };
        let me = Member { nickname, mac, game: settings.game.clone(), title: settings.title };
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos() as u64);
        let seed = time ^ (std::process::id() as u64) << 32 ^ u64::from_le_bytes([mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0, 0]);
        log::info!("rooms: room open on port {port}");
        // one more slot than members, to tell the next one the room is full
        Self::start(socket, settings, mac, password, Role::Host(Hosting { information, guests: Vec::new(), me, seed }), Standing::Hosting, enet::Host::new(SLOTS as usize + 1, true))
    }

    fn start(socket: UdpSocket, settings: &Settings, mac: Mac, password: &str, role: Role, standing: Standing, host: enet::Host) -> std::io::Result<RoomLink> {
        socket.set_read_timeout(Some(Duration::from_millis(10)))?;
        let shared = Shared {
            host,
            role,
            mac,
            game: (settings.game.clone(), settings.title),
            password: password.to_owned(),
            blocked: settings.blocked.clone(),
            members: Vec::new(),
            frames: VecDeque::new(),
            standing,
            invites: Vec::new(),
        };
        let (shared, stop) = (Arc::new(Mutex::new(shared)), Arc::new(AtomicBool::new(false)));
        let (thread_shared, thread_stop, thread_socket) = (shared.clone(), stop.clone(), socket.try_clone()?);
        let thread = std::thread::Builder::new().name("red panda".into()).spawn(move || serve(&thread_shared, &thread_socket, &thread_stop))?;
        Ok(RoomLink { shared, socket, stop, thread: Some(thread) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn members(&self) -> Vec<Member> {
        self.lock().members.clone()
    }
}

fn send_all(socket: &UdpSocket, datagrams: Vec<(SocketAddr, Vec<u8>)>) {
    for (to, datagram) in datagrams {
        let _ = socket.send_to(&datagram, to);
    }
}

fn serve(shared: &Mutex<Shared>, socket: &UdpSocket, stop: &AtomicBool) {
    let mut buffer = vec![0u8; 4096];
    while !stop.load(Ordering::Relaxed) {
        let received = match socket.recv_from(&mut buffer) {
            Ok((size, from)) => Some((size, from)),
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => None,
            // a port unreachable from an earlier send, on Windows
            Err(_) => None,
        };
        let now = Instant::now();
        let datagrams = {
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((size, from)) = received {
                shared.host.receive(from, &buffer[..size], now);
            }
            shared.host.service(now);
            shared.handle(now);
            shared.host.outgoing()
        };
        send_all(socket, datagrams);
    }
}

impl Link for RoomLink {
    fn mac(&self) -> Mac {
        self.lock().mac
    }

    fn send(&mut self, frame: &Frame) {
        let datagrams = {
            let mut shared = self.lock();
            shared.send_frame(frame, Instant::now());
            shared.host.outgoing()
        };
        send_all(&self.socket, datagrams);
    }

    fn receive(&mut self) -> Vec<Frame> {
        self.lock().frames.drain(..).collect()
    }

    fn found(&self) -> Vec<Found> {
        let shared = self.lock();
        let (server, server_bars) = match &shared.role {
            Role::Join(joining) => (joining.server, joining.peer.and_then(|peer| shared.host.rtt(peer)).map_or(0, bars)),
            Role::Host(_) => (SocketAddr::from(([127, 0, 0, 1], 0)), 3),
        };
        let guests: Vec<(Mac, Option<SocketAddr>, Option<u32>)> = match &shared.role {
            Role::Host(hosting) => hosting.guests.iter().map(|guest| (guest.member.mac, shared.host.address(guest.peer), shared.host.rtt(guest.peer))).collect(),
            Role::Join(_) => Vec::new(),
        };
        shared
            .members
            .iter()
            .map(|member| {
                let guest = guests.iter().find(|guest| guest.0 == member.mac);
                let (address, bars) = guest.map_or((server, server_bars), |guest| (guest.1.unwrap_or(server), guest.2.map_or(0, bars)));
                Found { mac: member.mac, name: member.nickname.clone(), game: member.game.clone(), address, bars }
            })
            .collect()
    }

    fn update(&mut self, settings: &Settings) {
        let mut shared = self.lock();
        shared.blocked = settings.blocked.clone();
        let game = (settings.game.clone(), settings.title);
        if shared.game != game {
            shared.game = game;
            let now = Instant::now();
            match &shared.role {
                Role::Join(joining) => {
                    if let (Some(peer), Standing::Joined) = (joining.peer, &shared.standing) {
                        let message = Writer::new(SET_GAME_INFO).text(&shared.game.0).u64(shared.game.1).0;
                        shared.send(peer, &message, now);
                    }
                }
                Role::Host(_) => shared.information(now),
            }
            let datagrams = shared.host.outgoing();
            send_all(&self.socket, datagrams);
        }
    }

    fn status(&self) -> Option<String> {
        Some(self.lock().standing())
    }

    /// asks a member to play, in the room's chat.
    fn invite(&mut self, to: Mac) {
        let datagrams = {
            let mut shared = self.lock();
            let Some(member) = shared.members.iter().find(|member| member.mac == to) else { return };
            let text = invitation(&member.nickname, &shared.game.0);
            let now = Instant::now();
            match &shared.role {
                Role::Join(joining) => {
                    if let (Some(peer), Standing::Joined) = (joining.peer, &shared.standing) {
                        shared.send(peer, &Writer::new(CHAT).text(&text).0, now);
                    }
                }
                Role::Host(hosting) => {
                    let message = Writer::new(CHAT).text(&hosting.me.nickname).text("").text(&text).0;
                    shared.broadcast(&message, None, now);
                }
            }
            shared.host.outgoing()
        };
        send_all(&self.socket, datagrams);
    }

    fn invites(&mut self) -> Vec<Invite> {
        std::mem::take(&mut self.lock().invites)
    }
}

/// 3 bars under 40 ms there and back, 2 under 100 ms, 1 slower.
fn bars(rtt: u32) -> u8 {
    match rtt {
        0..40 => 3,
        40..100 => 2,
        _ => 1,
    }
}

impl Drop for RoomLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let datagrams = {
            let mut shared = self.lock();
            let now = Instant::now();
            let peers: Vec<usize> = match &shared.role {
                Role::Join(joining) => joining.peer.into_iter().collect(),
                Role::Host(hosting) => hosting.guests.iter().map(|guest| guest.peer).collect(),
            };
            if matches!(shared.role, Role::Host(_)) {
                shared.broadcast(&[CLOSE_ROOM], None, now);
            }
            for peer in peers {
                shared.host.disconnect(peer, now);
            }
            shared.host.outgoing()
        };
        send_all(&self.socket, datagrams);
        log::info!("rooms: left");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_read_back() {
        let frame = Frame { kind: FrameKind::Data, channel: 11, from: [1, 2, 3, 4, 5, 6], to: BROADCAST, data: vec![9; 1600] };
        assert_eq!(read_wifi_packet(&wifi_packet(&frame)), Some(frame));
        let members = vec![Member { nickname: "Ann Smith".into(), mac: [0, 0x1F, 0x32, 1, 2, 3], game: "Smash".into(), title: 0x0004_0000_000E_DF00 }];
        let information = Information { name: "room".into(), description: "d".into(), slots: 4, port: PORT, game: "g".into(), host: String::new() };
        assert_eq!(read_room_information(&room_information(&information, &members)), Some(("room".into(), members)));
        assert_eq!(nickname("Zoë", &[0, 0, 0, 0, 0xAB, 0xCD]), "Zo-ABCD");
        assert_eq!(nickname("", &[0, 0, 0, 0, 1, 2]), "Player 0102");
        assert!(valid_nickname(&renamed("A very long name here", 12)));
        assert_eq!(renamed("Player", 2), "Player-2");
    }

    /// two devices join a room server named by ZAKURO_ROOM_TEST, Azahar's
    /// own, and trade frames through it.
    #[test]
    #[ignore]
    fn devices_meet_in_another_room() {
        let address = std::env::var("ZAKURO_ROOM_TEST").expect("ZAKURO_ROOM_TEST=host:port");
        let password = std::env::var("ZAKURO_ROOM_PASSWORD").unwrap_or_default();
        let settings = |name: &str| Settings { name: name.into(), game: "Smash".into(), title: 0x0004_0000_000E_DF00, ..Settings::default() };
        let mut ann = RoomLink::join(&settings("Anna"), [0x40, 0xF4, 0x07, 0, 0, 2], &address, &password).unwrap();
        let mut ben = RoomLink::join(&settings("Anna"), [0x40, 0xF4, 0x07, 0, 0, 2], &address, &password).unwrap();
        for _ in 0..600 {
            if ann.status().as_deref() == Some("In room (2)") && ben.status().as_deref() == Some("In room (2)") {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((ann.status(), ben.status()), (Some("In room (2)".into()), Some("In room (2)".into())));
        eprintln!("{} {:?}, {} {:?}", mac_string(&ann.mac()), ann.found(), mac_string(&ben.mac()), ben.found());
        let beacon = Frame { kind: FrameKind::Beacon, channel: 1, from: ann.mac(), to: BROADCAST, data: (0..3000u32).map(|i| i as u8).collect() };
        let answer = Frame { kind: FrameKind::Data, channel: 1, from: ben.mac(), to: ann.mac(), data: vec![1, 2, 3] };
        ann.send(&beacon);
        ben.send(&answer);
        let (mut got, mut heard) = (Vec::new(), Vec::new());
        for _ in 0..600 {
            got.extend(ben.receive());
            heard.extend(ann.receive());
            if !got.is_empty() && !heard.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((got, heard), (vec![beacon], vec![answer]));
    }

    /// two devices join a third's room on this machine and trade frames
    /// through it, a beacon to everyone and an answer to one.
    #[test]
    fn devices_meet_in_a_room() {
        let port = 24890;
        let settings = |name: &str| Settings { name: name.into(), game: "Smash".into(), ..Settings::default() };
        let Ok(mut room) = RoomLink::host(&settings("Host"), [0x40, 0xF4, 0x07, 0, 0, 1], port, "pw") else {
            eprintln!("no UDP sockets here, skipped");
            return;
        };
        let address = format!("127.0.0.1:{port}");
        let mut ann = RoomLink::join(&settings("Anna"), [0x40, 0xF4, 0x07, 0, 0, 2], &address, "pw").unwrap();
        // the same name and address again, which the room makes room for
        let mut ann_too = RoomLink::join(&settings("Anna"), [0x40, 0xF4, 0x07, 0, 0, 2], &address, "pw").unwrap();
        let wrong = RoomLink::join(&settings("Bob"), [0x40, 0xF4, 0x07, 0, 0, 4], &address, "no").unwrap();
        let lost = RoomLink::join(&settings("Lost"), [0x40, 0xF4, 0x07, 0, 0, 5], "127.0.0.1:99999", "").unwrap();
        assert_eq!(lost.status().as_deref(), Some("Not found"));
        let wait = |done: &dyn Fn() -> bool| {
            for _ in 0..400 {
                if done() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        assert!(wait(&|| ann.status().as_deref() == Some("In room (3)") && ann_too.status().as_deref() == Some("In room (3)")), "{:?} {:?}", ann.status(), ann_too.status());
        assert!(wait(&|| wrong.status().as_deref() == Some("Wrong password")));
        assert_ne!(ann.mac(), ann_too.mac());
        let names: Vec<String> = room.found().into_iter().map(|found| found.name).collect();
        assert_eq!(names, ["Anna", "Anna-2"]);
        let beacon = Frame { kind: FrameKind::Beacon, channel: 1, from: room.mac(), to: BROADCAST, data: vec![7; 3000] };
        room.send(&beacon);
        let mut got = (Vec::new(), Vec::new());
        for _ in 0..400 {
            got.0.extend(ann.receive());
            got.1.extend(ann_too.receive());
            if !got.0.is_empty() && !got.1.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((got.0.first(), got.1.first()), (Some(&beacon), Some(&beacon)));
        let answer = Frame { kind: FrameKind::Data, channel: 1, from: ann.mac(), to: room.mac(), data: vec![1, 2, 3] };
        ann.send(&answer);
        let to_ann_too = Frame { to: ann_too.mac(), ..answer.clone() };
        ann.send(&to_ann_too);
        let mut heard = Vec::new();
        let mut heard_too = Vec::new();
        for _ in 0..400 {
            heard.extend(room.receive());
            heard_too.extend(ann_too.receive());
            if !heard.is_empty() && !heard_too.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((heard, heard_too), (vec![answer], vec![to_ann_too]));
        ann.invite(room.mac());
        room.invite(ann_too.mac());
        let (mut asked, mut asked_too) = (Vec::new(), Vec::new());
        for _ in 0..400 {
            asked.extend(room.invites());
            asked_too.extend(ann_too.invites());
            if !asked.is_empty() && !asked_too.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(asked.first().map(|invite| invite.game.as_str()), Some("Smash"));
        assert_eq!(asked_too.first().map(|invite| invite.name.as_str()), Some("Host"));
        drop(ann_too);
        assert!(wait(&|| room.found().len() == 1));
        drop(room);
        assert!(wait(&|| ann.status().as_deref() == Some("Room closed")));
    }
}
