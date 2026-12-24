//! the guest's whole address space as one stretch of the host's, each
//! guest address at its own offset from the start, so recompiled code reaches
//! memory with one load or store instead of a page table walk. pages the
//! guest has not mapped fault, and the handler puts a page of zeros there,
//! which is what reading unmapped memory gives anyway.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// 4 GiB and a page, an access at the very top may run past the end.
const SPAN: usize = (1 << 32) + 0x1000;
/// views at once, tests make many.
const SLOTS: usize = 64;

static VIEWS: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
/// how many unmapped pages the code touched.
pub static FAULTS: AtomicUsize = AtomicUsize::new(0);
/// the first of those pages, at the guest's address.
pub static FAULTED: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];

/// the fault handler there was before ours, for faults that are not ours.
static mut PREVIOUS: Option<libc::sigaction> = None;

pub struct View {
    base: *mut u8,
    slot: usize,
}

impl View {
    /// a view with nothing mapped, none when the host cannot have one.
    pub fn new() -> Option<View> {
        // the title's pages are of 4 KiB, a host with bigger ones can't map them
        if unsafe { libc::sysconf(libc::_SC_PAGESIZE) } != 4096 {
            return None;
        }
        install();
        // SAFETY: a reservation of address space only, checked
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                SPAN,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return None;
        }
        let base = base as *mut u8;
        let Some(slot) = VIEWS.iter().position(|view| view.compare_exchange(0, base as usize, Ordering::AcqRel, Ordering::Acquire).is_ok()) else {
            // SAFETY: the reservation just made
            unsafe { libc::munmap(base as *mut libc::c_void, SPAN) };
            return None;
        };
        Some(View { base, slot })
    }

    pub fn base(&self) -> *mut u8 {
        self.base
    }

    /// size bytes of the shared file from offset at vaddr.
    pub fn map(&self, vaddr: u32, size: u32, fd: i32, offset: u64) -> bool {
        if vaddr as usize + size as usize > SPAN {
            return false;
        }
        // SAFETY: inside the reservation, which only this view uses
        let mapped = unsafe {
            libc::mmap(
                self.base.add(vaddr as usize) as *mut libc::c_void,
                size as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_FIXED,
                fd,
                offset as libc::off_t,
            )
        };
        mapped != libc::MAP_FAILED
    }

    /// leaves size bytes at vaddr unmapped again.
    pub fn unmap(&self, vaddr: u32, size: u32) {
        let size = (size as usize).min(SPAN - vaddr as usize);
        // SAFETY: as in map
        unsafe {
            libc::mmap(
                self.base.add(vaddr as usize) as *mut libc::c_void,
                size,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED | libc::MAP_NORESERVE,
                -1,
                0,
            );
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        VIEWS[self.slot].store(0, Ordering::Release);
        // SAFETY: the reservation View::new made
        unsafe { libc::munmap(self.base as *mut libc::c_void, SPAN) };
    }
}

fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: installing a handler, the old one kept for the rest
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_fault as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_NODEFER;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(libc::SIGSEGV, &action, &mut old) == 0 {
                PREVIOUS = Some(old);
            }
        }
    });
}

extern "C" fn on_fault(signal: libc::c_int, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
    // SAFETY: the kernel hands a valid siginfo, and only async-signal-safe
    // calls follow
    unsafe {
        let address = (*info).si_addr() as usize;
        for view in &VIEWS {
            let base = view.load(Ordering::Acquire);
            if base != 0 && (base..base + SPAN).contains(&address) {
                let page = address & !0xFFF;
                if libc::mprotect(page as *mut libc::c_void, 0x1000, libc::PROT_READ | libc::PROT_WRITE) != 0 {
                    const NO_ROOM: &[u8] = b"no memory for a page of the title's that nothing is mapped at\n";
                    libc::write(2, NO_ROOM.as_ptr().cast(), NO_ROOM.len());
                    libc::abort();
                }
                if let Some(slot) = FAULTED.get(FAULTS.fetch_add(1, Ordering::Relaxed)) {
                    slot.store((page - base) as u32, Ordering::Relaxed);
                }
                return;
            }
        }
        // not ours, the handler before decides
        let previous = std::ptr::addr_of!(PREVIOUS).read();
        match previous {
            Some(old) if old.sa_flags & libc::SA_SIGINFO != 0 && old.sa_sigaction > 1 => {
                let handler: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) = std::mem::transmute(old.sa_sigaction);
                handler(signal, info, context);
            }
            Some(old) if old.sa_sigaction > 1 => {
                let handler: extern "C" fn(libc::c_int) = std::mem::transmute(old.sa_sigaction);
                handler(signal);
            }
            _ => {
                // the default, the fault comes again and ends the process
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = libc::SIG_DFL;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a read of a page nothing is mapped at gives zeros, and the page is
    /// written down by its guest address
    #[test]
    fn an_unmapped_page_reads_zeros_and_is_written_down() {
        let Some(view) = View::new() else { return };
        // SAFETY: inside the view, the handler maps the page
        assert_eq!(unsafe { view.base().add(0x0EAB_CDEF).read_volatile() }, 0);
        let count = FAULTS.load(Ordering::Relaxed).min(FAULTED.len());
        assert!(FAULTED[..count].iter().any(|page| page.load(Ordering::Relaxed) == 0x0EAB_C000));
    }

    #[test]
    fn a_page_mapped_since_the_fault_stays() {
        let Some(view) = View::new() else { return };
        let at = view.base().wrapping_add(0x0800_0000);
        unsafe {
            libc::mmap(at.cast(), 0x1000, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED, -1, 0);
            at.write_volatile(7);
            let mut info: libc::siginfo_t = std::mem::zeroed();
            (&raw mut info).cast::<usize>().add(2).write(at as usize);
            on_fault(libc::SIGSEGV, &mut info, std::ptr::null_mut());
            assert_eq!(at.read_volatile(), 7);
        }
    }

    /// a title's addresses near the end of its own don't reach the host's
    #[test]
    fn nothing_past_the_view_is_mapped() {
        let Some(view) = View::new() else { return };
        assert!(!view.map(0xFFFF_F000, 0x10_0000, -1, 0));
        // SAFETY: a page of its own, at a place asked for right after the view
        let after = unsafe { view.base().add(SPAN) };
        let page = unsafe { libc::mmap(after.cast(), 0x1000, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE, -1, 0) };
        if page == after.cast() {
            unsafe { after.write_volatile(1) };
            view.unmap(0xFFFF_F000, 0x10_0000);
            assert_eq!(unsafe { after.read_volatile() }, 1);
            unsafe { libc::munmap(page, 0x1000) };
        }
    }
}
