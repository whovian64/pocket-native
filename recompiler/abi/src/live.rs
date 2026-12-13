//! what a library says of its functions for a host to change the game's
//! code while it runs: the code each of them came from, and how to take
//! one out, so that the interpreter runs what changed in its place.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::Code;

/// on a function's address, whether it was translated to AArch64 assembly,
/// see [Library::ways_in](crate::Library::ways_in).
pub const TRANSLATED: u32 = 2;

/// a function's address as the entry points have it, bit 0 set for Thumb.
pub fn entry(home: u32) -> u32 {
    if translated(home) { home & !TRANSLATED } else { home }
}

/// ARM's addresses go by four, Thumb's by two with bit 0 set.
fn translated(home: u32) -> bool {
    home & 3 == TRANSLATED
}

/// a function written by hand: the address it runs at, the function that
/// has the code there, and what was generated for that.
#[repr(C)]
pub struct Replaced {
    pub address: u32,
    pub home: u32,
    pub original: Option<Code>,
}

/// the C a library carries the code of its functions in, from, to and the
/// function for each piece, which [Library::homes](crate::Library::homes)
/// reads back.
pub fn source(ranges: &[[u32; 3]]) -> String {
    let mut source = format!("#include \"recomp.h\"\n\n#ifdef __ELF__\nRECOMP_EXPORT const uint32_t recomp_range_count = {};\n", ranges.len());
    source.push_str("RECOMP_EXPORT const uint8_t recomp_ranges[] __attribute__((aligned(4))) =\n");
    for range in ranges {
        source.push('"');
        source.extend(range.iter().flat_map(|word| word.to_le_bytes()).map(|byte| format!("\\{byte:03o}")));
        source.push_str("\"\n");
    }
    source + "\"\";\n#endif\n"
}

/// the functions with code in changed, which is in order.
pub(crate) fn homes(ranges: &[[u32; 3]], changed: &[Range<u32>]) -> BTreeSet<u32> {
    ranges
        .iter()
        .filter(|&&[start, end, _]| {
            let after = changed.partition_point(|range| range.end <= start);
            changed.get(after).is_some_and(|range| range.start < end)
        })
        .map(|&[_, _, home]| home)
        .collect()
}

/// where code goes on into a function, for the host to lead away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WayIn {
    /// a [Code], which the context has r15 for.
    Code(usize),
    /// the one translated functions call each other through: it goes to
    /// out with the address, the guest's, in w22.
    Inner { at: usize, address: u32, out: usize },
}

/// the ways into the function home, whose code the entry points have.
///
/// # Safety
///
/// code has to be home's, in a library that says what its functions are.
pub(crate) unsafe fn ways_in(home: u32, code: Code, out: usize) -> Vec<WayIn> {
    let at = code as usize;
    let mut ways = vec![WayIn::Code(at)];
    if translated(home) {
        // before it, the C beside it and the way in from other translated
        // functions, from where each is, see a64.rs
        let beside = |back: usize| {
            let place = at - back;
            match unsafe { (place as *const i32).read_unaligned() } {
                0 => None,
                offset => Some(place.wrapping_add_signed(offset as isize)),
            }
        };
        ways.extend(beside(8).map(WayIn::Code));
        ways.extend(beside(4).map(|at| WayIn::Inner { at, address: entry(home), out }));
    }
    ways
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_finds_every_function_it_is_in() {
        let ranges = [[0x100, 0x110, 0x102], [0x110, 0x120, 0x110], [0x108, 0x10C, 0x109], [0x200, 0x204, 0x110]];
        let over = |changed: &[Range<u32>]| homes(&ranges, changed).into_iter().collect::<Vec<_>>();
        assert_eq!(over(&[0x10B..0x10C]), [0x102, 0x109]);
        assert_eq!(over(&[0x10F..0x111]), [0x102, 0x110]);
        assert_eq!(over(&[0x10..0x20, 0x120..0x200]), [] as [u32; 0]);
        assert_eq!(over(&[0x10..0x20, 0x203..0x204]), [0x110]);
    }

    #[test]
    fn addresses_tell_translated_from_thumb() {
        assert_eq!((entry(0x0010_0002), entry(0x0010_0004)), (0x0010_0000, 0x0010_0004));
        assert_eq!((entry(0x0010_0003), entry(0x0010_0001)), (0x0010_0003, 0x0010_0001));
    }
}
