//! Server-sent events, ported from internal/runner/sse.go (#817). The reader
//! keeps Go's rules: the read limit counts consumed lines, not read-ahead, and a
//! stream that stops at the timeout keeps its events.

use std::io::{self, BufRead, BufReader, Read};
use std::time::Instant;

use serde::Serialize;

use super::helpers::MAX_BODY;

/// Go's maxEvents.
pub const MAX_EVENTS: usize = 5000;

/// One Server-Sent Event (Go's SSEEvent).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SseEvent {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Empty means "message".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub event: String,
    pub data: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub retry: i64,
    /// Milliseconds since the request started.
    #[serde(rename = "atMs", serialize_with = "super::timings::go_float")]
    pub at_ms: f64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// What the reader found: the raw bytes (up to the limit), the events, why it
/// stopped ("closed", "timeout" or "limit") and a read error, if any.
#[derive(Debug)]
pub struct EventStream {
    pub raw: Vec<u8>,
    pub events: Vec<SseEvent>,
    pub ended: &'static str,
    pub err: Option<io::Error>,
}

/// True for a text/event-stream content type (Go's isEventStream).
pub fn is_event_stream(content_type: &str) -> bool {
    content_type
        .trim()
        .to_lowercase()
        .starts_with("text/event-stream")
}

/// Decodes bytes as Go does (a range over the string, as encoding/json writes it):
/// every invalid byte becomes one U+FFFD. Rust's from_utf8_lossy would fold a
/// truncated sequence such as \xe2\x82 into one U+FFFD.
pub fn go_lossy(mut b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    loop {
        match std::str::from_utf8(b) {
            Ok(s) => {
                out.push_str(s);
                return out;
            }
            Err(e) => {
                let good = e.valid_up_to();
                // valid_up_to is always a char boundary, so this slice is valid UTF-8.
                out.push_str(std::str::from_utf8(&b[..good]).unwrap_or_default());
                out.push('\u{FFFD}');
                b = &b[good + 1..];
            }
        }
    }
}

fn trim_body(mut b: Vec<u8>) -> Vec<u8> {
    b.truncate(MAX_BODY);
    b
}

/// Reads an event stream until the server closes it, the timeout ends it, or the
/// size or event limit is reached (Go's readEvents). timed_out tells whether the
/// send's timeout has passed.
pub fn read_events<R: Read>(body: R, start: Instant, timed_out: &dyn Fn() -> bool) -> EventStream {
    let mut reader = BufReader::with_capacity(64 << 10, body.take(MAX_BODY as u64 + 1));
    let mut buf: Vec<u8> = Vec::new();
    let mut events: Vec<SseEvent> = Vec::new();
    let mut cur = SseEvent {
        id: String::new(),
        event: String::new(),
        data: String::new(),
        retry: 0,
        at_ms: 0.0,
    };
    let mut data: Vec<String> = Vec::new();
    let mut has_data = false;

    loop {
        // Like Go's ReadString: the bytes read so far come back with the error.
        let mut raw_line = Vec::new();
        let read = reader.read_until(b'\n', &mut raw_line);
        let rerr: Option<io::Error> = match &read {
            Ok(0) => Some(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(_) if raw_line.last() != Some(&b'\n') => {
                Some(io::Error::from(io::ErrorKind::UnexpectedEof))
            }
            Ok(_) => None,
            Err(e) => Some(io::Error::new(e.kind(), e.to_string())),
        };
        buf.extend_from_slice(&raw_line);
        let text = go_lossy(&raw_line);
        let line = text.trim_end_matches(['\r', '\n']);
        let is_eof = rerr
            .as_ref()
            .is_some_and(|e| e.kind() == io::ErrorKind::UnexpectedEof);
        let real_err = rerr.as_ref().filter(|_| !is_eof);

        let dispatch = |cur: &mut SseEvent,
                        data: &mut Vec<String>,
                        has_data: &mut bool,
                        events: &mut Vec<SseEvent>| {
            if *has_data {
                cur.data = data.join("\n");
                cur.at_ms = start.elapsed().as_micros() as f64 / 1000.0;
                events.push(cur.clone());
            }
            // The last ID carries over to the next event.
            *cur = SseEvent {
                id: cur.id.clone(),
                event: String::new(),
                data: String::new(),
                retry: 0,
                at_ms: 0.0,
            };
            data.clear();
            *has_data = false;
        };

        if line.is_empty() && rerr.is_none() {
            dispatch(&mut cur, &mut data, &mut has_data, &mut events);
        } else if !line.is_empty() && !line.starts_with(':') {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "data" => {
                    data.push(value.to_string());
                    has_data = true;
                }
                "event" => cur.event = value.to_string(),
                "id" if !value.contains('\0') => cur.id = value.to_string(),
                "retry" => {
                    if let Ok(n) = value.parse::<i64>() {
                        cur.retry = n;
                    }
                }
                _ => {}
            }
        }
        if events.len() >= MAX_EVENTS || buf.len() > MAX_BODY {
            return EventStream {
                raw: trim_body(buf),
                events,
                ended: "limit",
                err: None,
            };
        }
        if rerr.is_some() {
            dispatch(&mut cur, &mut data, &mut has_data, &mut events);
            if is_eof {
                return EventStream {
                    raw: trim_body(buf),
                    events,
                    ended: "closed",
                    err: None,
                };
            }
            if timed_out() {
                return EventStream {
                    raw: trim_body(buf),
                    events,
                    ended: "timeout",
                    err: None,
                };
            }
            return EventStream {
                raw: trim_body(buf),
                events,
                ended: "closed",
                err: real_err.map(|e| io::Error::new(e.kind(), e.to_string())),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Returns its text n bytes at a time (Go's smallReads).
    struct SmallReads {
        s: Vec<u8>,
        pos: usize,
        n: usize,
    }

    impl Read for SmallReads {
        fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
            let left = self.s.len() - self.pos;
            let k = p.len().min(self.n).min(left);
            p[..k].copy_from_slice(&self.s[self.pos..self.pos + k]);
            self.pos += k;
            Ok(k)
        }
    }

    fn never() -> bool {
        false
    }

    #[test]
    fn events_dispatch_with_ids_and_multi_line_data() {
        let input = ": comment\nretry: 1500\n\nid: 1\ndata: {\"delta\":\"Hel\"}\n\nevent: token\ndata: line one\r\ndata: line two\r\n\r\ndata: [DONE]\n\n";
        let s = read_events(input.as_bytes(), Instant::now(), &never);
        assert_eq!(s.ended, "closed");
        assert_eq!(s.events.len(), 3);
        assert_eq!(s.events[0].id, "1");
        assert_eq!(s.events[0].data, "{\"delta\":\"Hel\"}");
        assert_eq!(s.events[1].event, "token");
        assert_eq!(s.events[1].data, "line one\nline two");
        assert_eq!(s.events[1].id, "1");
        assert_eq!(s.events[2].data, "[DONE]");
    }

    #[test]
    fn a_stream_cut_at_the_timeout_keeps_its_events() {
        let start = Instant::now() - Duration::from_secs(1);
        let s = read_events("data: a\n\n".as_bytes(), start, &|| true);
        assert_eq!(s.events.len(), 1);
    }

    /// Go's TestSSEKeepsEventsWhenReadAheadIsNearTheLimit: read-ahead is not counted.
    #[test]
    fn events_near_the_limit_are_kept_with_small_reads() {
        let event_size = 4096;
        let target = MAX_BODY - 100;
        let mut sb = String::new();
        let mut n = 0;
        while target - sb.len() >= 2 * event_size {
            sb.push_str(&format!("data: {}\n\n", "d".repeat(event_size - 8)));
            n += 1;
        }
        let r = target - sb.len();
        if r >= 9 {
            sb.push_str(&format!("data: {}\n\n", "d".repeat(r - 8)));
            n += 1;
        } else if r >= 3 {
            sb.push_str(&format!(":{}\n", "c".repeat(r - 2)));
        } else {
            sb.push_str(&"\n".repeat(r));
        }
        sb.push_str(&format!(":{}\n", "p".repeat(98)).repeat(12));
        let body = SmallReads {
            s: sb.into_bytes(),
            pos: 0,
            n: 1000,
        };
        let s = read_events(body, Instant::now(), &never);
        assert_eq!(s.ended, "limit");
        assert_eq!(s.events.len(), n);
    }

    /// TestBodyFixtures (sse cases with invalid bytes): an invalid byte becomes one U+FFFD.
    #[test]
    fn an_invalid_byte_run_is_one_replacement_per_byte() {
        assert_eq!(go_lossy(b"a\xff\xfe\xfd"), "a\u{FFFD}\u{FFFD}\u{FFFD}");
        assert_eq!(
            go_lossy(b"cut \xe2\x82 short"),
            "cut \u{FFFD}\u{FFFD} short"
        );
        assert_eq!(go_lossy("é ok".as_bytes()), "é ok");
        let s = read_events(&b"data: \xff\xfe\xfd\n\n"[..], Instant::now(), &never);
        assert_eq!(s.events[0].data, "\u{FFFD}\u{FFFD}\u{FFFD}");
    }

    #[test]
    fn event_stream_content_types() {
        assert!(is_event_stream("text/event-stream; charset=utf-8"));
        assert!(!is_event_stream("application/json"));
    }

    /// The SSE cases the Go export writes (fixtures/runner/body.json, key "sse").
    #[test]
    fn sse_cases_match_go() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/runner/body.json")).unwrap();
        let cases = all["sse"].as_array().expect("sse cases");
        assert!(!cases.is_empty());
        for c in cases {
            let input = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                c["inB64"].as_str().unwrap(),
            )
            .unwrap();
            let s = read_events(input.as_slice(), Instant::now(), &never);
            assert_eq!(s.ended, c["ended"].as_str().unwrap(), "{c}");
            let want = c["events"].as_array().cloned().unwrap_or_default(); // Go writes null for none
            assert_eq!(s.events.len(), want.len(), "{c}");
            for (g, w) in s.events.iter().zip(want) {
                assert_eq!(
                    g.id,
                    w.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                    "{c}"
                );
                assert_eq!(
                    g.event,
                    w.get("event").and_then(|v| v.as_str()).unwrap_or(""),
                    "{c}"
                );
                assert_eq!(g.data, w["data"].as_str().unwrap(), "{c}");
                assert_eq!(
                    g.retry,
                    w.get("retry").and_then(|v| v.as_i64()).unwrap_or(0),
                    "{c}"
                );
            }
        }
    }
}
