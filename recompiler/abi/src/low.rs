use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const FROM: usize = 1 << 16;
pub const TO: usize = 1 << 32;
pub const END: usize = 3 * TO + 0x1000;

pub fn reserve() -> bool {
    #[cfg(target_os = "linux")]
    {
        let (at, size) = (FROM as *mut c_void, END - FROM);
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED_NOREPLACE;
        let got = unsafe { libc::mmap(at, size, libc::PROT_NONE, flags, -1, 0) };
        if got == at {
            return true;
        }
        if got != libc::MAP_FAILED {
            unsafe { libc::munmap(got, size) };
        }
    }
    false
}

/// whether a program here can have the game's memory at its own addresses.
pub fn possible() -> bool {
    let got = cfg!(target_arch = "aarch64") && reserve();
    #[cfg(target_os = "linux")]
    if got {
        // SAFETY: the reservation just made
        unsafe { libc::munmap(FROM as *mut c_void, END - FROM) };
    }
    got
}

static CODE: [[AtomicUsize; 2]; 1024] = [const { [const { AtomicUsize::new(0) }; 2] }; 1024];

static USED: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct Watched(usize);

impl Watched {
    pub(crate) fn new(code: std::ops::Range<usize>) -> Option<Watched> {
        let slot = CODE.iter().position(|[from, _]| from.compare_exchange(0, code.start, Ordering::AcqRel, Ordering::Relaxed).is_ok());
        if let Some(slot) = slot {
            CODE[slot][1].store(code.end, Ordering::Release);
            USED.fetch_max(slot + 1, Ordering::Release);
        }
        slot.map(Watched)
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        CODE[self.0][1].store(0, Ordering::Release);
        CODE[self.0][0].store(0, Ordering::Release);
    }
}

pub static HELPED: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// context has to be what the kernel gave a handler of SIGSEGV.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub unsafe fn helped(address: usize, context: *mut c_void) -> bool {
    if (FROM..TO - FROM).contains(&address) {
        return false;
    }
    let machine = unsafe { &mut (*(context as *mut libc::ucontext_t)).uc_mcontext };
    let at = machine.pc as usize;
    if !CODE[..USED.load(Ordering::Acquire)].iter().any(|[from, to]| from.load(Ordering::Acquire) <= at && at < to.load(Ordering::Acquire)) {
        return false;
    }
    let word = unsafe { *(at as *const u32) };
    let field = |from: u32, bits: u32| word >> from & ((1 << bits) - 1);
    let signed = |from: u32, bits: u32| (((word << (32 - from - bits)) as i32) >> (32 - bits)) as i64;
    let (base, float) = (field(5, 5) as usize, field(26, 1) != 0);
    if field(27, 1) == 0 || field(25, 1) != 0 || field(24, 6) == 0b001000 || !matches!(base, 0..=17 | 22) {
        return false;
    }
    let was = machine.regs[base];
    let pair = field(27, 3) == 0b101;
    let (size, load, offset, moves) = if pair {
        let size = if float { 2 + field(30, 2) } else { 2 + field(31, 1) };
        (size, field(22, 1) != 0, signed(15, 7) << size, field(23, 2))
    } else {
        let size = field(30, 2) + if float && field(23, 1) != 0 { 4 } else { 0 };
        let load = if float { field(22, 1) != 0 } else { field(22, 2) != 0 };
        if field(24, 1) != 0 {
            (size, load, (field(10, 12) << size) as i64, 2)
        } else if field(21, 1) != 0 {
            let index = machine.regs[field(16, 5) as usize] as u32;
            let index = if field(13, 3) == 6 { index as i32 as i64 } else { index as i64 };
            (size, load, index << (size * field(12, 1)), 2)
        } else {
            (size, load, signed(12, 9), if field(10, 1) != 0 { field(10, 2) } else { 2 })
        }
    };
    let there = if moves == 1 { was } else { was.wrapping_add(offset as u64) } as u32;
    let bytes = 1usize << size;
    for (number, register) in [Some(field(0, 5)), pair.then_some(field(10, 5))].into_iter().flatten().enumerate() {
        let from = there.wrapping_add((number * bytes) as u32);
        let places = (0..bytes).filter_map(|byte| {
            let place = from.wrapping_add(byte as u32) as usize;
            (FROM..TO - FROM).contains(&place).then_some((byte, place as *mut u8))
        });
        let mut value = [0u8; 16];
        unsafe {
            if !load {
                match float {
                    true => value = float_register(machine, register).map_or([0; 16], |at| at.read()),
                    false => value[..8].copy_from_slice(&machine.regs.get(register as usize).copied().unwrap_or(0).to_le_bytes()),
                }
                places.for_each(|(byte, place)| place.write_volatile(value[byte]));
                continue;
            }
            places.for_each(|(byte, place)| value[byte] = place.read_volatile());
            if float {
                if let Some(at) = float_register(machine, register) {
                    at.write(value);
                }
            } else if register != 31 {
                let loaded = u64::from_le_bytes(value[..8].try_into().expect("eight bytes"));
                let short = 64 - 8 * bytes as u32;
                let extends = !pair && field(23, 1) != 0;
                machine.regs[register as usize] = if extends { ((loaded << short) as i64 >> short) as u32 as u64 } else { loaded };
            }
        }
    }
    if moves != 2 {
        machine.regs[base] = was.wrapping_add(offset as u64) as u32 as u64;
    }
    machine.pc += 4;
    HELPED.fetch_add(1, Ordering::Relaxed);
    true
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
unsafe fn float_register(machine: *mut libc::mcontext_t, register: u32) -> Option<*mut [u8; 16]> {
    const RECORDS: usize = 288;
    const FPSIMD: u32 = 0x4650_8001;
    unsafe {
        let mut record = (machine as *mut u8).add(RECORDS) as *mut u32;
        while *record != 0 && *record.add(1) != 0 {
            if *record == FPSIMD {
                return Some((record.add(4) as *mut [u8; 16]).add(register as usize));
            }
            record = record.byte_add(*record.add(1) as usize);
        }
    }
    None
}

/// # Safety
/// none of its code runs here.
#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
pub unsafe fn helped(_address: usize, _context: *mut c_void) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_so_many_places_and_no_more() {
        let taken: Vec<Watched> = (0..CODE.len()).map_while(|n| Watched::new(16 * n + 16..16 * n + 32)).collect();
        assert!(taken.len() > CODE.len() - 32 && Watched::new(8..16).is_none());
        drop(taken);
        assert!(Watched::new(8..16).is_some());
    }
}
