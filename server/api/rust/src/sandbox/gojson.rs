//! JSON the way Go's encoding/json writes it (json.Marshal), so the text sent
//! to the script matches the Go server's byte for byte. serde_json writes the
//! same compact form, but leaves <, > and & and U+2028 and U+2029 as they are;
//! Go escapes them.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::Formatter;

/// The escape Go writes for one of the characters it escapes inside strings.
fn go_escape(c: char) -> Option<u32> {
    match c {
        '<' => Some(0x3c),
        '>' => Some(0x3e),
        '&' => Some(0x26),
        '\u{2028}' => Some(0x2028),
        '\u{2029}' => Some(0x2029),
        _ => None,
    }
}

/// The text of a \uXXXX escape, lowercase hex as Go writes it.
fn u_escape(n: u32) -> String {
    format!("{}u{:04x}", '\\', n)
}

/// serde_json's compact formatter with Go's extra string escapes.
#[derive(Clone, Copy, Debug, Default)]
pub struct GoFormatter;

impl Formatter for GoFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        let mut last = 0;
        for (i, c) in fragment.char_indices() {
            if let Some(n) = go_escape(c) {
                writer.write_all(&fragment.as_bytes()[last..i])?;
                writer.write_all(u_escape(n).as_bytes())?;
                last = i + c.len_utf8();
            }
        }
        writer.write_all(&fragment.as_bytes()[last..])
    }
}

/// json.Marshal of v, as a string.
pub fn to_go_json<T: Serialize + ?Sized>(v: &T) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, GoFormatter);
    v.serialize(&mut ser)
        .expect("serializing to a Vec does not fail");
    String::from_utf8(buf).expect("serde_json writes UTF-8")
}
