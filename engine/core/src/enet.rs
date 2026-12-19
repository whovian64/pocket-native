// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 whovian. Multiplayer code from Pocket Native, see LICENSE.
//! ENet's protocol (1.3), the part Azahar's rooms use: connecting, one
//! channel of reliable packets, cut into fragments past the MTU, pings,
//! acknowledgements and resends. a host here takes datagrams in and gives
//! datagrams out, the socket left to its owner.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::Instant;

const ACKNOWLEDGE: u8 = 1;
const CONNECT: u8 = 2;
const VERIFY_CONNECT: u8 = 3;
const DISCONNECT: u8 = 4;
const PING: u8 = 5;
const SEND_RELIABLE: u8 = 6;
const SEND_UNRELIABLE: u8 = 7;
const SEND_FRAGMENT: u8 = 8;
const SEND_UNSEQUENCED: u8 = 9;
const SEND_UNRELIABLE_FRAGMENT: u8 = 12;
const FLAG_ACKNOWLEDGE: u8 = 0x80;
const FLAG_UNSEQUENCED: u8 = 0x40;
/// each command's size before its data, by command.
const SIZES: [usize; 13] = [0, 8, 48, 44, 8, 4, 6, 8, 24, 8, 12, 16, 24];
const SENT_TIME: u16 = 0x8000;
const COMPRESSED: u16 = 0x4000;
const NO_PEER: u16 = 0xFFF;
/// the channel connecting, pings and disconnecting go on.
const SYSTEM: u8 = 0xFF;
const MAX_COMMANDS: usize = 32;

pub const MTU: usize = 1400;
const WINDOW: u32 = 65536;
/// the packet throttle's interval, acceleration and deceleration, which the
/// other side sends back.
const THROTTLE: [u32; 3] = [5000, 2, 2];
const PING_EVERY: u32 = 500;
/// how long a peer may say nothing, or leave a packet unanswered, before
/// it's gone.
const TIMEOUT: u32 = 15_000;
/// how much sent data may wait for its acknowledgement.
const IN_FLIGHT: usize = 64 * 1024;
const MAX_PACKET: usize = 1 << 20;
/// how far past the last delivered sequence a packet may be.
const AHEAD: u16 = 7 * 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected(usize),
    Received(usize, Vec<u8>),
    Disconnected(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Free,
    Connecting,
    /// a connection taken, its verification not acknowledged yet.
    Verifying,
    Connected,
    Disconnecting,
}

struct Outgoing {
    channel: u8,
    sequence: u16,
    command: Vec<u8>,
    first: u32,
    sent: u32,
    timeout: u32,
}

/// a packet coming in, whole or in fragments.
struct Incoming {
    count: u32,
    left: u32,
    got: Vec<bool>,
    data: Vec<u8>,
}

struct Peer {
    state: State,
    address: SocketAddr,
    /// what the other side knows this one by, put in every header.
    remote: u16,
    incoming_session: u8,
    outgoing_session: u8,
    connect_id: u32,
    mtu: usize,
    throttle: [u32; 3],
    system_sequence: u16,
    sequence: u16,
    delivered: u16,
    waiting: VecDeque<Outgoing>,
    sent: Vec<Outgoing>,
    acks: Vec<[u8; 8]>,
    incoming: HashMap<u16, Incoming>,
    heard: u32,
    rtt: u32,
    variance: u32,
}

impl Peer {
    fn free(address: SocketAddr) -> Peer {
        Peer {
            state: State::Free,
            address,
            remote: NO_PEER,
            incoming_session: 0xFF,
            outgoing_session: 0xFF,
            connect_id: 0,
            mtu: MTU,
            throttle: THROTTLE,
            system_sequence: 0,
            sequence: 0,
            delivered: 0,
            waiting: VecDeque::new(),
            sent: Vec::new(),
            acks: Vec::new(),
            incoming: HashMap::new(),
            heard: 0,
            rtt: 100,
            variance: 25,
        }
    }

    /// starts over at an address, the sessions kept for the next to differ.
    fn reset(&mut self, state: State, address: SocketAddr, now: u32) {
        let (incoming_session, outgoing_session) = (self.incoming_session, self.outgoing_session);
        *self = Peer { state, address, incoming_session, outgoing_session, heard: now, ..Peer::free(address) };
    }

    fn in_flight(&self) -> usize {
        self.sent.iter().map(|sent| sent.command.len()).sum()
    }

    fn queue(&mut self, channel: u8, mut command: Vec<u8>) {
        let sequence = if channel == SYSTEM {
            self.system_sequence = self.system_sequence.wrapping_add(1);
            self.system_sequence
        } else {
            self.sequence = self.sequence.wrapping_add(1);
            self.sequence
        };
        command[2..4].copy_from_slice(&sequence.to_be_bytes());
        self.waiting.push_back(Outgoing { channel, sequence, command, first: 0, sent: 0, timeout: 0 });
    }

    fn timeout(&self) -> u32 {
        (self.rtt + 4 * self.variance).clamp(30, 2000)
    }

    fn header(&self, now: u32) -> Vec<u8> {
        let id = if self.remote >= NO_PEER { NO_PEER } else { self.remote | (self.outgoing_session as u16 & 3) << 12 };
        let mut out = Vec::with_capacity(self.mtu);
        out.extend_from_slice(&(id | SENT_TIME).to_be_bytes());
        out.extend_from_slice(&(now as u16).to_be_bytes());
        out
    }
}

fn be16(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn command(kind: u8, channel: u8, size: usize) -> Vec<u8> {
    let mut out = vec![0; size];
    (out[0], out[1]) = (kind, channel);
    out
}

fn put32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// a connect or its verification, which share their fields up to the
/// connect's data.
#[allow(clippy::too_many_arguments)]
fn handshake(kind: u8, id: u16, incoming_session: u8, outgoing_session: u8, mtu: usize, window: u32, throttle: [u32; 3], connect_id: u32) -> Vec<u8> {
    let mut out = command(kind | FLAG_ACKNOWLEDGE, SYSTEM, SIZES[kind as usize]);
    out[4..6].copy_from_slice(&id.to_be_bytes());
    (out[6], out[7]) = (incoming_session, outgoing_session);
    put32(&mut out, 8, mtu as u32);
    put32(&mut out, 12, window);
    put32(&mut out, 16, 1);
    for (i, value) in throttle.into_iter().enumerate() {
        put32(&mut out, 28 + i * 4, value);
    }
    put32(&mut out, 40, connect_id);
    out
}

pub struct Host {
    peers: Vec<Peer>,
    accepts: bool,
    epoch: Instant,
    seed: u64,
    out: Vec<(SocketAddr, Vec<u8>)>,
    events: VecDeque<Event>,
}

impl Host {
    /// a host with room for so many peers, taking connections or not.
    pub fn new(peers: usize, accepts: bool) -> Host {
        let unspecified = SocketAddr::from(([0, 0, 0, 0], 0));
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        Host { peers: (0..peers).map(|_| Peer::free(unspecified)).collect(), accepts, epoch: Instant::now(), seed: hasher.finish() | 1, out: Vec::new(), events: VecDeque::new() }
    }

    fn ms(&self, now: Instant) -> u32 {
        now.saturating_duration_since(self.epoch).as_millis() as u32
    }

    fn random(&mut self) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 16) as u32
    }

    pub fn connect(&mut self, address: SocketAddr, now: Instant) -> Option<usize> {
        let slot = self.peers.iter().position(|peer| peer.state == State::Free)?;
        let (ms, connect_id) = (self.ms(now), self.random());
        let peer = &mut self.peers[slot];
        peer.reset(State::Connecting, address, ms);
        peer.connect_id = connect_id;
        let connect = handshake(CONNECT, slot as u16, peer.incoming_session, peer.outgoing_session, MTU, WINDOW, THROTTLE, connect_id);
        peer.queue(SYSTEM, connect);
        self.flush(slot, ms);
        Some(slot)
    }

    pub fn connected(&self, slot: usize) -> bool {
        self.peers.get(slot).is_some_and(|peer| peer.state == State::Connected)
    }

    pub fn address(&self, slot: usize) -> Option<SocketAddr> {
        self.peers.get(slot).filter(|peer| peer.state != State::Free).map(|peer| peer.address)
    }

    /// the time there and back, smoothed.
    pub fn rtt(&self, slot: usize) -> Option<u32> {
        self.peers.get(slot).filter(|peer| peer.state == State::Connected).map(|peer| peer.rtt)
    }

    /// sends a packet reliably, in order, in fragments when it's past the
    /// MTU.
    pub fn send(&mut self, slot: usize, data: &[u8], now: Instant) {
        let ms = self.ms(now);
        let Some(peer) = self.peers.get_mut(slot).filter(|peer| peer.state == State::Connected) else { return };
        let room = peer.mtu - 4 - SIZES[SEND_FRAGMENT as usize];
        if data.len() <= room {
            let mut out = command(SEND_RELIABLE | FLAG_ACKNOWLEDGE, 0, SIZES[SEND_RELIABLE as usize]);
            out[4..6].copy_from_slice(&(data.len() as u16).to_be_bytes());
            out.extend_from_slice(data);
            peer.queue(0, out);
        } else {
            let count = data.len().div_ceil(room);
            let start = peer.sequence.wrapping_add(1);
            for (number, chunk) in data.chunks(room).enumerate() {
                let mut out = command(SEND_FRAGMENT | FLAG_ACKNOWLEDGE, 0, SIZES[SEND_FRAGMENT as usize]);
                out[4..6].copy_from_slice(&start.to_be_bytes());
                out[6..8].copy_from_slice(&(chunk.len() as u16).to_be_bytes());
                put32(&mut out, 8, count as u32);
                put32(&mut out, 12, number as u32);
                put32(&mut out, 16, data.len() as u32);
                put32(&mut out, 20, (number * room) as u32);
                out.extend_from_slice(chunk);
                peer.queue(0, out);
            }
        }
        self.flush(slot, ms);
    }

    /// leaves a peer, telling it.
    pub fn disconnect(&mut self, slot: usize, now: Instant) {
        let ms = self.ms(now);
        let Some(peer) = self.peers.get_mut(slot) else { return };
        match peer.state {
            State::Connected => {
                peer.waiting.clear();
                peer.queue(SYSTEM, command(DISCONNECT | FLAG_ACKNOWLEDGE, SYSTEM, SIZES[DISCONNECT as usize]));
                peer.state = State::Disconnecting;
                self.flush(slot, ms);
            }
            State::Connecting | State::Verifying => {
                let mut datagram = peer.header(ms);
                datagram.extend_from_slice(&command(DISCONNECT | FLAG_UNSEQUENCED, SYSTEM, SIZES[DISCONNECT as usize]));
                self.out.push((peer.address, datagram));
                peer.reset(State::Free, peer.address, ms);
            }
            State::Free | State::Disconnecting => {}
        }
    }

    /// the datagrams to send, and where.
    pub fn outgoing(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        std::mem::take(&mut self.out)
    }

    pub fn events(&mut self) -> VecDeque<Event> {
        std::mem::take(&mut self.events)
    }

    fn drop_peer(&mut self, slot: usize, ms: u32) {
        let peer = &mut self.peers[slot];
        let was = peer.state;
        peer.reset(State::Free, peer.address, ms);
        if was != State::Free {
            self.events.push_back(Event::Disconnected(slot));
        }
    }

    /// resends what went unanswered, pings a quiet peer, and drops one
    /// gone.
    pub fn service(&mut self, now: Instant) {
        let ms = self.ms(now);
        for slot in 0..self.peers.len() {
            let peer = &mut self.peers[slot];
            if peer.state == State::Free {
                continue;
            }
            let lost = peer.sent.iter().any(|sent| ms.wrapping_sub(sent.first) > TIMEOUT);
            if lost || ms.wrapping_sub(peer.heard) > TIMEOUT {
                log::debug!("enet: {} timed out", peer.address);
                self.drop_peer(slot, ms);
                continue;
            }
            if peer.state == State::Connected && peer.sent.is_empty() && peer.waiting.is_empty() && ms.wrapping_sub(peer.heard) >= PING_EVERY {
                peer.queue(SYSTEM, command(PING | FLAG_ACKNOWLEDGE, SYSTEM, SIZES[PING as usize]));
            }
            self.flush(slot, ms);
        }
    }

    /// sends the acknowledgements due, the commands due again and new ones
    /// while the window has room, packed into datagrams.
    fn flush(&mut self, slot: usize, ms: u32) {
        let peer = &mut self.peers[slot];
        let mut commands: Vec<Vec<u8>> = peer.acks.drain(..).map(|ack| ack.to_vec()).collect();
        for sent in &mut peer.sent {
            if ms.wrapping_sub(sent.sent) >= sent.timeout {
                sent.sent = ms;
                sent.timeout = (sent.timeout * 2).min(TIMEOUT);
                commands.push(sent.command.clone());
            }
        }
        let mut in_flight = peer.in_flight();
        while let Some(next) = peer.waiting.front() {
            if in_flight > 0 && in_flight + next.command.len() > IN_FLIGHT {
                break;
            }
            let mut next = peer.waiting.pop_front().unwrap();
            in_flight += next.command.len();
            (next.first, next.sent, next.timeout) = (ms, ms, peer.timeout());
            commands.push(next.command.clone());
            peer.sent.push(next);
        }
        let mut datagram = peer.header(ms);
        let mut count = 0;
        for command in commands {
            if count == MAX_COMMANDS || datagram.len() + command.len() > peer.mtu {
                self.out.push((peer.address, std::mem::replace(&mut datagram, peer.header(ms))));
                count = 0;
            }
            datagram.extend_from_slice(&command);
            count += 1;
        }
        if count > 0 {
            self.out.push((peer.address, datagram));
        }
    }

    /// a datagram that came in from an address.
    pub fn receive(&mut self, from: SocketAddr, data: &[u8], now: Instant) {
        let ms = self.ms(now);
        if data.len() < 2 {
            return;
        }
        let field = be16(data, 0);
        if field & COMPRESSED != 0 {
            return;
        }
        let (session, id) = (((field >> 12) & 3) as u8, field & NO_PEER);
        let sent_time = if field & SENT_TIME != 0 {
            if data.len() < 4 {
                return;
            }
            Some(be16(data, 2))
        } else {
            None
        };
        let mut slot = if id == NO_PEER {
            None
        } else {
            let peer = self.peers.get(id as usize).filter(|peer| peer.state != State::Free && peer.address == from);
            match peer {
                Some(peer) if peer.remote < NO_PEER && session != peer.incoming_session => return,
                Some(_) => Some(id as usize),
                None => return,
            }
        };
        let mut at = if sent_time.is_some() { 4 } else { 2 };
        let mut disconnected = false;
        while at + 4 <= data.len() {
            let (flags, kind) = (data[at] & 0xF0, data[at] & 0x0F);
            let size = SIZES.get(kind as usize).copied().unwrap_or(0);
            if size == 0 || at + size > data.len() {
                break;
            }
            let body = &data[at..at + size];
            let (channel, sequence) = (body[1], be16(body, 2));
            let length = match kind {
                SEND_RELIABLE => be16(body, 4) as usize,
                SEND_UNRELIABLE | SEND_UNSEQUENCED | SEND_FRAGMENT | SEND_UNRELIABLE_FRAGMENT => be16(body, 6) as usize,
                _ => 0,
            };
            if at + size + length > data.len() {
                break;
            }
            let payload = &data[at + size..at + size + length];
            at += size + length;
            if kind == CONNECT {
                if slot.is_none() {
                    slot = self.accept(from, body, ms);
                }
                continue;
            }
            let Some(index) = slot else { break };
            let state = self.peers[index].state;
            let data_ok = state == State::Connected;
            match kind {
                ACKNOWLEDGE => self.acknowledged(index, channel, be16(body, 4), be16(body, 6), ms),
                VERIFY_CONNECT => {
                    if state == State::Connecting && !self.verified(index, body) {
                        self.drop_peer(index, ms);
                        return;
                    }
                }
                DISCONNECT => disconnected = true,
                SEND_RELIABLE | SEND_FRAGMENT | SEND_UNRELIABLE | SEND_UNSEQUENCED if !data_ok => break,
                SEND_RELIABLE => self.reliable(index, sequence, payload.to_vec()),
                SEND_FRAGMENT => self.fragment(index, body, payload),
                SEND_UNRELIABLE | SEND_UNSEQUENCED => self.events.push_back(Event::Received(index, payload.to_vec())),
                _ => {}
            }
            let peer = &mut self.peers[index];
            let acks = matches!(peer.state, State::Connected | State::Connecting) || (disconnected && peer.state != State::Free);
            if let (true, Some(sent_time), true) = (flags & FLAG_ACKNOWLEDGE != 0, sent_time, acks) {
                let mut ack = [0u8; 8];
                (ack[0], ack[1]) = (ACKNOWLEDGE, channel);
                ack[2..4].copy_from_slice(&sequence.to_be_bytes());
                ack[4..6].copy_from_slice(&sequence.to_be_bytes());
                ack[6..8].copy_from_slice(&sent_time.to_be_bytes());
                peer.acks.push(ack);
            }
            if disconnected {
                break;
            }
        }
        let Some(index) = slot else { return };
        if self.peers[index].state == State::Free {
            return;
        }
        self.peers[index].heard = ms;
        self.flush(index, ms);
        if disconnected {
            self.drop_peer(index, ms);
        }
    }

    /// a connection asked for: a free slot, new sessions and the
    /// verification, as ENet answers one.
    fn accept(&mut self, from: SocketAddr, body: &[u8], ms: u32) -> Option<usize> {
        let connect_id = be32(body, 40);
        if !self.accepts || self.peers.iter().any(|peer| peer.state != State::Free && peer.address == from && peer.connect_id == connect_id) {
            return None;
        }
        if !(1..=255).contains(&be32(body, 16)) {
            return None;
        }
        let slot = self.peers.iter().position(|peer| peer.state == State::Free)?;
        let peer = &mut self.peers[slot];
        peer.reset(State::Verifying, from, ms);
        let next = |asked: u8, mine: u8| {
            let mut session = if asked == 0xFF { mine } else { asked }.wrapping_add(1) & 3;
            if session == mine {
                session = session.wrapping_add(1) & 3;
            }
            session
        };
        peer.outgoing_session = next(body[6], peer.outgoing_session);
        peer.incoming_session = next(body[7], peer.incoming_session);
        peer.remote = be16(body, 4) & NO_PEER;
        peer.connect_id = connect_id;
        peer.mtu = (be32(body, 8) as usize).clamp(576, 4096).min(MTU);
        peer.throttle = [be32(body, 28), be32(body, 32), be32(body, 36)];
        let window = be32(body, 12).clamp(4096, WINDOW);
        let verify = handshake(VERIFY_CONNECT, slot as u16, peer.outgoing_session, peer.incoming_session, peer.mtu, window, peer.throttle, connect_id);
        peer.queue(SYSTEM, verify);
        Some(slot)
    }

    /// the server's answer to a connect, false when it isn't to this one.
    fn verified(&mut self, slot: usize, body: &[u8]) -> bool {
        let peer = &mut self.peers[slot];
        if be32(body, 40) != peer.connect_id || [be32(body, 28), be32(body, 32), be32(body, 36)] != THROTTLE || !(1..=255).contains(&be32(body, 16)) {
            return false;
        }
        peer.remote = be16(body, 4) & NO_PEER;
        (peer.incoming_session, peer.outgoing_session) = (body[6], body[7]);
        peer.mtu = peer.mtu.min((be32(body, 8) as usize).clamp(576, 4096));
        peer.sent.retain(|sent| sent.command[0] & 0x0F != CONNECT);
        peer.state = State::Connected;
        self.events.push_back(Event::Connected(slot));
        true
    }

    fn acknowledged(&mut self, slot: usize, channel: u8, sequence: u16, sent_time: u16, ms: u32) {
        let peer = &mut self.peers[slot];
        let sample = (ms as u16).wrapping_sub(sent_time) as u32;
        if sample < 10_000 {
            let difference = sample.abs_diff(peer.rtt);
            peer.variance = (peer.variance * 3 + difference) / 4;
            peer.rtt = (peer.rtt * 7 + sample) / 8;
        }
        let Some(index) = peer.sent.iter().position(|sent| sent.channel == channel && sent.sequence == sequence) else { return };
        let kind = peer.sent.remove(index).command[0] & 0x0F;
        match (peer.state, kind) {
            (State::Verifying, VERIFY_CONNECT) => {
                peer.state = State::Connected;
                self.events.push_back(Event::Connected(slot));
            }
            (State::Disconnecting, DISCONNECT) => self.drop_peer(slot, ms),
            _ => {}
        }
    }

    /// whether a sequence is one not delivered yet, within reach.
    fn ahead(peer: &Peer, sequence: u16) -> bool {
        let distance = sequence.wrapping_sub(peer.delivered);
        distance != 0 && distance <= AHEAD
    }

    fn reliable(&mut self, slot: usize, sequence: u16, data: Vec<u8>) {
        let peer = &mut self.peers[slot];
        if Self::ahead(peer, sequence) {
            peer.incoming.entry(sequence).or_insert(Incoming { count: 1, left: 0, got: Vec::new(), data });
            self.dispatch(slot);
        }
    }

    fn fragment(&mut self, slot: usize, body: &[u8], payload: &[u8]) {
        let peer = &mut self.peers[slot];
        let (start, count, number, total, offset) = (be16(body, 4), be32(body, 8), be32(body, 12), be32(body, 16) as usize, be32(body, 20) as usize);
        let valid = count >= 1 && number < count && total <= MAX_PACKET && total >= count as usize && offset < total && payload.len() <= total - offset;
        if !valid || !Self::ahead(peer, start) {
            return;
        }
        let incoming = peer.incoming.entry(start).or_insert_with(|| Incoming { count, left: count, got: vec![false; count as usize], data: vec![0; total] });
        if incoming.count != count || incoming.data.len() != total || incoming.got[number as usize] {
            return;
        }
        incoming.got[number as usize] = true;
        incoming.left -= 1;
        incoming.data[offset..offset + payload.len()].copy_from_slice(payload);
        self.dispatch(slot);
    }

    /// hands on the packets that are whole and next in order.
    fn dispatch(&mut self, slot: usize) {
        let peer = &mut self.peers[slot];
        loop {
            let next = peer.delivered.wrapping_add(1);
            if !peer.incoming.get(&next).is_some_and(|incoming| incoming.left == 0) {
                break;
            }
            let incoming = peer.incoming.remove(&next).unwrap();
            peer.delivered = next.wrapping_add((incoming.count - 1) as u16);
            self.events.push_back(Event::Received(slot, incoming.data));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn address(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    /// carries what each host sends to the other, dropping the datagrams
    /// `lose` picks.
    fn carry(a: &mut Host, b: &mut Host, now: Instant, lose: &mut dyn FnMut(&[u8]) -> bool) {
        for _ in 0..8 {
            let (from_a, from_b) = (a.outgoing(), b.outgoing());
            if from_a.is_empty() && from_b.is_empty() {
                break;
            }
            for (_, datagram) in from_a {
                if !lose(&datagram) {
                    b.receive(address(1), &datagram, now);
                }
            }
            for (_, datagram) in from_b {
                if !lose(&datagram) {
                    a.receive(address(2), &datagram, now);
                }
            }
        }
    }

    #[test]
    fn connects_sends_in_order_and_disconnects() {
        let (mut client, mut server) = (Host::new(1, false), Host::new(4, true));
        let mut now = Instant::now();
        let slot = client.connect(address(2), now).unwrap();
        carry(&mut client, &mut server, now, &mut |_| false);
        assert_eq!(client.events(), [Event::Connected(slot)]);
        assert_eq!(server.events(), [Event::Connected(0)]);
        let big: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        client.send(slot, b"hello", now);
        client.send(slot, &big, now);
        server.send(0, b"back", now);
        // every other datagram lost the first time round
        let mut count = 0;
        carry(&mut client, &mut server, now, &mut |_| {
            count += 1;
            count % 2 == 0
        });
        for _ in 0..20 {
            now += Duration::from_millis(250);
            client.service(now);
            server.service(now);
            carry(&mut client, &mut server, now, &mut |_| false);
        }
        assert_eq!(server.events(), [Event::Received(0, b"hello".to_vec()), Event::Received(0, big)]);
        assert_eq!(client.events(), [Event::Received(slot, b"back".to_vec())]);
        assert!(client.peers[slot].sent.is_empty() && server.peers[0].sent.is_empty());
        client.disconnect(slot, now);
        carry(&mut client, &mut server, now, &mut |_| false);
        assert_eq!(server.events(), [Event::Disconnected(0)]);
        assert_eq!(client.events(), [Event::Disconnected(slot)]);
        // the next connection on the slot is a new session
        let slot = client.connect(address(2), now).unwrap();
        carry(&mut client, &mut server, now, &mut |_| false);
        assert!(client.connected(slot) && server.connected(0));
        assert_ne!(server.peers[0].incoming_session, 0);
    }

    #[test]
    fn a_silent_peer_times_out() {
        let (mut client, mut server) = (Host::new(1, false), Host::new(1, true));
        let mut now = Instant::now();
        let slot = client.connect(address(2), now).unwrap();
        carry(&mut client, &mut server, now, &mut |_| false);
        client.events();
        // pings keep a quiet connection up
        for _ in 0..40 {
            now += Duration::from_millis(500);
            client.service(now);
            server.service(now);
            carry(&mut client, &mut server, now, &mut |_| false);
        }
        assert!(client.connected(slot));
        for _ in 0..40 {
            now += Duration::from_millis(500);
            client.service(now);
            client.outgoing();
        }
        assert_eq!(client.events(), [Event::Disconnected(slot)]);
    }
}
