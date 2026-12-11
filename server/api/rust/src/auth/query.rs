//! Query strings as Go writes them: url.QueryEscape for each part and
//! url.Values.Encode's sorted keys.

use std::collections::BTreeMap;

/// url.QueryEscape: letters, digits and - _ . ~ stay; a space is '+'; the rest is %XX.
pub fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// url.Values.Encode for single values: keys in sorted order.
pub fn encode(values: &BTreeMap<String, String>) -> String {
    values
        .iter()
        .map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v)))
        .collect::<Vec<_>>()
        .join("&")
}
