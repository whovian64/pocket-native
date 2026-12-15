//! the air local wireless goes through: the 802.11 frames consoles send each
//! other, as Azahar's rooms carry them, here between devices on a LAN over
//! UDP. a frame to everyone goes to every device heard from, one to a
//! console to the device it came from, and beacons, the frames a console
//! is found by, to everyone that might listen.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Mac = [u8; 6];
pub const BROADCAST: Mac = [0xFF; 6];

/// the kinds of frame, numbered as Azahar's rooms number them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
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
}

pub const DEFAULT_PORT: u16 = 24880;
/// how many devices on one machine can listen, each on a port of its own.
const PORTS: u16 = 8;

impl Default for Settings {
    fn default() -> Self {
        Settings { port: DEFAULT_PORT, peers: Vec::new(), mac: None }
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

fn hello(mac: Mac) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.push(HELLO);
    out.extend_from_slice(&mac);
    out
}

enum Datagram {
    Hello(Mac),
    Frame(Frame),
}

fn decode(bytes: &[u8]) -> Option<Datagram> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let mac = |at: usize| -> Option<Mac> { rest.get(at..at + 6)?.try_into().ok() };
    match *rest.first()? {
        HELLO => Some(Datagram::Hello(mac(1)?)),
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

pub struct Lan {
    socket: UdpSocket,
    mac: Mac,
    port: u16,
    first_port: u16,
    fixed: Vec<SocketAddr>,
    /// the devices heard from, by console, and when last.
    peers: HashMap<Mac, (SocketAddr, Instant)>,
    next_hello: Instant,
    failed_sends: u32,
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
                        peers: HashMap::new(),
                        next_hello: Instant::now(),
                        failed_sends: 0,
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
    /// the devices heard on another port and the peers named, one by one.
    /// a broadcast to each port of the range was 16 for every beacon, slow
    /// air on wifi and held back by a handheld saving power.
    fn everywhere(&self) -> Vec<SocketAddr> {
        let mut targets: Vec<SocketAddr> = std::iter::once(SocketAddrV4::new(Ipv4Addr::BROADCAST, self.first_port))
            .chain((self.first_port..self.first_port.saturating_add(PORTS)).filter(|&port| port != self.port).map(|port| SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)))
            .map(SocketAddr::V4)
            .collect();
        let elsewhere = self.peers.values().map(|(address, _)| *address).filter(|address| !address.ip().is_loopback() && address.port() != self.first_port);
        for address in elsewhere.chain(self.fixed.iter().copied()) {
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
        self.peers.retain(|_, (_, heard)| now.duration_since(*heard) < FORGET_AFTER);
        let bytes = hello(self.mac);
        for target in self.everywhere() {
            self.send_to(&bytes, target);
        }
    }
}

impl Link for Lan {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn send(&mut self, frame: &Frame) {
        let bytes = encode(frame);
        let targets: Vec<SocketAddr> = if frame.kind == FrameKind::Beacon {
            self.everywhere()
        } else if frame.to == BROADCAST {
            self.peers.values().map(|(address, _)| *address).collect()
        } else if let Some((address, _)) = self.peers.get(&frame.to) {
            vec![*address]
        } else {
            log::debug!("wireless: {} not heard from, the frame goes to everyone", mac_string(&frame.to));
            self.peers.values().map(|(address, _)| *address).collect()
        };
        for target in targets {
            self.send_to(&bytes, target);
        }
    }

    fn receive(&mut self) -> Vec<Frame> {
        self.say_hello();
        let mut frames = Vec::new();
        let mut buffer = [0u8; 2048];
        loop {
            let (size, from) = match self.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                // a port unreachable from an earlier send, on Windows
                Err(_) => continue,
            };
            let Some(datagram) = decode(&buffer[..size]) else { continue };
            let sender = match &datagram {
                Datagram::Hello(mac) => *mac,
                Datagram::Frame(frame) => frame.from,
            };
            if sender == self.mac {
                continue;
            }
            if !self.peers.contains_key(&sender) {
                log::info!("wireless: {} is at {from}", mac_string(&sender));
            }
            self.peers.insert(sender, (from, Instant::now()));
            if let Datagram::Frame(frame) = datagram {
                if frame.to == self.mac || frame.to == BROADCAST {
                    frames.push(frame);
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
        assert!(matches!(decode(&hello([1; 6])), Some(Datagram::Hello([1, 1, 1, 1, 1, 1]))));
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

    #[test]
    fn two_devices_on_one_machine_find_each_other() {
        let settings = Settings { port: 24990, ..Settings::default() };
        let (Ok(mut host), Ok(mut guest)) = (Lan::open(&settings, [1; 6]), Lan::open(&settings, [2; 6])) else {
            eprintln!("no UDP sockets here, skipped");
            return;
        };
        assert_ne!(host.port(), guest.port());
        if let Ok(twin) = Lan::open(&settings, [1; 6]) {
            assert_ne!(twin.mac(), host.mac());
        }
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
