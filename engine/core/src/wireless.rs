// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! the air local wireless goes through: the 802.11 frames consoles send each
//! other, as Azahar's rooms carry them, here between devices on a LAN over
//! UDP. devices find each other by hellos, broadcast and sent to the ones
//! broadcasts miss; a frame to everyone, a beacon among them, goes to every
//! device heard from, one to a console to the device it came from.

use serde::{Deserialize, Serialize};

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Mac = [u8; 6];
pub const BROADCAST: Mac = [0xFF; 6];

/// the kinds of frame, numbered as Azahar's rooms number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameKind {
    Beacon = 0,
    Data = 1,
    Authentication = 2,
    AssociationResponse = 3,
    Deauthentication = 4,
    NodeMap = 5,
}

impl FrameKind {
    fn from_u8(value: u8) -> Option<FrameKind> {
        use FrameKind::*;
        [Beacon, Data, Authentication, AssociationResponse, Deauthentication, NodeMap].get(value as usize).copied()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub kind: FrameKind,
    pub channel: u8,
    pub from: Mac,
    pub to: Mac,
    /// the frame's body, after the 802.11 header.
    pub data: Vec<u8>,
}

/// a way to the other consoles.
pub trait Link: Send {
    fn mac(&self) -> Mac;
    fn send(&mut self, frame: &Frame);
    /// the frames to this console that came in since the last call.
    fn receive(&mut self) -> Vec<Frame>;
    /// the devices heard from lately.
    fn found(&self) -> Vec<Found> {
        Vec::new()
    }
    /// asks a device's owner to play this game.
    fn invite(&mut self, _to: Mac) {}
    /// the settings that change while the link stays up.
    fn update(&mut self, _settings: &Settings) {}
    /// the invitations that came since the last call.
    fn invites(&mut self) -> Vec<Invite> {
        Vec::new()
    }
    /// hellos out and in while the game is paused, its frames kept for it.
    fn listen(&mut self) {}
    /// the port it is on, 0 for none.
    fn port(&self) -> u16 {
        0
    }
    /// how it stands with an Azahar room, none on the LAN.
    fn status(&self) -> Option<String> {
        None
    }
}

/// a device heard from, by its owner's name, with the game it plays and
/// how good the way to it is, 0 to 3 bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub mac: Mac,
    pub name: String,
    pub game: String,
    pub address: SocketAddr,
    pub bars: u8,
}

/// someone asking this device's owner to play a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub name: String,
    pub game: String,
}

/// the devices on a VPN, Tailscale's, which broadcasts don't reach: hellos
/// go to each until one answers.
static TAILNET: Mutex<Vec<std::net::IpAddr>> = Mutex::new(Vec::new());

pub fn set_tailnet(addresses: Vec<std::net::IpAddr>) {
    *TAILNET.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = addresses;
}

/// where local wireless goes, from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// the first of the ports devices listen on, the next ones for more
    /// than one on a device.
    pub port: u16,
    /// devices to send to beside the ones broadcasts reach, for networks
    /// that don't pass them.
    pub peers: Vec<SocketAddr>,
    /// this console's address, a new one each start when none.
    pub mac: Option<Mac>,
    /// the owner's name, which other devices list this one by.
    pub name: String,
    /// the game this device plays, which other devices list with it.
    pub game: String,
    /// devices nothing is taken from or sent to.
    pub blocked: Vec<Mac>,
    /// an Azahar room in place of the LAN.
    pub room: Option<Room>,
    /// the game's title ID, which a room lists with its name.
    pub title: u64,
}

/// an Azahar room this device joins, or is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Room {
    /// a room's address, "host" or "host:port", and its password.
    Join { address: String, password: String },
    /// this device the room, on a port.
    Host { port: u16, password: String },
}

pub const DEFAULT_PORT: u16 = 24880;
/// how many devices on one machine can listen, each on a port of its own.
const PORTS: u16 = 8;

impl Default for Settings {
    fn default() -> Self {
        Settings { port: DEFAULT_PORT, peers: Vec::new(), mac: None, name: String::new(), game: String::new(), blocked: Vec::new(), room: None, title: 0 }
    }
}

impl Settings {
    /// peers as "192.168.1.20" or "host:port", separated by commas or spaces.
    pub fn parse_peers(&mut self, list: &str) {
        for peer in list.split([',', ' ']).filter(|peer| !peer.is_empty()) {
            let address = peer.parse::<SocketAddr>().ok().or_else(|| {
                use std::net::ToSocketAddrs;
                let with_port = if peer.contains(':') { peer.to_owned() } else { format!("{peer}:{}", self.port) };
                with_port.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
            });
            match address {
                Some(address) => self.peers.push(address),
                None => log::warn!("wireless: no address for the peer {peer}"),
            }
        }
    }
}

/// "40:F4:07:12:34:56" as an address.
pub fn parse_mac(text: &str) -> Option<Mac> {
    let bytes: Vec<u8> = text.trim().split(':').map(|byte| u8::from_str_radix(byte, 16)).collect::<Result<_, _>>().ok()?;
    bytes.try_into().ok()
}

/// a console address of Nintendo's, the rest made up.
pub fn new_mac() -> Mac {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    hasher.write_u32(std::process::id());
    let random = hasher.finish().to_le_bytes();
    [0x40, 0xF4, 0x07, random[0], random[1], random[2]]
}

// -- the datagrams -----------------------------------------------------------

const MAGIC: &[u8; 4] = b"PNW\x01";
/// a frame, after Azahar's room message of the same id.
const WIFI_PACKET: u8 = 5;
/// a device saying it's there, so frames to everyone reach it.
const HELLO: u8 = 0x80;
/// a time sent to a device and sent back, for how long the way takes.
const PING: u8 = 0x81;
const PONG: u8 = 0x82;
const INVITE: u8 = 0x83;

pub fn encode(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.data.len() + 24);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&[WIFI_PACKET, frame.kind as u8, frame.channel]);
    out.extend_from_slice(&frame.from);
    out.extend_from_slice(&frame.to);
    out.extend_from_slice(&(frame.data.len() as u32).to_be_bytes());
    out.extend_from_slice(&frame.data);
    out
}

fn head(kind: u8, mac: Mac) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.push(kind);
    out.extend_from_slice(&mac);
    out
}

/// a text, its length first, cut to 64 bytes where a character ends.
fn put_text(out: &mut Vec<u8>, text: &str) {
    let end = (0..=text.len().min(64)).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
    out.push(end as u8);
    out.extend_from_slice(&text.as_bytes()[..end]);
}

fn text(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let length = *bytes.get(at)? as usize;
    let text = bytes.get(at + 1..at + 1 + length)?;
    Some((String::from_utf8_lossy(text).into_owned(), at + 1 + length))
}

/// a hello, whether it went out as a broadcast, the owner's name and the
/// game.
fn hello(mac: Mac, broadcast: bool, name: &str, game: &str) -> Vec<u8> {
    let mut out = head(HELLO, mac);
    out.push(broadcast as u8);
    put_text(&mut out, name);
    put_text(&mut out, game);
    out
}

enum Datagram {
    Hello { mac: Mac, broadcast: bool, name: String, game: String },
    Ping { mac: Mac, stamp: u64 },
    Pong { mac: Mac, stamp: u64 },
    Invite { mac: Mac, name: String, game: String },
    Frame(Frame),
}

impl Datagram {
    fn sender(&self) -> Mac {
        match self {
            Datagram::Hello { mac, .. } | Datagram::Ping { mac, .. } | Datagram::Pong { mac, .. } | Datagram::Invite { mac, .. } => *mac,
            Datagram::Frame(frame) => frame.from,
        }
    }
}

fn decode(bytes: &[u8]) -> Option<Datagram> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let mac = |at: usize| -> Option<Mac> { rest.get(at..at + 6)?.try_into().ok() };
    match *rest.first()? {
        HELLO => {
            let (name, next) = text(rest, 8)?;
            let (game, _) = text(rest, next)?;
            Some(Datagram::Hello { mac: mac(1)?, broadcast: *rest.get(7)? == 1, name, game })
        }
        kind @ (PING | PONG) => {
            let stamp = u64::from_le_bytes(rest.get(7..15)?.try_into().ok()?);
            Some(if kind == PING { Datagram::Ping { mac: mac(1)?, stamp } } else { Datagram::Pong { mac: mac(1)?, stamp } })
        }
        INVITE => {
            let (name, next) = text(rest, 7)?;
            let (game, _) = text(rest, next)?;
            Some(Datagram::Invite { mac: mac(1)?, name, game })
        }
        WIFI_PACKET => {
            let kind = FrameKind::from_u8(*rest.get(1)?)?;
            let length = u32::from_be_bytes(rest.get(15..19)?.try_into().ok()?) as usize;
            let data = rest.get(19..19 + length)?.to_vec();
            Some(Datagram::Frame(Frame { kind, channel: rest[2], from: mac(3)?, to: mac(9)?, data }))
        }
        _ => None,
    }
}

// -- over a LAN --------------------------------------------------------------

/// how often a device says it's there, and how long one is kept unheard.
const HELLO_EVERY: Duration = Duration::from_secs(1);
const FORGET_AFTER: Duration = Duration::from_secs(10);
/// how long a device's broadcasts may stop before the LAN is no way to it.
const LAN_FOR: Duration = Duration::from_secs(3);

/// a device heard from: where its last datagram came from, and where its
/// broadcasts do while they come, the LAN the way to it then.
struct Peer {
    address: SocketAddr,
    heard: Instant,
    lan: Option<(SocketAddr, Instant)>,
    name: String,
    game: String,
    /// how long a ping takes there and back, smoothed, and the pings since
    /// the last answered.
    rtt: Option<Duration>,
    unanswered: u32,
    /// when it last invited this device's owner.
    invited: Option<Instant>,
}

/// how often a device's invitations are shown.
const INVITE_EVERY: Duration = Duration::from_secs(10);

impl Peer {
    fn new(address: SocketAddr, heard: Instant) -> Peer {
        Peer { address, heard, lan: None, name: String::new(), game: String::new(), rtt: None, unanswered: 0, invited: None }
    }

    /// 3 bars under 40 ms there and back, 2 under 100 ms, 1 slower, none
    /// with three pings unanswered or none answered yet.
    fn bars(&self) -> u8 {
        match self.rtt {
            _ if self.unanswered >= 3 => 0,
            Some(rtt) if rtt < Duration::from_millis(40) => 3,
            Some(rtt) if rtt < Duration::from_millis(100) => 2,
            Some(_) => 1,
            None => 0,
        }
    }

    fn lan(&self) -> Option<SocketAddr> {
        self.lan.filter(|(_, heard)| heard.elapsed() < LAN_FOR).map(|(address, _)| address)
    }

    fn address(&self) -> SocketAddr {
        self.lan().unwrap_or(self.address)
    }
}

pub struct Lan {
    socket: UdpSocket,
    mac: Mac,
    port: u16,
    first_port: u16,
    fixed: Vec<SocketAddr>,
    name: String,
    game: String,
    blocked: Vec<Mac>,
    /// the devices heard from, by console.
    peers: HashMap<Mac, Peer>,
    invites: Vec<Invite>,
    /// what ping times count from.
    epoch: Instant,
    next_hello: Instant,
    failed_sends: u32,
    /// frames that came in while the game was paused.
    held: VecDeque<Frame>,
}

impl Lan {
    /// listens on the first free port from the settings' on.
    pub fn open(settings: &Settings, mac: Mac) -> std::io::Result<Lan> {
        let mut last = None;
        for port in settings.port..settings.port.saturating_add(PORTS) {
            match UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)) {
                Ok(socket) => {
                    // another instance on this device is another console
                    let mut mac = mac;
                    mac[5] ^= (port - settings.port) as u8;
                    socket.set_nonblocking(true)?;
                    socket.set_broadcast(true)?;
                    log::info!("wireless: listening on port {port} as {}", mac_string(&mac));
                    return Ok(Lan {
                        socket,
                        mac,
                        port,
                        first_port: settings.port,
                        fixed: settings.peers.clone(),
                        name: settings.name.clone(),
                        game: settings.game.clone(),
                        blocked: settings.blocked.clone(),
                        invites: Vec::new(),
                        epoch: Instant::now(),
                        peers: HashMap::new(),
                        next_hello: Instant::now(),
                        failed_sends: 0,
                        held: VecDeque::new(),
                    });
                }
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("no port")))
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// everyone a broadcast might reach: the LAN on the first port, where
    /// each device listens, this machine on every port of the range, and
    /// the devices its broadcasts don't reach and the peers named, one by
    /// one.
    /// a broadcast to each port of the range was 16 for every beacon, slow
    /// air on wifi and held back by a handheld saving power.
    fn everywhere(&self) -> Vec<SocketAddr> {
        let mut targets: Vec<SocketAddr> = std::iter::once(SocketAddrV4::new(Ipv4Addr::BROADCAST, self.first_port))
            .chain((self.first_port..self.first_port.saturating_add(PORTS)).filter(|&port| port != self.port).map(|port| SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)))
            .map(SocketAddr::V4)
            .collect();
        let unreached = self.peers.values().filter(|peer| !peer.lan().is_some_and(|address| address.port() == self.first_port)).map(Peer::address);
        for address in unreached.filter(|address| !address.ip().is_loopback()).chain(self.fixed.iter().copied()) {
            if !targets.contains(&address) {
                targets.push(address);
            }
        }
        targets
    }

    fn send_to(&mut self, bytes: &[u8], target: SocketAddr) {
        if let Err(error) = self.socket.send_to(bytes, target) {
            // a broadcast with no network up fails, which is no news
            self.failed_sends += 1;
            if self.failed_sends == 1 || self.failed_sends.is_power_of_two() {
                log::debug!("wireless: sending to {target} failed ({error}), {} so far", self.failed_sends);
            }
        }
    }

    fn say_hello(&mut self) {
        let now = Instant::now();
        if now < self.next_hello {
            return;
        }
        self.next_hello = now + HELLO_EVERY;
        self.peers.retain(|_, peer| now.duration_since(peer.heard) < FORGET_AFTER);
        let mut targets = self.everywhere();
        let tailnet = TAILNET.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        for address in tailnet.into_iter().filter(std::net::IpAddr::is_ipv4).map(|ip| SocketAddr::new(ip, self.first_port)) {
            if !targets.contains(&address) {
                targets.push(address);
            }
        }
        for target in targets {
            let bytes = hello(self.mac, target.ip() == std::net::IpAddr::V4(Ipv4Addr::BROADCAST), &self.name, &self.game);
            self.send_to(&bytes, target);
        }
        let mut ping = head(PING, self.mac);
        ping.extend_from_slice(&(self.epoch.elapsed().as_micros() as u64).to_le_bytes());
        let mut targets = Vec::new();
        for peer in self.peers.values_mut() {
            peer.unanswered += 1;
            targets.push(peer.address());
        }
        for target in targets {
            self.send_to(&ping, target);
        }
    }
}

impl Link for Lan {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn send(&mut self, frame: &Frame) {
        let bytes = encode(frame);
        // a beacon too goes to the devices heard from alone, which keeps a
        // blocked one from seeing the network
        let targets: Vec<SocketAddr> = if frame.to == BROADCAST {
            self.peers.values().map(Peer::address).collect()
        } else if let Some(peer) = self.peers.get(&frame.to) {
            vec![peer.address()]
        } else {
            log::debug!("wireless: {} not heard from, the frame goes to everyone", mac_string(&frame.to));
            self.peers.values().map(Peer::address).collect()
        };
        for target in targets {
            self.send_to(&bytes, target);
        }
    }

    fn found(&self) -> Vec<Found> {
        let mut found: Vec<Found> = self
            .peers
            .iter()
            .map(|(&mac, peer)| Found { mac, name: peer.name.clone(), game: peer.game.clone(), address: peer.address(), bars: peer.bars() })
            .collect();
        found.sort_by(|a, b| (&a.name, a.mac).cmp(&(&b.name, b.mac)));
        found
    }

    fn invite(&mut self, to: Mac) {
        let Some(address) = self.peers.get(&to).map(Peer::address) else { return };
        let mut bytes = head(INVITE, self.mac);
        put_text(&mut bytes, &self.name);
        put_text(&mut bytes, &self.game);
        self.send_to(&bytes, address);
    }

    fn invites(&mut self) -> Vec<Invite> {
        std::mem::take(&mut self.invites)
    }

    fn update(&mut self, settings: &Settings) {
        (self.fixed, self.name, self.game, self.blocked) = (settings.peers.clone(), settings.name.clone(), settings.game.clone(), settings.blocked.clone());
        let blocked = &self.blocked;
        self.peers.retain(|mac, _| !blocked.contains(mac));
    }

    fn listen(&mut self) {
        let frames = self.receive();
        self.held.extend(frames);
        // a long pause keeps the newest
        while self.held.len() > 512 {
            self.held.pop_front();
        }
    }

    fn receive(&mut self) -> Vec<Frame> {
        self.say_hello();
        let mut frames: Vec<Frame> = self.held.drain(..).collect();
        let mut buffer = [0u8; 2048];
        loop {
            let (size, from) = match self.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                // a port unreachable from an earlier send, on Windows
                Err(_) => continue,
            };
            let Some(datagram) = decode(&buffer[..size]) else { continue };
            let sender = datagram.sender();
            if sender == self.mac || self.blocked.contains(&sender) {
                continue;
            }
            let now = Instant::now();
            let peer = self.peers.entry(sender).or_insert_with(|| {
                log::info!("wireless: {} is at {from}", mac_string(&sender));
                Peer::new(from, now)
            });
            (peer.address, peer.heard) = (from, now);
            match datagram {
                Datagram::Hello { broadcast, name, game, .. } => {
                    if broadcast {
                        peer.lan = Some((from, now));
                    }
                    (peer.name, peer.game) = (name, game);
                }
                Datagram::Ping { stamp, .. } => {
                    let mut pong = head(PONG, self.mac);
                    pong.extend_from_slice(&stamp.to_le_bytes());
                    self.send_to(&pong, from);
                }
                Datagram::Pong { stamp, .. } => {
                    let rtt = self.epoch.elapsed().saturating_sub(Duration::from_micros(stamp));
                    peer.rtt = Some(peer.rtt.map_or(rtt, |old| (old * 3 + rtt) / 4));
                    peer.unanswered = 0;
                }
                Datagram::Invite { name, game, .. } => {
                    if peer.invited.is_none_or(|at| now.duration_since(at) >= INVITE_EVERY) {
                        peer.invited = Some(now);
                        log::info!("wireless: {name} invites this device to play {game}");
                        self.invites.push(Invite { name, game });
                    }
                }
                Datagram::Frame(frame) => {
                    if frame.to == self.mac || frame.to == BROADCAST {
                        frames.push(frame);
                    }
                }
            }
        }
        frames
    }
}

pub fn mac_string(mac: &Mac) -> String {
    mac.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(":")
}

// -- in memory ---------------------------------------------------------------

/// consoles in one process, for tests: what one sends the others get.
#[derive(Clone, Default)]
pub struct Air(Arc<Mutex<Vec<(Mac, VecDeque<Frame>)>>>);

impl Air {
    pub fn link(&self, mac: Mac) -> Box<dyn Link> {
        self.0.lock().unwrap().push((mac, VecDeque::new()));
        Box::new(AirLink { air: self.clone(), mac })
    }
}

struct AirLink {
    air: Air,
    mac: Mac,
}

impl Link for AirLink {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn send(&mut self, frame: &Frame) {
        for (mac, queue) in self.air.0.lock().unwrap().iter_mut() {
            if *mac != self.mac && (frame.to == BROADCAST || frame.to == *mac) {
                queue.push_back(frame.clone());
            }
        }
    }

    fn receive(&mut self) -> Vec<Frame> {
        let mut air = self.air.0.lock().unwrap();
        air.iter_mut().find(|(mac, _)| *mac == self.mac).map(|(_, queue)| queue.drain(..).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(to: Mac) -> Frame {
        Frame { kind: FrameKind::Data, channel: 11, from: [2, 0, 0, 0, 0, 1], to, data: vec![1, 2, 3, 4] }
    }

    #[test]
    fn frames_survive_the_wire() {
        let sent = frame([2, 0, 0, 0, 0, 2]);
        let Some(Datagram::Frame(received)) = decode(&encode(&sent)) else { panic!("not a frame") };
        assert_eq!(received, sent);
        assert!(matches!(decode(&hello([1; 6], true, "Ann", "Smash")), Some(Datagram::Hello { mac: [1, 1, 1, 1, 1, 1], broadcast: true, name, game }) if name == "Ann" && game == "Smash"));
        let mut long = String::from("é");
        long.extend(std::iter::repeat_n('a', 70));
        let mut cut = Vec::new();
        put_text(&mut cut, &long);
        assert_eq!(text(&cut, 0).map(|(text, _)| text.len()), Some(64));
        assert!(decode(b"PNW\x01\x05\x09").is_none());
        assert!(decode(&encode(&sent)[..20]).is_none());
        assert_eq!(parse_mac(&mac_string(&[0x40, 0xF4, 0x07, 1, 0xAB, 0xFF])), Some([0x40, 0xF4, 0x07, 1, 0xAB, 0xFF]));
        assert_eq!(parse_mac("40:F4:07"), None);
    }

    #[test]
    fn the_air_carries_frames_to_whom_they_are_for() {
        let air = Air::default();
        let (mut a, mut b, mut c) = (air.link([1; 6]), air.link([2; 6]), air.link([3; 6]));
        a.send(&frame(BROADCAST));
        a.send(&frame([3; 6]));
        assert_eq!(b.receive().len(), 1);
        assert_eq!(c.receive().len(), 2);
        assert!(a.receive().is_empty());
    }

    /// two devices on this machine find each other on the port range and
    /// trade frames, the way two players on one LAN do.
    /// a beacon goes to the LAN once, on the first port, and to each other
    /// port of this machine.
    #[test]
    fn broadcasts_go_to_the_lan_once() {
        let settings = Settings { port: 24970, ..Settings::default() };
        let Ok(lan) = Lan::open(&settings, [3; 6]) else {
            eprintln!("no UDP sockets here, skipped");
            return;
        };
        let targets = lan.everywhere();
        assert_eq!(targets.iter().filter(|target| target.ip() == std::net::IpAddr::V4(Ipv4Addr::BROADCAST)).count(), 1);
        assert_eq!(targets.len(), PORTS as usize);
    }

    /// a device whose broadcasts come in on the first port gets this one's
    /// by the LAN; one heard only on a VPN gets them sent to it.
    #[test]
    fn devices_broadcasts_miss_get_them_sent() {
        let settings = Settings { port: 24950, ..Settings::default() };
        let Ok(mut lan) = Lan::open(&settings, [4; 6]) else {
            eprintln!("no UDP sockets here, skipped");
            return;
        };
        let (near, far) = ("192.168.1.5:24950".parse().unwrap(), "100.64.0.5:24950".parse().unwrap());
        let now = Instant::now();
        lan.peers.insert([5; 6], Peer { lan: Some((near, now)), name: "Near".into(), ..Peer::new(near, now) });
        lan.peers.insert([6; 6], Peer { name: "Far".into(), ..Peer::new(far, now) });
        let targets = lan.everywhere();
        assert!(targets.contains(&far) && !targets.contains(&near));
        assert_eq!(lan.found().iter().map(|found| found.name.as_str()).collect::<Vec<_>>(), ["Far", "Near"]);
    }

    #[test]
    fn two_devices_on_one_machine_find_each_other() {
        let settings = Settings { port: 24990, name: "Ann".into(), game: "Smash".into(), ..Settings::default() };
        let (Ok(mut host), Ok(mut guest)) = (Lan::open(&settings, [1; 6]), Lan::open(&settings, [2; 6])) else {
            eprintln!("no UDP sockets here, skipped");
            return;
        };
        assert_ne!(host.port(), guest.port());
        // a device that blocks the host hears nothing from it
        let blocking = Settings { blocked: vec![host.mac()], ..settings.clone() };
        let Ok(mut other) = Lan::open(&blocking, [3; 6]) else { return };
        assert_ne!(other.mac(), host.mac());
        // the hellos first, then a ping there and back
        let heard = |lan: &Lan, mac: Mac| lan.peers.contains_key(&mac);
        for round in 0..200 {
            if round == 100 {
                host.next_hello = Instant::now();
            }
            host.receive();
            guest.receive();
            other.receive();
            if heard(&host, guest.mac()) && heard(&guest, host.mac()) && host.found().iter().any(|found| found.bars == 3) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!heard(&other, host.mac()) && heard(&other, guest.mac()));
        let found = host.found();
        let to_guest = found.iter().find(|found| found.mac == guest.mac()).unwrap();
        assert_eq!((to_guest.name.as_str(), to_guest.game.as_str(), to_guest.bars), ("Ann", "Smash", 3));
        host.invite(guest.mac());
        host.invite(guest.mac());
        let mut invites = Vec::new();
        for _ in 0..200 {
            guest.receive();
            invites.extend(guest.invites());
            if !invites.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        guest.receive();
        invites.extend(guest.invites());
        assert_eq!(invites, [Invite { name: "Ann".into(), game: "Smash".into() }]);
        let beacon = Frame { kind: FrameKind::Beacon, ..frame(BROADCAST) };
        let beacon = Frame { from: [1; 6], ..beacon };
        host.send(&beacon);
        let mut got = Vec::new();
        for _ in 0..200 {
            got.extend(guest.receive());
            host.receive();
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got.first(), Some(&beacon));
        // the guest answers the host alone
        guest.send(&Frame { from: [2; 6], ..frame([1; 6]) });
        let mut answer = Vec::new();
        for _ in 0..200 {
            answer.extend(host.receive());
            if !answer.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(answer.len(), 1);
        assert_eq!(answer[0].from, [2; 6]);
    }
}
