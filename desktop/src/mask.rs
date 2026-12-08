//! Secret masking for sends made from this computer, with the server's rules
//! (`redactor` and `responseMasker` in server/api/internal/runner/runner.go),
//! so a local send hides what a send through the server hides.
//!
//! What goes out, and what scripts see, keep the real values: only what is
//! shown is masked.

/// What a masked secret is shown as, on the web and the desktop alike.
pub const MASK: &str = "••••••••";

/// The shortest secret masked in a response (the server's `minEchoSecret`).
/// Shorter values (a PIN, "true", "1234") match too much legitimate content.
const MIN_ECHO_SECRET: usize = 6;

/// The shortest secret masked in the request view (the server's `redactor`).
const MIN_REQUEST_SECRET: usize = 4;

/// Masks secrets in what the user wrote (the request view): every occurrence,
/// anywhere, of a secret of 4 or more bytes, longest first.
#[allow(dead_code)] // local sends show no request view yet; kept for parity
pub fn redactor(secrets: &[String]) -> impl Fn(&str) -> String + use<> {
    let mut list: Vec<String> = secrets
        .iter()
        .filter(|s| s.len() >= MIN_REQUEST_SECRET)
        .cloned()
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    move |text: &str| {
        let mut text = text.to_string();
        for sec in &list {
            text = text.replace(sec.as_str(), MASK);
        }
        text
    }
}

/// Masks secrets in content the endpoint wrote, which, unlike the request,
/// the user didn't write: so it only masks a whole token (a secret "12345"
/// leaves "123456" and "a12345" alone) and skips short secrets. It also masks
/// the forms an echo commonly takes: JSON-escaped and URL-encoded.
pub fn response_masker(secrets: &[String]) -> impl Fn(&str) -> String + use<> {
    let mut list: Vec<String> = Vec::new();
    let mut add = |v: String| {
        if v.len() >= MIN_ECHO_SECRET && !list.contains(&v) {
            list.push(v);
        }
    };
    for sec in secrets.iter().filter(|s| s.len() >= MIN_ECHO_SECRET) {
        add(sec.clone());
        add(query_escape(sec));
        add(path_escape(sec));
        let plain = json_escape(sec, false);
        add(plain.replace('/', r"\/")); // JSON from PHP and others
        add(plain);
        add(json_escape(sec, true));
    }
    list.sort_by_key(|s| std::cmp::Reverse(s.len()));
    move |text: &str| {
        let mut text = text.to_string();
        for sec in &list {
            text = replace_token(&text, sec, MASK);
        }
        text
    }
}

/// Replaces each occurrence of `tok` in `s` that isn't part of a longer word:
/// where `tok` starts (ends) with a letter, digit or _, the byte before
/// (after) it must not be one.
fn replace_token(s: &str, tok: &str, with: &str) -> String {
    let bytes = s.as_bytes();
    let (head_word, tail_word) = (
        is_word_byte(tok.as_bytes()[0]),
        is_word_byte(tok.as_bytes()[tok.len() - 1]),
    );
    // A match starts on a character boundary, so stepping past a rejected
    // match by its first character's length stays on one.
    let step = tok.chars().next().map_or(1, char::len_utf8);
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while let Some(k) = s[i..].find(tok) {
        let (at, end) = (i + k, i + k + tok.len());
        if (head_word && at > 0 && is_word_byte(bytes[at - 1]))
            || (tail_word && end < s.len() && is_word_byte(bytes[end]))
        {
            i = at + step;
            continue;
        }
        out.push_str(&s[last..at]);
        out.push_str(with);
        last = end;
        i = end;
    }
    out.push_str(&s[last..]);
    out
}

fn is_word_byte(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

/// Go's `url.QueryEscape`: a space is `+`, all but `A-Za-z0-9-_.~` escaped.
fn query_escape(s: &str) -> String {
    escape(
        s,
        |c| c.is_ascii_alphanumeric() || b"-_.~".contains(&c),
        true,
    )
}

/// Go's `url.PathEscape`: as `QueryEscape` but `$&+:=@` stay and a space is
/// `%20`.
fn path_escape(s: &str) -> String {
    escape(
        s,
        |c| c.is_ascii_alphanumeric() || b"-_.~$&+:=@".contains(&c),
        false,
    )
}

fn escape(s: &str, keep: impl Fn(u8) -> bool, space_plus: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if keep(c) {
            out.push(c as char);
        } else if c == b' ' && space_plus {
            out.push('+');
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// The inside of a JSON string as Go's encoder writes it: `"` and `\`
/// escaped, `\n` `\r` `\t` `\b` `\f` short, other control characters,
/// U+2028 and U+2029 as `\u00xx`; with `html`, `<` `>` `&` too (Go's
/// `json.Marshal`).
fn json_escape(s: &str, html: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' if html => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// TestResponseMaskerLeavesLegitimateContentAlone, case for case.
    #[test]
    fn response_masker_leaves_legitimate_content_alone() {
        let m = MASK;
        let mask = response_masker(&owned(&["123456", "admin1", "true", "", "a/b+c\"d<e>"]));
        let cases = [
            (
                r#"{"n":1234567,"id":"x123456"}"#.to_string(),
                r#"{"n":1234567,"id":"x123456"}"#.to_string(),
            ), // part of a longer token
            (r#"{"n":123456}"#.into(), format!(r#"{{"n":{m}}}"#)), // the whole token
            ("administrator admin1".into(), format!("administrator {m}")),
            (r#"{"ok":true}"#.into(), r#"{"ok":true}"#.into()), // shorter than the minimum: never masked
            ("Bearer admin1.".into(), format!("Bearer {m}.")),
            (r#"{"k":"a/b+c\"d<e>"}"#.into(), format!(r#"{{"k":"{m}"}}"#)), // JSON-escaped
            (
                r#"{"k":"a\/b+c\"d<e>"}"#.into(),
                format!(r#"{{"k":"{m}"}}"#),
            ), // PHP-style \/
            ("?q=a%2Fb%2Bc%22d%3Ce%3E".into(), format!("?q={m}")),          // URL-encoded
            (
                "\u{89}PNG\0\u{1}\u{ff}".into(),
                "\u{89}PNG\0\u{1}\u{ff}".into(),
            ), // binary without the secret
        ];
        for (input, want) in cases {
            assert_eq!(mask(&input), want, "mask({input:?})");
        }
    }

    /// The other forms the server masks: Go's `json.Marshal` (HTML-escaped)
    /// and `url.PathEscape`.
    #[test]
    fn response_masker_masks_html_escaped_json_and_path_escaped_forms() {
        let mask = response_masker(&owned(&["a b<c>/d"]));
        assert_eq!(mask(r#""a b<c>/d""#), format!(r#""{MASK}""#));
        assert_eq!(mask("/x/a%20b%3Cc%3E%2Fd"), format!("/x/{MASK}"));
        assert_eq!(mask("?q=a+b%3Cc%3E%2Fd"), format!("?q={MASK}"));
    }

    /// The forms are byte for byte what Go's url.QueryEscape, url.PathEscape
    /// and json.Marshal write (output of a Go program, go1 stdlib).
    #[test]
    fn escaped_forms_match_go() {
        let s = "x$&+,/:;=?@!*'()~\u{2028}\u{8}\u{c}\u{1}";
        assert_eq!(
            query_escape(s),
            "x%24%26%2B%2C%2F%3A%3B%3D%3F%40%21%2A%27%28%29~%E2%80%A8%08%0C%01"
        );
        assert_eq!(
            path_escape(s),
            "x$&+%2C%2F:%3B=%3F@%21%2A%27%28%29~%E2%80%A8%08%0C%01"
        );
        assert_eq!(
            json_escape(s, true),
            r"x$\u0026+,/:;=?@!*'()~\u2028\b\f\u0001"
        );
    }

    #[test]
    fn response_masker_masks_every_whole_occurrence_longest_first() {
        let mask = response_masker(&owned(&["secret", "secret-longer"]));
        assert_eq!(
            mask("secret-longer secret xsecret secret"),
            format!("{MASK} {MASK} xsecret {MASK}")
        );
        // A token that starts or ends with a non-word character matches
        // next to a word.
        let mask = response_masker(&owned(&["-tok-en-"]));
        assert_eq!(mask("a-tok-en-b"), format!("a{MASK}b"));
        // Non-ASCII text around and inside a secret.
        let mask = response_masker(&owned(&["clé-secrète"]));
        assert_eq!(mask("é clé-secrète é"), format!("é {MASK} é"));
        // Bytes decide, as in Go: a non-ASCII letter is not a word byte.
        assert_eq!(mask("éclé-secrète"), format!("é{MASK}"));
    }

    /// As the server's redactor in TestSendWithVariablesScriptsAndRedaction:
    /// what the user wrote is masked anywhere, from 4 bytes on.
    #[test]
    fn redactor_masks_any_substring_from_four_bytes() {
        let redact = redactor(&owned(&["test-redact-me-supersecret", "abcd", "abc"]));
        assert_eq!(
            redact("Bearer test-redact-me-supersecret"),
            format!("Bearer {MASK}")
        );
        assert_eq!(redact("xabcdx abc"), format!("x{MASK}x abc"));
    }
}
