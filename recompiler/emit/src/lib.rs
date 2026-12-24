use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

const WORDS: &str = "crate::codegen::words::";

#[proc_macro]
pub fn emit(input: TokenStream) -> TokenStream {
    let mut parts: Vec<TokenStream> = vec![TokenStream::new()];
    for token in input {
        match &token {
            TokenTree::Punct(punct) if punct.as_char() == ',' => parts.push(TokenStream::new()),
            _ => parts.last_mut().expect("never empty").extend([token]),
        }
    }
    parts.retain(|part| !part.is_empty());
    let mut parts = parts.into_iter();
    let (Some(out), Some(line)) = (parts.next(), parts.next()) else { return error("emit! takes an Out and a line") };
    let args: Vec<TokenStream> = parts.collect();
    let Some(TokenTree::Literal(literal)) = line.clone().into_iter().next() else { return error("the line has to be a literal") };
    let text = literal.to_string().trim_matches('"').replace("\\t", "\t");

    let mut format = line;
    for arg in &args {
        format.extend([comma()]);
        format.extend(arg.clone());
    }
    let mut line = Line { span: literal.span(), args: args.into_iter() };
    let code = match line.code(&text) {
        Ok(code) => code,
        Err(why) => return error(&format!("{why}: {text:?}")),
    };
    let out = group(Delimiter::Parenthesis, out);
    let mut formatted = parse("::core::format_args!");
    formatted.extend([group(Delimiter::Parenthesis, format)]);
    let mut written = TokenStream::from_iter([out.clone()]);
    written.extend(method("line", vec![formatted]));
    let mut encoded = TokenStream::from_iter([out.clone()]);
    encoded.extend(code);
    let mut result = parse("if ");
    result.extend([out]);
    result.extend(parse(".is_text()"));
    result.extend([group(Delimiter::Brace, written)]);
    result.extend(parse("else"));
    result.extend([group(Delimiter::Brace, encoded)]);
    TokenStream::from_iter([group(Delimiter::Brace, result)])
}

fn error(why: &str) -> TokenStream {
    let mut result = parse("::core::compile_error!");
    result.extend([group(Delimiter::Parenthesis, TokenStream::from_iter([TokenTree::Literal(Literal::string(why))]))]);
    result.extend(parse(";"));
    TokenStream::from_iter([group(Delimiter::Brace, result)])
}

fn parse(code: &str) -> TokenStream {
    code.parse().expect("written here")
}

fn comma() -> TokenTree {
    TokenTree::Punct(Punct::new(',', Spacing::Alone))
}

fn group(delimiter: Delimiter, inner: TokenStream) -> TokenTree {
    TokenTree::Group(Group::new(delimiter, inner))
}

fn list(delimiter: Delimiter, parts: Vec<TokenStream>) -> TokenTree {
    let mut inner = TokenStream::new();
    for part in parts {
        inner.extend(part);
        inner.extend([comma()]);
    }
    group(delimiter, inner)
}

fn call(name: &str, arguments: Vec<TokenStream>) -> TokenStream {
    let mut result = parse(&format!("{WORDS}{name}"));
    result.extend([list(Delimiter::Parenthesis, arguments)]);
    result
}

fn method(name: &str, arguments: Vec<TokenStream>) -> TokenStream {
    let mut result = parse(&format!(".{name}"));
    result.extend([list(Delimiter::Parenthesis, arguments)]);
    result
}

fn borrowed(value: TokenStream) -> TokenStream {
    let mut result = parse("&");
    result.extend([group(Delimiter::Parenthesis, value)]);
    result
}

type Result<T> = std::result::Result<T, String>;

struct Line {
    span: Span,
    args: std::vec::IntoIter<TokenStream>,
}

impl Line {
    fn code(&mut self, text: &str) -> Result<TokenStream> {
        if let Some(rest) = text.strip_prefix("{TEST_MARK}") {
            let mut code = parse(".test()");
            code.extend(self.instruction(rest)?);
            return Ok(code);
        }
        if let Some(label) = text.strip_suffix(':') {
            return Ok(method("label", vec![self.whole(label)?]));
        }
        let code = text.strip_prefix('\t').ok_or("neither a label nor an instruction")?;
        if let Some(name) = code.strip_prefix("pn_") {
            return Ok(method("expand", vec![parse(&format!("{WORDS}Macro::{}", camel(name)))]));
        }
        let Some(directive) = code.strip_prefix('.') else { return self.instruction(code) };
        match directive.split_once(' ').ok_or("a directive it doesn't know")? {
            ("globl" | "hidden" | "type" | "size", _) => Ok(parse(".nothing()")),
            ("p2align", "4") => Ok(parse(".align()")),
            ("long", rest) if rest.ends_with(" - .") => Ok(method("way_to", vec![self.whole(&rest[..rest.len() - 4])?])),
            _ => Err("a directive it doesn't know".to_owned()),
        }
    }

    fn whole(&mut self, text: &str) -> Result<TokenStream> {
        self.value(hole(text).ok_or("a name has to be a hole")?)
    }

    fn instruction(&mut self, code: &str) -> Result<TokenStream> {
        let (name, rest) = code.split_once(' ').unwrap_or((code, ""));
        let mut arguments = vec![self.mnemonic(name)?];
        let mut operands = split(rest);
        let last = operands.pop_if(|last| hole(last).is_some());
        let mut ops = operands.into_iter().map(|operand| self.operand(operand)).collect::<Result<Vec<_>>>()?;
        ops.resize_with(5, || parse(&format!("{WORDS}Op::Nil")));
        arguments.push(TokenStream::from_iter([list(Delimiter::Bracket, ops)]));
        let Some(last) = last else { return Ok(method("ins", arguments)) };
        arguments.push(borrowed(self.whole(last)?));
        Ok(method("ins_with", arguments))
    }

    fn mnemonic(&mut self, name: &str) -> Result<TokenStream> {
        if let Some(condition) = name.strip_prefix("b.") {
            return Ok(call("M::BCond", vec![self.condition(condition)?]));
        }
        match name.split_once('{') {
            None => Ok(parse(&format!("{WORDS}M::{}", camel(name)))),
            Some(("", _)) => self.whole(name),
            Some((start, _)) => {
                let suffix = self.whole(&name[start.len()..])?;
                let mut code = parse(&format!("{WORDS}M::{}", camel(start)));
                code.extend(method("with", vec![borrowed(suffix)]));
                Ok(code)
            }
        }
    }

    fn condition(&mut self, name: &str) -> Result<TokenStream> {
        if hole(name).is_some() {
            return self.whole(name);
        }
        const NAMES: [&str; 14] = ["eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le"];
        let at = NAMES.iter().position(|&condition| condition == name).ok_or(format!("an operand it doesn't know, {name}"))?;
        Ok(parse(&format!("{WORDS}Cond({at})")))
    }

    fn value(&mut self, inside: &str) -> Result<TokenStream> {
        let name = inside.split(':').next().unwrap_or_default();
        if name.is_empty() {
            let argument = self.args.next().ok_or("an argument is missing")?;
            return Ok(TokenStream::from_iter([group(Delimiter::Parenthesis, argument)]));
        }
        Ok(TokenStream::from_iter([TokenTree::Ident(Ident::new(name, self.span))]))
    }

    fn number(&mut self, text: &str) -> Result<TokenStream> {
        let digits = text.strip_prefix("0x").unwrap_or(text);
        if hole(digits).is_some() {
            return Ok(call("Number::number", vec![borrowed(self.whole(digits)?)]));
        }
        let value = if digits.len() != text.len() { i64::from_str_radix(digits, 16) } else { digits.parse() };
        Ok(parse(&format!("({}i64)", value.map_err(|_| format!("{text} is no number"))?)))
    }

    fn register(&mut self, text: &str) -> Result<Option<(TokenStream, bool, bool)>> {
        match text {
            "sp" => return Ok(Some((parse("(31i64)"), true, true))),
            "wzr" => return Ok(Some((parse("(31i64)"), false, false))),
            "xzr" => return Ok(Some((parse("(31i64)"), true, false))),
            _ => {}
        }
        match text.split_at_checked(1) {
            Some((kind @ ("w" | "x"), n)) if numbered(n) => Ok(Some((self.number(n)?, kind == "x", false))),
            _ => Ok(None),
        }
    }

    fn operand(&mut self, text: &str) -> Result<TokenStream> {
        if hole(text).is_some() {
            return Ok(call("Operand::op", vec![borrowed(self.whole(text)?)]));
        }
        if let Some(number) = text.strip_prefix('#') {
            return if number == "0.0" { Ok(parse(&format!("{WORDS}Op::Zero"))) } else { Ok(call("Op::Imm", vec![self.number(number)?])) };
        }
        if text == "nzcv" {
            return Ok(parse(&format!("{WORDS}Op::Nzcv")));
        }
        if let Some((n, x, sp)) = self.register(text)? {
            return Ok(call("Op::general", vec![n, parse(&x.to_string()), parse(&sp.to_string())]));
        }
        if let Some(inner) = text.strip_prefix('[') {
            return self.memory(inner);
        }
        if let Some(name) = text.strip_prefix(":lo12:") {
            return Ok(call("Op::Low", vec![self.whole(name)?]));
        }
        if let Some((kind, amount)) = text.split_once(" #") {
            let kind = if hole(kind).is_some() { self.whole(kind)? } else { parse(&format!("{WORDS}M::{}", camel(kind))) };
            return Ok(call("Op::shift", vec![kind, self.number(amount)?]));
        }
        if let Some(option) = extension(text) {
            return Ok(parse(&format!("{WORDS}Op::Extend {{ option: {option}, amount: 0 }}")));
        }
        if let Some((register, lanes)) = text.strip_prefix('v').and_then(|rest| rest.split_once('.')) {
            return Ok(call("Op::vector", vec![self.number(register)?, self.whole(lanes)?]));
        }
        if let Some((kind, n)) = text.strip_prefix('{').and_then(|rest| rest.split_once('}')) {
            return Ok(call("Op::float", vec![self.value(kind)?, self.number(n)?]));
        }
        if let Some((size @ ("b" | "h" | "s" | "d" | "q"), n)) = text.split_at_checked(1).filter(|(_, n)| numbered(n)) {
            return Ok(call("Op::float", vec![parse(&format!("'{size}'")), self.number(n)?]));
        }
        if let Some(name) = text.strip_prefix("pn_").or(text.strip_prefix("recomp_")) {
            return Ok(parse(&format!("{WORDS}Op::To({WORDS}Label::{})", camel(name))));
        }
        Ok(call("Op::When", vec![self.condition(text)?]))
    }

    fn memory(&mut self, inner: &str) -> Result<TokenStream> {
        let (inside, after) = inner.split_once(']').ok_or("no end of an address")?;
        let mut parts = inside.split(", ");
        let (base, ..) = self.register(parts.next().unwrap_or_default())?.ok_or("no base")?;
        let Some(second) = parts.next() else {
            let (offset, mode) = match after.strip_prefix(", #") {
                Some(offset) => (self.number(offset)?, "2"),
                None => (parse("(0i64)"), "0"),
            };
            return Ok(call("Op::at", vec![base, offset, parse(mode)]));
        };
        if let Some(offset) = second.strip_prefix('#') {
            return Ok(call("Op::at", vec![base, self.number(offset)?, parse(if after == "!" { "1" } else { "0" })]));
        }
        if let Some(name) = second.strip_prefix(":lo12:") {
            return Ok(call("Op::low_at", vec![base, self.whole(name)?]));
        }
        let index = self.operand(second)?;
        let option = parts.next().and_then(extension).ok_or("an index it doesn't know")?;
        Ok(call("Op::index", vec![base, index, parse(&option.to_string())]))
    }
}

fn hole(text: &str) -> Option<&str> {
    let inside = text.strip_prefix('{')?.strip_suffix('}')?;
    (!inside.contains(['{', '}'])).then_some(inside)
}

fn numbered(text: &str) -> bool {
    hole(text).is_some() || !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn extension(name: &str) -> Option<u32> {
    if let Some(name) = name.strip_suffix(" #2").or(name.strip_suffix(" #3")) {
        return extension(name).map(|option| option | 8);
    }
    ["uxtb", "uxth", "uxtw", "uxtx", "sxtb", "sxth", "sxtw", "sxtx"].iter().position(|&extension| extension == name).map(|at| at as u32)
}

fn split(text: &str) -> Vec<&str> {
    let (mut parts, mut from, mut inside) = (Vec::new(), 0, false);
    let bytes = text.as_bytes();
    for at in 0..=bytes.len() {
        match bytes.get(at) {
            None if at > from => parts.push(&text[from..at]),
            Some(b'[') => inside = true,
            Some(b']') => inside = false,
            Some(b',') if !inside && bytes[at - 1] != b']' => {
                parts.push(&text[from..at]);
                from = at + 2;
            }
            _ => {}
        }
    }
    parts
}

fn camel(name: &str) -> String {
    name.split('_').filter(|part| !part.is_empty()).map(|part| part[..1].to_uppercase() + &part[1..]).collect()
}
