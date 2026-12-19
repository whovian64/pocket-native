//! soc:U, the console's BSD sockets, on the host's own. Every host socket
//! is non-blocking; a title's blocking call sleeps its thread, and [tick]
//! tries the call again until it's done or its time is up.

use std::collections::BTreeMap;

use crate::kernel::ipc::{CommandBuffer, Descriptor, Header};
use crate::kernel::thread::{nanos_to_ticks, ThreadId, ThreadStatus};
use zakuro_common::VAddr;
use crate::System;

/// the console's errno values, in order from 1.
const ERRNOS: [i32; 76] = [
    libc::E2BIG, libc::EACCES, libc::EADDRINUSE, libc::EADDRNOTAVAIL, libc::EAFNOSUPPORT, libc::EAGAIN, libc::EALREADY, libc::EBADF,
    libc::EBADMSG, libc::EBUSY, libc::ECANCELED, libc::ECHILD, libc::ECONNABORTED, libc::ECONNREFUSED, libc::ECONNRESET, libc::EDEADLK,
    libc::EDESTADDRREQ, libc::EDOM, libc::EDQUOT, libc::EEXIST, libc::EFAULT, libc::EFBIG, libc::EHOSTUNREACH, libc::EIDRM, libc::EILSEQ,
    libc::EINPROGRESS, libc::EINTR, libc::EINVAL, libc::EIO, libc::EISCONN, libc::EISDIR, libc::ELOOP, libc::EMFILE, libc::EMLINK,
    libc::EMSGSIZE, libc::EMULTIHOP, libc::ENAMETOOLONG, libc::ENETDOWN, libc::ENETRESET, libc::ENETUNREACH, libc::ENFILE, libc::ENOBUFS,
    libc::ENODATA, libc::ENODEV, libc::ENOENT, libc::ENOEXEC, libc::ENOLCK, libc::ENOLINK, libc::ENOMEM, libc::ENOMSG, libc::ENOPROTOOPT,
    libc::ENOSPC, libc::ENOSR, libc::ENOSTR, libc::ENOSYS, libc::ENOTCONN, libc::ENOTDIR, libc::ENOTEMPTY, libc::ENOTSOCK, libc::ENOTSUP,
    libc::ENOTTY, libc::ENXIO, libc::EOPNOTSUPP, libc::EOVERFLOW, libc::EPERM, libc::EPIPE, libc::EPROTO, libc::EPROTONOSUPPORT,
    libc::EPROTOTYPE, libc::ERANGE, libc::EROFS, libc::ESPIPE, libc::ESRCH, libc::ESTALE, libc::ETIME, libc::ETIMEDOUT,
];

const EAGAIN: i32 = 6;
const EBADF: i32 = 8;
const EINPROGRESS: i32 = 26;
const EINVAL: i32 = 28;
const EAFNOSUPPORT: i32 = 5;
const EPROTONOSUPPORT: i32 = 68;
const ETIMEDOUT: i32 = 76;

const AF_INET: u8 = 2;
const SOCKADDR_SIZE: usize = 8;
const ADDRINFO_SIZE: usize = 0x130;
const HOSTS: usize = 24;
const HOSTENT_SIZE: usize = 8 + 256 + HOSTS * 256 + HOSTS * 16;
const O_NONBLOCK: u32 = 4;
const MSG_DONTWAIT: u32 = 4;

/// how long a blocking call with no time of its own waits, near enough
/// forever, and one connecting, about what the host gives up after.
const FOREVER: u64 = nanos_to_ticks(3_600_000_000_000);
const CONNECTING: u64 = nanos_to_ticks(30_000_000_000);

/// the console's error for one host call, negative as soc:U answers it.
fn errno(error: i32) -> i32 {
    -ERRNOS.iter().position(|&known| known == error).map_or(EINVAL, |index| index as i32 + 1)
}

fn last_error() -> i32 {
    errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EINVAL))
}

struct Socket {
    fd: i32,
    blocking: bool,
}

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

/// a title's thread asleep in a blocking call: the request to try again.
struct Waiting {
    thread: ThreadId,
    request: Vec<u32>,
    until: u64,
}

#[derive(Default)]
pub struct SocState {
    sockets: BTreeMap<u32, Socket>,
    waiting: Vec<Waiting>,
}

impl SocState {
    /// the lowest number free, as the console hands them out.
    fn add(&mut self, fd: i32) -> u32 {
        let number = (0..).find(|number| !self.sockets.contains_key(number)).unwrap();
        self.sockets.insert(number, Socket { fd, blocking: true });
        number
    }

    fn fd(&self, number: u32) -> Option<i32> {
        self.sockets.get(&number).map(|socket| socket.fd)
    }

    pub(crate) fn take_host(&mut self, before: &mut SocState) {
        self.sockets = std::mem::take(&mut before.sockets);
    }
}

/// what a call did: answered, or a blocking one not done before this tick.
enum Done {
    Now,
    Until(u64),
}

fn sockaddr(bytes: &[u8]) -> Option<libc::sockaddr_in> {
    if bytes.len() < SOCKADDR_SIZE || bytes[1] != AF_INET {
        return None;
    }
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    address.sin_family = libc::AF_INET as libc::sa_family_t;
    address.sin_port = u16::from_ne_bytes([bytes[2], bytes[3]]);
    address.sin_addr.s_addr = u32::from_ne_bytes(bytes[4..8].try_into().unwrap());
    Some(address)
}

fn console_sockaddr(address: &libc::sockaddr_in) -> [u8; SOCKADDR_SIZE] {
    let port = address.sin_port.to_ne_bytes();
    let ip = address.sin_addr.s_addr.to_ne_bytes();
    [SOCKADDR_SIZE as u8, AF_INET, port[0], port[1], ip[0], ip[1], ip[2], ip[3]]
}

fn empty_sockaddr() -> (libc::sockaddr_in, libc::socklen_t) {
    (unsafe { std::mem::zeroed() }, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t)
}

/// the console's send and receive flags as the host's.
fn flags(flags: u32) -> i32 {
    let mut host = libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT;
    if flags & 1 != 0 {
        host |= libc::MSG_OOB;
    }
    if flags & 2 != 0 {
        host |= libc::MSG_PEEK;
    }
    host
}

/// the console's socket option as the host's level and name, if it has one.
fn option(level: u32, name: u32) -> Option<(i32, i32)> {
    Some(match (level, name) {
        (0xFFFF, 0x0004) => (libc::SOL_SOCKET, libc::SO_REUSEADDR),
        (0xFFFF, 0x0008) => (libc::SOL_SOCKET, libc::SO_KEEPALIVE),
        (0xFFFF, 0x0010) => (libc::SOL_SOCKET, libc::SO_DONTROUTE),
        (0xFFFF, 0x0020) => (libc::SOL_SOCKET, libc::SO_BROADCAST),
        (0xFFFF, 0x0080) => (libc::SOL_SOCKET, libc::SO_LINGER),
        (0xFFFF, 0x0100) => (libc::SOL_SOCKET, libc::SO_OOBINLINE),
        (0xFFFF, 0x1001) => (libc::SOL_SOCKET, libc::SO_SNDBUF),
        (0xFFFF, 0x1002) => (libc::SOL_SOCKET, libc::SO_RCVBUF),
        (0xFFFF, 0x1003) => (libc::SOL_SOCKET, libc::SO_SNDLOWAT),
        (0xFFFF, 0x1004) => (libc::SOL_SOCKET, libc::SO_RCVLOWAT),
        (0xFFFF, 0x1008) => (libc::SOL_SOCKET, libc::SO_TYPE),
        (0xFFFF, 0x1009) => (libc::SOL_SOCKET, libc::SO_ERROR),
        (6, 0x2001) => (libc::IPPROTO_TCP, libc::TCP_NODELAY),
        _ => return None,
    })
}

/// the console's poll events as the host's, and back.
fn poll_events(events: u32) -> i16 {
    let mut host = 0;
    if events & 0x01 != 0 {
        host |= libc::POLLIN;
    }
    if events & 0x04 != 0 {
        host |= libc::POLLPRI;
    }
    if events & 0x18 != 0 {
        host |= libc::POLLOUT;
    }
    host
}

fn console_events(host: i16, asked: u32) -> u32 {
    let mut events = 0;
    if host & libc::POLLIN != 0 {
        events |= 0x01;
    }
    if host & libc::POLLPRI != 0 {
        events |= 0x04;
    }
    if host & libc::POLLOUT != 0 {
        events |= if asked & 0x08 == 0 && asked & 0x10 != 0 { 0x10 } else { 0x08 };
    }
    if host & libc::POLLERR != 0 {
        events |= 0x20;
    }
    if host & libc::POLLHUP != 0 {
        events |= 0x40;
    }
    if host & libc::POLLNVAL != 0 {
        events |= 0x80;
    }
    events
}

/// whether a host socket can go on with events, now.
fn ready(fd: i32, events: i16) -> bool {
    let mut poll = libc::pollfd { fd, events, revents: 0 };
    unsafe { libc::poll(&mut poll, 1, 0) > 0 }
}

/// the host's addresses for a name, IPv4 only, as the console has.
fn lookup(name: &str, service: Option<&str>, kind: i32) -> Result<Vec<(libc::sockaddr_in, i32, i32)>, i32> {
    let name = std::ffi::CString::new(name).map_err(|_| -305)?;
    let service = service.map(std::ffi::CString::new).transpose().map_err(|_| -305)?;
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = libc::AF_INET;
    hints.ai_socktype = kind;
    let mut found = std::ptr::null_mut();
    let result = unsafe { libc::getaddrinfo(name.as_ptr(), service.as_ref().map_or(std::ptr::null(), |service| service.as_ptr()), &hints, &mut found) };
    if result != 0 {
        return Err(match result {
            libc::EAI_AGAIN => -302,
            libc::EAI_FAMILY => -303,
            libc::EAI_MEMORY => -304,
            libc::EAI_SOCKTYPE => -307,
            libc::EAI_SYSTEM => last_error(),
            _ => -305,
        });
    }
    let mut addresses = Vec::new();
    let mut next = found;
    while let Some(info) = unsafe { next.as_ref() } {
        if info.ai_family == libc::AF_INET && !info.ai_addr.is_null() {
            addresses.push((unsafe { *(info.ai_addr as *const libc::sockaddr_in) }, info.ai_socktype, info.ai_protocol));
        }
        next = info.ai_next;
    }
    unsafe { libc::freeaddrinfo(found) };
    Ok(addresses)
}

fn read_text(system: &mut System, address: VAddr, length: u32) -> String {
    let mut bytes = vec![0u8; length.min(0x1000) as usize];
    system.memory.read_bytes(address, &mut bytes);
    let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// writes data to the receiving thread's static buffer id, as much as fits,
/// and gives its descriptor and address.
fn to_static(system: &mut System, buffer: &CommandBuffer, tls: VAddr, id: u32, data: &[u8]) -> [u32; 2] {
    let (address, capacity) = buffer.static_buffer(&mut system.memory, tls, id);
    let size = data.len().min(capacity as usize);
    system.memory.write_bytes(address, &data[..size]);
    [Descriptor::static_buffer(size as u32, id), address]
}

fn reply(system: &mut System, buffer: &CommandBuffer, command: u16, normal: &[u32], translate: &[u32]) {
    buffer.set(&mut system.memory, 0, Header::new(command, normal.len() as u32 + 1, translate.len() as u32).0);
    buffer.set(&mut system.memory, 1, 0);
    for (index, &word) in normal.iter().chain(translate).enumerate() {
        buffer.set(&mut system.memory, index as u32 + 2, word);
    }
}

pub fn handle(system: &mut System, buffer: &CommandBuffer, header: Header) -> bool {
    if !system.services.ac.internet {
        return false;
    }
    let Some(thread) = system.kernel.current().map(|thread| (thread.id, thread.tls)) else { return true };
    let request: Vec<u32> = (0..16).map(|index| buffer.get(&mut system.memory, index)).collect();
    match request_once(system, thread.1, header, false) {
        Some(Done::Until(until)) => {
            let now = system.cpu.cycles;
            system.services.soc.waiting.push(Waiting { thread: thread.0, request, until });
            system.kernel.sleep_current(until.saturating_sub(now), now);
        }
        Some(Done::Now) => {}
        None => return false,
    }
    true
}

/// the waiting threads' calls again, each answered and woken once done.
pub fn tick(system: &mut System) {
    if system.services.soc.waiting.is_empty() {
        return;
    }
    let now = system.cpu.cycles;
    let waiting = std::mem::take(&mut system.services.soc.waiting);
    for wait in waiting {
        let thread = system.kernel.thread(wait.thread);
        if thread.status != ThreadStatus::Sleeping || thread.wakeup_at != Some(wait.until) || now >= wait.until {
            continue;
        }
        let tls = thread.tls;
        let buffer = CommandBuffer::new(tls);
        for (index, &word) in wait.request.iter().enumerate() {
            buffer.set(&mut system.memory, index as u32, word);
        }
        match request_once(system, tls, Header(wait.request[0]), true) {
            Some(Done::Until(_)) => system.services.soc.waiting.push(wait),
            _ => system.kernel.wake_early(wait.thread, now),
        }
    }
}

/// one try at a request, again when it blocked before; for one that blocks,
/// the answer it has if its time runs out is already written.
fn request_once(system: &mut System, tls: VAddr, header: Header, again: bool) -> Option<Done> {
    let buffer = CommandBuffer::new(tls);
    let command = header.command_id();
    let w: Vec<u32> = (0..16).map(|index| buffer.get(&mut system.memory, index)).collect();
    let now = system.cpu.cycles;
    match command {
        // InitializeSockets / CloseSockets / AddGlobalSocket
        0x0001 | 0x0021 | 0x0023 => buffer.reply(&mut system.memory, command, &[]),
        // ShutdownSockets
        0x0019 => {
            system.services.soc.sockets.clear();
            buffer.reply(&mut system.memory, command, &[]);
        }
        // Socket(domain, type, protocol)
        0x0002 => {
            let (domain, kind, protocol) = (w[1], w[2], w[3]);
            let ret = match (domain, kind, protocol) {
                (2, 1, 0 | 6) | (2, 2, 0 | 17) => {
                    let fd = unsafe { libc::socket(libc::AF_INET, kind as i32 | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
                    if fd < 0 { last_error() } else { system.services.soc.add(fd) as i32 }
                }
                (2, _, _) => -EPROTONOSUPPORT,
                _ => -EAFNOSUPPORT,
            };
            log::debug!("soc:U: socket({domain}, {kind}, {protocol}) = {ret}");
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // Listen(socket, backlog)
        0x0003 => {
            let ret = match system.services.soc.fd(w[1]) {
                Some(fd) if unsafe { libc::listen(fd, w[2] as i32) } == 0 => 0,
                Some(_) => last_error(),
                None => -EBADF,
            };
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // Accept(socket, address size), the address to static buffer 0
        0x0004 => {
            let (number, size) = (w[1], w[2] as usize);
            let Some(socket) = system.services.soc.sockets.get(&number) else {
                let address = to_static(system, &buffer, tls, 0, &[]);
                reply(system, &buffer, command, &[-EBADF as u32], &address);
                return Some(Done::Now);
            };
            let (fd, blocking) = (socket.fd, socket.blocking);
            let (mut from, mut length) = empty_sockaddr();
            let accepted = unsafe { libc::accept4(fd, &mut from as *mut _ as *mut libc::sockaddr, &mut length, libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC) };
            let (ret, data) = if accepted >= 0 { (system.services.soc.add(accepted) as i32, console_sockaddr(&from).to_vec()) } else { (last_error(), Vec::new()) };
            let address = to_static(system, &buffer, tls, 0, &data[..data.len().min(size)]);
            if ret == -EAGAIN && blocking {
                reply(system, &buffer, command, &[-ETIMEDOUT as u32], &address);
                return Some(Done::Until(now + FOREVER));
            }
            reply(system, &buffer, command, &[ret as u32], &address);
        }
        // Bind(socket, size, address) / Connect(socket, size, address)
        0x0005 | 0x0006 => {
            let (number, size, at) = (w[1], w[2], w[6]);
            let mut bytes = vec![0u8; (size as usize).min(0x1C)];
            system.memory.read_bytes(at, &mut bytes);
            let Some(socket) = system.services.soc.sockets.get(&number) else {
                buffer.reply(&mut system.memory, command, &[-EBADF as u32]);
                return Some(Done::Now);
            };
            let (fd, blocking) = (socket.fd, socket.blocking);
            let Some(address) = sockaddr(&bytes) else {
                buffer.reply(&mut system.memory, command, &[-EAFNOSUPPORT as u32]);
                return Some(Done::Now);
            };
            let pointer = &address as *const _ as *const libc::sockaddr;
            let length = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let ret = if command == 0x0005 {
                if unsafe { libc::bind(fd, pointer, length) } == 0 { 0 } else { last_error() }
            } else if again {
                // connected once the socket can be written, to what SO_ERROR says
                if !ready(fd, libc::POLLOUT) {
                    -EINPROGRESS
                } else {
                    let mut error = 0i32;
                    let mut length = std::mem::size_of::<i32>() as libc::socklen_t;
                    unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_ERROR, &mut error as *mut _ as *mut libc::c_void, &mut length) };
                    if error == 0 { 0 } else { errno(error) }
                }
            } else if unsafe { libc::connect(fd, pointer, length) } == 0 {
                0
            } else {
                last_error()
            };
            log::debug!("soc:U: {} {number} {:?} = {ret}", if command == 0x0005 { "bind" } else { "connect" }, std::net::SocketAddrV4::new(u32::from_be(address.sin_addr.s_addr).into(), u16::from_be(address.sin_port)));
            if command == 0x0006 && ret == -EINPROGRESS && blocking {
                buffer.reply(&mut system.memory, command, &[-ETIMEDOUT as u32]);
                return Some(Done::Until(now + CONNECTING));
            }
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // RecvFromOther(socket, size, flags, address size, buffer) /
        // RecvFrom(socket, size, flags, address size), data to static
        // buffer 0 and the address to 1
        0x0007 | 0x0008 => {
            let (number, size, flag, address_size) = (w[1], w[2] as usize, w[3], w[4] as usize);
            let mapped = (w[7], w[8]);
            let socket = system.services.soc.sockets.get(&number).map(|socket| (socket.fd, socket.blocking));
            let mut data = vec![0u8; size.min(0x10_0000)];
            let (mut from, mut length) = empty_sockaddr();
            let ret = match socket {
                Some((fd, _)) => {
                    let got = unsafe { libc::recvfrom(fd, data.as_mut_ptr() as *mut libc::c_void, data.len(), flags(flag), &mut from as *mut _ as *mut libc::sockaddr, &mut length) };
                    if got < 0 { last_error() } else { got as i32 }
                }
                None => -EBADF,
            };
            let got = ret.max(0) as usize;
            let from = if ret >= 0 && from.sin_family == libc::AF_INET as libc::sa_family_t { console_sockaddr(&from).to_vec() } else { Vec::new() };
            let from = &from[..from.len().min(address_size)];
            let blocks = ret == -EAGAIN && socket.is_some_and(|(_, blocking)| blocking) && flag & MSG_DONTWAIT == 0;
            let ret = if blocks { -ETIMEDOUT } else { ret };
            if command == 0x0007 {
                system.memory.write_bytes(mapped.1, &data[..got]);
                let address = to_static(system, &buffer, tls, 0, from);
                reply(system, &buffer, command, &[ret as u32], &[address[0], address[1], mapped.0, mapped.1]);
            } else {
                let received = to_static(system, &buffer, tls, 0, &data[..got]);
                let address = to_static(system, &buffer, tls, 1, from);
                reply(system, &buffer, command, &[ret as u32, got as u32], &[received[0], received[1], address[0], address[1]]);
            }
            if blocks {
                return Some(Done::Until(now + FOREVER));
            }
        }
        // SendToOther(socket, size, flags, address size, address, buffer) /
        // SendTo(socket, size, flags, address size, data, address)
        0x0009 | 0x000A => {
            let (number, size, flag, address_size) = (w[1], w[2] as usize, w[3], w[4] as usize);
            let (data_at, address_at) = if command == 0x0009 { (w[10], w[8]) } else { (w[8], w[10]) };
            let mapped = (w[9], w[10]);
            let mut data = vec![0u8; size.min(0x10_0000)];
            system.memory.read_bytes(data_at, &mut data);
            let mut bytes = vec![0u8; address_size.min(0x1C)];
            system.memory.read_bytes(address_at, &mut bytes);
            let socket = system.services.soc.sockets.get(&number).map(|socket| (socket.fd, socket.blocking));
            let ret = match (socket, address_size) {
                (None, _) => -EBADF,
                (Some((fd, _)), 0) => {
                    let sent = unsafe { libc::send(fd, data.as_ptr() as *const libc::c_void, data.len(), flags(flag)) };
                    if sent < 0 { last_error() } else { sent as i32 }
                }
                (Some((fd, _)), _) => match sockaddr(&bytes) {
                    Some(to) => {
                        let sent = unsafe { libc::sendto(fd, data.as_ptr() as *const libc::c_void, data.len(), flags(flag), &to as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) };
                        if sent < 0 { last_error() } else { sent as i32 }
                    }
                    None => -EAFNOSUPPORT,
                },
            };
            let blocks = ret == -EAGAIN && socket.is_some_and(|(_, blocking)| blocking) && flag & MSG_DONTWAIT == 0;
            let ret = if blocks { -ETIMEDOUT } else { ret };
            if command == 0x0009 {
                reply(system, &buffer, command, &[ret as u32], &[mapped.0, mapped.1]);
            } else {
                buffer.reply(&mut system.memory, command, &[ret as u32]);
            }
            if blocks {
                return Some(Done::Until(now + FOREVER));
            }
        }
        // Close(socket)
        0x000B => {
            let ret = if system.services.soc.sockets.remove(&w[1]).is_some() { 0 } else { -EBADF };
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // Shutdown(socket, how)
        0x000C => {
            let how = match w[2] {
                0 => libc::SHUT_RD,
                1 => libc::SHUT_WR,
                _ => libc::SHUT_RDWR,
            };
            let ret = match system.services.soc.fd(w[1]) {
                Some(fd) if unsafe { libc::shutdown(fd, how) } == 0 => 0,
                Some(_) => last_error(),
                None => -EBADF,
            };
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // GetHostByName(name size, out size, name)
        0x000D => {
            let name = read_text(system, w[4], w[1]);
            let (ret, data) = match lookup(&name, None, 0) {
                Ok(addresses) if !addresses.is_empty() => {
                    let mut data = vec![0u8; HOSTENT_SIZE];
                    let count = addresses.len().min(HOSTS);
                    data[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
                    data[2..4].copy_from_slice(&4u16.to_le_bytes());
                    data[4..6].copy_from_slice(&(count as u16).to_le_bytes());
                    let length = name.len().min(255);
                    data[8..8 + length].copy_from_slice(&name.as_bytes()[..length]);
                    let first = 8 + 256 + HOSTS * 256;
                    for (index, (address, _, _)) in addresses.iter().take(count).enumerate() {
                        data[first + index * 16..first + index * 16 + 4].copy_from_slice(&address.sin_addr.s_addr.to_ne_bytes());
                    }
                    (0, data)
                }
                Ok(_) => (-305, Vec::new()),
                Err(error) => (error, Vec::new()),
            };
            log::debug!("soc:U: gethostbyname({name}) = {ret}");
            let out = to_static(system, &buffer, tls, 0, &data);
            reply(system, &buffer, command, &[ret as u32], &out);
        }
        // GetAddrInfo(node size, service size, hints size, out size, node,
        // service, hints): the count, and as many as fit to static buffer 0
        0x000F => {
            let (node_size, service_size, hints_size, out_size) = (w[1], w[2], w[3], w[4] as usize);
            let node = read_text(system, w[6], node_size);
            let service = (service_size > 0).then(|| read_text(system, w[8], service_size));
            let mut hints = [0u8; 16];
            if hints_size >= 16 {
                system.memory.read_bytes(w[10], &mut hints);
            }
            let kind = match u32::from_le_bytes(hints[8..12].try_into().unwrap()) {
                1 => libc::SOCK_STREAM,
                2 => libc::SOCK_DGRAM,
                _ => 0,
            };
            let (ret, count, data) = match lookup(&node, service.as_deref(), kind) {
                Ok(addresses) => {
                    let mut data = Vec::new();
                    for (address, kind, protocol) in &addresses {
                        let mut info = vec![0u8; ADDRINFO_SIZE];
                        info[4..8].copy_from_slice(&(AF_INET as u32).to_le_bytes());
                        info[8..12].copy_from_slice(&(*kind as u32).to_le_bytes());
                        info[12..16].copy_from_slice(&(*protocol as u32).to_le_bytes());
                        info[16..20].copy_from_slice(&(SOCKADDR_SIZE as u32).to_le_bytes());
                        info[20 + 256..20 + 256 + SOCKADDR_SIZE].copy_from_slice(&console_sockaddr(address));
                        data.extend(info);
                    }
                    data.truncate(out_size / ADDRINFO_SIZE * ADDRINFO_SIZE);
                    (0, addresses.len() as u32, data)
                }
                Err(error) => (error, 0, Vec::new()),
            };
            log::debug!("soc:U: getaddrinfo({node}, {service:?}) = {ret}, {count}");
            let out = to_static(system, &buffer, tls, 0, &data);
            reply(system, &buffer, command, &[ret as u32, count], &out);
        }
        // GetSockOpt(socket, level, name, size)
        0x0011 => {
            let (number, level, name, size) = (w[1], w[2], w[3], w[4] as usize);
            let mut value = vec![0u8; size.min(0x100)];
            let mut length = value.len() as libc::socklen_t;
            let ret = match (system.services.soc.fd(number), option(level, name)) {
                (None, _) => -EBADF,
                (Some(fd), Some((level, name))) => {
                    if unsafe { libc::getsockopt(fd, level, name, value.as_mut_ptr() as *mut libc::c_void, &mut length) } == 0 {
                        if name == libc::SO_ERROR && length >= 4 {
                            let error = i32::from_le_bytes(value[..4].try_into().unwrap());
                            value[..4].copy_from_slice(&(if error == 0 { 0 } else { -errno(error) }).to_le_bytes());
                        }
                        0
                    } else {
                        last_error()
                    }
                }
                (Some(_), None) => {
                    log::debug!("soc:U: getsockopt level {level:X} name {name:X}, zeros");
                    0
                }
            };
            value.truncate(length as usize);
            let out = to_static(system, &buffer, tls, 0, &value);
            reply(system, &buffer, command, &[ret as u32, value.len() as u32], &out);
        }
        // SetSockOpt(socket, level, name, size, value)
        0x0012 => {
            let (number, level, name, size) = (w[1], w[2], w[3], w[4] as usize);
            let mut value = vec![0u8; size.min(0x100)];
            system.memory.read_bytes(w[8], &mut value);
            let ret = match (system.services.soc.fd(number), option(level, name)) {
                (None, _) => -EBADF,
                (Some(fd), Some((level, name))) => {
                    if unsafe { libc::setsockopt(fd, level, name, value.as_ptr() as *const libc::c_void, value.len() as libc::socklen_t) } == 0 { 0 } else { last_error() }
                }
                (Some(_), None) => {
                    log::debug!("soc:U: setsockopt level {level:X} name {name:X}, ignored");
                    0
                }
            };
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // Fcntl(socket, command, value): only O_NONBLOCK, which is the title's
        0x0013 => {
            let (number, what, value) = (w[1], w[2], w[3]);
            let ret = match (system.services.soc.sockets.get_mut(&number), what) {
                (None, _) => -EBADF,
                (Some(socket), 3) => if socket.blocking { 0 } else { O_NONBLOCK as i32 },
                (Some(socket), 4) => {
                    socket.blocking = value & O_NONBLOCK == 0;
                    0
                }
                (Some(_), _) => -EINVAL,
            };
            buffer.reply(&mut system.memory, command, &[ret as u32]);
        }
        // Poll(count, timeout ms, fds): fd, events, revents in each
        0x0014 => {
            let (count, timeout) = (w[1] as usize, w[2] as i32);
            let mut fds = vec![0u8; count.min(0x100) * 12];
            system.memory.read_bytes(w[6], &mut fds);
            let word = |fds: &[u8], at: usize| u32::from_le_bytes(fds[at..at + 4].try_into().unwrap());
            let mut polls: Vec<libc::pollfd> = fds
                .chunks(12)
                .map(|fd| libc::pollfd { fd: system.services.soc.fd(word(fd, 0)).unwrap_or(-1), events: poll_events(word(fd, 4)), revents: 0 })
                .collect();
            let ret = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, 0) };
            let mut ret = if ret < 0 { last_error() } else { ret };
            for (index, poll) in polls.iter().enumerate() {
                let at = index * 12;
                let revents = if poll.fd < 0 { 0x80 } else { console_events(poll.revents, word(&fds, at + 4)) };
                fds[at + 8..at + 12].copy_from_slice(&revents.to_le_bytes());
            }
            let invalid = polls.iter().filter(|poll| poll.fd < 0).count() as i32;
            if ret >= 0 {
                ret += invalid;
            }
            let out = to_static(system, &buffer, tls, 0, &fds);
            reply(system, &buffer, command, &[ret as u32], &out);
            if ret == 0 && timeout != 0 {
                let until = if timeout < 0 { now + FOREVER } else { now + nanos_to_ticks(timeout as u64 * 1_000_000) };
                return Some(Done::Until(until));
            }
        }
        // SockAtMark(socket)
        0x0015 => buffer.reply(&mut system.memory, command, &[0]),
        // GetHostId, this device's address
        0x0016 => {
            let address = crate::room::local_address().and_then(|address| match address {
                std::net::IpAddr::V4(address) => Some(u32::from_ne_bytes(address.octets())),
                _ => None,
            });
            buffer.reply(&mut system.memory, command, &[address.unwrap_or(u32::from_ne_bytes([127, 0, 0, 1]))]);
        }
        // GetSockName(socket, size) / GetPeerName(socket, size)
        0x0017 | 0x0018 => {
            let (number, size) = (w[1], w[2] as usize);
            let (mut address, mut length) = empty_sockaddr();
            let ret = match system.services.soc.fd(number) {
                Some(fd) => {
                    let pointer = &mut address as *mut _ as *mut libc::sockaddr;
                    let done = if command == 0x0017 { unsafe { libc::getsockname(fd, pointer, &mut length) } } else { unsafe { libc::getpeername(fd, pointer, &mut length) } };
                    if done == 0 { 0 } else { last_error() }
                }
                None => -EBADF,
            };
            let data = if ret == 0 { console_sockaddr(&address).to_vec() } else { Vec::new() };
            let out = to_static(system, &buffer, tls, 0, &data[..data.len().min(size)]);
            reply(system, &buffer, command, &[ret as u32], &out);
        }
        _ => return None,
    }
    Some(Done::Now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::tests::system_with_thread;
    use crate::services::{handle_request, Target};

    fn call(system: &mut System, buffer: &CommandBuffer, words: &[u32]) -> Vec<u32> {
        for (index, &word) in words.iter().enumerate() {
            buffer.set(&mut system.memory, index as u32, word);
        }
        handle_request(system, Target::service("soc:U".into(), 0));
        (0..8).map(|index| buffer.get(&mut system.memory, index)).collect()
    }

    /// a title's UDP socket sends to and hears from a host socket, through
    /// the console's own structures.
    #[test]
    fn a_datagram_goes_out_and_comes_back() {
        let (mut system, buffer) = system_with_thread();
        system.services.ac.internet = true;
        let at = (system.kernel.current().unwrap().tls & !0xFFF) + 0x800;
        let host = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = host.local_addr().unwrap().port();
        let socket = call(&mut system, &buffer, &[Header::new(0x0002, 3, 2).0, 2, 2, 0, 0x20, 0])[2];
        assert_eq!(socket, 0);
        let mut to = vec![8, 2];
        to.extend(port.to_be_bytes());
        to.extend([127, 0, 0, 1]);
        system.memory.write_bytes(at, &to);
        system.memory.write_bytes(at + 0x80, b"ping");
        let sent = call(&mut system, &buffer, &[Header::new(0x000A, 4, 6).0, socket, 4, 0, 8, 0x20, 0, Descriptor::static_buffer(4, 2), at + 0x80, Descriptor::static_buffer(8, 1), at]);
        assert_eq!(sent[1..3], [0, 4]);
        let mut got = [0u8; 16];
        let (size, from) = host.recv_from(&mut got).unwrap();
        assert_eq!(&got[..size], b"ping");
        host.send_to(b"pong!", from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // the thread's static buffers, at 0x180 in its TLS
        for (index, address) in [(0u32, at + 0x100), (1, at + 0x180)] {
            buffer.set(&mut system.memory, 0x40 + index * 2, Descriptor::static_buffer(0x40, index));
            buffer.set(&mut system.memory, 0x41 + index * 2, address);
        }
        let received = call(&mut system, &buffer, &[Header::new(0x0008, 4, 2).0, socket, 0x40, 0, 8, 0x20, 0]);
        assert_eq!(received[1..4], [0, 5, 5]);
        let mut data = [0u8; 5];
        system.memory.read_bytes(at + 0x100, &mut data);
        assert_eq!(&data, b"pong!");
        let mut address = [0u8; 8];
        system.memory.read_bytes(at + 0x180, &mut address);
        assert_eq!(address[..2], [8, 2]);
        assert_eq!(address[4..], [127, 0, 0, 1]);
        // nothing more: a blocking socket's thread waits, one that doesn't hears EAGAIN
        call(&mut system, &buffer, &[Header::new(0x0013, 3, 2).0, socket, 4, 4, 0x20, 0]);
        let again = call(&mut system, &buffer, &[Header::new(0x0008, 4, 2).0, socket, 0x40, 0, 8, 0x20, 0]);
        assert_eq!(again[2] as i32, -EAGAIN);
        // and a blocking one's thread sleeps until the datagram is there
        call(&mut system, &buffer, &[Header::new(0x0013, 3, 2).0, socket, 4, 0, 0x20, 0]);
        call(&mut system, &buffer, &[Header::new(0x0008, 4, 2).0, socket, 0x40, 0, 8, 0x20, 0]);
        let thread = system.kernel.current_thread.unwrap();
        assert_eq!(system.kernel.thread(thread).status, ThreadStatus::Sleeping);
        tick(&mut system);
        assert_eq!(system.services.soc.waiting.len(), 1);
        host.send_to(b"later", from).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        tick(&mut system);
        assert!(system.services.soc.waiting.is_empty());
        assert_eq!(system.kernel.thread(thread).wakeup_at, Some(system.cpu.cycles));
        assert_eq!((0..4).map(|index| buffer.get(&mut system.memory, index)).collect::<Vec<_>>()[1..3], [0, 5]);
        system.memory.read_bytes(at + 0x100, &mut data);
        assert_eq!(&data, b"later");
        assert_eq!(call(&mut system, &buffer, &[Header::new(0x000B, 1, 2).0, socket, 0x20, 0])[1..3], [0, 0]);
    }
}
