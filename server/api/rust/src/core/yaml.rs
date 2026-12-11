//! A YAML writer that follows gopkg.in/yaml.v3 for the shapes the collection files use:
//! block mappings and sequences indented by two, and a scalar style chosen the way
//! yaml.v3 chooses it (plain, single-quoted, double-quoted or literal). Lines are
//! never folded, as yaml.v3 does not fold at the default width here.

use regex::Regex;
use std::sync::OnceLock;

/// A YAML value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Y {
    Map(Vec<(String, Y)>),
    Seq(Vec<Y>),
    Str(String),
    Int(i64),
    Bool(bool),
}

/// The text of a whole document (a block mapping at the top level).
pub fn document(root: &Y) -> String {
    let mut out = String::new();
    match root {
        Y::Map(m) if !m.is_empty() => emit_map(&mut out, m, 0, false),
        Y::Map(_) => out.push_str("{}\n"),
        other => {
            out.push_str(&scalar_or_inline(other));
            out.push('\n');
        }
    }
    out
}

fn pad(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push(' ');
    }
}

fn emit_map(out: &mut String, entries: &[(String, Y)], indent: usize, inline_first: bool) {
    for (i, (k, v)) in entries.iter().enumerate() {
        if !(i == 0 && inline_first) {
            pad(out, indent);
        }
        out.push_str(&key_text(k));
        out.push(':');
        match v {
            Y::Map(m) if !m.is_empty() => {
                out.push('\n');
                emit_map(out, m, indent + 2, false);
            }
            Y::Seq(s) if !s.is_empty() => {
                out.push('\n');
                emit_seq(out, s, indent + 2, false);
            }
            Y::Str(s) if s.contains('\n') => {
                out.push(' ');
                literal_block(out, s, indent + 2);
            }
            other => {
                out.push(' ');
                out.push_str(&scalar_or_inline(other));
                out.push('\n');
            }
        }
    }
}

fn emit_seq(out: &mut String, items: &[Y], indent: usize, inline_first: bool) {
    for (i, item) in items.iter().enumerate() {
        if !(i == 0 && inline_first) {
            pad(out, indent);
        }
        out.push_str("- ");
        match item {
            Y::Map(m) if !m.is_empty() => emit_map(out, m, indent + 2, true),
            Y::Seq(s) if !s.is_empty() => emit_seq(out, s, indent + 2, true),
            Y::Str(s) if s.contains('\n') => literal_block(out, s, indent + 2),
            other => {
                out.push_str(&scalar_or_inline(other));
                out.push('\n');
            }
        }
    }
}

/// The text of a scalar or an empty collection, without a line break.
fn scalar_or_inline(v: &Y) -> String {
    match v {
        Y::Str(s) => str_scalar(s),
        Y::Int(n) => n.to_string(),
        Y::Bool(b) => b.to_string(),
        Y::Map(_) => "{}".into(),
        Y::Seq(_) => "[]".into(),
    }
}

/// A literal block: the header, then each line indented by content_indent.
fn literal_block(out: &mut String, s: &str, content_indent: usize) {
    let body = s.strip_suffix('\n').unwrap_or(s);
    let chomp = if s.ends_with("\n\n") {
        "+"
    } else if s.ends_with('\n') {
        ""
    } else {
        "-"
    };
    let indicator = if s.starts_with(' ') { "2" } else { "" };
    out.push('|');
    out.push_str(indicator);
    out.push_str(chomp);
    out.push('\n');
    for line in body.split('\n') {
        if !line.is_empty() {
            pad(out, content_indent);
            out.push_str(line);
        }
        out.push('\n');
    }
}

/// A mapping key: a string written with the same style rules as a value.
fn key_text(k: &str) -> String {
    str_scalar(k)
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("yaml pattern"))
}

/// Whether yaml.v3 would read the text as a plain string (not a number, bool or null).
fn resolves_to_string(s: &str) -> bool {
    static NULL_BOOL: OnceLock<Regex> = OnceLock::new();
    static NUMBER: OnceLock<Regex> = OnceLock::new();
    static OLD_BOOL: OnceLock<Regex> = OnceLock::new();
    static BASE60: OnceLock<Regex> = OnceLock::new();
    if s.is_empty() || s == "<<" || s == "=" {
        return false;
    }
    let null_bool = regex(
        &NULL_BOOL,
        r"^(~|null|Null|NULL|true|True|TRUE|false|False|FALSE)$",
    );
    if null_bool.is_match(s) {
        return false;
    }
    let number = regex(
        &NUMBER,
        r"^[-+]?(0x[0-9a-fA-F_]+|0o[0-7_]+|0b[01_]+|[0-9][0-9_]*|\.[0-9]+|[0-9][0-9_]*\.[0-9_]*|\.inf|\.Inf|\.INF|\.nan|\.NaN|\.NAN)([eE][-+]?[0-9]+)?$",
    );
    if number.is_match(s) {
        return false;
    }
    let old_bool = regex(
        &OLD_BOOL,
        r"^(y|Y|yes|Yes|YES|n|N|no|No|NO|on|On|ON|off|Off|OFF)$",
    );
    let base60 = regex(&BASE60, r"^[-+]?[0-9][0-9_]*(:[0-5]?[0-9])+(\.[0-9_]*)?$");
    !(old_bool.is_match(s) || base60.is_match(s))
}

/// yaml.v3's printable test: tabs and other control characters are not printable.
fn printable(c: char) -> bool {
    let u = c as u32;
    u == 0x0A
        || (0x20..=0x7E).contains(&u)
        || u == 0x85
        || (0xA0..=0xD7FF).contains(&u)
        || ((0xE000..=0xFFFD).contains(&u) && u != 0xFEFF)
        || (0x10000..=0x10FFFF).contains(&u)
}

fn blank(c: Option<&char>) -> bool {
    matches!(c, None | Some(' ') | Some('\t') | Some('\n'))
}

/// Whether the text may be written unquoted in block context.
fn plain_allowed(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() || s.starts_with("---") || s.starts_with("...") {
        return false;
    }
    if chars.iter().any(|&c| !printable(c) || c == '\n') {
        return false;
    }
    if chars[0] == ' ' || chars[chars.len() - 1] == ' ' {
        return false;
    }
    if "#,[]{}&*!|>'\"%@\x60".contains(chars[0]) {
        return false;
    }
    if "?:-".contains(chars[0]) && blank(chars.get(1)) {
        return false;
    }
    for i in 1..chars.len() {
        if chars[i] == ':' && blank(chars.get(i + 1)) {
            return false;
        }
        if chars[i] == '#' && blank(Some(&chars[i - 1])) {
            return false;
        }
    }
    true
}

/// A string scalar on one line, quoted the way yaml.v3 quotes it.
pub fn str_scalar(s: &str) -> String {
    if !resolves_to_string(s) {
        return double_quoted(s);
    }
    if plain_allowed(s) {
        return s.to_string();
    }
    if s.chars().all(printable) && !s.contains('\n') {
        return format!("'{}'", s.replace('\'', "''"));
    }
    double_quoted(s)
}

fn double_quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c if !printable(c) => {
                let u = c as u32;
                if u <= 0xFF {
                    out.push_str(&format!("\\x{u:02X}"));
                } else if u <= 0xFFFF {
                    out.push_str(&format!("\\u{u:04X}"));
                } else {
                    out.push_str(&format!("\\U{u:08X}"));
                }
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

    #[test]
    fn quoting_follows_yaml_v3() {
        assert_eq!(str_scalar("Notes"), "Notes");
        assert_eq!(str_scalar("1"), "\"1\"");
        assert_eq!(str_scalar("{}"), "'{}'");
        assert_eq!(str_scalar(""), "\"\"");
        assert_eq!(str_scalar("yes"), "\"yes\"");
        assert_eq!(str_scalar("a: b"), "'a: b'");
        assert_eq!(str_scalar("trailing "), "'trailing '");
        assert_eq!(str_scalar("https://x.test/a"), "https://x.test/a");
        assert_eq!(str_scalar("tab\there"), "\"tab\\there\"");
    }

    #[test]
    fn maps_and_sequences_are_indented_by_two() {
        let doc = Y::Map(vec![
            ("name".into(), Y::Str("x".into())),
            (
                "variables".into(),
                Y::Seq(vec![Y::Map(vec![
                    ("key".into(), Y::Str("a".into())),
                    ("value".into(), Y::Str("b".into())),
                ])]),
            ),
            (
                "body".into(),
                Y::Map(vec![("content".into(), Y::Str("one\ntwo".into()))]),
            ),
        ]);
        assert_eq!(
            document(&doc),
            "name: x\nvariables:\n  - key: a\n    value: b\nbody:\n  content: |-\n    one\n    two\n"
        );
    }
}
