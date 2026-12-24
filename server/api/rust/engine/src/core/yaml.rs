//! A YAML writer that follows gopkg.in/yaml.v3: block mappings and sequences, and a scalar style
//! chosen the way its encoder (stringv) and its emitter (yaml_emitter_analyze_scalar) choose it:
//! plain, single-quoted, double-quoted or literal. Lines are never folded, as yaml.v3 does not
//! fold at its default width. Strings are valid UTF-8 here, so yaml.v3's !!binary never applies.

use regex::Regex;
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::OnceLock;

/// A YAML value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Y {
    Map(Vec<(String, Y)>),
    Seq(Vec<Y>),
    Str(String),
    /// A scalar written from a yaml.Node with no tag: plain where the text allows it, even when
    /// it then reads as a number or a boolean.
    Raw(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
}

/// The text of a whole document (a block mapping at the top level), as an Encoder with
/// SetIndent(2) writes it.
pub fn document(root: &Y) -> String {
    document_indent(root, 2)
}

/// yaml.Marshal of a decoded JSON value: indented by four, keys in yaml.v3's order, every number
/// a float64.
pub fn marshal_json(v: &Value) -> String {
    document_indent(&from_json(v), 4)
}

fn document_indent(root: &Y, step: usize) -> String {
    let mut e = Emitter {
        out: String::new(),
        step,
    };
    match root {
        Y::Map(m) if !m.is_empty() => e.map(m, 0, false),
        Y::Seq(s) if !s.is_empty() => e.seq(s, 0, false),
        other => {
            e.out.push_str(&one_line(other));
            e.out.push('\n');
        }
    }
    e.out
}

fn from_json(v: &Value) -> Y {
    match v {
        Value::Null => Y::Null,
        Value::Bool(b) => Y::Bool(*b),
        Value::Number(n) => Y::Float(n.as_f64().unwrap_or_default()),
        Value::String(s) => Y::Str(s.clone()),
        Value::Array(a) => Y::Seq(a.iter().map(from_json).collect()),
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            sort_keys(&mut keys);
            Y::Map(
                keys.into_iter()
                    .map(|k| (k.clone(), from_json(&m[k.as_str()])))
                    .collect(),
            )
        }
    }
}

/// Sorts keys with yaml.v3's comparison. It is not a total order for every set of keys, which
/// slice::sort_by may refuse with a panic, so this is an insertion sort; the keys come in byte
/// order, where few of them have to move.
fn sort_keys(keys: &mut [&String]) {
    let runes: Vec<Vec<char>> = keys.iter().map(|k| k.chars().collect()).collect();
    let mut order: Vec<usize> = (0..keys.len()).collect();
    for i in 1..order.len() {
        let mut j = i;
        while j > 0 && key_less(&runes[order[j]], &runes[order[j - 1]]) {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
    let sorted: Vec<&String> = order.iter().map(|&i| keys[i]).collect();
    keys.copy_from_slice(&sorted);
}

/// yaml.v3's keyList.Less for two strings (sorter.go): numbers inside them compare by value, and
/// letters come after everything else, except right after a digit.
fn key_less(a: &[char], b: &[char]) -> bool {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    let digit = |c: char| c.general_category() == GeneralCategory::DecimalNumber;
    let letter = |c: char| c.general_category_group() == GeneralCategoryGroup::Letter;
    let number = |s: &[char], from: usize, lead: i64| {
        let mut n = lead;
        let mut i = from;
        while i < s.len() && digit(s[i]) {
            n = n.wrapping_mul(10).wrapping_add(s[i] as i64 - '0' as i64);
            i += 1;
        }
        (n, i)
    };
    let mut digits = false;
    for i in 0..a.len().min(b.len()) {
        if a[i] == b[i] {
            digits = digit(a[i]);
            continue;
        }
        let (al, bl) = (letter(a[i]), letter(b[i]));
        if al && bl {
            return a[i] < b[i];
        }
        if al || bl {
            return if digits { al } else { bl };
        }
        let mut lead = 0;
        if a[i] == '0' || b[i] == '0' {
            let before = a[..i].iter().rev().take_while(|c| digit(**c));
            lead = i64::from(before.into_iter().any(|c| *c != '0'));
        }
        let (an, ai) = number(a, i, lead);
        let (bn, bi) = number(b, i, lead);
        return match an.cmp(&bn).then(ai.cmp(&bi)) {
            Ordering::Equal => a[i] < b[i],
            o => o == Ordering::Less,
        };
    }
    a.len() < b.len()
}

struct Emitter {
    out: String,
    /// The emitter's best_indent.
    step: usize,
}

impl Emitter {
    fn pad(&mut self, n: usize) {
        self.out.extend(std::iter::repeat_n(' ', n));
    }

    /// The indent of what is inside a mapping at indent: the next multiple of the step.
    fn deeper(&self, indent: usize) -> usize {
        self.step * ((indent + self.step) / self.step)
    }

    fn map(&mut self, entries: &[(String, Y)], indent: usize, inline_first: bool) {
        let inner = self.deeper(indent);
        for (i, (k, v)) in entries.iter().enumerate() {
            if !(i == 0 && inline_first) {
                self.pad(indent);
            }
            // The emitter writes a key of more than 128 bytes, or one that is written as a
            // literal block, as an explicit key.
            // yaml.v3's check_simple_key refuses any scalar over more than one line.
            let block = k.contains('\n') && Analysis::of(k).block;
            if k.contains(BREAKS) || k.len() > 128 {
                self.out.push_str("? ");
                if block {
                    self.literal(k, inner);
                } else {
                    self.out.push_str(&indent_breaks(str_scalar(k), inner));
                    self.out.push('\n');
                }
                self.pad(indent);
                self.out.push(':');
                match v {
                    Y::Map(m) if !m.is_empty() => {
                        self.pad(inner - indent - 1);
                        self.map(m, inner, true);
                        continue;
                    }
                    Y::Seq(s) if !s.is_empty() => {
                        self.pad(inner - indent - 1);
                        self.seq(s, inner, true);
                        continue;
                    }
                    _ => {}
                }
            } else {
                self.out.push_str(&key_text(k));
                self.out.push(':');
            }
            match v {
                Y::Map(m) if !m.is_empty() => {
                    self.out.push('\n');
                    self.map(m, inner, false);
                }
                Y::Seq(s) if !s.is_empty() => {
                    self.out.push('\n');
                    self.seq(s, inner, false);
                }
                other => {
                    self.out.push(' ');
                    self.scalar(other, inner);
                }
            }
        }
    }

    fn seq(&mut self, items: &[Y], indent: usize, inline_first: bool) {
        for (i, item) in items.iter().enumerate() {
            if !(i == 0 && inline_first) {
                self.pad(indent);
            }
            self.out.push_str("- ");
            match item {
                Y::Map(m) if !m.is_empty() => self.map(m, indent + 2, true),
                Y::Seq(s) if !s.is_empty() => self.seq(s, indent + 2, true),
                other => self.scalar(other, indent + 2),
            }
        }
    }

    /// A scalar or an empty collection, and the end of its line.
    fn scalar(&mut self, v: &Y, content_indent: usize) {
        match v {
            Y::Str(s) | Y::Raw(s) if s.contains('\n') && Analysis::of(s).block => {
                self.literal(s, content_indent)
            }
            other => {
                self.out
                    .push_str(&indent_breaks(one_line(other), content_indent));
                self.out.push('\n');
            }
        }
    }

    /// A literal block: the header, then each line indented by content_indent.
    fn literal(&mut self, s: &str, content_indent: usize) {
        let chomp = if s == "\n" || s.ends_with("\n\n") {
            "+"
        } else if s.ends_with('\n') {
            ""
        } else {
            "-"
        };
        self.out.push('|');
        if s.starts_with([' ', '\n']) {
            self.out.push_str(&self.step.to_string());
        }
        self.out.push_str(chomp);
        // As yaml.v3's write_literal: the first line break of the value ends the header line;
        // otherwise the first text starts a line of its own. Text after a break is indented.
        let mut breaks = true;
        let mut line_start = false;
        for c in s.chars() {
            if matches!(c, '\n' | '\u{2028}' | '\u{2029}') {
                self.out.push(c);
                breaks = true;
                line_start = true;
                continue;
            }
            if breaks {
                if !line_start {
                    self.out.push('\n');
                }
                self.pad(content_indent);
                breaks = false;
                line_start = false;
            }
            self.out.push(c);
        }
        if !s.ends_with('\n') {
            self.out.push('\n');
        }
    }
}

/// The text of a scalar or an empty collection, without a line break.
fn one_line(v: &Y) -> String {
    match v {
        Y::Str(s) => str_scalar(s),
        Y::Raw(s) => {
            let a = Analysis::of(s);
            if s.contains('\n') {
                double_quoted(s)
            } else if a.plain {
                s.clone()
            } else {
                a.quoted(s)
            }
        }
        Y::Int(n) => n.to_string(),
        Y::Float(f) => float(*f),
        Y::Bool(b) => b.to_string(),
        Y::Null => "null".into(),
        Y::Map(_) => "{}".into(),
        Y::Seq(_) => "[]".into(),
    }
}

/// strconv.FormatFloat(f, 'g', -1, 64): an exponent from 1e+06 up and below 1e-04.
fn float(f: f64) -> String {
    let s = format!("{f:e}");
    let (digits, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if f == 0.0 || (-4..6).contains(&exp) {
        return format!("{f}");
    }
    let sign = if exp < 0 { '-' } else { '+' };
    format!("{digits}e{sign}{:02}", exp.abs())
}

/// yaml.v3's single-quoted writer: after a line or paragraph separator (U+2028, U+2029) the
/// next character that is not a space starts at the scalar's indent.
fn indent_breaks(text: String, indent: usize) -> String {
    const SEPARATORS: [char; 2] = ['\u{2028}', '\u{2029}'];
    if !text.starts_with('\'') || !text.contains(SEPARATORS) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + indent);
    let mut column = None;
    let last = text.len() - 1;
    for (i, c) in text.char_indices() {
        if SEPARATORS.contains(&c) {
            out.push(c);
            column = Some(0);
            continue;
        }
        match column {
            Some(n) if c == ' ' => column = Some(n + 1),
            // The closing quote is an indicator, written without the indent.
            Some(n) if i != last => {
                out.extend(std::iter::repeat_n(' ', indent.saturating_sub(n)));
                column = None;
            }
            _ => column = None,
        }
        out.push(c);
    }
    out
}

/// A mapping key: a string written with the same style rules as a value, on one line.
fn key_text(k: &str) -> String {
    if k.contains(BREAKS) {
        return double_quoted(k);
    }
    str_scalar(k)
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("yaml pattern"))
}

/// Whether yaml.v3 may write the text plain: it reads back as a string (resolve.go), and YAML 1.1
/// does not read it as a boolean or a base 60 number.
fn reads_as_string(s: &str) -> bool {
    static FLOAT: OnceLock<Regex> = OnceLock::new();
    static BASE60: OnceLock<Regex> = OnceLock::new();
    let Some(first) = s.bytes().next() else {
        return false;
    };
    const WORDS: [&str; 37] = [
        "~", "null", "Null", "NULL", "true", "True", "TRUE", "false", "False", "FALSE", ".nan",
        ".NaN", ".NAN", ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf", "-.Inf",
        "-.INF", "y", "Y", "yes", "Yes", "YES", "on", "On", "ON", "n", "N", "no", "No", "NO",
        "off", "Off",
    ];
    if WORDS.contains(&s) || s == "OFF" {
        return false;
    }
    let float = regex(
        &FLOAT,
        r"^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$",
    );
    let is_float = |s: &str| float.is_match(s) && s.parse::<f64>().is_ok_and(f64::is_finite);
    match first {
        b'.' => !is_float(s),
        b'0'..=b'9' | b'+' | b'-' => {
            let base60 = regex(&BASE60, r"^[-+]?[0-9][0-9_]*(:[0-5]?[0-9])+(\.[0-9_]*)?$");
            let plain = s.replace('_', "");
            !(is_timestamp(s) || is_int(&plain) || is_float(&plain) || base60.is_match(s))
        }
        _ => true,
    }
}

/// strconv.ParseInt or ParseUint with base 0, in 64 bits.
fn is_int(s: &str) -> bool {
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = digits.to_ascii_lowercase();
    let (radix, body) = if let Some(h) = lower.strip_prefix("0x") {
        (16, h)
    } else if let Some(b) = lower.strip_prefix("0b") {
        (2, b)
    } else if let Some(o) = lower.strip_prefix("0o") {
        (8, o)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    // from_str_radix takes a sign of its own, which Go does not.
    !body.starts_with(['+', '-'])
        && u64::from_str_radix(body, radix).is_ok_and(|n| !negative || n <= 1 << 63)
}

/// yaml.v3's parseTimestamp.
fn is_timestamp(s: &str) -> bool {
    static TIME: OnceLock<Regex> = OnceLock::new();
    let re = regex(
        &TIME,
        r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:[Tt]([0-9]{1,2}):([0-9]{1,2}):([0-9]{1,2})(?:[.,][0-9]+)?(?:Z|[-+][0-9]{2}:[0-9]{2}))|(?: +([0-9]{1,2}):([0-9]{1,2}):([0-9]{1,2})(?:[.,][0-9]+)?))?$",
    );
    let Some(c) = re.captures(s) else {
        return false;
    };
    let n = |i: usize| {
        c.get(i)
            .map_or(0, |m| m.as_str().parse::<u32>().unwrap_or(99))
    };
    chrono::NaiveDate::from_ymd_opt(n(1) as i32, n(2), n(3)).is_some()
        && n(4).max(n(7)) < 24
        && [5, 6, 8, 9].into_iter().all(|i| n(i) < 60)
}

/// yaml.v3's printable test. A character outside the Basic Multilingual Plane (an emoji) is not
/// printable there, so it is written as an escape.
fn printable(c: char) -> bool {
    matches!(c, '\n' | ' '..='~' | '\u{a0}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}')
        && c != '\u{feff}'
}

/// The characters the emitter takes for a line break.
const BREAKS: [char; 5] = ['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];

/// Which styles a scalar may have outside of flow collections (yaml_emitter_analyze_scalar).
struct Analysis {
    plain: bool,
    single: bool,
    block: bool,
}

impl Analysis {
    fn of(s: &str) -> Self {
        let chars: Vec<char> = s.chars().collect();
        let is_break = |c: char| BREAKS.contains(&c);
        let blank = |c: Option<&char>| matches!(c, None | Some(' ' | '\t'));
        let mut indicators = s.starts_with("---") || s.starts_with("...");
        let (mut breaks, mut special, mut tabs) = (false, false, false);
        let (mut break_space, mut space_break) = (false, false);
        for (i, &c) in chars.iter().enumerate() {
            let before = i.checked_sub(1).map(|p| chars[p]);
            let followed_by_blank = blank(chars.get(i + 1));
            indicators |= match c {
                '#' => before.is_none_or(|b| matches!(b, ' ' | '\t' | '\0') || is_break(b)),
                ':' => followed_by_blank,
                '?' | '-' => i == 0 && followed_by_blank,
                ',' | '[' | ']' | '{' | '}' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%'
                | '@' | '`' => i == 0,
                _ => false,
            };
            match c {
                '\t' => tabs = true,
                c if !printable(c) => special = true,
                _ => {}
            }
            if c == ' ' {
                break_space |= before.is_some_and(is_break);
            } else if is_break(c) {
                breaks = true;
                space_break |= before == Some(' ');
            }
        }
        let edge = |c: Option<&char>| c.is_some_and(|&c| c == ' ' || is_break(c));
        let single = !(break_space || space_break || tabs || special);
        Analysis {
            plain: single && !breaks && !indicators && !edge(chars.first()) && !edge(chars.last()),
            single,
            block: !chars.is_empty() && !(space_break || special || chars.last() == Some(&' ')),
        }
    }

    fn quoted(&self, s: &str) -> String {
        if self.single {
            format!("'{}'", s.replace('\'', "''"))
        } else {
            double_quoted(s)
        }
    }
}

/// A string scalar on one line, quoted the way yaml.v3 quotes it.
pub fn str_scalar(s: &str) -> String {
    let a = Analysis::of(s);
    if s.contains('\n') || !reads_as_string(s) {
        double_quoted(s)
    } else if a.plain {
        s.to_string()
    } else {
        a.quoted(s)
    }
}

fn double_quoted(s: &str) -> String {
    // yaml.v3's is_bom looks at the start of the value, not at the character: a value that
    // starts with a BOM has every character escaped.
    let all = s.starts_with('\u{feff}');
    let mut out = String::from("\"");
    for c in s.chars() {
        let named = match c {
            '\0' => "\\0",
            '\x07' => "\\a",
            '\x08' => "\\b",
            '\t' => "\\t",
            '\n' => "\\n",
            '\x0b' => "\\v",
            '\x0c' => "\\f",
            '\r' => "\\r",
            '\x1b' => "\\e",
            '"' => "\\\"",
            '\\' => "\\\\",
            '\u{85}' => "\\N",
            '\u{a0}' => "\\_",
            '\u{2028}' => "\\L",
            '\u{2029}' => "\\P",
            c if all || !printable(c) => {
                out.push_str(&hex_escape(c as u32));
                continue;
            }
            c => {
                out.push(c);
                continue;
            }
        };
        out.push_str(named);
    }
    out.push('"');
    out
}

/// yaml.v3's escape of a character by its value.
fn hex_escape(u: u32) -> String {
    if u <= 0xFF {
        format!("\\x{u:02X}")
    } else if u <= 0xFFFF {
        format!("\\u{u:04X}")
    } else {
        format!("\\U{u:08X}")
    }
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
