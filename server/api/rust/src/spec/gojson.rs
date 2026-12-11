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
            return format!("{f:.0}");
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
