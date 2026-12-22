//! guest memory written since the GPU last read it. a title flushes its CPU's
//! data cache over anything it wrote before the GPU reads it, services and
//! DMA write memory themselves, and the GPU knows what it wrote: a texture,
//! mesh or buffer nothing in here touched since it was read is still what it
//! was, without reading it again. most titles also flush everything every
//! frame or two, which says nothing about what changed, those are kept
//! apart.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

struct Log {
    writes: Vec<(u32, u32)>,
    /// the stamp of the first write kept.
    start: u64,
    /// per PAGE bytes, the stamp of the last write under BULK over them,
    /// so that a check of what none went over since skips the writes
    pages: Vec<u64>,
    /// the writes of BULK or more since start, with their stamps.
    bulk: Vec<(u64, u32, u32)>,
}

static LOG: Mutex<Log> = Mutex::new(Log { writes: Vec::new(), start: 0, pages: Vec::new(), bulk: Vec::new() });

const PAGE: u32 = 1 << 14;

/// the stamp of now, read without taking the log, which most checks find
/// unchanged since their last.
static NOW: AtomicU64 = AtomicU64::new(0);

/// the last stamp anything was checked at.
static TAKEN: AtomicU64 = AtomicU64::new(0);

fn taken(stamp: u64) -> u64 {
    TAKEN.fetch_max(stamp, Ordering::AcqRel);
    stamp
}

/// writes kept before the oldest go, what was read before them is read
/// again.
const KEPT: usize = 1 << 14;

/// a flush this big is a title flushing everything, which tells nothing
/// about what changed.
pub const BULK: u32 = 16 << 20;

/// len bytes at addr were written.
pub fn note(addr: u32, len: u32) {
    if len == 0 {
        return;
    }
    let mut log = LOG.lock().unwrap();
    // the last write over again tells nothing new, unless what it wrote was
    // looked at since
    if log.writes.last() == Some(&(addr, len)) && TAKEN.load(Ordering::Acquire) < log.start + log.writes.len() as u64 {
        return;
    }
    if log.writes.len() == KEPT {
        log.start += KEPT as u64;
        log.writes.clear();
        log.bulk.clear();
    }
    log.writes.push((addr, len));
    let now = log.start + log.writes.len() as u64;
    if len < BULK {
        if log.pages.is_empty() {
            log.pages = vec![0; (u32::MAX / PAGE) as usize + 1];
        }
        let last = addr.saturating_add(len - 1) / PAGE;
        log.pages[(addr / PAGE) as usize..=last as usize].fill(now);
    } else {
        log.bulk.push((now, addr, addr.saturating_add(len)));
    }
    NOW.store(now, Ordering::Release);
}

/// everything counts as written since any stamp taken before, for memory
/// replaced whole.
pub fn forget() {
    let mut log = LOG.lock().unwrap();
    log.start += log.writes.len() as u64 + 1;
    log.writes.clear();
    log.bulk.clear();
    NOW.store(log.start, Ordering::Release);
}

/// the stamp of now, to take before reading what it is to cover.
pub fn now() -> u64 {
    taken(NOW.load(Ordering::Acquire))
}

/// what wrote over len bytes at addr since stamp, and the stamp of now.
pub fn written_since(stamp: u64, addr: u32, len: u32) -> (Written, u64) {
    if NOW.load(Ordering::Acquire) == stamp {
        return (Written::Nothing, stamp);
    }
    let log = LOG.lock().unwrap();
    let now = taken(log.start + log.writes.len() as u64);
    if stamp < log.start {
        return (Written::Something, now);
    }
    let end = addr.saturating_add(len);
    let pages = (addr / PAGE) as usize..=(end.saturating_sub(1) / PAGE) as usize;
    if len > 0 && log.pages.get(pages).is_none_or(|pages| pages.iter().all(|&page| page <= stamp)) {
        let bulk = log.bulk.iter().rev().take_while(|&&(at, ..)| at > stamp).any(|&(_, from, to)| from < end && addr < to);
        return (if bulk { Written::Everything } else { Written::Nothing }, now);
    }
    let mut written = Written::Nothing;
    for &(at, size) in &log.writes[(stamp - log.start) as usize..] {
        if at < end && addr < at.saturating_add(size) {
            if size < BULK {
                return (Written::Something, now);
            }
            written = Written::Everything;
        }
    }
    (written, now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Nothing,
    /// a flush of everything, it may have changed or not.
    Everything,
    /// a write over it.
    Something,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_over_a_range_since_a_stamp() {
        let stamp = now();
        assert_eq!(written_since(stamp, 0x7000_0000, 0x100).0, Written::Nothing);
        note(0x7000_0080, 4);
        let (written, later) = written_since(stamp, 0x7000_0000, 0x100);
        assert_eq!(written, Written::Something);
        assert_eq!(written_since(later, 0x7000_0000, 0x100).0, Written::Nothing);
        note(0x7000_0100, 4);
        assert_eq!(written_since(later, 0x7000_0000, 0x100).0, Written::Nothing, "just past it");
        note(0x6F00_0000, BULK + 0x0100_0000);
        assert_eq!(written_since(later, 0x7000_0000, 0x100).0, Written::Everything);
        // a page written elsewhere, then the range, then past it
        let later = now();
        note(0x7100_0000, 4);
        assert_eq!(written_since(later, 0x7100_0100, 0x100).0, Written::Nothing, "the same page, not the range");
        assert_eq!(written_since(later, 0x7100_4000, 0x100).0, Written::Nothing, "another page");
        note(0x7100_4080, 0x10);
        // the same write once more, before and after a look
        let last = LOG.lock().unwrap().writes.len();
        note(0x7100_4080, 0x10);
        assert_eq!(LOG.lock().unwrap().writes.len(), last);
        let looked = now();
        note(0x7100_4080, 0x10);
        assert_eq!(written_since(looked, 0x7100_4080, 0x10).0, Written::Something, "written again since");
        assert_eq!(written_since(later, 0x70FF_F000, 0x8000).0, Written::Something, "over two pages");
    }
}
