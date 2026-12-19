//! the 802.11 frames local wireless is made of, laid out as the console and
//! Azahar lay them out: the beacon a network is found by, the handshake a
//! console joins with, and the data frames after.

use serde::{Deserialize, Serialize};

use crate::wireless::Mac;

/// what a title knows a network by, as it gives and takes it.
pub const NETWORK_INFO_SIZE: usize = 0x108;
pub const APPLICATION_DATA_SIZE: usize = 0xC8;
pub const MAX_NODES: usize = 16;
pub const NODE_INFO_SIZE: usize = 40;

/// where the network info keeps what's read of it.
pub mod network {
    pub const HOST_MAC: usize = 0x00;
    pub const CHANNEL: usize = 0x06;
    pub const OUI: usize = 0x0C;
    pub const OUI_TYPE: usize = 0x0F;
    pub const WLAN_COMM_ID: usize = 0x10;
    pub const ID: usize = 0x14;
    pub const NETWORK_ID: usize = 0x18;
    pub const TOTAL_NODES: usize = 0x1C;
    pub const MAX_NODES: usize = 0x1D;
    pub const APPLICATION_DATA_SIZE: usize = 0x3F;
    pub const APPLICATION_DATA: usize = 0x40;
}

pub const NINTENDO_OUI: [u8; 3] = [0x00, 0x1F, 0x32];
const TAG_SSID: u8 = 0;
const TAG_VENDOR: u8 = 221;
const OUI_DUMMY: u8 = 20;
pub const OUI_NETWORK_INFO: u8 = 21;
const OUI_ENCRYPTED_0: u8 = 24;
const OUI_ENCRYPTED_1: u8 = 25;
/// how much of the encrypted node list fits the first tag.
const ENCRYPTED_CUTOFF: usize = 0xFA;
const CAPABILITIES: u16 = 0x0431;
const BEACON_INTERVAL_TU: u16 = 100;
const UPTIME_US: u64 = 900_000_000;

pub const ETHER_SECURE_DATA: u16 = 0x876D;
pub const ETHER_EAPOL: u16 = 0x888E;
pub const EAPOL_START: u16 = 0x0201;
pub const EAPOL_LOGOFF: u16 = 0x0202;
const LLC_SIZE: usize = 8;
const SECURE_DATA_SIZE: usize = 14;
const EAPOL_NODE_SIZE: usize = 0x28;
const BEACON_NODE_SIZE: usize = 0x1E;

/// a console in a network: its friend code seed, its owner's name and
/// the number it has there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfo {
    pub seed: u64,
    pub name: [u16; 10],
    pub id: u16,
}

impl NodeInfo {
    /// as a title lays one out.
    pub fn read(bytes: &[u8]) -> NodeInfo {
        let mut name = [0u16; 10];
        for (i, unit) in name.iter_mut().enumerate() {
            *unit = u16::from_le_bytes([bytes[8 + i * 2], bytes[9 + i * 2]]);
        }
        NodeInfo { seed: u64::from_le_bytes(bytes[..8].try_into().unwrap()), name, id: u16::from_le_bytes([bytes[32], bytes[33]]) }
    }

    pub fn bytes(&self) -> [u8; NODE_INFO_SIZE] {
        let mut out = [0u8; NODE_INFO_SIZE];
        out[..8].copy_from_slice(&self.seed.to_le_bytes());
        for (i, unit) in self.name.iter().enumerate() {
            out[8 + i * 2..10 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        out[32..34].copy_from_slice(&self.id.to_le_bytes());
        out
    }

    /// as frames carry one, big endian, with the gap before the number or
    /// without.
    fn wire(&self, padded: bool) -> Vec<u8> {
        let mut out = self.seed.to_be_bytes().to_vec();
        out.extend(self.name.iter().flat_map(|unit| unit.to_be_bytes()));
        if padded {
            out.extend_from_slice(&[0; 4]);
        }
        out.extend_from_slice(&self.id.to_be_bytes());
        if padded {
            out.extend_from_slice(&[0; 6]);
        }
        out
    }

    fn from_wire(bytes: &[u8], padded: bool) -> NodeInfo {
        let mut name = [0u16; 10];
        for (i, unit) in name.iter_mut().enumerate() {
            *unit = u16::from_be_bytes([bytes[8 + i * 2], bytes[9 + i * 2]]);
        }
        let at = if padded { 32 } else { 28 };
        NodeInfo { seed: u64::from_be_bytes(bytes[..8].try_into().unwrap()), name, id: u16::from_be_bytes([bytes[at], bytes[at + 1]]) }
    }
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

// -- beacons -----------------------------------------------------------------

/// the beacon of a network: the fixed fields, an empty SSID, and Nintendo's
/// tags, the network info and the node list, encrypted.
pub fn beacon(network: &[u8], nodes: &[NodeInfo], bitmask: u16) -> Vec<u8> {
    let mut out = UPTIME_US.to_le_bytes().to_vec();
    out.extend_from_slice(&BEACON_INTERVAL_TU.to_le_bytes());
    out.extend_from_slice(&CAPABILITIES.to_le_bytes());
    out.extend_from_slice(&[TAG_SSID, 8, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&[TAG_VENDOR, 7, 0x00, 0x1F, 0x32, OUI_DUMMY, 0x0A, 0x00, 0x00]);

    let size = (network[network::APPLICATION_DATA_SIZE] as usize).min(APPLICATION_DATA_SIZE);
    let mut tag = network[network::OUI..network::OUI + 0x1F].to_vec();
    tag.extend_from_slice(&[0; 20]);
    tag.push(size as u8);
    tag.extend_from_slice(&network[network::APPLICATION_DATA..network::APPLICATION_DATA + size]);
    let hash = sha1(&tag);
    tag[0x1F..0x1F + 20].copy_from_slice(&hash);
    out.extend_from_slice(&[TAG_VENDOR, tag.len() as u8]);
    out.extend_from_slice(&tag);

    let mut list = vec![0u8; 16];
    list.extend_from_slice(&bitmask.to_be_bytes());
    let count = (network[network::MAX_NODES] as usize).min(nodes.len());
    for node in &nodes[..count] {
        list.extend(node.wire(false));
    }
    let hash = md5(&list[16..]);
    list[..16].copy_from_slice(&hash);
    beacon_crypt(network, &mut list);
    let (first, second) = list.split_at(list.len().min(ENCRYPTED_CUTOFF));
    for (kind, part) in [(OUI_ENCRYPTED_0, first), (OUI_ENCRYPTED_1, second)] {
        if kind == OUI_ENCRYPTED_1 && part.is_empty() {
            break;
        }
        out.extend_from_slice(&[TAG_VENDOR, (4 + part.len()) as u8, 0x00, 0x1F, 0x32, kind]);
        out.extend_from_slice(part);
    }
    out
}

/// the wlan comm id of the network a beacon is of.
pub fn beacon_wlan_comm_id(beacon: &[u8]) -> Option<u32> {
    let mut at = 12;
    while at + 2 <= beacon.len() {
        let (tag, length) = (beacon[at], beacon[at + 1] as usize);
        let body = beacon.get(at + 2..at + 2 + length)?;
        if tag == TAG_VENDOR && body.len() >= 8 && body[..3] == NINTENDO_OUI && body[3] == OUI_NETWORK_INFO {
            return Some(u32::from_be_bytes(body[4..8].try_into().unwrap()));
        }
        at += 2 + length;
    }
    None
}

/// the network a beacon is of, as a scan finds it, and the nodes in it.
pub fn beacon_network(from: Mac, channel: u8, beacon: &[u8]) -> Option<(Vec<u8>, Vec<NodeInfo>)> {
    let mut network = vec![0u8; NETWORK_INFO_SIZE];
    network[network::HOST_MAC..network::HOST_MAC + 6].copy_from_slice(&from);
    network[network::CHANNEL] = channel;
    let (mut found, mut first, mut second) = (false, Vec::new(), Vec::new());
    let mut at = 12;
    while at + 2 <= beacon.len() {
        let (tag, length) = (beacon[at], beacon[at + 1] as usize);
        let body = beacon.get(at + 2..at + 2 + length)?;
        if tag == TAG_VENDOR && body.len() >= 4 && body[..3] == NINTENDO_OUI {
            match body[3] {
                OUI_NETWORK_INFO if body.len() > 0x33 => {
                    network[network::OUI..network::OUI + 0x1F].copy_from_slice(&body[..0x1F]);
                    let size = (body[0x33] as usize).min(APPLICATION_DATA_SIZE).min(body.len() - 0x34);
                    network[network::APPLICATION_DATA_SIZE] = size as u8;
                    network[network::APPLICATION_DATA..network::APPLICATION_DATA + size].copy_from_slice(&body[0x34..0x34 + size]);
                    found = true;
                }
                OUI_ENCRYPTED_0 => first = body.to_vec(),
                OUI_ENCRYPTED_1 => second = body.to_vec(),
                _ => {}
            }
        }
        at += 2 + length;
    }
    found.then(|| {
        let nodes = beacon_nodes(&network, &first, &second);
        (network, nodes)
    })
}

/// the nodes in the encrypted tags of a beacon, each from the tag's OUI
/// on, of the network a title found.
pub fn beacon_nodes(network: &[u8], first: &[u8], second: &[u8]) -> Vec<NodeInfo> {
    let mut list: Vec<u8> = first.get(4..).unwrap_or_default().to_vec();
    list.extend_from_slice(second.get(4..).unwrap_or_default());
    beacon_crypt(network, &mut list);
    let count = (network[network::MAX_NODES] as usize).min(MAX_NODES);
    (0..count)
        .map_while(|i| list.get(0x12 + i * BEACON_NODE_SIZE..0x12 + (i + 1) * BEACON_NODE_SIZE))
        .map(|bytes| NodeInfo::from_wire(bytes, false))
        .collect()
}

/// AES-CTR with the beacon key, all zeroes as Azahar has it: whoever reads a
/// beacon is the emulator, which only has to agree with itself and Azahar.
fn beacon_crypt(network: &[u8], data: &mut [u8]) {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let mut counter = [0u8; 16];
    counter[..6].copy_from_slice(&network[network::HOST_MAC..network::HOST_MAC + 6]);
    let comm = u32::from_be_bytes(network[network::WLAN_COMM_ID..network::WLAN_COMM_ID + 4].try_into().unwrap());
    counter[6..10].copy_from_slice(&comm.to_le_bytes());
    counter[10] = network[network::ID];
    let id = u32::from_be_bytes(network[network::NETWORK_ID..network::NETWORK_ID + 4].try_into().unwrap());
    counter[12..16].copy_from_slice(&id.to_le_bytes());
    let cipher = aes::Aes128::new(&[0u8; 16].into());
    let mut counter = u128::from_be_bytes(counter);
    for chunk in data.chunks_mut(16) {
        let mut block = aes::Block::from(counter.to_be_bytes());
        cipher.encrypt_block(&mut block);
        for (byte, key) in chunk.iter_mut().zip(block.iter()) {
            *byte ^= key;
        }
        counter = counter.wrapping_add(1);
    }
}

// -- joining -----------------------------------------------------------------

pub fn authentication(sequence: u16) -> Vec<u8> {
    [0u16, sequence, 0].iter().flat_map(|half| half.to_le_bytes()).collect()
}

pub fn authentication_sequence(frame: &[u8]) -> Option<u16> {
    le16(frame, 2)
}

pub fn association_response(association_id: u16, network_id: u32) -> Vec<u8> {
    let mut out: Vec<u8> = [CAPABILITIES, 0, association_id | 0xC000].iter().flat_map(|half| half.to_le_bytes()).collect();
    out.extend_from_slice(&[TAG_SSID, 8]);
    out.extend_from_slice(format!("{network_id:08X}").as_bytes());
    out
}

/// whether it let the console in, and the association id it got.
pub fn association_result(frame: &[u8]) -> Option<(u16, u16)> {
    Some((le16(frame, 2)?, le16(frame, 4)? & 0x3FFF))
}

fn llc(ether_type: u16) -> Vec<u8> {
    let mut out = vec![0xAA, 0xAA, 0x03, 0, 0, 0];
    out.extend_from_slice(&ether_type.to_be_bytes());
    out
}

pub fn ether_type(frame: &[u8]) -> Option<u16> {
    be16(frame, 6)
}

pub fn eapol_kind(frame: &[u8]) -> Option<u16> {
    be16(frame, LLC_SIZE)
}

/// a console asking a host to take it in, as a client (1) or a spectator (2).
pub fn eapol_start(association_id: u16, connection: u8, node: &NodeInfo) -> Vec<u8> {
    let mut out = llc(ETHER_EAPOL);
    out.extend_from_slice(&EAPOL_START.to_be_bytes());
    out.extend_from_slice(&association_id.to_be_bytes());
    out.extend_from_slice(&[connection, 0, 0, 0]);
    out.extend(NodeInfo { id: 0, ..*node }.wire(true));
    out
}

pub fn parse_eapol_start(frame: &[u8]) -> Option<(u8, NodeInfo)> {
    let body = frame.get(LLC_SIZE..LLC_SIZE + 8 + EAPOL_NODE_SIZE)?;
    Some((body[4], NodeInfo::from_wire(&body[8..], true)))
}

/// the host's answer, the number the console got and everyone in the
/// network, which is also sent again as consoles come and go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logoff {
    pub assigned: u16,
    pub client: Mac,
    pub connected: u8,
    pub max: u8,
    pub nodes: Vec<NodeInfo>,
}

pub fn eapol_logoff(logoff: &Logoff) -> Vec<u8> {
    let mut out = llc(ETHER_EAPOL);
    out.extend_from_slice(&EAPOL_LOGOFF.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&logoff.assigned.to_be_bytes());
    out.extend_from_slice(&logoff.client);
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&[logoff.connected, logoff.max, 0, 0, 0, 0]);
    for index in 0..MAX_NODES {
        out.extend(logoff.nodes.get(index).copied().unwrap_or_default().wire(true));
    }
    out
}

pub fn parse_eapol_logoff(frame: &[u8]) -> Option<Logoff> {
    let body = frame.get(LLC_SIZE..LLC_SIZE + 0x18 + MAX_NODES * EAPOL_NODE_SIZE)?;
    let max = body[0x13];
    let nodes = (0..(max as usize).min(MAX_NODES)).map(|i| NodeInfo::from_wire(&body[0x18 + i * EAPOL_NODE_SIZE..], true)).collect();
    Some(Logoff { assigned: be16(body, 4)?, client: body[6..12].try_into().unwrap(), connected: body[0x12], max, nodes })
}

// -- data --------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecureData {
    pub channel: u8,
    pub sequence: u16,
    pub dest: u16,
    pub src: u16,
    pub management: bool,
}

pub fn data(payload: &[u8], header: &SecureData) -> Vec<u8> {
    let size = (payload.len() + SECURE_DATA_SIZE) as u16;
    let mut out = llc(ETHER_SECURE_DATA);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(size - 4).to_be_bytes());
    out.extend_from_slice(&[header.management as u8, header.channel]);
    for half in [header.sequence, header.dest, header.src] {
        out.extend_from_slice(&half.to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// the header of a data frame and what it carries.
pub fn parse_data(frame: &[u8]) -> Option<(SecureData, &[u8])> {
    let size = be16(frame, LLC_SIZE)? as usize;
    let header = frame.get(LLC_SIZE..LLC_SIZE + SECURE_DATA_SIZE)?;
    let payload = frame.get(LLC_SIZE + SECURE_DATA_SIZE..LLC_SIZE + size.max(SECURE_DATA_SIZE))?;
    let secure = SecureData { management: header[6] != 0, channel: header[7], sequence: be16(header, 8)?, dest: be16(header, 10)?, src: be16(header, 12)? };
    Some((secure, payload))
}

/// which console has which number, from the host, Azahar's own frame: a
/// count of eight bytes, then each console's address and number.
pub fn node_map(stations: &[(Mac, u16)]) -> Vec<u8> {
    let mut out = (stations.len() as u64).to_le_bytes().to_vec();
    for (mac, id) in stations {
        out.extend_from_slice(mac);
        out.extend_from_slice(&id.to_le_bytes());
    }
    out
}

pub fn parse_node_map(frame: &[u8]) -> Vec<(Mac, u16)> {
    let count = frame.get(..8).map_or(0, |bytes| u64::from_le_bytes(bytes.try_into().unwrap())) as usize;
    frame[8.min(frame.len())..].chunks_exact(8).take(count.min(MAX_NODES * 2)).map(|entry| (entry[..6].try_into().unwrap(), u16::from_le_bytes([entry[6], entry[7]]))).collect()
}

// -- hashes ------------------------------------------------------------------

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state = [0x6745_2301u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    for block in padded(data, true).chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..80 {
            w[i] = if i < 16 { u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap()) } else { (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1) };
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i / 20 {
                0 => ((b & c) | (!b & d), 0x5A82_7999),
                1 => (b ^ c ^ d, 0x6ED9_EBA1),
                2 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (word, add) in state.iter_mut().zip([a, b, c, d, e]) {
            *word = word.wrapping_add(add);
        }
    }
    let mut out = [0u8; 20];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn md5(data: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
    let mut state = [0x6745_2301u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];
    for block in padded(data, false).chunks(64) {
        let m: Vec<u32> = block.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let k = ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
            let f = f.wrapping_add(a).wrapping_add(k).wrapping_add(m[g]);
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(f.rotate_left(SHIFTS[i / 16 * 4 + i % 4]));
        }
        for (word, add) in state.iter_mut().zip([a, b, c, d]) {
            *word = word.wrapping_add(add);
        }
    }
    let mut out = [0u8; 16];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// a message padded to whole blocks, its length in bits last.
fn padded(data: &[u8], big_endian: bool) -> Vec<u8> {
    let mut out = data.to_vec();
    out.push(0x80);
    while out.len() % 64 != 56 {
        out.push(0);
    }
    let bits = data.len() as u64 * 8;
    out.extend_from_slice(&if big_endian { bits.to_be_bytes() } else { bits.to_le_bytes() });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn hashes_match_their_test_vectors() {
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(&[b'a'; 1000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"The quick brown fox jumps over the lazy dog")), "9e107d9d372bb6826bd81d3542a419d6");
    }

    fn network(max: u8) -> Vec<u8> {
        let mut network = vec![0u8; NETWORK_INFO_SIZE];
        network[..6].copy_from_slice(&[0x40, 0xF4, 0x07, 1, 2, 3]);
        network[network::OUI..network::OUI + 3].copy_from_slice(&NINTENDO_OUI);
        network[network::OUI_TYPE] = OUI_NETWORK_INFO;
        network[network::WLAN_COMM_ID..network::WLAN_COMM_ID + 4].copy_from_slice(&0x0012_3400u32.to_be_bytes());
        network[network::NETWORK_ID..network::NETWORK_ID + 4].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
        network[network::MAX_NODES] = max;
        network[network::APPLICATION_DATA_SIZE] = 3;
        network[network::APPLICATION_DATA..network::APPLICATION_DATA + 3].copy_from_slice(b"mk7");
        network
    }

    fn node(id: u16) -> NodeInfo {
        let mut name = [0u16; 10];
        name[..2].copy_from_slice(&[u16::from(b'P'), u16::from(b'0' + id as u8)]);
        NodeInfo { seed: 0x0102_0304_0506_0000 + id as u64, name, id }
    }

    /// what a host puts in its beacon, a scanning title gets back from
    /// DecryptBeaconData, a full network's list split over both tags.
    #[test]
    fn a_beacon_carries_the_network_and_its_nodes() {
        let network = network(16);
        let nodes: Vec<NodeInfo> = (1..=16).map(node).collect();
        let beacon = beacon(&network, &nodes, 0xFFFF);
        assert_eq!(beacon_wlan_comm_id(&beacon), Some(0x0012_3400));
        let mut tags = Vec::new();
        let mut at = 12;
        while at < beacon.len() {
            let length = beacon[at + 1] as usize;
            tags.push(beacon[at + 2..at + 2 + length].to_vec());
            at += 2 + length;
        }
        assert_eq!(at, beacon.len());
        let encrypted: Vec<&Vec<u8>> = tags.iter().filter(|tag| tag.len() > 4 && tag[..3] == NINTENDO_OUI && tag[3] >= OUI_ENCRYPTED_0).collect();
        assert_eq!(encrypted.len(), 2);
        assert_eq!(beacon_nodes(&network, encrypted[0], encrypted[1]), nodes);
        let info = tags.iter().find(|tag| tag.len() > 4 && tag[3] == OUI_NETWORK_INFO).unwrap();
        assert_eq!(&info[info.len() - 3..], b"mk7");
    }

    #[test]
    fn joining_frames_read_back() {
        assert_eq!(authentication_sequence(&authentication(2)), Some(2));
        assert_eq!(association_result(&association_response(1, 0xDEAD_BEEF)), Some((0, 1)));
        let start = eapol_start(1, 1, &node(3));
        assert_eq!(ether_type(&start), Some(ETHER_EAPOL));
        assert_eq!(eapol_kind(&start), Some(EAPOL_START));
        assert_eq!(start.len(), LLC_SIZE + 0x30);
        assert_eq!(parse_eapol_start(&start), Some((1, NodeInfo { id: 0, ..node(3) })));
        let logoff = Logoff { assigned: 2, client: [1, 2, 3, 4, 5, 6], connected: 2, max: 4, nodes: vec![node(1), node(2), NodeInfo::default(), NodeInfo::default()] };
        let frame = eapol_logoff(&logoff);
        assert_eq!(frame.len(), LLC_SIZE + 0x298);
        assert_eq!(parse_eapol_logoff(&frame), Some(logoff));
    }

    #[test]
    fn data_frames_read_back() {
        let header = SecureData { channel: 1, sequence: 7, dest: 0xFFFF, src: 2, management: false };
        let frame = data(b"hello", &header);
        assert_eq!(ether_type(&frame), Some(ETHER_SECURE_DATA));
        assert_eq!(parse_data(&frame), Some((header, &b"hello"[..])));
        let map = [([1; 6], 1), ([2; 6], 2)];
        assert_eq!(parse_node_map(&node_map(&map)), map);
    }
}
