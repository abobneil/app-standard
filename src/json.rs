//! JSON as the Node version saw it: missing keys read as `Undef`, numbers keep the text they came with.

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Undef,
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

static UNDEF: J = J::Undef;

impl J {
    pub fn get(&self, key: &str) -> &J {
        match self {
            J::Obj(o) => o.iter().rev().find(|(k, _)| k == key).map_or(&UNDEF, |(_, v)| v),
            _ => &UNDEF,
        }
    }
    pub fn items(&self) -> &[J] {
        if let J::Arr(a) = self { a } else { &[] }
    }
    pub fn pairs(&self) -> &[(String, J)] {
        if let J::Obj(o) = self { o } else { &[] }
    }
    pub fn str(&self) -> Option<&str> {
        if let J::Str(s) = self { Some(s) } else { None }
    }
    pub fn num(&self) -> Option<f64> {
        if let J::Num(n) = self { n.parse().ok() } else { None }
    }
    /// Null or missing.
    pub fn none(&self) -> bool {
        matches!(self, J::Undef | J::Null)
    }
    pub fn truthy(&self) -> bool {
        match self {
            J::Undef | J::Null => false,
            J::Bool(b) => *b,
            J::Num(_) => self.num().is_some_and(|n| n != 0.0),
            J::Str(s) => !s.is_empty(),
            J::Arr(_) | J::Obj(_) => true,
        }
    }
    /// `JSON.stringify(v)`, or `JSON.stringify(v, null, 2)` with `pretty`.
    pub fn write(&self, pretty: bool) -> String {
        let mut out = String::new();
        self.put(&mut out, pretty, 0);
        out
    }
    fn put(&self, out: &mut String, pretty: bool, depth: usize) {
        let line = |out: &mut String, d: usize| {
            if pretty {
                out.push('\n');
                out.extend(std::iter::repeat_n("  ", d));
            }
        };
        match self {
            J::Undef | J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Num(n) => out.push_str(n),
            J::Str(s) => quote(out, s),
            J::Arr(a) if a.is_empty() => out.push_str("[]"),
            J::Obj(o) if o.is_empty() => out.push_str("{}"),
            J::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    line(out, depth + 1);
                    v.put(out, pretty, depth + 1);
                }
                line(out, depth);
                out.push(']');
            }
            J::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    line(out, depth + 1);
                    quote(out, k);
                    out.push_str(if pretty { ": " } else { ":" });
                    v.put(out, pretty, depth + 1);
                }
                line(out, depth);
                out.push('}');
            }
        }
    }
}

/// As a JavaScript template string shows it.
impl std::fmt::Display for J {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            J::Undef => f.write_str("undefined"),
            J::Null => f.write_str("null"),
            J::Bool(b) => write!(f, "{b}"),
            J::Num(s) | J::Str(s) => f.write_str(s),
            J::Arr(_) | J::Obj(_) => f.write_str(&self.write(false)),
        }
    }
}

impl From<&str> for J { fn from(s: &str) -> J { J::Str(s.into()) } }
impl From<String> for J { fn from(s: String) -> J { J::Str(s) } }
impl From<f64> for J { fn from(n: f64) -> J { J::Num(n.to_string()) } }

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

const MAX_DEPTH: usize = 200;

pub fn parse(text: &str) -> Option<J> {
    let mut p = Parser { b: text.as_bytes(), i: 0 };
    let v = p.value(0)?;
    p.space();
    (p.i == p.b.len()).then_some(v)
}

struct Parser<'a> { b: &'a [u8], i: usize }

impl Parser<'_> {
    fn space(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\n' | b'\r' | b'\t')) { self.i += 1; }
    }
    fn eat(&mut self, word: &str) -> Option<()> {
        self.b[self.i..].starts_with(word.as_bytes()).then(|| self.i += word.len())
    }
    fn value(&mut self, depth: usize) -> Option<J> {
        if depth > MAX_DEPTH { return None; }
        self.space();
        match self.b.get(self.i)? {
            b'n' => self.eat("null").map(|()| J::Null),
            b't' => self.eat("true").map(|()| J::Bool(true)),
            b'f' => self.eat("false").map(|()| J::Bool(false)),
            b'"' => self.string().map(J::Str),
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.space();
                if self.eat("]").is_some() { return Some(J::Arr(a)); }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.space();
                    if self.eat("]").is_some() { return Some(J::Arr(a)); }
                    self.eat(",")?;
                }
            }
            b'{' => {
                self.i += 1;
                let mut o = Vec::new();
                self.space();
                if self.eat("}").is_some() { return Some(J::Obj(o)); }
                loop {
                    self.space();
                    let k = self.string()?;
                    self.space();
                    self.eat(":")?;
                    o.push((k, self.value(depth + 1)?));
                    self.space();
                    if self.eat("}").is_some() { return Some(J::Obj(o)); }
                    self.eat(",")?;
                }
            }
            _ => self.number(),
        }
    }
    fn digits(&mut self) -> Option<()> {
        let from = self.i;
        while self.b.get(self.i).is_some_and(u8::is_ascii_digit) { self.i += 1; }
        (self.i > from).then_some(())
    }
    fn number(&mut self) -> Option<J> {
        let from = self.i;
        let _ = self.eat("-");
        if self.eat("0").is_none() { self.digits()?; }
        if self.eat(".").is_some() { self.digits()?; }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) { self.i += 1; }
            self.digits()?;
        }
        Some(J::Num(String::from_utf8_lossy(&self.b[from..self.i]).into_owned()))
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        if !h.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        self.eat("\"")?;
        let mut out = String::new();
        loop {
            let from = self.i;
            while !matches!(self.b.get(self.i)?, b'"' | b'\\' | 0..=31) { self.i += 1; }
            // Cut only at ASCII, so this is whole UTF-8.
            out.push_str(std::str::from_utf8(&self.b[from..self.i]).ok()?);
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    out.push(match e {
                        b'"' | b'\\' | b'/' => e as char,
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut u = self.hex4()?;
                            if (0xd800..0xdc00).contains(&u) && self.b[self.i..].starts_with(b"\\u") {
                                let back = self.i;
                                self.i += 2;
                                let low = self.hex4()?;
                                if (0xdc00..0xe000).contains(&low) { u = 0x10000 + ((u - 0xd800) << 10) + (low - 0xdc00); } else { self.i = back; }
                            }
                            char::from_u32(u).unwrap_or('\u{fffd}')
                        }
                        _ => return None,
                    });
                }
                _ => return None, // a bare control character
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_what_json_allows() {
        let t = r#" {"a":[1,-2.50,1e3,true,null],"b":{"c":"x\n\"\u00e9\ud83d\ude00\u0001"},"d":[],"e":{}} "#;
        let j = parse(t).unwrap();
        assert_eq!(j.write(false), "{\"a\":[1,-2.50,1e3,true,null],\"b\":{\"c\":\"x\\n\\\"é😀\\u0001\"},\"d\":[],\"e\":{}}");
        assert_eq!(parse(&j.write(true)), Some(j.clone()));
        assert!(j.write(true).starts_with("{\n  \"a\": [\n    1,\n"));
        assert_eq!(j.get("b").get("nope").to_string(), "undefined");
        assert_eq!(parse(r#""\ud800x""#), Some(J::Str("\u{fffd}x".into())));
    }

    #[test]
    fn refuses_what_json_does_not() {
        for t in ["", "{", "[1,]", "{\"a\"}", "01", "1.", "nul", "\"\n\"", "\"\\u+123\"", "1 2", "{\"a\":1,}", "\"abc", "\"\\"] {
            assert_eq!(parse(t), None, "{t}");
        }
        assert_eq!(parse(&"[".repeat(100_000)), None);
    }
}
