//! filters for the screens as other programs keep them: RetroArch's .glsl
//! and .slang files and its .glslp and .slangp presets of several, and the
//! one file shaders of Dolphin, Citra and Azahar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// what a pass's size goes by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    Source,
    Viewport,
    Absolute,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Wrap {
    #[default]
    Border,
    Edge,
    Repeat,
    Mirror,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Format {
    #[default]
    Plain,
    Float,
    Srgb,
}

#[derive(Debug, Clone)]
pub struct Pass {
    /// the vertex and the fragment stage, in the ways to try in turn.
    pub stages: Vec<[String; 2]>,
    /// the names it goes by in later passes besides its number.
    pub alias: String,
    /// how it reads what came before, none to go by Smooth scaling.
    pub linear: Option<bool>,
    pub wrap: Wrap,
    pub mipmap: bool,
    pub format: Format,
    /// across and down, none for the last pass over the whole viewport.
    pub scale: Option<[(Scale, f32); 2]>,
    /// FrameCount starts over after that many, 0 for never.
    pub frames: u32,
}

#[derive(Debug, Clone)]
pub struct Lookup {
    pub name: String,
    pub path: PathBuf,
    pub linear: bool,
    pub wrap: Wrap,
    pub mipmap: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Preset {
    pub passes: Vec<Pass>,
    pub lookups: Vec<Lookup>,
    /// every parameter's value, the preset's over the files' own.
    pub values: HashMap<String, f32>,
    /// named as .slang files name what they are given rather than .glsl.
    pub slang: bool,
    /// the pass .glsl files call Feedback.
    pub feedback: usize,
}

/// no pass, file or chain of files is anywhere near these.
const MOST_PASSES: usize = 64;
const MOST_BYTES: u64 = 4 << 20;
const DEEPEST: usize = 16;

/// the extensions of the files taken, in a folder of them.
pub const EXTENSIONS: [&str; 4] = ["glslp", "slangp", "glsl", "slang"];

const COPY: &str = "#if defined(VERTEX)
in vec4 VertexCoord;
in vec2 TexCoord;
out vec2 at;
uniform mat4 MVPMatrix;
void main() {
    gl_Position = MVPMatrix * VertexCoord;
    at = TexCoord;
}
#elif defined(FRAGMENT)
in vec2 at;
out vec4 color;
uniform sampler2D Texture;
uniform sampler2D Source;
void main() {
    color = texture(FROM, at);
}
#endif
";

/// Dolphin's, Citra's and Azahar's names for what their shaders are given.
const DOLPHIN: &str = "in vec2 at_;
out vec4 color_;
uniform sampler2D Source;
uniform vec4 SourceSize;
uniform vec4 OutputSize;
uniform uint FrameCount;
#define float2 vec2
#define float3 vec3
#define float4 vec4
#define uint2 uvec2
#define uint3 uvec3
#define uint4 uvec4
#define int2 ivec2
#define int3 ivec3
#define int4 ivec4
#define frac fract
#define lerp mix
#define saturate(x) clamp(x, 0.0, 1.0)
#define layer 0
#define color_texture Source
#define color_texture_r Source
#define frag_tex_coord at_
#define i_resolution SourceSize
#define o_resolution OutputSize
vec4 Sample() { return texture(Source, at_); }
vec4 SampleLocation(vec2 location) { return texture(Source, location); }
vec4 SampleLayer(int other) { return texture(Source, at_); }
#define SampleOffset(offset) textureOffset(Source, at_, offset)
#define SampleFetch(location) texelFetch(Source, location, 0)
vec2 GetResolution() { return SourceSize.xy; }
vec2 GetInvResolution() { return SourceSize.zw; }
vec2 GetIResolution() { return SourceSize.xy; }
vec2 GetIInvResolution() { return SourceSize.zw; }
vec2 GetWindowResolution() { return OutputSize.xy; }
vec2 GetInvWindowResolution() { return OutputSize.zw; }
vec2 GetOResolution() { return OutputSize.xy; }
vec2 GetOInvResolution() { return OutputSize.zw; }
vec2 GetCoordinates() { return at_; }
float GetTime() { return float(FrameCount) / 60.0; }
void SetOutput(vec4 color) { color_ = color; }
";

const DOLPHIN_VERTEX: &str = "in vec4 Position;
in vec2 TexCoord;
out vec2 at_;
uniform mat4 MVP;
void main() {
    gl_Position = MVP * Position;
    at_ = TexCoord;
}
";

/// for the files written for desktops' looser rules, where the driver has it.
const HEADER: &str = "#version 310 es
#extension GL_EXT_shader_implicit_conversions : enable
#extension GL_EXT_shader_non_constant_global_initializers : enable
#extension GL_EXT_gpu_shader5 : enable
";
const PRECISION: &str = "precision highp float;
precision highp int;
precision highp sampler2D;
";

fn read(path: &Path) -> Result<String, String> {
    let named = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if std::fs::metadata(path).map_err(|error| named(&error))?.len() > MOST_BYTES {
        return Err(named(&"too big"));
    }
    Ok(String::from_utf8_lossy(&std::fs::read(path).map_err(|error| named(&error))?).replace("\r\n", "\n"))
}

/// a path out of a file in from, Windows's way of writing it too.
fn beside(from: &Path, path: &str) -> PathBuf {
    from.parent().unwrap_or(Path::new("")).join(path.trim().replace('\\', "/"))
}

/// a directive's rest when the line is one, `#pragma stage` for one.
fn directive<'a>(line: &'a str, words: &[&str]) -> Option<&'a str> {
    let mut rest = line.trim_start().strip_prefix('#')?;
    for word in words {
        rest = rest.trim_start().strip_prefix(word)?;
        if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
    }
    Some(rest.trim())
}

/// a file with the ones it includes in their places.
fn whole(path: &Path, depth: usize) -> Result<String, String> {
    if depth > DEEPEST {
        return Err(format!("{}: includes go too deep", path.display()));
    }
    let mut out = String::new();
    for line in read(path)?.lines() {
        match directive(line, &["include"]).and_then(|rest| rest.split('"').nth(1)) {
            Some(other) => out += &whole(&beside(path, other), depth + 1)?,
            None => out += line,
        }
        out.push('\n');
        if out.len() as u64 > MOST_BYTES {
            return Err(format!("{}: too big with what it includes", path.display()));
        }
    }
    Ok(out)
}

/// a `#pragma parameter NAME "words" default least most step`'s name and
/// default.
fn parameters(source: &str) -> impl Iterator<Item = (String, f32)> + '_ {
    source.lines().filter_map(|line| {
        let rest = directive(line, &["pragma", "parameter"])?;
        let name = rest.split_whitespace().next()?;
        let default = rest.rsplit_once('"')?.1.split_whitespace().next()?;
        Some((name.to_owned(), default.trim_end_matches('f').parse().ok()?))
    })
}

/// the two stages of a .glsl, in one source told apart by VERTEX and
/// FRAGMENT, as the newer dialect and as the older. A version line has to be
/// the first, so the file's own goes: the ones with both ask __VERSION__.
fn glsl(source: &str) -> Vec<[String; 2]> {
    let modern = source.contains("__VERSION__") || source.lines().filter_map(|line| directive(line, &["version"])).any(|version| version != "100");
    let body: String = source.lines().filter(|line| !["version", "pragma"].iter().any(|word| directive(line, &[word]).is_some())).flat_map(|line| [line, "\n"]).collect();
    let stages = |header: &str, precision: &str, body: &str| ["VERTEX", "FRAGMENT"].map(|stage| format!("{header}#define {stage}\n#define PARAMETER_UNIFORM\n{precision}{body}"));
    let mut ways = Vec::new();
    if modern {
        let body = eased(&body);
        ways.push(stages(HEADER, PRECISION, &body));
        ways.extend(settled(&body).map(|body| stages(HEADER, PRECISION, &body)));
    }
    ways.push(stages("#version 100\n", "precision highp float;\nprecision highp int;\n", &body));
    ways
}

/// the two stages of a .slang, which are Vulkan's GLSL: its blocks of
/// uniforms turned into structs, its sampler bindings left out.
fn slang(source: &str) -> Vec<[String; 2]> {
    let mut stages = [String::new(), String::new()];
    let mut stage = None;
    for line in source.lines() {
        if let Some(name) = directive(line, &["pragma", "stage"]) {
            stage = Some(usize::from(!name.starts_with("vertex")));
            continue;
        }
        if ["version", "pragma", "extension"].iter().any(|word| directive(line, &[word]).is_some()) {
            continue;
        }
        for (_, text) in stages.iter_mut().enumerate().filter(|(index, _)| stage.is_none_or(|stage| stage == *index)) {
            *text += line;
            text.push('\n');
        }
    }
    let stages = stages.map(|text| eased(&unbound(&text)));
    let whole = |stages: &[String; 2]| stages.each_ref().map(|text| format!("{HEADER}{PRECISION}{text}"));
    let moved = stages.each_ref().map(|text| settled(text));
    let mut ways = vec![whole(&stages)];
    if moved.iter().any(Option::is_some) {
        let mut stages = stages.into_iter();
        ways.push(whole(&moved.map(|moved| stages.next().map(|stage| moved.unwrap_or(stage)).unwrap_or_default())));
    }
    ways
}

/// the source without its comments, each a space.
fn bare(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("//").into_iter().chain(rest.find("/*")).min() {
        let (before, comment) = rest.split_at(at);
        out += before;
        out.push(' ');
        rest = if comment.starts_with("//") { comment.find('\n').map_or("", |end| &comment[end..]) } else { comment[2..].split_once("*/").map_or("", |(_, after)| after) };
    }
    out + rest
}

/// what OpenGL ES has no short way to write, written out: lists in braces,
/// and a number in each part of a vector, `a.xx`. Constants some sources
/// turn into variables are constants again, and the one word it keeps for
/// itself that Vulkan doesn't is another.
fn eased(source: &str) -> String {
    let source: String = bare(source).split_inclusive('\n').filter(|line| directive(line, &["extension"]).is_none() && directive(line, &["define", "const"]).is_none_or(|rest| !rest.is_empty())).collect();
    let source = source.replace(" packed", " packed_").replace("(packed", "(packed_");
    let mut out = String::with_capacity(source.len());
    let mut rest = source.as_str();
    while let Some(at) = rest.find('{') {
        let (before, list) = rest.split_at(at);
        out += before;
        // `kind name[size] = {` or `kind[size] name = {`, the size and the
        // kind together
        let kind = before.trim_end().strip_suffix('=').and_then(|left| {
            let left = left[left.trim_end().rfind([';', '{', '}', '\n']).map_or(0, |end| end + 1)..].trim();
            let (open, close) = (left.find('[').unwrap_or(left.len()), left.rfind(']').map_or(left.len(), |close| close + 1));
            let names: Vec<&str> = words(left.get(..open)?).chain(words(left.get(close..)?)).collect();
            Some(format!("{}{}", names.get(names.len().checked_sub(2)?)?, left.get(open..close)?))
        });
        let end = kind.as_ref().and_then(|_| closing(list));
        let (Some(kind), Some(end)) = (kind, end) else {
            out.push('{');
            rest = &list[1..];
            continue;
        };
        out += &listed(&list[1..end], &kind);
        rest = &list[end + 1..];
    }
    spread(&(out + rest))
}

/// where the list's first brace closes.
fn closing(list: &str) -> Option<usize> {
    let mut depth = 0;
    list.char_indices().find_map(|(at, c)| {
        depth += i32::from(c == '{') - i32::from(c == '}');
        (depth == 0).then_some(at)
    })
}

/// a list's parts as the kind made from them, lists within as the kind with
/// a size less.
fn listed(parts: &str, kind: &str) -> String {
    let inner = kind.split_once('[').map_or(kind.to_owned(), |(name, sizes)| format!("{name}{}", sizes.split_once(']').map_or("", |(_, rest)| rest).trim()));
    let mut out = format!("{kind}(");
    let mut rest = parts;
    while let Some((before, list)) = rest.find('{').map(|at| rest.split_at(at)) {
        let Some(end) = closing(list) else { break };
        out += before;
        out += &listed(&list[1..end], &inner);
        rest = &list[end + 1..];
    }
    // a comma after the last is fine in braces alone
    out += rest.trim_end().strip_suffix(',').unwrap_or(rest);
    out + ")"
}

/// `a.xx`, which a lone number has no parts for, as a function's of it, and
/// `0.5.xx` as `vec2(0.5)`, a constant still.
fn spread(source: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    let mut used = [false; 5];
    while let Some(at) = rest.find(".x") {
        let (before, after) = rest.split_at(at);
        out += before;
        let size = after[1..].chars().take_while(|&c| c == 'x').count();
        rest = &after[1 + size..];
        let number = out.len() - out.chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').count();
        let start = spread_from(&out);
        // one part alone is a vector's but for a number behind a macro
        let next = rest.trim_start();
        let set = next.starts_with('=') && !next.starts_with("==") || ["+=", "-=", "*=", "/="].iter().any(|set| next.starts_with(set));
        let macros = || !set && source.contains(&format!("#define {} ", &out[start..]));
        if size > 4 || rest.starts_with(part) || start == out.len() || size == 1 && !macros() {
            out += &after[..1 + size];
        } else if number == start {
            out = format!("{}vec{size}({})", &out[..start], &out[start..]);
        } else {
            used[size] = true;
            out = format!("{}part{size}_({})", &out[..start], &out[start..]);
        }
    }
    let functions = (1..5).filter(|&size| used[size]).flat_map(|size| {
        let made = if size == 1 { "float".to_owned() } else { format!("vec{size}") };
        let of = move |kind: &str, value: &str| format!("{made} part{size}_({kind} a) {{ return {made}({value}); }}\n");
        [of("float", "a"), of("vec2", "a.x"), of("vec3", "a.x"), of("vec4", "a.x")]
    });
    functions.collect::<String>() + &out + rest
}

/// where what a `.` at the end goes after starts: a name, a call, brackets or
/// parts of them.
fn spread_from(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut at = bytes.len();
    loop {
        if at > 0 && matches!(bytes[at - 1], b')' | b']') {
            let mut depth = 0;
            while at > 0 {
                at -= 1;
                depth += i32::from(matches!(bytes[at], b')' | b']')) - i32::from(matches!(bytes[at], b'(' | b'['));
                if depth == 0 {
                    break;
                }
            }
            if at > 0 && matches!(bytes[at - 1], b')' | b']') {
                continue;
            }
        }
        while at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
            at -= 1;
        }
        if at > 0 && bytes[at - 1] == b'.' {
            at -= 1;
        } else {
            return at;
        }
    }
}

/// the words in a source, the numbers left out.
fn words(source: &str) -> impl Iterator<Item = &str> {
    source.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|word| word.starts_with(|c: char| c.is_alphabetic() || c == '_'))
}

/// a source's statements outside any braces, by where each starts and ends,
/// the semicolon left out. Preprocessor lines and functions come between.
fn statements(source: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = source.as_bytes();
    let (mut found, mut depth, mut start, mut at) = (Vec::new(), 0usize, 0, 0);
    let mut fresh = true;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if fresh && rest[0] == b'#' {
            let mut end = 0;
            while let Some(line) = rest[end..].iter().position(|&byte| byte == b'\n') {
                end += line + 1;
                if !rest[..end - 1].ends_with(b"\\") {
                    break;
                }
            }
            at += if end == 0 { rest.len() } else { end };
            if depth == 0 {
                start = at;
            }
            continue;
        }
        match rest[0] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                // a function's end, where a value's braces go on to a ;
                if depth == 0 && !source[start..at].split('{').next().unwrap_or_default().contains('=') {
                    start = at + 1;
                }
            }
            b';' if depth == 0 => {
                found.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
        fresh = rest[0] == b'\n' || fresh && rest[0].is_ascii_whitespace();
        at += 1;
    }
    found
}

/// the source, its comments gone, with the globals that start as more than a
/// constant, which OpenGL ES won't have, given what they start as once main
/// does. None without any.
fn settled(source: &str) -> Option<String> {
    let macros: Vec<(&str, &str)> = source.lines().filter_map(|line| directive(line, &["define"])).filter_map(|rest| Some((words(rest).next()?, rest))).collect();
    let mut changing: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    let mut late: Vec<&str> = Vec::new();
    let all = statements(source);
    // what the functions are called, as the text before their brackets
    for (index, _) in source.match_indices('{') {
        if let Some(name) = source[..index].trim_end().strip_suffix(')').and_then(|before| words(&before[..before.rfind('(')?]).last()) {
            changing.insert(name);
        }
    }
    for range in all {
        let text = &source[range.clone()];
        let Some((kind, parts)) = declared(text) else {
            if !text.contains('=') {
                changing.extend(words(text).last());
            }
            continue;
        };
        let constant = words(text).take(2).any(|word| word == "const");
        let mut here = String::new();
        let mut any = false;
        for (name, size, value) in parts {
            loop {
                let more: Vec<&str> = macros.iter().filter(|(name, body)| !changing.contains(name) && words(body).skip(1).any(|word| changing.contains(word))).map(|(name, _)| *name).collect();
                if more.is_empty() {
                    break;
                }
                changing.extend(more);
            }
            if words(value).any(|word| changing.contains(word)) {
                here += &format!("\n{kind} {name}{size};\nvoid {name}_() {{ {name} = {value}; }}\n#define {name}_late\n");
                any = true;
                changing.insert(name);
                if !late.contains(&name) {
                    late.push(name);
                }
            } else {
                here += &format!("{}{kind} {name}{size} = {value};", if constant { "const " } else { "" });
                if !constant {
                    changing.insert(name);
                }
            }
        }
        if any {
            let start = range.start + text.len() - text.trim_start().len();
            out += &source[copied..start];
            out += &here;
            copied = (range.end + 1).min(source.len());
        }
    }
    let (out, freed) = unfixed(&(out + &source[copied..]));
    // which of them there are goes by the source's own #if
    let starts: String = late.iter().map(|name| format!("\n#ifdef {name}_late\n{name}_();\n#endif\n")).collect();
    let mut parts = out.split("void main");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let body = part.find('{').map_or(0, |open| open + 1);
        out += &format!("void main{}{}{}", &part[..body], if body > 0 { &starts } else { "" }, &part[body..]);
    }
    (freed || !late.is_empty()).then_some(out)
}

/// the source with the constants in its functions as plain variables, which
/// may start as more than a constant, those that are a list's size kept, and
/// whether there were any. So are the ones macros write.
fn unfixed(source: &str) -> (String, bool) {
    let mut out = String::with_capacity(source.len());
    let (mut depth, mut any, mut defining) = (0i32, false, false);
    for line in source.split_inclusive('\n') {
        let text = line.trim_start();
        defining |= directive(line, &["define"]).is_some();
        if defining {
            any |= line.contains("const ");
            out += &line.replace("const ", "");
            defining = line.trim_end().ends_with('\\');
            continue;
        }
        let kind = text.strip_prefix("static ").unwrap_or(text).trim_start().strip_prefix("const ").map(str::trim_start);
        match kind.filter(|kind| depth > 0 && !words(kind).nth(1).is_some_and(|name| source.contains(&format!("[{name}]")))) {
            Some(kind) => {
                out += &line[..line.len() - text.len()];
                out += kind;
                any = true;
            }
            None => out += line,
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
    }
    (out, any)
}

/// a name, the brackets after it and what it starts as.
type Start<'a> = (&'a str, &'a str, &'a str);

/// `const float a = 1.0, b[2] = float[2](1.0, 2.0)`'s type and each of its
/// parts, none for a statement that isn't such.
fn declared(text: &str) -> Option<(&str, Vec<Start<'_>>)> {
    let mut rest = text.trim();
    for word in ["static ", "const "] {
        rest = rest.strip_prefix(word).unwrap_or(rest).trim_start();
    }
    for precision in ["highp ", "mediump ", "lowp ", "COMPAT_PRECISION "] {
        rest = rest.strip_prefix(precision).unwrap_or(rest).trim_start();
    }
    let kind = words(rest).next().filter(|kind| rest.starts_with(kind))?;
    if ["uniform", "in", "out", "layout", "attribute", "varying", "struct", "precision", "flat"].contains(&kind) || kind.starts_with("COMPAT") {
        return None;
    }
    let mut parts = Vec::new();
    let mut depth = 0;
    let body = &rest[kind.len()..];
    let mut start = 0;
    for (at, c) in body.char_indices().chain([(body.len(), ',')]) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                let (name, value) = body[start..at].split_once('=')?;
                let name = name.trim();
                let (name, size) = name.split_at(name.find('[').unwrap_or(name.len()));
                let name = name.trim();
                if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    return None;
                }
                parts.push((name, size, value.trim()));
                start = at + 1;
            }
            _ => {}
        }
    }
    Some((kind, parts))
}

/// the source without Vulkan's layouts, locations alone kept.
fn unbound(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("layout") {
        let (before, after) = rest.split_at(at);
        out += before;
        let body = after["layout".len()..].trim_start();
        let bound = body.strip_prefix('(').and_then(|body| body.split_once(')')).filter(|(inside, _)| ["set", "binding", "push_constant", "std140", "std430"].iter().any(|word| inside.contains(word)));
        let Some((_, after_layout)) = bound.filter(|_| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_')) else {
            out += "layout";
            rest = &after["layout".len()..];
            continue;
        };
        rest = after_layout;
        // a block, its members as a struct's, or as themselves where the
        // block has no name of its own to reach them by
        let Some((name, members, instance, end)) = block(after_layout) else { continue };
        let members: String = members.split_inclusive(';').map(|member| member.trim_start().strip_prefix("layout").and_then(|member| member.split_once(')')).map_or(member, |(_, member)| member)).collect();
        if instance.is_empty() {
            out.extend(members.split_inclusive(';').filter(|member| member.contains(';')).map(|member| {
                let at = member.find(|c: char| c.is_alphabetic()).unwrap_or(0);
                format!("{}uniform {}", &member[..at], &member[at..])
            }));
        } else {
            out += &format!("struct {name}_ {{{members}}};\nuniform {name}_ {instance};");
        }
        rest = end;
    }
    out + rest
}

/// ` uniform Name { members } instance;`'s parts and what comes after.
fn block(source: &str) -> Option<(&str, &str, &str, &str)> {
    let (name, rest) = source.trim_start().strip_prefix("uniform")?.split_once('{')?;
    let (members, rest) = rest.split_once('}')?;
    let (instance, rest) = rest.split_once(';')?;
    let (name, instance) = (name.trim(), instance.trim());
    let word = |text: &str| text.chars().all(|c| c.is_alphanumeric() || c == '_');
    (!name.is_empty() && word(name) && word(instance)).then_some((name, members, instance, rest))
}

/// a Dolphin shader with its options at their defaults.
fn dolphin(source: &str) -> Vec<[String; 2]> {
    let mut options = Vec::new();
    if let Some((_, rest)) = source.split_once("[configuration]") {
        let mut name = None;
        for line in rest.split("[/configuration]").next().unwrap_or_default().lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match (key.trim(), value.trim()) {
                ("OptionName", value) => name = Some(value.to_owned()),
                ("DefaultValue", value) => {
                    let values: Vec<f32> = value.split(',').map(|part| match part.trim() {
                        "True" | "true" => 1.0,
                        part => part.trim_end_matches('f').parse().unwrap_or(0.0),
                    }).collect();
                    options.extend(name.take().map(|name| (name, values)));
                }
                _ => {}
            }
        }
    }
    let mut given = String::new();
    if !options.is_empty() {
        let kind = |values: &[f32]| if values.len() > 1 { format!("vec{}", values.len().min(4)) } else { "float".to_owned() };
        let members: String = options.iter().map(|(name, values)| format!("{} {name}; ", kind(values))).collect();
        let values: Vec<String> = options.iter().map(|(_, values)| format!("{}({})", kind(values), values.iter().take(4).map(|value| format!("{value:?}")).collect::<Vec<_>>().join(", "))).collect();
        given = format!("struct Options_ {{ {members}}};\nconst Options_ options_ = Options_({});\n#define GetOption(x) (options_.x)\n#define OptionEnabled(x) (options_.x != 0.0)\n", values.join(", "));
    }
    let body: String = source.lines().filter(|line| directive(line, &["version"]).is_none()).flat_map(|line| [line, "\n"]).collect();
    vec![[format!("{HEADER}{PRECISION}{DOLPHIN_VERTEX}"), format!("{HEADER}{PRECISION}{DOLPHIN}{given}{}", eased(&body))]]
}

fn copy(slang: bool) -> Vec<[String; 2]> {
    let body = COPY.replace("uniform sampler2D Texture;\nuniform sampler2D Source;", &format!("uniform sampler2D {0};", if slang { "Source" } else { "Texture" })).replace("FROM", if slang { "Source" } else { "Texture" });
    let body = if slang { body.replace("MVPMatrix", "MVP").replace("VertexCoord", "Position") } else { body };
    vec![["VERTEX", "FRAGMENT"].map(|stage| format!("{HEADER}#define {stage}\n{PRECISION}{body}"))]
}

fn pass(stages: Vec<[String; 2]>) -> Pass {
    Pass { stages, alias: String::new(), linear: None, wrap: Wrap::default(), mipmap: false, format: Format::Plain, scale: None, frames: 0 }
}

/// one file's pass, and whether it names things as .slang does.
fn file(path: &Path, values: &mut HashMap<String, f32>) -> Result<(Pass, bool), String> {
    let is_slang = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("slang"));
    let source = whole(path, 0)?;
    values.extend(parameters(&source));
    let mut built = if is_slang {
        pass(slang(&source))
    } else {
        return Ok(one(&source));
    };
    for line in source.lines() {
        if let Some(name) = directive(line, &["pragma", "name"]) {
            built.alias = name.to_owned();
        }
        if let Some(format) = directive(line, &["pragma", "format"]) {
            built.format = if format.contains("SFLOAT") { Format::Float } else if format.contains("SRGB") { Format::Srgb } else { Format::Plain };
        }
    }
    Ok((built, true))
}

/// the pass of a source in one of the other two dialects.
fn one(source: &str) -> (Pass, bool) {
    if source.contains("SetOutput") && !source.contains("VERTEX") {
        return (pass(dolphin(source)), true);
    }
    (pass(glsl(source)), false)
}

impl Preset {
    /// a .glsl's source as a filter of one pass.
    pub fn of_source(source: &str) -> Preset {
        let (pass, slang) = one(source);
        Preset { passes: vec![pass], values: parameters(source).collect(), slang, ..Preset::default() }
    }

    pub fn load(path: &Path) -> Result<Preset, String> {
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !extension.ends_with('p') {
            let mut values = HashMap::new();
            let (pass, slang) = file(path, &mut values)?;
            return Ok(Preset { passes: vec![pass], values, slang, ..Preset::default() });
        }
        let mut keys = HashMap::new();
        settings(path, &mut keys, 0)?;
        let text = |key: &str| keys.get(key).map(|(value, _): &(String, PathBuf)| value.as_str()).filter(|value| !value.is_empty());
        let number = |key: &str| text(key).and_then(|value| value.trim_end_matches('f').parse::<f32>().ok());
        let on = |key: &str| text(key).map(|value| value.eq_ignore_ascii_case("true") || value == "1");
        let wrap = |key: &str| match text(key) {
            Some("clamp_to_edge") => Wrap::Edge,
            Some("repeat") => Wrap::Repeat,
            Some("mirrored_repeat") => Wrap::Mirror,
            _ => Wrap::Border,
        };
        let count = number("shaders").ok_or("no shaders in the preset")? as usize;
        if count == 0 || count > MOST_PASSES {
            return Err(format!("{count} shaders"));
        }
        let mut preset = Preset { slang: extension == "slangp", feedback: number("feedback_pass").unwrap_or(0.0) as usize, ..Preset::default() };
        for index in 0..count {
            let (shader, from) = keys.get(&format!("shader{index}")).ok_or(format!("no shader{index}"))?;
            let (mut pass, slang) = file(&beside(from, shader), &mut preset.values)?;
            if slang != preset.slang {
                return Err(format!("{shader} is not of the preset's kind"));
            }
            if let Some(alias) = text(&format!("alias{index}")) {
                pass.alias = alias.to_owned();
            }
            pass.linear = on(&format!("filter_linear{index}"));
            pass.wrap = wrap(&format!("wrap_mode{index}"));
            pass.mipmap = on(&format!("mipmap_input{index}")) == Some(true);
            pass.frames = number(&format!("frame_count_mod{index}")).unwrap_or(0.0) as u32;
            if on(&format!("float_framebuffer{index}")) == Some(true) {
                pass.format = Format::Float;
            } else if on(&format!("srgb_framebuffer{index}")) == Some(true) {
                pass.format = Format::Srgb;
            }
            let side = |side: &str| {
                let kind = text(&format!("scale_type{side}{index}")).or(text(&format!("scale_type{index}")));
                let by = number(&format!("scale{side}{index}")).or(number(&format!("scale{index}")));
                let kind = match kind {
                    Some("viewport") => Scale::Viewport,
                    Some("absolute") => Scale::Absolute,
                    Some(_) => Scale::Source,
                    None => by.map(|_| Scale::Source)?,
                };
                Some((kind, by.unwrap_or(1.0)))
            };
            // without a size the last is over the viewport, the others as
            // big as what they read
            let (x, y) = (side("_x"), side("_y"));
            pass.scale = match (x, y) {
                (None, None) if index + 1 == count => None,
                (x, y) => Some([x, y].map(|side| side.unwrap_or((Scale::Source, 1.0)))),
            };
            preset.passes.push(pass);
        }
        // the last one at a size of its own is scaled to the viewport after
        if preset.passes[count - 1].scale.is_some_and(|scale| scale != [(Scale::Viewport, 1.0); 2]) {
            preset.passes.push(pass(copy(preset.slang)));
        } else {
            preset.passes[count - 1].scale = None;
        }
        for name in text("textures").into_iter().flat_map(|names| names.split(';')).map(str::trim).filter(|name| !name.is_empty()) {
            let (path, from) = keys.get(name).ok_or(format!("no {name}"))?;
            preset.lookups.push(Lookup {
                name: name.to_owned(),
                path: beside(from, path),
                linear: on(&format!("{name}_linear")).unwrap_or(false),
                wrap: wrap(&format!("{name}_wrap_mode")),
                mipmap: on(&format!("{name}_mipmap")) == Some(true),
            });
        }
        for (name, value) in &mut preset.values {
            *value = number(name).unwrap_or(*value);
        }
        Ok(preset)
    }
}

/// a preset's `key = "value"` lines, each with the file it is from, the ones
/// of the presets it is made from under its own.
fn settings(path: &Path, keys: &mut HashMap<String, (String, PathBuf)>, depth: usize) -> Result<(), String> {
    if depth > DEEPEST {
        return Err(format!("{}: made from presets too deep", path.display()));
    }
    let text = read(path)?;
    for line in text.lines() {
        if let Some(other) = directive(line, &["reference"]) {
            settings(&beside(path, other.trim_matches('"')), keys, depth + 1)?;
        }
    }
    for line in text.lines().map(str::trim).filter(|line| !line.starts_with(['#', '/'])) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        let value = match value.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next().unwrap_or_default(),
            None => value.split(['#', ' ', '\t']).next().unwrap_or_default().split("//").next().unwrap_or_default(),
        };
        keys.insert(key.trim().to_owned(), (value.to_owned(), path.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glsl_comes_apart_into_its_stages() {
        let file = "#version 130\n#pragma parameter LINE \"Line depth\" 0.25 0.0 1.0 0.05\n#if defined(VERTEX)\n#elif defined(FRAGMENT)\n#endif\n";
        let preset = Preset::of_source(file);
        assert_eq!(preset.values["LINE"], 0.25);
        let pass = &preset.passes[0];
        let [vertex, fragment] = &pass.stages[0];
        assert!(vertex.starts_with("#version 310 es\n") && vertex.contains("#define VERTEX\n") && !vertex.contains("130"));
        assert!(fragment.contains("#define FRAGMENT\n"));
        assert!(pass.stages[1][0].starts_with("#version 100\n"));
        let old = Preset::of_source("void main() {}");
        assert!(old.passes[0].stages.len() == 1 && old.passes[0].stages[0][0].starts_with("#version 100\n"));
    }

    #[test]
    fn vulkans_blocks_become_structs() {
        let out = unbound("layout(push_constant) uniform Push\n{\n   vec4 SourceSize;\n} params;\nlayout(location = 0) in vec4 Position;\nlayout(set = 0, binding = 2) uniform sampler2D Source;\nlayout(std140, set = 0, binding = 0) uniform UBO { mat4 MVP; float x; };\n");
        assert!(out.contains("struct Push_ {\n   vec4 SourceSize;\n};\nuniform Push_ params;"), "{out}");
        assert!(out.contains("layout(location = 0) in vec4 Position;") && out.contains(" uniform sampler2D Source;"), "{out}");
        assert!(out.contains("uniform mat4 MVP;") && out.contains("uniform float x;") && !out.contains("binding"), "{out}");
    }

    /// a global started from a uniform is read through a function, one that
    /// is a constant stays, and so does what is in the functions.
    #[test]
    fn globals_that_are_not_constants_move() {
        let source = "uniform float GAIN;\n#define TWICE (GAIN * 2.0)\nconst float a = 1.0, b = a;\n/* c */ float c = TWICE;\nvec2 d = vec2(c, b);\nfloat f(float x) { return 1.0; }\nconst float g = f(2.0);\nfloat list[2] = float[2](GAIN, 1.0);\nvoid main() { float h = GAIN; }\n";
        let out = settled(&eased(source)).unwrap();
        for kept in ["const float a = 1.0, b = a;", "float c;\nvoid c_() { c = TWICE; }\n#define c_late\n", "void d_() { d = vec2(c, b); }", "void g_() { g = f(2.0); }", "float list[2];\nvoid list_() { list = float[2](GAIN, 1.0); }", "void main() {\n#ifdef c_late\nc_();\n#endif\n\n#ifdef d_late", "#endif\n float h = GAIN; }"] {
            assert!(out.contains(kept), "{kept} in {out}");
        }
        assert_eq!(settled("const float a = 1.0;\nvoid main() {}\n"), None);
    }

    #[test]
    fn short_ways_are_written_out() {
        let out = eased("const float a[2] = { 1.0, b.x, }; // { c }\nint d[2][2] = {{1, 2}, {3, 4}};\nvec2[2] c = {e, f};\n#define const\nvoid main() { if (a == 1) { c = 0.5.xx + d.g(1, h[2]).xx * sqrt(e).x; } }\n");
        let (functions, out) = out.split_once("const").unwrap();
        assert!(functions.starts_with("vec2 part2_(float a) { return vec2(a); }\n") && functions.lines().count() == 4, "{functions}");
        assert_eq!(out, " float a[2] = float[2]( 1.0, b.x);  \nint d[2][2] = int[2][2](int[2](1, 2), int[2](3, 4));\nvec2[2] c = vec2[2](e, f);\nvoid main() { if (a == 1) { c = vec2(0.5) + part2_(d.g(1, h[2])) * sqrt(e).x; } }\n");
        let out = settled("void f(float x) {\n  const float y = x * 2.0;\n  const int n = 2;\n  float z[n];\n}\n").unwrap();
        assert!(out.contains("  float y = x") && out.contains("  const int n"), "{out}");
    }

    #[test]
    fn a_preset_reads_as_retroarch_would() {
        let dir = std::env::temp_dir().join(format!("pn-preset-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("shaders")).unwrap();
        std::fs::write(dir.join("shaders/a.slang"), "#version 450\n#pragma name FIRST\n#pragma format R16G16B16A16_SFLOAT\n#pragma parameter GAIN \"Gain\" 1.5 0.0 2.0 0.1\n#include \"shared.inc\"\n#pragma stage vertex\nvertex\n#pragma stage fragment\nfragment\n").unwrap();
        std::fs::write(dir.join("shaders/shared.inc"), "shared\n").unwrap();
        std::fs::write(dir.join("base.slangp"), "shaders = 2\nshader0 = shaders/a.slang\nscale_type0 = source\nscale0 = \"2.0\"\nfilter_linear0 = true\nshader1 = \"shaders/a.slang\" # twice\nalias1 = SECOND\ntextures = \"LUT\"\nLUT = lut.png\nLUT_linear = true\n").unwrap();
        std::fs::write(dir.join("mine.slangp"), "#reference \"base.slangp\"\nGAIN = \"0.5\"\n").unwrap();
        let preset = Preset::load(&dir.join("mine.slangp")).unwrap();
        assert_eq!((preset.passes.len(), preset.values["GAIN"], preset.slang), (2, 0.5, true));
        let [first, second] = &preset.passes[..] else { panic!() };
        assert_eq!((first.alias.as_str(), first.format, first.scale, first.linear), ("FIRST", Format::Float, Some([(Scale::Source, 2.0); 2]), Some(true)));
        assert_eq!((second.alias.as_str(), second.scale, second.linear), ("SECOND", None, None));
        let [vertex, fragment] = &first.stages[0];
        assert!(vertex.contains("shared\n\nvertex"), "{vertex}");
        assert!(!vertex.contains("fragment\n") && fragment.contains("fragment\n"));
        assert_eq!((preset.lookups[0].path.clone(), preset.lookups[0].linear), (dir.join("lut.png"), true));
        // one that leads to itself ends
        std::fs::write(dir.join("loop.slangp"), "#reference \"loop.slangp\"\n").unwrap();
        assert!(Preset::load(&dir.join("loop.slangp")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dolphins_options_are_at_their_defaults() {
        let preset = Preset::of_source("/*\n[configuration]\n[OptionRangeFloat]\nGUIName = Bright\nOptionName = BRIGHT\nMinValue = 0.0\nDefaultValue = 1.5\n[OptionBool]\nOptionName = ON\nDefaultValue = True\n[/configuration]\n*/\nvoid main() { SetOutput(Sample() * GetOption(BRIGHT)); }\n");
        assert!(preset.passes[0].stages[0][1].contains("struct Options_ { float BRIGHT; float ON; };\nconst Options_ options_ = Options_(float(1.5), float(1.0));"));
    }
}
