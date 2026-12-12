//! The request timeline, ported from the timing part of internal/runner/runner.go
//! (#818). Go reads httptrace's marks for every connection phase. reqwest does
//! not expose connection marks, so this port has the phases it can measure: the
//! socket wait before the DNS lookup, the lookup itself, the wait until the first
//! response headers, and the content download. Connect, TLS and request-sent
//! marks are not separate phases here, so a timeline is shorter than Go's.

use std::time::Instant;

use serde::Serialize;

/// One timeline phase (Go's Phase): the name, where it starts and its length, in ms
/// from the start of the request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub name: &'static str,
    pub start_ms: f64,
    pub ms: f64,
}

fn ms(a: Instant, b: Instant) -> f64 {
    b.duration_since(a).as_micros() as f64 / 1000.0
}

/// Builds the timeline from the marks. start is the start of the request; dns is
/// the lookup's start and end, when one ran; sent is when the request was handed to
/// the client (before the lookup, which runs inside send); first_byte when the
/// response headers arrived; end when the body ended. The wait for the first byte
/// starts when the lookup ends, or at sent when there was none. As in Go, a phase
/// is kept only when both marks are set and in order, and a timeline with at most
/// one phase is replaced by one "Total" phase.
pub fn phases(
    start: Instant,
    dns: Option<(Instant, Instant)>,
    sent: Instant,
    first_byte: Option<Instant>,
    end: Instant,
) -> Vec<Phase> {
    let at = |t: Instant| ms(start, t);
    let mut out = Vec::new();
    let mut add = |name: &'static str, a: Option<Instant>, b: Option<Instant>| match (a, b) {
        (Some(a), Some(b)) if b >= a => out.push(Phase {
            name,
            start_ms: at(a),
            ms: ms(a, b),
        }),
        _ => {}
    };
    add("Socket wait", Some(start), dns.map(|d| d.0));
    add("DNS lookup", dns.map(|d| d.0), dns.map(|d| d.1));
    let ttfb_from = dns.map(|d| d.1).unwrap_or(sent);
    add("Waiting (TTFB)", Some(ttfb_from), first_byte);
    add("Content download", first_byte, Some(end));
    if out.len() <= 1 {
        return vec![Phase {
            name: "Total",
            start_ms: 0.0,
            ms: ms(start, end),
        }];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn phases_keep_the_ordered_marks_and_fall_back_to_total() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_millis(s);
        // The send is handed over at 20 ms, but the lookup runs from 5 to 15 ms inside
        // it: the wait for the first byte starts when the lookup ends, not at 20 ms.
        let got = phases(t0, Some((at(5), at(15))), at(20), Some(at(60)), at(90));
        let names: Vec<&str> = got.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "Socket wait",
                "DNS lookup",
                "Waiting (TTFB)",
                "Content download"
            ]
        );
        assert_eq!(got[1].start_ms, 5.0);
        assert_eq!(got[1].ms, 10.0);
        assert_eq!(got[2].start_ms, 15.0);
        assert_eq!(got[2].ms, 45.0);
        assert_eq!(got[3].ms, 30.0);

        // Without a lookup the wait starts at the hand-over; one phase left is the total.
        let got = phases(t0, None, at(0), None, at(40));
        assert_eq!(
            got,
            vec![Phase {
                name: "Total",
                start_ms: 0.0,
                ms: 40.0
            }]
        );
    }
}
