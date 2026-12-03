//! whether a phone is strong enough to build a game, by its memory and its
//! fastest core: blocked under 4 GB or with no core newer than the
//! Cortex-A73's generation, warned under 8 GB or with nothing newer than the
//! A77's, and how many files it compiles at once.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Tier {
    Blocked,
    Warned,
    Fine,
}

#[derive(Debug)]
pub struct Verdict {
    pub tier: Tier,
    /// why, when it isn't fine.
    pub why: String,
    pub jobs: usize,
    /// what it counted, for the build's log.
    pub cores: String,
}

/// cores by implementer and part, as /proc/cpuinfo gives them: their tier,
/// and whether one is fast enough to take a compile of its own.
const CORES: &[(u32, u32, Tier, bool)] = &[
    // Arm: A35, A53, A55, A510, A520, A32, A34, A65, then A57, A72, A73
    (0x41, 0xd04, Tier::Blocked, false),
    (0x41, 0xd03, Tier::Blocked, false),
    (0x41, 0xd05, Tier::Blocked, false),
    (0x41, 0xd46, Tier::Blocked, false),
    (0x41, 0xd80, Tier::Blocked, false),
    (0x41, 0xd01, Tier::Blocked, false),
    (0x41, 0xd02, Tier::Blocked, false),
    (0x41, 0xd06, Tier::Blocked, false),
    (0x41, 0xd07, Tier::Blocked, false),
    (0x41, 0xd08, Tier::Blocked, false),
    (0x41, 0xd09, Tier::Blocked, false),
    // A75, then A76, A77, A76AE, Neoverse N1
    (0x41, 0xd0a, Tier::Warned, false),
    (0x41, 0xd0b, Tier::Warned, true),
    (0x41, 0xd0d, Tier::Warned, true),
    (0x41, 0xd0e, Tier::Warned, true),
    (0x41, 0xd0c, Tier::Warned, true),
    // A78, A78AE, A78C, X1, A710, X2, A715, X3, A720, X4, A725, X925,
    // Neoverse V1, N2, V2
    (0x41, 0xd41, Tier::Fine, true),
    (0x41, 0xd42, Tier::Fine, true),
    (0x41, 0xd4b, Tier::Fine, true),
    (0x41, 0xd44, Tier::Fine, true),
    (0x41, 0xd47, Tier::Fine, true),
    (0x41, 0xd48, Tier::Fine, true),
    (0x41, 0xd4d, Tier::Fine, true),
    (0x41, 0xd4e, Tier::Fine, true),
    (0x41, 0xd81, Tier::Fine, true),
    (0x41, 0xd82, Tier::Fine, true),
    (0x41, 0xd87, Tier::Fine, true),
    (0x41, 0xd85, Tier::Fine, true),
    (0x41, 0xd40, Tier::Fine, true),
    (0x41, 0xd49, Tier::Fine, true),
    (0x41, 0xd4f, Tier::Fine, true),
    // Qualcomm: the first Kryo, Kryo 2xx gold (A73) and silver, 3xx and
    // 4xx silver, then 3xx gold (A75), 4xx gold (A76), then Oryon
    (0x51, 0x205, Tier::Blocked, false),
    (0x51, 0x211, Tier::Blocked, false),
    (0x51, 0x800, Tier::Blocked, false),
    (0x51, 0x801, Tier::Blocked, false),
    (0x51, 0x803, Tier::Blocked, false),
    (0x51, 0x805, Tier::Blocked, false),
    (0x51, 0x802, Tier::Warned, false),
    (0x51, 0x804, Tier::Warned, true),
    (0x51, 0x001, Tier::Fine, true),
    // Samsung: M1 and M2, then M3, M4, M5
    (0x53, 0x001, Tier::Blocked, false),
    (0x53, 0x002, Tier::Warned, false),
    (0x53, 0x003, Tier::Warned, true),
    (0x53, 0x004, Tier::Warned, true),
];

const GIB: u64 = 1024 * 1024;

/// the verdict from /proc/cpuinfo's and /proc/meminfo's text.
pub fn judge(cpuinfo: &str, meminfo: &str) -> Verdict {
    let field = |block: &str, name: &str| {
        block.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let value = value.trim();
            (key.trim() == name).then(|| u32::from_str_radix(value.trim_start_matches("0x"), 16).ok()).flatten()
        })
    };
    let cores: Vec<Option<(Tier, bool)>> = cpuinfo
        .split("\n\n")
        .filter(|block| block.contains("CPU part"))
        .map(|block| {
            let (implementer, part) = (field(block, "CPU implementer")?, field(block, "CPU part")?);
            CORES.iter().find(|core| core.0 == implementer && core.1 == part).map(|core| (core.2, core.3))
        })
        .collect();
    let known = cores.iter().flatten().map(|core| core.0).max();
    let unknown = cores.is_empty() || cores.iter().any(Option::is_none);
    // an unknown core may be the newest there is, or not one at all
    let cpu = match known {
        Some(Tier::Fine) => Tier::Fine,
        _ if unknown => Tier::Warned,
        Some(tier) => tier,
        None => Tier::Warned,
    };
    let kib = meminfo.lines().find_map(|line| line.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
    // MemTotal is under what the box says, a 4 GB phone's about 3.6 GiB
    let memory = if kib * 10 < 33 * GIB { Tier::Blocked } else if kib * 10 < 65 * GIB { Tier::Warned } else { Tier::Fine };
    // an x86 Chromebook runs the app's Arm code translated, far too slowly
    let arm = !cpuinfo.contains("vendor_id");
    let tier = if arm { cpu.min(memory) } else { Tier::Blocked };
    let gb = kib as f64 / GIB as f64;
    let why = if !arm {
        "building games needs an Arm processor".to_owned()
    } else if memory == Tier::Blocked {
        format!("this phone has {gb:.1} GB of memory, building a game needs 4 GB")
    } else if cpu == Tier::Blocked {
        "this phone's processor is too slow to build games".to_owned()
    } else if tier == Tier::Warned && memory == Tier::Warned {
        format!("with {gb:.1} GB of memory a big game may not build, and it takes long")
    } else if tier == Tier::Warned && unknown && known != Some(Tier::Fine) {
        "this phone's processor isn't one Pocket Native knows, building may take very long".to_owned()
    } else if tier == Tier::Warned {
        "building a big game on this phone takes half an hour or more".to_owned()
    } else {
        String::new()
    };
    // a slow core compiles at about a third of a fast one's pace, worth
    // half a job beside them
    let big = cores.iter().flatten().filter(|core| core.1).count();
    let little = cores.iter().flatten().filter(|core| !core.1).count();
    let jobs = (big + little / 2).min((kib * 2 / (3 * GIB)) as usize).max(1);
    Verdict { tier, why, jobs, cores: format!("{big} fast cores, {little} slow, {gb:.1} GB") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpus(parts: &[(u32, u32)]) -> String {
        parts.iter().enumerate().map(|(i, (implementer, part))| format!("processor\t: {i}\nCPU implementer\t: {implementer:#x}\nCPU part\t: {part:#x}\n\n")).collect()
    }

    fn memory(gib_tenths: u64) -> String {
        format!("MemTotal:       {} kB\nMemFree: 1 kB\n", gib_tenths * GIB / 10)
    }

    #[test]
    fn phones_land_where_the_table_puts_them() {
        // Snapdragon 8 Elite, 12 GB: fine, its 8 Oryon cores capped by memory
        let s25 = judge(&cpus(&[(0x51, 0x001); 8]), &memory(110));
        assert_eq!((s25.tier, s25.jobs), (Tier::Fine, 7));
        // Snapdragon 855 (1+3 A76-class, 4 A55), 8 GB: warned for the processor
        let sd855 = judge(&cpus(&[(0x51, 0x804), (0x51, 0x804), (0x51, 0x804), (0x51, 0x804), (0x51, 0x805), (0x51, 0x805), (0x51, 0x805), (0x51, 0x805)]), &memory(75));
        assert_eq!((sd855.tier, sd855.jobs), (Tier::Warned, 5));
        // Dimensity 930 or 7020 (2 A78, 6 A55), 8 GB: fine, 4 at once where
        // its two fast cores alone gave 2
        let d930 = judge(&cpus(&[(0x41, 0xd41), (0x41, 0xd41), (0x41, 0xd05), (0x41, 0xd05), (0x41, 0xd05), (0x41, 0xd05), (0x41, 0xd05), (0x41, 0xd05)]), &memory(74));
        assert_eq!((d930.tier, d930.jobs), (Tier::Fine, 4));
        // Snapdragon 835 or a budget chip of A53s: blocked
        assert_eq!(judge(&cpus(&[(0x51, 0x800), (0x51, 0x801)]), &memory(75)).tier, Tier::Blocked);
        assert_eq!(judge(&cpus(&[(0x41, 0xd03); 8]), &memory(110)).tier, Tier::Blocked);
        // a fine processor in a 3 GB phone is blocked, in a 6 GB one warned
        assert_eq!(judge(&cpus(&[(0x41, 0xd44), (0x41, 0xd05)]), &memory(28)).tier, Tier::Blocked);
        assert_eq!(judge(&cpus(&[(0x41, 0xd44), (0x41, 0xd05)]), &memory(56)).tier, Tier::Warned);
        // an unknown core beside known slow ones is only warned
        assert_eq!(judge(&cpus(&[(0x41, 0xfff), (0x41, 0xd05)]), &memory(110)).tier, Tier::Warned);
        // and with no core listed at all, but x86 is blocked
        assert_eq!(judge("", &memory(110)).tier, Tier::Warned);
        assert_eq!(judge("processor\t: 0\nvendor_id\t: GenuineIntel\n\n", &memory(110)).tier, Tier::Blocked);
    }
}
