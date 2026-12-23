//! functions written by hand to run instead of the ones 3dsrecomp generates,
//! found in C files by the RECOMP_OVERRIDE marks recomp.h gives them.

use std::path::{Path, PathBuf};

/// one function written by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Override {
    /// the module whose function it replaces, none for the executable.
    pub module: Option<String>,
    /// what it replaces, an address or an offset in the module, odd for
    /// Thumb.
    pub address: u32,
    /// the C function, as the mark names it.
    pub name: String,
    /// the name the generated function it replaces goes by for it.
    pub original: String,
}

/// a C file of overrides.
pub struct File {
    pub path: PathBuf,
    pub source: String,
    pub overrides: Vec<Override>,
}

/// the C files at path, a file or a directory of them.
pub fn load(path: &Path) -> Result<Vec<File>, String> {
    let paths = if path.is_dir() {
        let entries = std::fs::read_dir(path).map_err(|e| format!("could not read {}, {e}", path.display()))?;
        let mut paths: Vec<PathBuf> =
            entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "c")).collect();
        paths.sort();
        paths
    } else {
        vec![path.to_owned()]
    };
    paths
        .into_iter()
        .map(|path| {
            let source = std::fs::read_to_string(&path).map_err(|e| format!("could not read {}, {e}", path.display()))?;
            let overrides = parse(&source).map_err(|e| format!("{}, {e}", path.display()))?;
            Ok(File { path, source, overrides })
        })
        .collect()
}

/// the runtime's own routines, the same in many titles, each C that
/// overrides ADDRESS with the routine's words in a comment, a Thumb one's
/// halves. in a module ADDRESS becomes where the routine is loaded.
const BUILTINS: &[(&str, &str)] = &[
    ("memcpy_w", include_str!("builtins/memcpy_w.c")),
    ("memcpy", include_str!("builtins/memcpy.c")),
    ("lz", include_str!("builtins/lz.c")),
    ("mtx34_mul", include_str!("builtins/mtx34_mul.c")),
    ("uncompress_lz", include_str!("builtins/uncompress_lz.c")),
    ("quat_mtx34", include_str!("builtins/quat_mtx34.c")),
    ("mtx44_mul", include_str!("builtins/mtx44_mul.c")),
    ("mtx34_uniform", include_str!("builtins/mtx34_uniform.c")),
    ("strcmp", include_str!("builtins/strcmp.c")),
    (
        "strcmp_v4",
        concat!(
            "/* words: E3100003 03110003 1A00001E E92D4000 E59FE0A0 E4902004 E4913004 E042C00E E1CCC002 E01CC38E 01520003 1A000006 E4902004 E4913004 E042C00E E1CCC002 E01CC38E 01520003 0AFFFFF1 E8BD4000 E1A00C03 E0500C02 031C0EFF 1A000007 E1A00803 E0500802 031C0CFF 1A000003 E1A00403 E0500402 031C08FF 00530002 11A00060 E1A0F00E E4D02001 E4D13001 E3520001 21520003 1A000004 E4D02001 E4D13001 E3520001 21520003 0AFFFFF5 E0420003 E1A0F00E */\n",
            include_str!("builtins/strcmp.c")
        ),
    ),
    ("command_block", include_str!("builtins/command_block.c")),
    ("mtx34_mulvec", include_str!("builtins/mtx34_mulvec.c")),
    ("mtx34_rotate", include_str!("builtins/mtx34_rotate.c")),
    ("pool_reset", include_str!("builtins/pool_reset.c")),
    ("triangle_circle", include_str!("builtins/triangle_circle.c")),
    ("fill_w", include_str!("builtins/fill_w.c")),
    ("inflate_fast", include_str!("builtins/inflate_fast.c")),
    ("uldivmod", include_str!("builtins/uldivmod.c")),
    ("yaz0", include_str!("builtins/yaz0.c")),
    ("uidiv", include_str!("builtins/uidiv.c")),
    (
        "yaz0_rev",
        concat!(
            "/* words: E92D41F0 E5915004 E6BF4F35 E1A02004 E2811010 E3A05000 E3A0EA01 E24EE001 E1B050A5 1A000001 E4D16001 E3A05080 E1160005 1A000011 E4D13001 E4D17001 E0873403 E1B07623 E003300E E2833001 E2877002 1A000001 E4D17001 E2877012 E0444007 E750C003 E2577001 E4C0C001 1AFFFFFB E3540000 1AFFFFE8 EA000003 E4D1C001 E2544001 E4C0C001 1AFFFFE3 E8BD41F0 E1A00002 E12FFF1E */\n",
            include_str!("builtins/yaz0.c")
        ),
    ),
    ("memcmp", include_str!("builtins/memcmp.c")),
    ("vec_ctor", include_str!("builtins/vec_ctor.c")),
    (
        "vec_ctor_v4",
        concat!(
            "/* halves: B5FF B081 001C 0017 000E D007 9D01 E002 0028 47B0 19ED 0020 1E64 D2F9 9801 B005 BDF0 */\n",
            include_str!("builtins/vec_ctor.c")
        ),
    ),
];

/// the words a builtin's source gives, or its halves for a Thumb one, each
/// with the bits that have to match, a ? for a digit that may be anything,
/// and whether it is Thumb.
fn words(source: &str) -> (Vec<(u32, u32)>, bool) {
    let comment = source.split("*/").next().unwrap_or("");
    let (thumb, list) = match comment.split_once("halves:") {
        Some((_, list)) => (true, list),
        None => (false, comment.split_once("words:").map_or("", |(_, list)| list)),
    };
    let hex = |word: String| u32::from_str_radix(&word, 16).expect("a word");
    let words = list
        .split_whitespace()
        .map(|word| (hex(word.replace('?', "0")), hex(word.chars().map(|c| if c == '?' { '0' } else { 'F' }).collect())))
        .collect();
    (words, thumb)
}

/// the builtins for wherever the executable's or a module's code has their
/// words, apart from what files already override.
pub fn builtins(programs: &[(String, crate::discover::Program)], files: &[File]) -> Result<Vec<File>, String> {
    let mut found = Vec::new();
    for (index, (module, program)) in programs.iter().enumerate() {
        let module = (index > 0).then_some(module.as_str());
        if module.is_some_and(|name| name.is_empty() || !name.chars().all(is_identifier)) {
            continue;
        }
        let text = &program.text;
        let words: Vec<u32> = text.bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        let halves: Vec<u32> = text.bytes.chunks_exact(2).map(|half| u16::from_le_bytes([half[0], half[1]]) as u32).collect();
        for (name, source) in BUILTINS {
            let (signature, thumb) = self::words(source);
            let (code, size) = if thumb { (&halves, 2) } else { (&words, 4) };
            for (i, window) in code.windows(signature.len()).enumerate() {
                let address = text.base + size * i as u32 | thumb as u32;
                let overridden = |o: &Override| o.module.as_deref() == module && (o.address ^ address) & !1 == 0;
                let matches = window.iter().zip(&signature).all(|(&word, &(value, mask))| word & mask == value);
                if !matches || files.iter().flat_map(|file| &file.overrides).any(overridden) {
                    continue;
                }
                let (path, source) = match module {
                    None => (format!("builtin_{name}_{address:08X}.c"), source.replace("ADDRESS", &format!("0x{address:08X}"))),
                    Some(module) => (
                        format!("builtin_{name}_{module}_{address:X}.c"),
                        source
                            .replace("RECOMP_OVERRIDE(ADDRESS)", &format!("RECOMP_OVERRIDE_IN({module}, 0x{address:X})"))
                            .replace("RECOMP_ORIGINAL(ADDRESS)", &format!("RECOMP_ORIGINAL_IN({module}, 0x{address:X})"))
                            .replace("ADDRESS", &format!("(m{index:03}_base + 0x{address:X}u)")),
                    ),
                };
                found.push(File { path: path.into(), overrides: parse(&source)?, source });
            }
        }
    }
    Ok(found)
}

/// the overrides a C source marks.
pub fn parse(source: &str) -> Result<Vec<Override>, String> {
    let code = strip_comments(source);
    let mut overrides = Vec::new();
    let mut rest = code.as_str();
    while let Some(at) = rest.find("RECOMP_OVERRIDE") {
        let before = rest[..at].chars().next_back();
        rest = &rest[at + "RECOMP_OVERRIDE".len()..];
        if before.is_some_and(is_identifier) {
            continue;
        }
        let (in_module, after) = match rest.strip_prefix("_IN") {
            Some(after) => (true, after),
            None => (false, rest),
        };
        let Some(after) = after.trim_start().strip_prefix('(') else { continue };
        let Some(end) = after.find(')') else { return Err("a RECOMP_OVERRIDE is not closed".to_owned()) };
        let arguments: Vec<&str> = after[..end].split(',').map(str::trim).collect();
        rest = &after[end..];
        let item = match (in_module, arguments.as_slice()) {
            (false, [literal]) => Override {
                module: None,
                address: number(literal)?,
                name: format!("override_{literal}"),
                original: format!("original_{literal}"),
            },
            (true, [module, literal]) => {
                if module.is_empty() || !module.chars().all(is_identifier) {
                    return Err(format!("{module} is not a module name"));
                }
                Override {
                    module: Some((*module).to_owned()),
                    address: number(literal)?,
                    name: format!("override_{module}_{literal}"),
                    original: format!("original_{module}_{literal}"),
                }
            }
            (true, _) => return Err("RECOMP_OVERRIDE_IN takes a module and an offset".to_owned()),
            (false, _) => return Err("RECOMP_OVERRIDE takes an address".to_owned()),
        };
        if overrides.iter().any(|o: &Override| o.module == item.module && o.address == item.address) {
            return Err(format!("0x{:08X} is overridden twice", item.address));
        }
        overrides.push(item);
    }
    Ok(overrides)
}

fn is_identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// a literal as C writes it, which also has to fit in a name.
fn number(literal: &str) -> Result<u32, String> {
    let parsed = match literal.strip_prefix("0x").or_else(|| literal.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => literal.parse(),
    };
    match parsed {
        Ok(value) if literal.chars().all(is_identifier) => Ok(value),
        _ => Err(format!("{literal} is not an address")),
    }
}

/// the source with its comments and the insides of its strings blanked
/// out.
fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            '"' | '\'' => {
                out.push(c);
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        chars.next();
                        out.push_str("  ");
                    } else if inner == c {
                        out.push(c);
                        break;
                    } else {
                        out.push(' ');
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_found_outside_comments() {
        let source = r#"
            #include "overrides.h"
            /* RECOMP_OVERRIDE(0x1000) is only an example */
            // RECOMP_OVERRIDE(0x2000) too
            const char *text = "RECOMP_OVERRIDE(0x3000)";
            RECOMP_OVERRIDE(0x0012A4F1) {
                RETURN_TO(ctx->r[14]);
            }
            RECOMP_OVERRIDE_IN(DllField, 0x40) {
                CALL(RECOMP_ORIGINAL_IN(DllField, 0x40));
            }
        "#;
        let overrides = parse(source).unwrap();
        assert_eq!(
            overrides,
            [
                Override {
                    module: None,
                    address: 0x0012_A4F1,
                    name: "override_0x0012A4F1".to_owned(),
                    original: "original_0x0012A4F1".to_owned(),
                },
                Override {
                    module: Some("DllField".to_owned()),
                    address: 0x40,
                    name: "override_DllField_0x40".to_owned(),
                    original: "original_DllField_0x40".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn builtins_are_found_by_their_words() {
        let mut bytes = vec![0; 8];
        let mut at = Vec::new();
        for (name, source) in BUILTINS {
            let (words, thumb) = words(source);
            assert!(words.len() > 8);
            // the Thumb ones at any half
            bytes.resize(bytes.len().next_multiple_of(4) + if thumb { 2 } else { 0 }, 0);
            at.push((*name, bytes.len() as u32 | thumb as u32));
            bytes.extend(words.iter().flat_map(|(word, _)| word.to_le_bytes()[..if thumb { 2 } else { 4 }].to_vec()));
        }
        let program = |base| crate::discover::Program {
            text: crate::image::Segment { base, bytes: bytes.clone() },
            seeds: Vec::new(),
            slots: None,
        };
        let programs = [("executable".to_owned(), program(0x0010_0000)), ("DllField".to_owned(), program(0x0000_0180))];
        let found = builtins(&programs, &[]).unwrap();
        assert_eq!(found.len(), 2 * BUILTINS.len());
        for (file, (name, at)) in found.iter().zip(&at) {
            assert_eq!(file.overrides[0].address, 0x0010_0000 + at, "{name}");
        }
        let module = &found[BUILTINS.len()];
        assert_eq!(module.overrides[0].module.as_deref(), Some("DllField"));
        assert_eq!(module.overrides[0].address, 0x0188);
        assert!(module.source.contains("RECOMP_OVERRIDE_IN(DllField, 0x188)") && !module.source.contains("ADDRESS"));
        assert!(builtins(&programs, &found).unwrap().is_empty());
    }

    #[test]
    fn bad_marks_are_reported() {
        assert!(parse("RECOMP_OVERRIDE(main) {}").is_err());
        assert!(parse("RECOMP_OVERRIDE(0x10) {} RECOMP_OVERRIDE(16) {}").is_err());
        assert!(parse("RECOMP_OVERRIDE_IN(0x10) {}").is_err());
    }
}
