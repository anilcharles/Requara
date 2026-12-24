//! Parses JSON into a serde_json Value the way Go's json.Unmarshal into
//! interface{} does, for text that json_syntax (auth.rs) has already checked:
//! invalid UTF-8 becomes U+FFFD, a lone surrogate escape becomes U+FFFD, and
//! nesting is not limited by the recursion limit of serde_json (Go allows
//! 10000 levels, and this parser keeps its own stack). A number out of range
//! for float64 is an error, as in Go. Iterative, so deep input can't overflow
//! the stack.

use serde_json::{Map, Value};

enum Frame {
    Array(Vec<Value>),
    Object(Map<String, Value>, Option<String>),
}

struct Cursor<'a> {
    data: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn ws(&mut self) {
        while self.i < self.data.len() && matches!(self.data[self.i], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.i += 1;
        }
    }

    fn peek(&self) -> Result<u8, String> {
        self.data
            .get(self.i)
            .copied()
            .ok_or_else(|| "unexpected end of JSON input".to_string())
    }

    /// An object key and its colon.
    fn key(&mut self) -> Result<String, String> {
        self.ws();
        let k = self.string()?;
        self.ws();
        if self.peek()? != b':' {
            return Err("invalid character after object key".into());
        }
        self.i += 1;
        Ok(k)
    }

    /// A string token, from its opening quote to its closing one.
    fn string(&mut self) -> Result<String, String> {
        if self.peek()? != b'"' {
            return Err("invalid character looking for beginning of object key string".into());
        }
        let start = self.i;
        let mut j = self.i + 1;
        loop {
            match self.data.get(j) {
                None => return Err("unexpected end of JSON input".into()),
                Some(b'\\') => j += 2,
                Some(b'"') => break,
                Some(_) => j += 1,
            }
        }
        self.i = j + 1;
        let raw = String::from_utf8_lossy(&self.data[start..=j]).into_owned();
        let fixed = fix_surrogates(raw.as_bytes());
        serde_json::from_slice::<String>(&fixed).map_err(|e| e.to_string())
    }

    /// true, false, null, or a number.
    fn scalar(&mut self) -> Result<Value, String> {
        let start = self.i;
        while self.i < self.data.len()
            && !matches!(
                self.data[self.i],
                b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
            )
        {
            self.i += 1;
        }
        let tok = String::from_utf8_lossy(&self.data[start..self.i]).into_owned();
        match tok.as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" => Ok(Value::Null),
            _ => serde_json::from_str::<Value>(&tok).map_err(|_| {
                format!("json: cannot unmarshal number {tok} into Go value of type float64")
            }),
        }
    }
}

/// Go's decoder turns a surrogate escape that isn't half of a pair into U+FFFD.
/// Escapes are copied as they are otherwise, and a pair is left alone.
fn fix_surrogates(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if let Some(cp) = escape_at(raw, i) {
            if (0xD800..0xDC00).contains(&cp) {
                let low = if raw.get(i + 6..i + 8) == Some(&b"\\u"[..]) {
                    hex4(raw.get(i + 8..i + 12))
                } else {
                    None
                };
                match low {
                    Some(lo) if (0xDC00..0xE000).contains(&lo) => {
                        out.extend_from_slice(&raw[i..i + 12]);
                        i += 12;
                    }
                    _ => {
                        out.extend_from_slice(b"\\uFFFD");
                        i += 6;
                    }
                }
                continue;
            }
            if (0xDC00..0xE000).contains(&cp) {
                out.extend_from_slice(b"\\uFFFD");
            } else {
                out.extend_from_slice(&raw[i..i + 6]);
            }
            i += 6;
            continue;
        }
        if raw[i] == b'\\' && i + 1 < raw.len() {
            out.extend_from_slice(&raw[i..i + 2]);
            i += 2;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// The code point of a \uXXXX escape at i, if one starts there.
fn escape_at(raw: &[u8], i: usize) -> Option<u32> {
    if raw[i] == b'\\' && raw.get(i + 1) == Some(&b'u') {
        hex4(raw.get(i + 2..i + 6))
    } else {
        None
    }
}

fn hex4(s: Option<&[u8]>) -> Option<u32> {
    let s = s?;
    if s.len() != 4 {
        return None;
    }
    let mut n = 0u32;
    for &c in s {
        n = n * 16 + (c as char).to_digit(16)?;
    }
    Some(n)
}

/// Runs f on a thread with a stack big enough for the deepest tree parse allows
/// (10000 levels), since serde's drop of a deep Value recurses.
pub fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    // WebAssembly has no threads here; the browser's build has a stack that is big enough.
    if cfg!(target_arch = "wasm32") {
        return f();
    }
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(f)
        .expect("a thread for JSON")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Parses checked JSON text into a Value.
pub fn parse(data: &[u8]) -> Result<Value, String> {
    let mut p = Cursor { data, i: 0 };
    let mut stack: Vec<Frame> = Vec::new();
    loop {
        p.ws();
        let mut v = match p.peek()? {
            b'{' => {
                p.i += 1;
                p.ws();
                if p.peek()? == b'}' {
                    p.i += 1;
                    Value::Object(Map::new())
                } else {
                    let k = p.key()?;
                    stack.push(Frame::Object(Map::new(), Some(k)));
                    continue;
                }
            }
            b'[' => {
                p.i += 1;
                p.ws();
                if p.peek()? == b']' {
                    p.i += 1;
                    Value::Array(Vec::new())
                } else {
                    stack.push(Frame::Array(Vec::new()));
                    continue;
                }
            }
            b'"' => Value::String(p.string()?),
            _ => p.scalar()?,
        };
        // Hand the finished value to its parent, then close containers while they end.
        loop {
            match stack.last_mut() {
                None => return Ok(v),
                Some(Frame::Array(a)) => a.push(v),
                Some(Frame::Object(m, k)) => {
                    m.insert(k.take().unwrap_or_default(), v);
                }
            }
            p.ws();
            match p.peek()? {
                b',' => {
                    p.i += 1;
                    if let Some(Frame::Object(_, k)) = stack.last_mut() {
                        *k = Some(p.key()?);
                    }
                    break;
                }
                _ => {
                    p.i += 1;
                    v = match stack.pop() {
                        Some(Frame::Array(a)) => Value::Array(a),
                        Some(Frame::Object(m, _)) => Value::Object(m),
                        None => return Err("invalid JSON".into()),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn surrogates_and_nesting() {
        assert_eq!(parse(br#""\udc00""#).unwrap(), "\u{FFFD}");
        assert_eq!(parse("\"😀\"".as_bytes()).unwrap(), "\u{1F600}");
        assert_eq!(parse(br#""\ud800x""#).unwrap(), "\u{FFFD}x");
        let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
        assert!(parse(deep.as_bytes()).is_ok());
    }

    #[test]
    fn objects_and_numbers() {
        let v = parse(br#" {"a": [1, 2.5, null, true], "b": {}, "a2": "x", "c": [[]]} "#).unwrap();
        assert_eq!(v["a"][1], 2.5);
        assert_eq!(v["c"][0], serde_json::json!([]));
        assert!(parse(b"1e400").is_err());
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        assert_eq!(parse(b"\"a\xffb\"").unwrap(), "a\u{FFFD}b");
    }
}
