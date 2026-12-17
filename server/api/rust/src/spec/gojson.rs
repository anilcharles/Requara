//! Go-compatible JSON text. The Go server builds its client-facing strings with
//! encoding/json (sorted map keys, HTML characters escaped, float64 numbers printed
//! the way strconv does) and fmt's %q. Samples and examples are compared byte for
//! byte, so the same rules are kept here.

use serde_json::Value;
use std::fmt::Write;

/// encoding/json.Marshal of a value: map keys sorted, HTML characters escaped.
pub fn marshal(v: &Value) -> String {
    let mut out = String::new();
    write_compact(&mut out, v);
    out
}

/// A JSON string literal as encoding/json writes it (HTML characters escaped).
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    write_string(&mut out, s);
    out
}

fn write_compact(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => write!(out, "{i}").unwrap(),
            (_, Some(u), _) => write!(out, "{u}").unwrap(),
            (_, _, Some(f)) => out.push_str(&float(f)),
            _ => out.push_str("null"),
        },
        Value::String(s) => write_string(out, s),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_compact(out, x);
            }
            out.push(']');
        }
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, k);
                out.push(':');
                write_compact(out, &m[k.as_str()]);
            }
            out.push('}');
        }
    }
}

/// Writes a control or HTML character as a four-digit hex escape.
fn push_hex_escape(out: &mut String, c: char) {
    out.push('\\');
    out.push('u');
    write!(out, "{:04x}", c as u32).unwrap();
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '<' | '>' | '&' => push_hex_escape(out, c),
            '\u{2028}' | '\u{2029}' => push_hex_escape(out, c),
            c if (c as u32) < 0x20 => push_hex_escape(out, c),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A float64 as encoding/json prints it: whole numbers without a fraction,
/// exponent form outside 1e-6 .. 1e21 with the exponent sign kept.
pub fn float(f: f64) -> String {
    if f == 0.0 {
        return "0".to_string();
    }
    let abs = f.abs();
    if (1e-6..1e21).contains(&abs) {
        if f.fract() == 0.0 {
            // The shortest digits that read back as f, then zeros, as strconv writes them.
            return format!("{f}");
        }
        return format!("{f}");
    }
    let s = format!("{f:e}");
    if s.contains("e-") {
        s
    } else {
        s.replace('e', "e+")
    }
}

/// fmt.Sprint of a value taken from YAML or JSON.
pub fn sprint(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "<nil>".to_string(),
        Value::Bool(b) => b.to_string(),
        _ => marshal(v),
    }
}

/// fmt's %q (strconv.Quote) for a string.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\x0b' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                write!(out, "\\x{:02x}", c as u32).unwrap()
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A JSON tree whose fields are written in the order they are listed, for output
/// whose layout must match Go's struct field order.
#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    /// A number, already written the way Go writes it.
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    pub fn str(s: impl Into<String>) -> J {
        J::Str(s.into())
    }

    pub fn int(n: i64) -> J {
        J::Num(n.to_string())
    }
}

/// encoding/json.MarshalIndent(v, "", "  ").
pub fn indent(v: &J) -> String {
    let mut out = String::new();
    write_indent(&mut out, v, 0);
    out
}

/// encoding/json.Marshal of a J tree.
pub fn compact(v: &J) -> String {
    let mut out = String::new();
    write_j_compact(&mut out, v);
    out
}

fn write_j_compact(out: &mut String, v: &J) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => write_string(out, s),
        J::Arr(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_j_compact(out, x);
            }
            out.push(']');
        }
        J::Obj(m) => {
            out.push('{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, k);
                out.push(':');
                write_j_compact(out, x);
            }
            out.push('}');
        }
    }
}

fn write_indent(out: &mut String, v: &J, depth: usize) {
    let pad = "  ".repeat(depth);
    let inner = "  ".repeat(depth + 1);
    match v {
        J::Arr(a) if !a.is_empty() => {
            out.push_str("[\n");
            for (i, x) in a.iter().enumerate() {
                out.push_str(&inner);
                write_indent(out, x, depth + 1);
                if i + 1 < a.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push(']');
        }
        J::Obj(m) if !m.is_empty() => {
            out.push_str("{\n");
            for (i, (k, x)) in m.iter().enumerate() {
                out.push_str(&inner);
                write_string(out, k);
                out.push_str(": ");
                write_indent(out, x, depth + 1);
                if i + 1 < m.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push('}');
        }
        other => write_j_compact(out, other),
    }
}

/// A serde_json Value as a J tree, with object keys sorted as Go's maps are.
pub fn from_value(v: &Value) -> J {
    match v {
        Value::Null => J::Null,
        Value::Bool(b) => J::Bool(*b),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => J::Num(i.to_string()),
            (_, Some(u), _) => J::Num(u.to_string()),
            (_, _, Some(f)) => J::Num(float(f)),
            _ => J::Null,
        },
        Value::String(s) => J::Str(s.clone()),
        Value::Array(a) => J::Arr(a.iter().map(from_value).collect()),
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            J::Obj(
                keys.into_iter()
                    .map(|k| (k.clone(), from_value(&m[k.as_str()])))
                    .collect(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn floats_print_like_go() {
        assert_eq!(float(4200.0), "4200");
        assert_eq!(float(0.0), "0");
        assert_eq!(float(2.4), "2.4");
        assert_eq!(float(1e21), "1e+21");
        assert_eq!(float(1.5e-7), "1.5e-7");
    }

    #[test]
    fn marshal_sorts_keys_and_escapes_html() {
        let want = concat!(
            "{\"a\":\"",
            "\\",
            "u003c",
            "\\",
            "u0026",
            "\\",
            "u003e\",\"b\":1}"
        );
        assert_eq!(marshal(&json!({"b": 1, "a": "<&>"})), want);
    }

    #[test]
    fn quote_matches_strconv() {
        assert_eq!(quote("a\"b\\"), "\"a\\\"b\\\\\"");
        assert_eq!(quote("\x01"), "\"\\x01\"");
    }
}
