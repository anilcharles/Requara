//! Go's encoding/json as decodeBody uses it: the scanner's syntax errors, and a serde
//! Deserializer that fills a type the way Go fills a struct. Keys match a field by exact name,
//! then without regard to case; null changes nothing; the last key wins; a value of the wrong
//! type is refused with Go's text ("json: cannot unmarshal number into Go struct field
//! KV.params.key of type string").
//!
//! Known differences, in the text of a 400 only: a number that does not fit an int is shown as
//! serde_json prints it (1e2 is "100.0"), and an anonymous Go struct is named "struct".

use std::any::type_name;
use std::fmt;

use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, Visitor};
use serde_json::{Map, Value};

/// Why a body is not JSON.
#[derive(Debug, PartialEq)]
pub enum ScanError {
    /// The body ends before the value does (Go's io.ErrUnexpectedEOF).
    Eof,
    Syntax(String),
}

/// Go's quoteChar.
fn quote_char(c: u8) -> String {
    match c {
        b'\'' => r"'\''".into(),
        b'"' => "'\"'".into(),
        b'\\' => r"'\\'".into(),
        b'\n' => r"'\n'".into(),
        b'\r' => r"'\r'".into(),
        b'\t' => r"'\t'".into(),
        0x07 => r"'\a'".into(),
        0x08 => r"'\b'".into(),
        0x0b => r"'\v'".into(),
        0x0c => r"'\f'".into(),
        0x00..=0x1f | 0x7f => format!(r"'\x{c:02x}'"),
        0x80..=0xa0 | 0xad => format!(r"'\u{c:04x}'"),
        _ => format!("'{}'", c as char),
    }
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Result<u8, ScanError> {
        self.b.get(self.i).copied().ok_or(ScanError::Eof)
    }

    fn bad<T>(&self, context: &str) -> Result<T, ScanError> {
        let c = self.peek()?;
        Err(ScanError::Syntax(format!(
            "invalid character {} {context}",
            quote_char(c)
        )))
    }

    fn space(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.i += 1;
        }
    }

    /// A string, from its opening quote.
    fn string(&mut self) -> Result<(), ScanError> {
        self.i += 1;
        loop {
            match self.peek()? {
                b'"' => {
                    self.i += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.i += 1;
                    match self.peek()? {
                        b'b' | b'f' | b'n' | b'r' | b't' | b'\\' | b'/' | b'"' => self.i += 1,
                        b'u' => {
                            self.i += 1;
                            for _ in 0..4 {
                                if !self.peek()?.is_ascii_hexdigit() {
                                    return self.bad(r"in \u hexadecimal character escape");
                                }
                                self.i += 1;
                            }
                        }
                        _ => return self.bad("in string escape code"),
                    }
                }
                0x00..=0x1f => return self.bad("in string literal"),
                _ => self.i += 1,
            }
        }
    }

    /// At least one digit, or Go's error for the place.
    fn digits(&mut self, context: &str) -> Result<(), ScanError> {
        if !self.peek()?.is_ascii_digit() {
            return self.bad(context);
        }
        while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Result<(), ScanError> {
        if self.b[self.i] == b'-' {
            self.i += 1;
        }
        if self.peek()? == b'0' {
            self.i += 1;
        } else {
            self.digits("in numeric literal")?;
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            self.digits("after decimal point in numeric literal")?;
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek()?, b'+' | b'-') {
                self.i += 1;
            }
            self.digits("in exponent of numeric literal")?;
        }
        Ok(())
    }

    fn literal(&mut self, word: &str) -> Result<(), ScanError> {
        for &want in &word.as_bytes()[1..] {
            self.i += 1;
            if self.peek()? != want {
                return self.bad(&format!(
                    "in literal {word} (expecting {})",
                    quote_char(want)
                ));
            }
        }
        self.i += 1;
        Ok(())
    }

    /// An object key and its colon.
    fn key(&mut self) -> Result<(), ScanError> {
        self.space();
        if self.peek()? != b'"' {
            return self.bad("looking for beginning of object key string");
        }
        self.string()?;
        self.space();
        if self.peek()? != b':' {
            return self.bad("after object key");
        }
        self.i += 1;
        Ok(())
    }

    fn value(&mut self) -> Result<(), ScanError> {
        // The open objects and arrays: no recursion, so a deep body can't end the stack.
        let mut open: Vec<u8> = vec![];
        loop {
            self.space();
            match self.peek()? {
                b'{' => {
                    self.i += 1;
                    self.space();
                    if self.peek()? != b'}' {
                        self.key()?;
                        open.push(b'{');
                        continue;
                    }
                    self.i += 1;
                }
                b'[' => {
                    self.i += 1;
                    self.space();
                    if self.peek()? != b']' {
                        open.push(b'[');
                        continue;
                    }
                    self.i += 1;
                }
                b'"' => self.string()?,
                b'-' | b'0'..=b'9' => self.number()?,
                b't' => self.literal("true")?,
                b'f' => self.literal("false")?,
                b'n' => self.literal("null")?,
                _ => return self.bad("looking for beginning of value"),
            }
            // A value ended: the next one, or the end of what holds it.
            loop {
                let Some(&holder) = open.last() else {
                    return Ok(());
                };
                self.space();
                match (holder, self.peek()?) {
                    (b'{', b',') => {
                        self.i += 1;
                        self.key()?;
                        break;
                    }
                    (b'[', b',') => {
                        self.i += 1;
                        break;
                    }
                    (b'{', b'}') | (b'[', b']') => {
                        self.i += 1;
                        open.pop();
                    }
                    (b'{', _) => return self.bad("after object key:value pair"),
                    _ => return self.bad("after array element"),
                }
            }
        }
    }
}

/// Checks the first JSON value of a body as Go's scanner does: where it ends, or what is wrong
/// with it. Anything after the value is not read, as json.Decoder leaves it.
pub fn scan(body: &[u8]) -> Result<usize, ScanError> {
    let mut s = Scanner { b: body, i: 0 };
    s.value()?;
    Ok(s.i)
}

/// A decode error, worded as Go words it.
#[derive(Debug)]
pub struct GoError(String);

impl fmt::Display for GoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GoError {}

impl de::Error for GoError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        GoError(msg.to_string())
    }
}

/// Fills T from a decoded value.
pub fn from_value<T: DeserializeOwned>(v: Value) -> Result<T, GoError> {
    T::deserialize(De {
        v,
        at: Place::default(),
    })
}

/// The Go type each named body type stands for; any other is an anonymous struct there.
fn go_struct(rust: &str) -> &'static str {
    match rust {
        "Kv" => "runner.KV",
        "Auth" => "runner.Auth",
        "MonitorIn" => "api.monitorIn",
        _ => "struct",
    }
}

/// The Go type a Rust type is the port of, from its name (as reflect prints it).
fn go_type(rust: &str) -> String {
    let (head, args) = match rust.split_once('<') {
        Some((h, a)) => (h, a.strip_suffix('>').unwrap_or(a)),
        None => (rust, ""),
    };
    let elem = || go_type(args);
    match head.rsplit("::").next().unwrap_or(head) {
        "Option" | "Box" => elem(),
        "Vec" => format!("[]{}", elem()),
        "HashMap" | "BTreeMap" => {
            // The key is a String; a hasher may follow the value.
            let v = args.split_once(", ").map_or("", |(_, v)| v);
            let v = v
                .strip_suffix(", std::hash::random::RandomState")
                .unwrap_or(v);
            format!("map[string]{}", go_type(v))
        }
        "Map" => "map[string]interface {}".into(),
        "Value" => "interface {}".into(),
        "String" | "str" => "string".into(),
        "bool" => "bool".into(),
        "i32" => "int32".into(),
        "i8" | "i16" | "i64" | "isize" => "int".into(),
        "u8" | "u16" | "u32" | "u64" | "usize" => "uint".into(),
        "f32" | "f64" => "float64".into(),
        s => go_struct(s).into(),
    }
}

/// Where a value is: the innermost Go struct and the field names from the body down to it.
#[derive(Clone, Default)]
struct Place {
    strukt: &'static str,
    path: String,
}

struct De {
    v: Value,
    at: Place,
}

impl De {
    fn mismatch(&self, go_type: &str) -> GoError {
        let got = match &self.v {
            Value::Null => "null".to_string(),
            Value::Bool(_) => "bool".into(),
            // Go shows a number only when it is one the int can't hold.
            Value::Number(n) if go_type.starts_with("int") || go_type.starts_with("uint") => {
                format!("number {n}")
            }
            Value::Number(_) => "number".into(),
            Value::String(_) => "string".into(),
            Value::Array(_) => "array".into(),
            Value::Object(_) => "object".into(),
        };
        GoError(if self.at.path.is_empty() {
            format!("json: cannot unmarshal {got} into Go value of type {go_type}")
        } else {
            let Place { strukt, path } = &self.at;
            format!(
                "json: cannot unmarshal {got} into Go struct field {strukt}{path} of type {go_type}"
            )
        })
    }
}

macro_rules! integers {
    ($($method:ident $visit:ident $t:ty, $go:literal;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
            let n = match &self.v {
                Value::Null => Some(0),
                Value::Number(n) => n
                    .as_i64()
                    .and_then(|n| <$t>::try_from(n).ok())
                    .or_else(|| n.as_u64().and_then(|n| <$t>::try_from(n).ok())),
                _ => None,
            };
            match n {
                Some(n) => visitor.$visit(n),
                None => Err(self.mismatch($go)),
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for De {
    type Error = GoError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        self.v
            .into_deserializer()
            .deserialize_any(visitor)
            .map_err(|e: serde_json::Error| GoError(e.to_string()))
    }

    integers! {
        deserialize_i8 visit_i8 i8, "int8";
        deserialize_i16 visit_i16 i16, "int16";
        deserialize_i32 visit_i32 i32, "int32";
        deserialize_i64 visit_i64 i64, "int";
        deserialize_u8 visit_u8 u8, "uint8";
        deserialize_u16 visit_u16 u16, "uint16";
        deserialize_u32 visit_u32 u32, "uint32";
        deserialize_u64 visit_u64 u64, "uint";
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        self.deserialize_f64(visitor)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        match &self.v {
            Value::Null => visitor.visit_f64(0.0),
            Value::Number(n) => visitor.visit_f64(n.as_f64().unwrap_or_default()),
            _ => Err(self.mismatch("float64")),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        match &self.v {
            Value::Null => visitor.visit_bool(false),
            Value::Bool(b) => visitor.visit_bool(*b),
            _ => Err(self.mismatch("bool")),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        match self.v {
            Value::Null => visitor.visit_string(String::new()),
            Value::String(s) => visitor.visit_string(s),
            _ => Err(self.mismatch("string")),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        match self.v {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, GoError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, GoError> {
        let items = match &mut self.v {
            Value::Null => vec![],
            Value::Array(a) => std::mem::take(a),
            _ => return Err(self.mismatch(&go_type(type_name::<V::Value>()))),
        };
        visitor.visit_seq(Items {
            items: items.into_iter(),
            at: self.at,
        })
    }

    fn deserialize_map<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, GoError> {
        let map = match &mut self.v {
            Value::Null => Map::new(),
            Value::Object(m) => std::mem::take(m),
            _ => return Err(self.mismatch(&go_type(type_name::<V::Value>()))),
        };
        visitor.visit_map(Entries {
            entries: map.into_iter(),
            next: None,
            fields: None,
            at: self.at,
        })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        mut self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, GoError> {
        let go = go_type(type_name::<V::Value>());
        let map = match &mut self.v {
            Value::Null => Map::new(),
            Value::Object(m) => std::mem::take(m),
            _ => return Err(self.mismatch(&go)),
        };
        let mut known = Map::new();
        for (k, v) in map {
            let lower = k.to_lowercase();
            let field = fields
                .iter()
                .find(|f| **f == k)
                .or_else(|| fields.iter().find(|f| f.to_lowercase() == lower));
            // Null leaves a field as it is, so it is the same as a key that is not there.
            if let Some(f) = field
                && !v.is_null()
            {
                known.shift_remove(*f);
                known.insert((*f).into(), v);
            }
        }
        let strukt = go_struct(
            type_name::<V::Value>()
                .rsplit("::")
                .next()
                .unwrap_or_default(),
        );
        visitor.visit_map(Entries {
            entries: known.into_iter(),
            next: None,
            fields: Some(strukt.split_once('.').map_or("", |(_, s)| s)),
            at: self.at,
        })
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, GoError> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        i128 u128 char bytes byte_buf unit unit_struct tuple tuple_struct enum identifier
    }
}

struct Items {
    items: std::vec::IntoIter<Value>,
    at: Place,
}

impl<'de> de::SeqAccess<'de> for Items {
    type Error = GoError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, GoError> {
        self.items
            .next()
            .map(|v| {
                seed.deserialize(De {
                    v,
                    at: self.at.clone(),
                })
            })
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

struct Entries {
    entries: serde_json::map::IntoIter,
    next: Option<(String, Value)>,
    /// For a struct, its Go name: its fields join the path (a map's keys do not).
    fields: Option<&'static str>,
    at: Place,
}

impl<'de> de::MapAccess<'de> for Entries {
    type Error = GoError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, GoError> {
        self.next = self.entries.next();
        match &self.next {
            Some((k, _)) => seed.deserialize(k.clone().into_deserializer()).map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, GoError> {
        let (k, v) = self.next.take().unwrap_or_default();
        let mut at = self.at.clone();
        if let Some(strukt) = self.fields {
            at.strukt = strukt;
            at.path = format!("{}.{k}", at.path);
        }
        seed.deserialize(De { v, at })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::core::model::{Auth, Kv};

    /// The expected texts are what Go 1.26's json.Decoder answers.
    #[test]
    fn syntax_errors_are_gos() {
        for (body, want) in [
            (r#"{"name":tru}"#, "'}' in literal true (expecting 'e')"),
            (r#"{"a" 1}"#, "'1' after object key"),
            ("{a:1}", "'a' looking for beginning of object key string"),
            (
                r#"{"a":1,}"#,
                "'}' looking for beginning of object key string",
            ),
            ("[1 2]", "'2' after array element"),
            ("{\"a\":\"f\x01\"}", r"'\x01' in string literal"),
            (r#"{"a":"\x"}"#, "'x' in string escape code"),
            (r#"{"a":01}"#, "'1' after object key:value pair"),
            (r#"{"a":-}"#, "'}' in numeric literal"),
            (r#"{"a":1]"#, "']' after object key:value pair"),
            (r#"{"a":.5}"#, "'.' looking for beginning of value"),
            (r#"{"a":1.}"#, "'}' after decimal point in numeric literal"),
            ("}", "'}' looking for beginning of value"),
            ("[,1]", "',' looking for beginning of value"),
            ("nope", "'o' in literal null (expecting 'u')"),
            (
                r#"{"a":"\u12g"}"#,
                r"'g' in \u hexadecimal character escape",
            ),
            (r#"{"a":1x}"#, "'x' after object key:value pair"),
            (r#"{"a":é}"#, "'Ã' looking for beginning of value"),
        ] {
            assert_eq!(
                scan(body.as_bytes()),
                Err(ScanError::Syntax(format!("invalid character {want}"))),
                "{body}"
            );
        }
    }

    #[test]
    fn a_value_ends_where_go_ends_it() {
        assert_eq!(scan(br#" {"a":[1,{}, []],"b":-0.5e+3} x"#), Ok(29));
        for cut in [
            "{", r#"{"a""#, r#"{"a":"#, "[1,", r#""ab"#, r#""\u1"#, "tr", "-", "1.",
        ] {
            assert_eq!(scan(cut.as_bytes()), Err(ScanError::Eof), "{cut}");
        }
        // Deep nesting is walked, not recursed into.
        assert_eq!(scan("[".repeat(200_000).as_bytes()), Err(ScanError::Eof));
    }

    #[derive(serde::Deserialize, Debug, Default)]
    #[serde(default)]
    struct Inner {
        #[serde(rename = "X")]
        x: i64,
    }

    #[derive(serde::Deserialize, Debug, Default)]
    #[serde(default)]
    struct Body {
        name: String,
        params: Vec<Kv>,
        auth: Auth,
        n: i64,
        f: f64,
        i32: i32,
        m: HashMap<String, String>,
        p: Option<bool>,
        r: Value,
        ak: HashMap<String, Kv>,
        #[serde(rename = "in")]
        inner: Inner,
    }

    fn decode(s: &str) -> Result<Body, String> {
        from_value(serde_json::from_str(s).unwrap()).map_err(|e| e.to_string())
    }

    #[test]
    fn wrong_types_are_worded_as_go_words_them() {
        for (body, want) in [
            (
                r#"{"name":5}"#,
                "number into Go struct field .name of type string",
            ),
            (
                r#"{"name":1.5}"#,
                "number into Go struct field .name of type string",
            ),
            (
                r#"{"params":{}}"#,
                "object into Go struct field .params of type []runner.KV",
            ),
            (
                r#"{"params":[{"key":1}]}"#,
                "number into Go struct field KV.params.key of type string",
            ),
            (
                r#"{"params":["x"]}"#,
                "string into Go struct field .params of type runner.KV",
            ),
            (
                r#"{"auth":"x"}"#,
                "string into Go struct field .auth of type runner.Auth",
            ),
            (
                r#"{"auth":{"type":3}}"#,
                "number into Go struct field Auth.auth.type of type string",
            ),
            (
                r#"{"n":1.5}"#,
                "number 1.5 into Go struct field .n of type int",
            ),
            (r#"{"n":"a"}"#, "string into Go struct field .n of type int"),
            (
                r#"{"i32":3000000000}"#,
                "number 3000000000 into Go struct field .i32 of type int32",
            ),
            (
                r#"{"f":"x"}"#,
                "string into Go struct field .f of type float64",
            ),
            (
                r#"{"m":{"a":1}}"#,
                "number into Go struct field .m of type string",
            ),
            (
                r#"{"m":[]}"#,
                "array into Go struct field .m of type map[string]string",
            ),
            (r#"{"p":1}"#, "number into Go struct field .p of type bool"),
            (
                r#"{"ak":{"z":{"key":1}}}"#,
                "number into Go struct field KV.ak.key of type string",
            ),
            (
                r#"{"in":{"X":"a"}}"#,
                "string into Go struct field .in.X of type int",
            ),
        ] {
            assert_eq!(
                decode(body).unwrap_err(),
                format!("json: cannot unmarshal {want}"),
                "{body}"
            );
        }
    }

    #[test]
    fn a_body_of_the_wrong_kind_names_the_whole_type() {
        let e = from_value::<HashMap<String, Value>>(serde_json::json!([1])).unwrap_err();
        assert_eq!(
            e.to_string(),
            "json: cannot unmarshal array into Go value of type map[string]interface {}"
        );
        let e = from_value::<Kv>(serde_json::json!("x")).unwrap_err();
        assert_eq!(
            e.to_string(),
            "json: cannot unmarshal string into Go value of type runner.KV"
        );
    }

    #[test]
    fn keys_fold_null_changes_nothing_and_the_last_key_wins() {
        let b = decode(
            r#"{"NAME":"a","Name":"b","name":null,"params":null,"n":null,"p":null,"f":2,
                "m":{"k":null},"auth":null,"r":{"b":1,"a":null},"unknown":[1],"ak":{"k":null}}"#,
        )
        .unwrap();
        assert_eq!(b.name, "b");
        assert_eq!((b.n, b.f, b.i32, b.p, b.inner.x), (0, 2.0, 0, None, 0));
        assert!(b.params.is_empty());
        assert_eq!(b.auth, Auth::default());
        assert_eq!(b.m["k"], "");
        assert_eq!(b.ak["k"], Kv::default());
        assert_eq!(b.r.to_string(), r#"{"b":1,"a":null}"#);
        assert_eq!(decode("null").unwrap().name, "");
    }
}
