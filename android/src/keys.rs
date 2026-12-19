//! a keyboard's keys, as the launcher's Keyboard keys page keeps them in
//! config/keyboard.txt: a line for each key, its Android keycode and the
//! input it presses, "29=A". Without the file, Citra's and Azahar's layout.

use std::collections::HashMap;
use std::path::Path;

/// the inputs a key can press, by the names the file has for them.
pub const INPUTS: [&str; 19] = [
    "A", "B", "X", "Y", "L", "R", "ZL", "ZR", "Start", "Select", "Up", "Down", "Left", "Right", "CircleUp", "CircleDown", "CircleLeft", "CircleRight", "Menu",
];

/// keycode and input: A, S, Z, X, Q, W, 1, 2, M and Enter, N and the arrows.
const DEFAULTS: [(u32, usize); 15] = [(29, 0), (47, 1), (54, 2), (52, 3), (45, 4), (51, 5), (8, 6), (9, 7), (41, 8), (66, 8), (42, 9), (19, 10), (20, 11), (21, 12), (22, 13)];

pub fn defaults() -> HashMap<u32, usize> {
    DEFAULTS.into_iter().collect()
}

/// the file's keys, a line it can't read skipped.
pub fn parse(text: &str) -> HashMap<u32, usize> {
    text.lines()
        .filter_map(|line| {
            let (code, name) = line.split_once('=')?;
            Some((code.trim().parse().ok()?, INPUTS.iter().position(|input| *input == name.trim())?))
        })
        .collect()
}

/// the keys in the file, the defaults without one.
pub fn read(path: &Path) -> HashMap<u32, usize> {
    std::fs::read_to_string(path).map_or_else(|_| defaults(), |text| parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_the_defaults() {
        let keys = read(Path::new("/nonexistent/keyboard.txt"));
        assert_eq!(keys, defaults());
        assert_eq!(keys.len(), 15);
        assert_eq!((keys[&29], keys[&41], keys[&66], keys[&22]), (0, 8, 8, 13));
        assert!(!keys.contains_key(&111));
    }

    #[test]
    fn parses_lines() {
        let keys = parse("29=B\n47 = CircleUp\r\n62=Menu\n\nfoo=A\n10=Nope\n8\n");
        assert_eq!(keys, HashMap::from([(29, 1), (47, 14), (62, 18)]));
        assert!(parse("").is_empty());
    }

    #[test]
    fn written_defaults_read_back() {
        let text: String = DEFAULTS.iter().map(|&(code, input)| format!("{code}={}\n", INPUTS[input])).collect();
        assert_eq!(parse(&text), defaults());
    }
}
