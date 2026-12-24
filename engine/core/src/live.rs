//! changing a game's code while its library runs, for the code mods and
//! cheats the library wasn't built with: the new code goes in the game's
//! memory, and the functions it is in are taken out of the library, the
//! host's own code over every way into them, so that the interpreter runs
//! them. the rest of the library runs on as it was, at no cost.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use recomp_abi::live::WayIn;
use recomp_abi::{Context, EXIT_UNWIND};
use zakuro_common::memory_map::PAGE_SIZE;

use crate::cheats::Space;
use crate::memory::Memory;
use crate::recompiled::Library;
use crate::System;

/// what stands in for a function taken out: the host goes on from r15.
unsafe extern "C" fn taken_out(ctx: *mut Context) {
    unsafe { (*ctx).exit = EXIT_UNWIND };
}

/// the functions taken out of a library, and what was at their ways in.
#[derive(Default)]
pub(crate) struct Taken {
    homes: BTreeSet<u32>,
    /// their code, which lookups don't give any more.
    pub(crate) codes: HashSet<usize>,
    was: BTreeMap<usize, Vec<u8>>,
}

impl Taken {
    /// takes out homes and puts back the ones not among them. nothing of
    /// the library may be running.
    pub(crate) fn set(&mut self, library: &recomp_abi::Library, homes: BTreeSet<u32>) -> Result<(), String> {
        if homes == self.homes {
            return Ok(());
        }
        let mut writes = BTreeMap::new();
        let (mut codes, mut was) = (HashSet::new(), BTreeMap::new());
        for way in homes.iter().flat_map(|&home| library.ways_in(home)) {
            let (at, jump) = match way {
                WayIn::Code(at) => {
                    codes.insert(at);
                    (at, jump(taken_out as *const () as usize)?)
                }
                WayIn::Inner { out: 0, .. } => return Err("the library has no way out of its translated functions".into()),
                WayIn::Inner { at, address, out } => (at, jump_inner(out, address)?),
            };
            // SAFETY: a function of the library's, longer than the jump
            let now = unsafe { std::slice::from_raw_parts(at as *const u8, jump.len()) };
            let old = self.was.get(&at).cloned().unwrap_or_else(|| now.to_vec());
            if now != jump {
                writes.insert(at, jump);
            }
            was.insert(at, old);
        }
        // the ones that were out and aren't now
        writes.extend(self.was.iter().filter(|(at, _)| !was.contains_key(at)).map(|(&at, old)| (at, old.clone())));
        // SAFETY: the bytes are the library's own functions', none running
        let written = unsafe { write_code(&writes) };
        let before = std::mem::replace(self, Taken { homes, codes, was });
        if written.is_err() {
            // some of it may be in place: what was out or should be is run
            // by the interpreter, with or without a jump over its code
            self.homes.extend(before.homes);
            self.codes.extend(before.codes);
            self.was.extend(before.was);
        }
        written
    }

    pub(crate) fn homes(&self) -> &BTreeSet<u32> {
        &self.homes
    }
}

/// the machine code of a jump to the host's code at to.
fn jump(to: usize) -> Result<Vec<u8>, String> {
    let mut code = if cfg!(target_arch = "aarch64") {
        // ldr x16, 8; br x16
        [0x5800_0050u32, 0xD61F_0200].map(u32::to_le_bytes).concat()
    } else if cfg!(target_arch = "x86_64") {
        // jmp [rip]
        vec![0xFF, 0x25, 0, 0, 0, 0]
    } else {
        return Err("not on this processor".into());
    };
    code.extend(to.to_le_bytes());
    Ok(code)
}

/// the same to the way out of a translated function, with the guest's
/// address of it in w22.
fn jump_inner(to: usize, address: u32) -> Result<Vec<u8>, String> {
    if !cfg!(target_arch = "aarch64") {
        return Err("not on this processor".into());
    }
    // ldr w22, 12; ldr x16, 12; br x16
    let mut code = [0x1800_0076u32, 0x5800_0070, 0xD61F_0200, address].map(u32::to_le_bytes).concat();
    code.extend(to.to_le_bytes());
    Ok(code)
}

/// writes into code that is mapped to run. each page gets a copy with the
/// writes in it put in its place, as systems that let no program write to
/// its code, Android's, allow. failing, some of them may be written.
#[cfg(unix)]
unsafe fn write_code(writes: &BTreeMap<usize, Vec<u8>>) -> Result<(), String> {
    use std::io::Error;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let mut pages: BTreeMap<usize, *mut u8> = BTreeMap::new();
    for (&at, bytes) in writes {
        for place in (at / page..=(at + bytes.len() - 1) / page).map(|index| index * page) {
            pages.insert(place, std::ptr::null_mut());
        }
    }
    let drop_copies = |pages: &BTreeMap<usize, *mut u8>| {
        for copy in pages.values().filter(|copy| !copy.is_null()) {
            unsafe { libc::munmap(copy.cast(), page) };
        }
    };
    for place in pages.keys().copied().collect::<Vec<_>>() {
        let copy = unsafe { libc::mmap(std::ptr::null_mut(), page, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
        if copy == libc::MAP_FAILED {
            drop_copies(&pages);
            return Err(format!("no memory for the changed code, {}", Error::last_os_error()));
        }
        pages.insert(place, copy.cast());
        let bytes = unsafe {
            std::ptr::copy_nonoverlapping(place as *const u8, copy.cast(), page);
            std::slice::from_raw_parts_mut(copy.cast::<u8>(), page)
        };
        for (&at, new) in writes.range(..place + page) {
            let (from, to) = (at.max(place), (at + new.len()).min(place + page));
            if from < to {
                bytes[from - place..to - place].copy_from_slice(&new[from - at..to - at]);
            }
        }
        if unsafe { libc::mprotect(copy, page, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
            let error = Error::last_os_error();
            drop_copies(&pages);
            return Err(format!("the system runs no code made here, {error}"));
        }
    }
    for (&place, copy) in &mut pages {
        if unsafe { move_page(*copy, place, page) } {
            *copy = std::ptr::null_mut();
            unsafe { sync_code(place, page) };
        } else {
            let error = Error::last_os_error();
            drop_copies(&pages);
            return Err(format!("the changed code could not go in place, {error}"));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
unsafe fn write_code(_writes: &BTreeMap<usize, Vec<u8>>) -> Result<(), String> {
    Err("not on this system".into())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn move_page(copy: *mut u8, place: usize, page: usize) -> bool {
    // the system call itself, the crate has no mremap for Android:
    // MREMAP_MAYMOVE and MREMAP_FIXED
    unsafe { libc::syscall(libc::SYS_mremap, copy, page, page, 1 | 2, place) != -1 }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
unsafe fn move_page(_copy: *mut u8, _place: usize, _page: usize) -> bool {
    false
}

/// has the processor fetch the code at place anew.
#[cfg(target_arch = "aarch64")]
unsafe fn sync_code(place: usize, size: usize) {
    use std::arch::asm;
    unsafe {
        let ctr: u64;
        asm!("mrs {}, ctr_el0", out(reg) ctr);
        let (data, code) = (4usize << (ctr >> 16 & 15), 4usize << (ctr & 15));
        for line in (place..place + size).step_by(data) {
            asm!("dc cvau, {}", in(reg) line);
        }
        asm!("dsb ish");
        for line in (place..place + size).step_by(code) {
            asm!("ic ivau, {}", in(reg) line);
        }
        asm!("dsb ish", "isb");
    }
}

#[cfg(not(target_arch = "aarch64"))]
unsafe fn sync_code(_place: usize, _size: usize) {}

/// where now isn't what it was, as addresses from base on.
fn differences(was: &[u8], now: &[u8], base: u32) -> Vec<Range<u32>> {
    let mut found: Vec<Range<u32>> = Vec::new();
    for (index, _) in was.iter().zip(now).enumerate().filter(|(_, (was, now))| was != now) {
        let at = base + index as u32;
        match found.last_mut() {
            Some(range) if range.end == at => range.end += 1,
            _ => found.push(at..at + 1),
        }
    }
    found
}

impl System {
    /// whether the game's code can change while it runs: its library says
    /// what its functions came from, or it has none.
    pub fn code_changes(&self) -> bool {
        self.recompiled.as_ref().is_none_or(|library| library.knows_code())
    }

    /// has the game run the code change makes of its own from here on, its
    /// data changed too before it starts. how many functions the
    /// interpreter runs for it. the game has to be between two frames.
    pub fn change_code(&mut self, starting: bool, change: impl FnOnce(&mut [u8])) -> Result<usize, String> {
        let title = self.title.as_ref().ok_or("no game runs")?;
        let mut built = title.code().map_err(|error| error.to_string())?;
        let mut now = built.clone();
        change(&mut now);
        let segments = crate::loader::segments(&title.exheader);
        let mut out = 0;
        if let Some(library) = &self.recompiled {
            if let Some((_, patch)) = library.code_mods() {
                let _ = crate::mods::apply_ips(&mut built, patch);
            }
            let text = &title.exheader.text;
            let size = (text.num_pages * PAGE_SIZE) as usize;
            let changed = differences(&built[..size.min(built.len())], &now[..size.min(now.len())], text.address);
            out = library.take_out(&changed, false)?;
        }
        if starting {
            let size = (title.exheader.text.size as usize).min(built.len()).min(now.len());
            self.code.patch = if built[..size] == now[..size] { Vec::new() } else { recomp_abi::mods::diff(&built[..size], &now[..size]) };
        }
        drop(built);
        let (mut old, mut changed) = (vec![0; PAGE_SIZE as usize], Vec::new());
        for segment in &segments {
            let (name, address, mut place) = (segment.name, segment.info.address, segment.bytes(now.len()));
            if name == ".data" && !starting {
                continue;
            }
            // a mod's own code is after .data, in what its exheader calls .bss
            if name == ".data" && title.laid_out() {
                place.end = now.len();
            }
            let Some(bytes) = now.get(place) else { continue };
            for (index, page) in bytes.chunks(old.len()).enumerate() {
                let at = address + (index * old.len()) as u32;
                self.memory.read_bytes_quiet(at, &mut old[..page.len()]);
                if old[..page.len()] != *page {
                    self.memory.poke_bytes(at, page);
                    changed.push(at..at + page.len() as u32);
                }
            }
        }
        changed.into_iter().for_each(|range| self.code_changed(range));
        Ok(out)
    }

    pub(crate) fn start_code(&mut self) {
        let (None, Some(title)) = (self.code.started, &self.title) else { return };
        let mut text = vec![0; title.exheader.text.size as usize];
        self.memory.read_bytes_quiet(title.exheader.text.address, &mut text);
        let check = recomp_abi::pieces::check(&text);
        self.code.started = Some(check);
        let pieces = self.recompiled.as_ref().is_some_and(|library| library.in_pieces());
        if self.code.again > 0 {
            if let Ok(mut built) = title.code() {
                built.truncate(text.len());
                self.code.patch = if built == text { Vec::new() } else { recomp_abi::mods::diff(&built, &text) };
            }
        }
        if pieces && self.recompiled.as_ref().and_then(|library| library.title()) != Some(check) {
            log::warn!("what is translated is of other code than the title has now, with its code mods and cheats: the interpreter runs it till that is translated");
            self.recompiled = None;
        }
        let library = self.config.recompiled.as_ref();
        if library.zip(self.recompiled.as_ref()).is_some_and(|(path, library)| library.is_whole(path)) {
            self.newer = None;
        }
        if let Some(library) = library.filter(|_| pieces || self.newer.is_some()) {
            let (library, patch, low) = (library.clone(), std::mem::take(&mut self.code.patch), self.memory.low());
            let translator = self.config.translator.clone().filter(|_| self.newer.is_some());
            zakuro_common::behind::write(move || {
                let path = library.with_extension("code");
                let partial = path.with_extension("code.new");
                let written = if patch.is_empty() { std::fs::remove_file(&path) } else { std::fs::write(&partial, &patch).and_then(|()| std::fs::rename(&partial, &path)) };
                if let Err(error) = written.or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) }) {
                    log::warn!("could not write {} for the translator, {error}", path.display());
                }
                if let Some((translator, rom)) = translator {
                    crate::newer::translate(translator, rom, library, low);
                }
            });
        }
        if let Some(newer) = &self.newer {
            newer.starts_with(check);
        }
    }

    pub(crate) fn code_changed(&mut self, range: Range<u32>) {
        self.code.changed |= self.code.started.is_some() && overlaps(&self.code_places(), &range);
    }

    pub(crate) fn leave_changed_code(&mut self) {
        if !self.code.changed || self.newer.take().is_none() & self.recompiled.as_ref().is_none_or(|library| !library.in_pieces()) {
            return;
        }
        if let Some(library) = self.recompiled.take_if(|library| library.in_pieces()) {
            library.close();
        }
        if let Some(path) = self.config.recompiled.as_ref().filter(|_| self.config.translator.is_some() && !self.code.stays && self.code.again < AGAIN) {
            log::info!("the title's code changed while it runs: the interpreter runs it till it is translated again");
            self.newer = crate::newer::Newer::watch(path, None, self.memory.low());
            (self.code.started, self.code.changed, self.code.again) = (None, false, self.code.again + 1);
            return;
        }
        log::warn!("the title's code changed while it runs: the interpreter runs all of it till the title starts again");
    }

    fn code_places(&self) -> Vec<Range<u32>> {
        let text = self.title.iter().map(|title| title.exheader.text.address..title.exheader.text.address + title.exheader.text.num_pages * PAGE_SIZE);
        text.chain(self.cro.modules.iter().map(|module| module.base..module.base.saturating_add(module.size))).collect()
    }

    /// the game's memory for its cheats, whose writes into its code count.
    pub fn cheat_space(&mut self) -> impl Space + '_ {
        let library = self.recompiled.as_deref().filter(|library| library.knows_code() && !library.in_pieces());
        CheatSpace { places: self.code_places(), library, memory: &mut self.memory, changed: &mut self.code.changed, stays: &mut self.code.stays }
    }
}

#[derive(Default)]
pub(crate) struct Code {
    pub(crate) started: Option<u64>,
    patch: Vec<u8>,
    pub(crate) changed: bool,
    /// changed where a translation of the executable's code doesn't see it.
    pub(crate) stays: bool,
    again: u32,
}

/// how often a game's changed code is translated while it runs, for one that
/// keeps changing it.
const AGAIN: u32 = 5;

fn overlaps(places: &[Range<u32>], range: &Range<u32>) -> bool {
    places.iter().any(|own| range.start < own.end && own.start < range.end)
}

struct CheatSpace<'a> {
    memory: &'a mut Memory,
    library: Option<&'a Library>,
    places: Vec<Range<u32>>,
    changed: &'a mut bool,
    stays: &'a mut bool,
}

impl Space for CheatSpace<'_> {
    fn read(&mut self, addr: u32, out: &mut [u8]) {
        self.memory.read(addr, out);
    }

    fn write(&mut self, addr: u32, data: &[u8]) {
        let range = addr..addr.saturating_add(data.len() as u32);
        if overlaps(&self.places, &range) {
            let mut now = vec![0; data.len()];
            self.memory.read(addr, &mut now);
            if now == data {
                return;
            }
            *self.changed = true;
            *self.stays |= !overlaps(&self.places[..1], &range);
            if let Some(Err(error)) = self.library.filter(|_| overlaps(&self.places[..1], &range)).map(|library| library.take_out(std::slice::from_ref(&range), true)) {
                log::warn!("a cheat's change to the code at {addr:08X} has no effect, {error}");
            }
        }
        self.memory.write(addr, data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_join_what_is_side_by_side() {
        let mut now = vec![0u8; 16];
        (now[2], now[3], now[9]) = (1, 1, 1);
        assert_eq!(differences(&[0; 16], &now, 0x10_0000), [0x10_0002..0x10_0004, 0x10_0009..0x10_000A]);
        assert!(differences(&now, &now, 0).is_empty());
    }
}
