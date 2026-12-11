//! Masking secrets: what a request sends (redactor) and what the endpoint
//! echoes back (response masker), as the Go runner does them (runner.go).

use std::collections::HashSet;

use super::helpers::MASK;
use super::query::{path_escape, query_escape};

/// Secrets shorter than this are not masked in a response: a PIN or "true" matches too much.
pub const MIN_ECHO_SECRET: usize = 6;

/// Replaces every occurrence of each secret of four bytes or more, longest first.
pub struct Redactor {
    list: Vec<String>,
}

pub fn redactor(secrets: &[String]) -> Redactor {
    let mut list: Vec<String> = secrets.iter().filter(|s| s.len() >= 4).cloned().collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    Redactor { list }
}

impl Redactor {
    pub fn apply(&self, s: &str) -> String {
        self.list
            .iter()
            .fold(s.to_string(), |acc, sec| acc.replace(sec.as_str(), MASK))
    }
}

/// Masks the forms an echo takes: the value as is, URL-encoded, and JSON-escaped.
/// Go sorts the candidates with an unstable sort, so from three secrets on, two
/// equal-length candidates that overlap in a response can be masked in a different
/// order. No port can copy that order; only that case differs.
pub struct ResponseMasker {
    list: Vec<String>,
}

pub fn response_masker(secrets: &[String]) -> ResponseMasker {
    let mut cands: Vec<String> = Vec::new();
    for sec in secrets {
        if sec.len() < MIN_ECHO_SECRET {
            continue;
        }
        cands.push(sec.clone());
        cands.push(query_escape(sec));
        cands.push(path_escape(sec));
        let plain = json_inner(sec, false);
        cands.push(plain.replace('/', "\\/")); // JSON from PHP and others
        cands.push(plain.clone());
        cands.push(json_inner(sec, true));
    }
    let mut seen = HashSet::new();
    let mut list: Vec<String> = cands
        .into_iter()
        .filter(|v| v.len() >= MIN_ECHO_SECRET && seen.insert(v.clone()))
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    ResponseMasker { list }
}

impl ResponseMasker {
    pub fn apply(&self, s: &str) -> String {
        self.list
            .iter()
            .fold(s.to_string(), |acc, sec| replace_token(&acc, sec, MASK))
    }
}

/// The inside of a JSON string, as Go's encoding/json writes it. With
/// escape_html, < > and & become escapes (json.Marshal); without it they stay
/// (an Encoder with SetEscapeHTML(false)). U+2028 and U+2029 are escaped either way.
pub fn json_inner(s: &str, escape_html: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let n = c as u32;
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '<' | '>' | '&' if escape_html => push_u_escape(&mut out, n),
            _ if n < 0x20 || n == 0x2028 || n == 0x2029 => push_u_escape(&mut out, n),
            _ => out.push(c),
        }
    }
    out
}

fn push_u_escape(out: &mut String, n: u32) {
    out.push('\\');
    out.push('u');
    out.push_str(&format!("{n:04x}"));
}

/// Replaces each occurrence of tok in s that isn't part of a longer word: where
/// tok starts (ends) with a letter, digit or _, the byte before (after) it must
/// not be one.
pub fn replace_token(s: &str, tok: &str, with: &str) -> String {
    let (sb, tb) = (s.as_bytes(), tok.as_bytes());
    if tb.is_empty() || !s.contains(tok) {
        return s.to_string();
    }
    let head_word = is_word_byte(tb[0]);
    let tail_word = is_word_byte(tb[tb.len() - 1]);
    let mut out: Vec<u8> = Vec::with_capacity(sb.len());
    let (mut last, mut i) = (0, 0);
    while let Some(k) = find_bytes(&sb[i..], tb) {
        let at = i + k;
        let end = at + tb.len();
        if (head_word && at > 0 && is_word_byte(sb[at - 1]))
            || (tail_word && end < sb.len() && is_word_byte(sb[end]))
        {
            i = at + 1;
            continue;
        }
        out.extend_from_slice(&sb[last..at]);
        out.extend_from_slice(with.as_bytes());
        last = end;
        i = end;
    }
    if last == 0 {
        return s.to_string();
    }
    out.extend_from_slice(&sb[last..]);
    String::from_utf8(out)
        .expect("a token matches at character boundaries, so the text stays UTF-8")
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn is_word_byte(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}
