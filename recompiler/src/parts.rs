//! what a game's library was linked from, kept beside it on the card in
//! games/<id>/parts: the objects, packed, and a list of the functions and
//! files in them with a hash of what each was made from. an update compiles
//! the functions that changed and links them in front of the objects it has,
//! whose own copies then go unused: between two releases that is a few in a
//! hundred, where the whole game takes a handheld most of an hour.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const FORMAT: &str = "pocket native parts 1";
/// the list, in the folder and, not packed, in a build's own.
pub const LIST: &str = "list";
/// how the error of a pack that doesn't read as one ends.
pub const DAMAGED: &str = "is damaged";
pub const MADE: &str = "parts.txt";

/// the files that hold what there is one of in a library: the newest alone
/// is linked.
const SINGLE: [&str; 4] = ["entries.c", "ranges.c", "modules.c", "mods.c"];

/// FNV-1a, the same in every build of this program.
pub fn hash(bytes: &[u8]) -> u64 {
    more(0xCBF2_9CE4_8422_2325, bytes)
}

fn more(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3))
}

/// what goes through it hashed as hash does.
struct Hashed<T> {
    inner: T,
    hash: u64,
}

impl<T> Hashed<T> {
    fn new(inner: T) -> Hashed<T> {
        Hashed { inner, hash: hash(b"") }
    }
}

impl<T: Read> Read for Hashed<T> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hash = more(self.hash, &buffer[..read]);
        Ok(read)
    }
}

impl<T: Write> Write for Hashed<T> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hash = more(self.hash, &bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// a file's hash, a piece at a time: a library is up to 250 MB.
pub fn hash_file(path: &Path) -> std::io::Result<u64> {
    let mut file = Hashed::new(std::fs::File::open(path)?);
    std::io::copy(&mut std::io::BufReader::with_capacity(1 << 20, &mut file), &mut std::io::sink())?;
    Ok(file.hash)
}

/// the packs in folder no list names gone: a build cut short left them.
pub fn tidy(folder: &Path, packs: &[(String, u64)]) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".pack") && !packs.iter().any(|(pack, _)| *pack == name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parts {
    /// the packs of objects, in the order they came, each with its hash: a
    /// build or a copy to the card cut short leaves a list with packs that
    /// aren't its own.
    pub packs: Vec<(String, u64)>,
    /// each generated function and what it was made from.
    pub functions: HashMap<String, u64>,
    /// each file compiled whole, the overrides and the tables.
    pub files: BTreeMap<String, u64>,
    /// the library linked from them.
    pub library: u64,
}

impl Parts {
    fn text(&self) -> String {
        let mut text = format!("{FORMAT}\nlibrary {:016x}\n", self.library);
        self.packs.iter().for_each(|(pack, hash)| text += &format!("pack {pack} {hash:016x}\n"));
        self.files.iter().for_each(|(name, hash)| text += &format!("file {name} {hash:016x}\n"));
        let functions: BTreeMap<&String, &u64> = self.functions.iter().collect();
        functions.iter().for_each(|(name, hash)| text += &format!("code {name} {hash:016x}\n"));
        text
    }

    fn read(text: &str) -> Option<Parts> {
        let mut lines = text.lines();
        if lines.next() != Some(FORMAT) {
            return None;
        }
        let mut parts = Parts::default();
        let number = |text: &str| u64::from_str_radix(text, 16).ok();
        for line in lines {
            match line.split(' ').collect::<Vec<_>>()[..] {
                ["library", hash] => parts.library = number(hash)?,
                ["pack", name, hash] => parts.packs.push((name.to_owned(), number(hash)?)),
                ["file", name, hash] => drop(parts.files.insert(name.to_owned(), number(hash)?)),
                ["code", name, hash] => drop(parts.functions.insert(name.to_owned(), number(hash)?)),
                _ => return None,
            }
        }
        Some(parts)
    }

    /// the parts in folder, none when there are none this can use.
    pub fn load(folder: &Path) -> Option<Parts> {
        let packed = std::fs::read(folder.join(LIST)).ok()?;
        let text = miniz_oxide::inflate::decompress_to_vec_zlib(&packed).ok()?;
        let parts = Parts::read(std::str::from_utf8(&text).ok()?)?;
        (!parts.packs.is_empty() && parts.packs.iter().all(|(pack, _)| folder.join(pack).is_file())).then_some(parts)
    }

    /// the list in folder, which its packs are in already, and what an
    /// earlier list held gone after it.
    pub fn save(&self, folder: &Path) -> Result<(), String> {
        let at = |path: &Path, error: std::io::Error| format!("{}, {error}", path.display());
        let (list, made) = (folder.join(LIST), folder.join("list.new"));
        std::fs::write(&made, miniz_oxide::deflate::compress_to_vec_zlib(self.text().as_bytes(), 6)).map_err(|e| at(&made, e))?;
        crate::swap::put(&made, &list)?;
        tidy(folder, &self.packs);
        Ok(())
    }

    /// the parts a build wrote down in its folder, before any pack.
    pub fn made(dir: &Path) -> Option<Parts> {
        Parts::read(&std::fs::read_to_string(dir.join(MADE)).ok()?)
    }

    pub fn write_made(&self, dir: &Path) -> Result<(), String> {
        std::fs::write(dir.join(MADE), self.text()).map_err(|e| format!("{}, {e}", dir.join(MADE).display()))
    }
}

/// the objects of sources in dir as one more pack in folder, each deflated
/// on its own, never over one there, which the list there may go by.
pub fn pack(dir: &Path, sources: &[String], folder: &Path) -> Result<(String, u64), String> {
    let there = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let next = there.filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".pack")?.parse::<u32>().ok()).max().map_or(0, |last| last + 1);
    let name = format!("{next:03}.pack");
    let to = &folder.join(&name);
    let at = |error: std::io::Error| format!("{}, {error}", to.display());
    std::fs::create_dir_all(folder).map_err(at)?;
    let mut out = Hashed::new(std::io::BufWriter::new(std::fs::File::create(to).map_err(at)?));
    for source in sources {
        let object = dir.join(source).with_extension("o");
        let bytes = std::fs::read(&object).map_err(|e| format!("{}, {e}", object.display()))?;
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 4);
        out.write_all(&(source.len() as u32).to_le_bytes()).map_err(at)?;
        out.write_all(source.as_bytes()).map_err(at)?;
        out.write_all(&(packed.len() as u64).to_le_bytes()).map_err(at)?;
        out.write_all(&packed).map_err(at)?;
    }
    let hash = out.hash;
    out.inner.into_inner().map_err(|e| at(e.into_error()))?.sync_all().map_err(at)?;
    Ok((name, hash))
}

/// a pack's objects written into dir, but those of the sources in without,
/// which its files compiled whole join, and where each went. one that isn't
/// all there or not the one with that hash is damaged.
fn unpack(pack: &Path, hash: u64, dir: &Path, without: &mut BTreeSet<String>) -> Result<Vec<PathBuf>, String> {
    let damaged = || format!("{} {DAMAGED}", pack.display());
    let mut from = Hashed::new(std::io::BufReader::new(std::fs::File::open(pack).map_err(|e| format!("{}, {e}", pack.display()))?));
    let mut objects = Vec::new();
    loop {
        let mut word = [0u8; 4];
        match from.read_exact(&mut word) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof && from.hash == hash => return Ok(objects),
            Err(_) => return Err(damaged()),
        }
        let mut name = vec![0u8; (u32::from_le_bytes(word) as usize).min(4096)];
        from.read_exact(&mut name).map_err(|_| damaged())?;
        let source = String::from_utf8(name).map_err(|_| damaged())?;
        let mut size = [0u8; 8];
        from.read_exact(&mut size).map_err(|_| damaged())?;
        let mut packed = Vec::new();
        from.by_ref().take(u64::from_le_bytes(size)).read_to_end(&mut packed).map_err(|_| damaged())?;
        if without.contains(&source) {
            continue;
        }
        if whole(&source) {
            without.insert(source.clone());
        }
        let object = miniz_oxide::inflate::decompress_to_vec_zlib(&packed).map_err(|_| damaged())?;
        // one folder for all, the name in it the source's, its folders too
        let to = dir.join(format!("{:04}-{}.o", objects.len(), source.replace(['/', '\\'], "-")));
        std::fs::write(&to, object).map_err(|e| format!("{}, {e}", to.display()))?;
        objects.push(to);
    }
}

/// the objects of parts in folder unpacked under dir, the newest pack's
/// first, as the linker takes the first of a name. a file compiled whole
/// comes once, not when fresh has it, and a table not when the library to
/// be, now, has none.
pub fn objects(folder: &Path, parts: &Parts, now: &Parts, fresh: &[String], dir: &Path) -> Result<Vec<PathBuf>, String> {
    let _ = std::fs::remove_dir_all(dir);
    let gone = SINGLE.iter().filter(|table| !now.files.contains_key(**table)).map(|table| (*table).to_owned());
    let mut without: BTreeSet<String> = fresh.iter().filter(|source| whole(source)).cloned().chain(gone).collect();
    let mut objects = Vec::new();
    for (pack, hash) in parts.packs.iter().rev() {
        let into = dir.join(pack.trim_end_matches(".pack"));
        std::fs::create_dir_all(&into).map_err(|e| format!("{}, {e}", into.display()))?;
        objects.extend(unpack(&folder.join(pack), *hash, &into, &mut without)?);
    }
    Ok(objects)
}

/// whether a source is compiled whole, an override or a table, rather than
/// function by function.
pub fn whole(source: &str) -> bool {
    source.starts_with("hand/") || SINGLE.contains(&source)
}

/// the header the generated C includes, taken apart, for a function's hash
/// to have only what the function goes by.
pub struct Header {
    /// what every function goes by: the types, the conditions, what this
    /// can't tell the name of.
    common: u64,
    /// the names common goes by.
    seeds: BTreeSet<String>,
    /// each macro, inline function and variable by its name, all of its
    /// forms, and the names it goes by.
    items: HashMap<String, (u64, BTreeSet<String>)>,
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
}

impl Header {
    pub fn new(text: &str) -> Header {
        let text = without_comments(text).replace("\\\n", " ");
        let mut header = Header { common: hash(b""), seeds: BTreeSet::new(), items: HashMap::new() };
        let mut bodies: HashMap<String, String> = HashMap::new();
        let mut lines = text.lines();
        // the conditions the lines are under, part of what each item is
        let mut under: Vec<String> = Vec::new();
        while let Some(line) = lines.next() {
            let directive = line.trim_start().strip_prefix('#').map(str::trim_start);
            match directive.map(|rest| rest.split_whitespace().next().unwrap_or("")) {
                Some("if" | "ifdef" | "ifndef") => {
                    under.push(line.trim().to_owned());
                    continue;
                }
                Some("else" | "elif") => {
                    under.last_mut().into_iter().for_each(|condition| *condition += line.trim());
                    continue;
                }
                Some("endif") => {
                    under.pop();
                    continue;
                }
                _ => {}
            }
            let mut item = line.to_owned();
            if directive.is_none() {
                // to where its brackets close, and a function to its body
                let open = |text: &str| {
                    let depth = |open: char, close: char| text.matches(open).count() > text.matches(close).count();
                    depth('{', '}') || depth('(', ')') || text.contains("static inline ") && !text.contains('{') && !text.trim_end().ends_with(';')
                };
                while open(&item) {
                    let Some(line) = lines.next() else { break };
                    item.push('\n');
                    item.push_str(line);
                }
            }
            if item.trim().is_empty() {
                continue;
            }
            let item = item + "\n" + &under.join(" ");
            for name in Header::names(&item, &bodies) {
                match name {
                    Some(name) => {
                        let (hash, goes_by) = header.items.entry(name.clone()).or_insert((hash(b""), BTreeSet::new()));
                        *hash = more(*hash, item.as_bytes());
                        goes_by.extend(words(&item).map(str::to_owned));
                        if item.starts_with("#define") {
                            bodies.insert(name, item.clone());
                        }
                    }
                    None => {
                        header.common = more(header.common, item.as_bytes());
                        header.seeds.extend(words(&item).map(str::to_owned));
                    }
                }
            }
        }
        header
    }

    /// the names an item of the header gives something, or None when it
    /// goes for everything.
    fn names(item: &str, macros: &HashMap<String, String>) -> Vec<Option<String>> {
        if let Some(rest) = item.strip_prefix("#define ").or_else(|| item.strip_prefix("#undef ")) {
            return vec![words(rest).next().map(str::to_owned)];
        }
        if item.starts_with('#') {
            return vec![None];
        }
        let head = item.split('{').next().unwrap_or(item);
        if head.contains("static inline ") && head.contains('(') {
            // name(...), or (name)(...) where a macro has the name too
            let before = head.split_once("static inline ").map_or(head, |(_, rest)| rest);
            let before = before.replacen(" (", " ", 1);
            return vec![before.split(['(', ')']).next().and_then(|before| words(before).last()).map(str::to_owned)];
        }
        if let Some((_, rest)) = head.split_once("extern ").filter(|_| !head.contains('(')) {
            return vec![rest.split(';').next().and_then(|rest| words(rest).last()).map(str::to_owned)];
        }
        // a macro that writes functions, RECOMP_STREX(8): the names it pastes
        let called = item.lines().next().and_then(|line| line.split_once('(')).filter(|(name, _)| macros.contains_key(*name));
        if let Some((name, rest)) = called {
            let body = &macros[name];
            let argument = rest.trim_end().trim_end_matches(';').trim_end_matches(')');
            let parameter = body.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |(parameter, _)| parameter.trim());
            let pasted: BTreeSet<String> = body.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '#').filter_map(|word| Some(format!("{}{argument}", word.strip_suffix(&format!("##{parameter}"))?))).collect();
            if !argument.contains(',') && !parameter.is_empty() && !pasted.is_empty() {
                return pasted.into_iter().map(Some).collect();
            }
        }
        vec![None]
    }

    /// what a C text was made from: itself and all of the header it goes by.
    pub fn hash(&self, text: &str) -> u64 {
        let mut reached: BTreeSet<&str> = BTreeSet::new();
        let mut left: Vec<&str> = words(text).chain(self.seeds.iter().map(String::as_str)).collect();
        while let Some(word) = left.pop() {
            if let Some((name, (_, goes_by))) = self.items.get_key_value(word) {
                if reached.insert(name) {
                    left.extend(goes_by.iter().map(String::as_str));
                }
            }
        }
        reached.iter().fold(more(self.common, text.as_bytes()), |hash, name| more(more(hash, name.as_bytes()), &self.items[*name].0.to_le_bytes()))
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "#ifndef H\n#define H\n#include <stdint.h>\ntypedef struct Context Context;\nstruct Context {\n    int r;\n};\n/* one, two */\n#define ONE 1\n#define TWICE(x) ((x) * 2)\nstatic inline int (add)(Context *ctx,\n                        int a) {\n    return a + ONE;\n}\n#ifdef FAST\nextern unsigned char shared;\n#define STORE(bits) \\\n    static inline int store##bits(Context *ctx) { \\\n        return shared + bits; \\\n    }\nSTORE(8)\n#else\nstatic inline int store8(Context *ctx) { return 0; }\n#endif\n#endif\n";

    /// a function's hash goes with what it uses of the header, however far
    /// down, and with nothing else of it.
    #[test]
    fn a_functions_hash_has_only_the_header_it_goes_by() {
        let functions = ["void a(Context *ctx) { add(ctx, 1); }", "void b(Context *ctx) { TWICE(2); }", "void c(Context *ctx) { store8(ctx); }", "void d(Context *ctx) { ctx->r = 1; }"];
        let hashes = |text: &str| functions.map(|function| Header::new(text).hash(function));
        let before = hashes(TEXT);
        let changed = |from: &str, to: &str| {
            assert!(TEXT.contains(from), "{from}");
            let after = hashes(&TEXT.replacen(from, to, 1));
            std::array::from_fn::<bool, 4, _>(|i| before[i] != after[i])
        };
        assert_eq!(changed("ONE 1", "ONE 3"), [true, false, false, false]);
        assert_eq!(changed("(x) * 2", "(x) + (x)"), [false, true, false, false]);
        assert_eq!(changed("a + ONE", "a - ONE"), [true, false, false, false]);
        assert_eq!(changed("shared + bits", "shared - bits"), [false, false, true, false]);
        assert_eq!(changed("unsigned char shared", "char shared"), [false, false, true, false]);
        assert_eq!(changed("return 0", "return 1"), [false, false, true, false]);
        assert_eq!(changed("#ifdef FAST", "#ifndef FAST"), [false, false, true, false]);
        assert_eq!(changed("int r;", "int r, s;"), [true; 4]);
        assert_eq!(changed("one, two", "three"), [false; 4]);
        assert_eq!(changed("#define ONE 1\n", "#define ONE 1\n#define NEW 5\n"), [false; 4]);
    }

    /// what recomp.h gives by name is found by it, or a change to it would
    /// go unseen: only the types and the include go for everything.
    #[test]
    fn the_real_header_comes_apart() {
        let header = Header::new(&format!("{}\n{}", crate::abi::HEADER, crate::codegen::around()));
        for name in ["mem_read8", "mem_write32", "swap8", "strex8", "strex64", "media_lane", "media_parallel", "RECOMP_FLAGS_DECL", "recomp_shared", "CALL", "RETURNED_T", "RECOMP_APART", "C_LE", "F_Z"] {
            assert!(header.items.contains_key(name), "{name}");
        }
        assert!(header.items["strex8"].1.contains("RECOMP_STREX") && header.items["RECOMP_STREX"].1.contains("recomp_shared") && header.items["swap8"].1.contains("RECOMP_ATOMIC"));
        // what each file of functions begins with is part of it too
        assert!(header.items["RECOMP_VIEW"].1.contains("view") && header.seeds.contains("RECOMP_APART"));
        assert!(!header.seeds.contains("strex8") && !header.seeds.contains("mem_read8"), "{:?}", header.seeds);
    }

    #[test]
    fn a_list_and_its_packs_come_back() {
        let dir = std::env::temp_dir().join(format!("pn-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (made, kept) = (dir.join("made"), dir.join("parts"));
        std::fs::create_dir_all(made.join("hand")).unwrap();
        for (name, text) in [("code000.o", "old code"), ("entries.o", "old entries"), ("hand/x.o", "old hand")] {
            std::fs::write(made.join(name), text).unwrap();
        }
        let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect::<Vec<String>>();
        assert_eq!(Parts::load(&kept), None);
        let mut parts = Parts { packs: Vec::new(), functions: [("f_1".to_owned(), 1), ("a_2".to_owned(), 2)].into(), files: [("entries.c".to_owned(), 3)].into(), library: 4 };
        parts.packs.push(pack(&made, &names(&["code000.c", "entries.c", "hand/x.c"]), &kept).unwrap());
        assert_eq!(parts.packs[0], ("000.pack".to_owned(), hash_file(&kept.join("000.pack")).unwrap()));
        parts.save(&kept).unwrap();
        assert_eq!(Parts::load(&kept).as_ref(), Some(&parts));

        std::fs::write(made.join("code000.o"), "new code").unwrap();
        std::fs::write(made.join("hand/x.o"), "new hand").unwrap();
        parts.packs.push(pack(&made, &names(&["code000.c", "hand/x.c"]), &kept).unwrap());
        assert_eq!(parts.packs[1].0, "001.pack");
        // one no list names goes with the next save, one it names stays
        std::fs::write(kept.join("007.pack"), "left").unwrap();
        parts.save(&kept).unwrap();
        assert!(!kept.join("007.pack").exists() && kept.join("000.pack").exists());
        let read = |now: &Parts, fresh: &[&str]| objects(&kept, &parts, now, &names(fresh), &dir.join("link")).unwrap().iter().map(|object| std::fs::read_to_string(object).unwrap()).collect::<Vec<_>>();
        // the newest first, a file compiled whole once, and not again
        assert_eq!(read(&parts, &[]), ["new code", "new hand", "old code", "old entries"]);
        assert_eq!(read(&parts, &["code000.c", "hand/x.c"]), ["new code", "old code", "old entries"]);
        // a table the library no longer has
        assert_eq!(read(&Parts::default(), &["hand/x.c"]), ["new code", "old code"]);

        // one cut short, between two objects too, and another build's under
        // its name are told from a full card
        let file = kept.join("001.pack");
        let (whole, other) = (std::fs::read(&file).unwrap(), std::fs::read(kept.join("000.pack")).unwrap());
        let first = 4 + 9 + 8 + u64::from_le_bytes(whole[13..21].try_into().unwrap()) as usize;
        for bytes in [&whole[..20], &whole[..first], &[], &other] {
            std::fs::write(&file, bytes).unwrap();
            assert!(objects(&kept, &parts, &parts, &[], &dir.join("link")).unwrap_err().ends_with(DAMAGED), "{}", bytes.len());
        }
        std::fs::write(&file, &whole).unwrap();
        assert!(objects(&kept, &parts, &parts, &[], &dir.join("link")).is_ok());

        // a pack that is gone leaves no parts to go by
        std::fs::remove_file(kept.join("001.pack")).unwrap();
        assert_eq!(Parts::load(&kept), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
