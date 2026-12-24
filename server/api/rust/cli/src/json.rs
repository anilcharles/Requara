//! JSON as the Go requara-cli read and wrote it (encoding/json), because MCP clients, reports
//! and the server see the text: a number keeps the digits it was given in, however large; the
//! keys of a parsed object are sorted; `<`, `>` and `&` are escaped; and a syntax error is
//! worded as Go words it.

use std::fmt;

/// Go's limit on nesting.
const MAX_DEPTH: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    /// The number's own text.
    Num(String),
    Str(String),
    Arr(Vec<Value>),
    /// In the order written out: sorted when parsed or made by `map`, as given by `object`.
    Obj(Vec<(String, Value)>),
}

/// An object with its keys in the order given, as Go writes a struct.
pub fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Obj(fields.map(|(k, v)| (k.to_string(), v)).into())
}

/// An object with its keys sorted, as Go writes a map.
pub fn map(mut fields: Vec<(String, Value)>) -> Value {
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Obj(fields)
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}

impl From<i64> for Value {
    fn from(n: i64) -> Self {
        Value::Num(n.to_string())
    }
}

impl Value {
    /// A field by its name; like Go, a name that differs only in case matches too.
    pub fn get(&self, key: &str) -> Option<&Value> {
        let Value::Obj(fields) = self else {
            return None;
        };
        fields
            .iter()
            .find(|(k, _)| k == key)
            .or_else(|| fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
            .map(|(_, v)| v)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The text of a string field, "" when it is missing or something else.
    pub fn text(&self, key: &str) -> &str {
        self.get(key).and_then(Value::as_str).unwrap_or("")
    }

    /// A whole-number field, 0 when it is missing.
    pub fn int(&self, key: &str) -> i64 {
        match self.get(key) {
            Some(Value::Num(n)) => n.parse().unwrap_or(0),
            _ => 0,
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Value::Bool(true)))
    }

    /// The items of an array field, none when it is missing.
    pub fn items(&self, key: &str) -> &[Value] {
        self.get(key).map_or(&[], Value::list)
    }

    /// The items of an array, none for anything else.
    pub fn list(&self) -> &[Value] {
        match self {
            Value::Arr(items) => items,
            _ => &[],
        }
    }

    /// Sets a key of an object, keeping the keys sorted.
    pub fn set(&mut self, key: &str, value: Value) {
        if !matches!(self, Value::Obj(_)) {
            *self = Value::Obj(vec![]);
        }
        if let Value::Obj(fields) = self {
            match fields.binary_search_by(|(k, _)| k.as_str().cmp(key)) {
                Ok(i) => fields[i].1 = value,
                Err(i) => fields.insert(i, (key.to_string(), value)),
            }
        }
    }

    /// What Go calls this kind of value in "cannot unmarshal … into".
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Arr(_) => "array",
            Value::Obj(_) => "object",
        }
    }

    /// Go's json.Marshal.
    pub fn compact(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, true);
        out
    }

    /// Go's json.Marshal with SetEscapeHTML(false).
    pub fn compact_plain(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, false);
        out
    }

    /// Go's json.MarshalIndent(v, "", "  ").
    pub fn indented(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(0), true);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, html: bool) {
        let inner = indent.map(|n| n + 1);
        let line = |out: &mut String, depth: Option<usize>| {
            if let Some(n) = depth {
                out.push('\n');
                out.extend(std::iter::repeat_n("  ", n));
            }
        };
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Num(n) => out.push_str(n),
            Value::Str(s) => write_string(out, s, html),
            Value::Arr(items) if items.is_empty() => out.push_str("[]"),
            Value::Arr(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, inner);
                    v.write(out, inner, html);
                }
                line(out, indent);
                out.push(']');
            }
            Value::Obj(fields) if fields.is_empty() => out.push_str("{}"),
            Value::Obj(fields) => {
                out.push('{');
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, inner);
                    write_string(out, k, html);
                    out.push_str(if indent.is_some() { ": " } else { ":" });
                    v.write(out, inner, html);
                }
                line(out, indent);
                out.push('}');
            }
        }
    }
}

fn write_string(out: &mut String, s: &str, html: bool) {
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
            '<' | '>' | '&' if !html => out.push(c),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' | '\0'..='\u{1f}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A syntax error, in Go's words.
#[derive(Debug, PartialEq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Reads one JSON value with nothing after it.
pub fn parse(raw: &[u8]) -> Result<Value, Error> {
    let mut p = Parser { raw, at: 0 };
    let v = p.value(0)?;
    p.space();
    match p.peek() {
        None => Ok(v),
        Some(c) => Err(bad(c, "after top-level value")),
    }
}

struct Parser<'a> {
    raw: &'a [u8],
    at: usize,
}

fn bad(c: u8, context: &str) -> Error {
    let shown = match c {
        b'\'' => r"\'".to_string(),
        b'"' => "\"".to_string(),
        b'\\' => r"\\".to_string(),
        b'\n' => r"\n".to_string(),
        b'\r' => r"\r".to_string(),
        b'\t' => r"\t".to_string(),
        7 => r"\a".to_string(),
        8 => r"\b".to_string(),
        11 => r"\v".to_string(),
        12 => r"\f".to_string(),
        0..=0x1f | 0x7f => format!("\\x{c:02x}"),
        0x80..=0xa0 | 0xad => format!("\\u{c:04x}"),
        _ => (c as char).to_string(),
    };
    Error(format!("invalid character '{shown}' {context}"))
}

fn ended() -> Error {
    Error("unexpected end of JSON input".into())
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.raw.get(self.at).copied()
    }

    fn next(&mut self) -> Result<u8, Error> {
        let c = self.peek().ok_or_else(ended)?;
        self.at += 1;
        Ok(c)
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        self.space();
        match self.next()? {
            b'{' => self.object(depth + 1),
            b'[' => self.array(depth + 1),
            b'"' => self.string().map(Value::Str),
            b't' => self.literal("true", Value::Bool(true)),
            b'f' => self.literal("false", Value::Bool(false)),
            b'n' => self.literal("null", Value::Null),
            c @ (b'-' | b'0'..=b'9') => self.number(c),
            c => Err(bad(c, "looking for beginning of value")),
        }
    }

    fn literal(&mut self, word: &str, v: Value) -> Result<Value, Error> {
        for want in word.bytes().skip(1) {
            let c = self.next()?;
            if c != want {
                let context = format!("in literal {word} (expecting '{}')", want as char);
                return Err(bad(c, &context));
            }
        }
        Ok(v)
    }

    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
    }

    fn digit(&mut self, context: &str) -> Result<u8, Error> {
        match self.next()? {
            c @ b'0'..=b'9' => Ok(c),
            c => Err(bad(c, context)),
        }
    }

    fn number(&mut self, first: u8) -> Result<Value, Error> {
        let start = self.at - 1;
        let lead = match first {
            b'-' => self.digit("in numeric literal")?,
            c => c,
        };
        if lead != b'0' {
            self.digits();
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            self.digit("after decimal point in numeric literal")?;
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            self.digit("in exponent of numeric literal")?;
            self.digits();
        }
        let text = String::from_utf8_lossy(&self.raw[start..self.at]);
        Ok(Value::Num(text.into_owned()))
    }

    fn array(&mut self, depth: usize) -> Result<Value, Error> {
        deep(depth)?;
        let mut items = vec![];
        self.space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            items.push(self.value(depth)?);
            self.space();
            match self.next()? {
                b',' => {}
                b']' => return Ok(Value::Arr(items)),
                c => return Err(bad(c, "after array element")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, Error> {
        deep(depth)?;
        // Sorted, and the last of two equal keys wins, as in a Go map.
        let mut fields = std::collections::BTreeMap::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Value::Obj(vec![]));
        }
        loop {
            self.space();
            match self.next()? {
                b'"' => {}
                c => return Err(bad(c, "looking for beginning of object key string")),
            }
            let key = self.string()?;
            self.space();
            match self.next()? {
                b':' => {}
                c => return Err(bad(c, "after object key")),
            }
            fields.insert(key, self.value(depth)?);
            self.space();
            match self.next()? {
                b',' => {}
                b'}' => return Ok(Value::Obj(fields.into_iter().collect())),
                c => return Err(bad(c, "after object key:value pair")),
            }
        }
    }

    /// The rest of a string whose opening quote was read.
    fn string(&mut self) -> Result<String, Error> {
        let mut out: Vec<u8> = vec![];
        loop {
            match self.next()? {
                b'"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let c = match self.next()? {
                        c @ (b'"' | b'\\' | b'/') => c as char,
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode()?,
                        c => return Err(bad(c, "in string escape code")),
                    };
                    out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                c if c < 0x20 => return Err(bad(c, "in string literal")),
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let mut n = 0;
        for _ in 0..4 {
            let c = self.next()?;
            let d = (c as char)
                .to_digit(16)
                .ok_or_else(|| bad(c, "in \\u hexadecimal character escape"))?;
            n = n * 16 + d;
        }
        Ok(n)
    }

    /// The character after `\u`; half of a surrogate pair on its own is U+FFFD.
    fn unicode(&mut self) -> Result<char, Error> {
        let first = self.hex4()?;
        if (0xd800..0xdc00).contains(&first) && self.raw[self.at..].starts_with(b"\\u") {
            let back = self.at;
            self.at += 2;
            let second = self.hex4()?;
            if (0xdc00..0xe000).contains(&second) {
                let c = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                return Ok(char::from_u32(c).unwrap_or('\u{fffd}'));
            }
            self.at = back;
        }
        Ok(char::from_u32(first).unwrap_or('\u{fffd}'))
    }
}

fn deep(depth: usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error("exceeded max depth".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(s: &str) -> String {
        parse(s.as_bytes()).unwrap().compact()
    }

    #[test]
    fn numbers_keep_their_text_and_keys_are_sorted() {
        assert_eq!(
            round(r#" {"b": [12345678901234567890, 1.0, 0.10, 1e3], "a": null, "b2": {}} "#),
            r#"{"a":null,"b":[12345678901234567890,1.0,0.10,1e3],"b2":{}}"#
        );
        assert_eq!(round(r#"{"a":1,"a":2}"#), r#"{"a":2}"#);
    }

    #[test]
    fn strings_are_escaped_as_go_escapes_them() {
        assert_eq!(
            round(r#""<a>&\u2028\u0001\b\/é\ud83d\ude00\ud83dx""#),
            "\"\\u003ca\\u003e\\u0026\\u2028\\u0001\\b/é😀\u{fffd}x\""
        );
        assert_eq!(parse(b"\"<&>\"").unwrap().compact_plain(), "\"<&>\"");
    }

    #[test]
    fn syntax_errors_read_as_gos() {
        for (raw, want) in [
            ("", "unexpected end of JSON input"),
            ("[{", "unexpected end of JSON input"),
            (
                "<html>",
                "invalid character '<' looking for beginning of value",
            ),
            (
                "[1,]",
                "invalid character ']' looking for beginning of value",
            ),
            (
                "{\"a\":1,}",
                "invalid character '}' looking for beginning of object key string",
            ),
            ("{\"a\" 1}", "invalid character '1' after object key"),
            (
                "{\"a\":1 2}",
                "invalid character '2' after object key:value pair",
            ),
            ("[1 2]", "invalid character '2' after array element"),
            ("1 x", "invalid character 'x' after top-level value"),
            ("01", "invalid character '1' after top-level value"),
            (
                "nul!",
                "invalid character '!' in literal null (expecting 'l')",
            ),
            ("-x", "invalid character 'x' in numeric literal"),
            (
                "1.x",
                "invalid character 'x' after decimal point in numeric literal",
            ),
            (
                "1ex",
                "invalid character 'x' in exponent of numeric literal",
            ),
            ("\"\\q\"", "invalid character 'q' in string escape code"),
            (
                "\"\\u12g4\"",
                "invalid character 'g' in \\u hexadecimal character escape",
            ),
            ("\"\n\"", "invalid character '\\n' in string literal"),
        ] {
            assert_eq!(
                parse(raw.as_bytes()).unwrap_err().to_string(),
                want,
                "{raw}"
            );
        }
    }

    #[test]
    fn nesting_has_gos_limit() {
        let nested = |n: usize| "[".repeat(n) + &"]".repeat(n);
        let check = move || {
            assert_eq!(
                parse(nested(10_000).as_bytes()).unwrap().compact(),
                nested(10_000)
            );
            let err = parse(nested(10_001).as_bytes()).unwrap_err();
            assert_eq!(err.to_string(), "exceeded max depth");
        };
        let thread = std::thread::Builder::new().stack_size(crate::STACK);
        thread.spawn(check).unwrap().join().unwrap();
    }
}
