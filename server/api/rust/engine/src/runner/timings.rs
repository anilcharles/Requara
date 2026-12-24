//! The request timeline, ported from the timing part of internal/runner/runner.go
//! (#818, #904). The connection marks come from conn_timing.rs.

use serde::Serialize;

use crate::clock::Instant;

/// The connection marks of one send (Go's tracer fields).
#[derive(Debug, Default, Clone, Copy)]
pub struct ConnMarks {
    pub conn_start: Option<Instant>,
    pub conn_done: Option<Instant>,
    pub tls_start: Option<Instant>,
    pub tls_done: Option<Instant>,
    /// When a request was last sent: a connection was made. The done marks above are set for one
    /// that failed too, as Go's ConnectDone and TLSHandshakeDone are.
    pub wrote: Option<Instant>,
    /// When response headers last arrived, a redirect's included.
    pub first_byte: Option<Instant>,
    /// When the first connection was asked for (its lookup included).
    pub began: Option<Instant>,
    /// The TLS start of the connection being made.
    pub handshake: Option<Instant>,
}

/// One timeline phase (Go's Phase): the name, where it starts and its length, in ms
/// from the start of the request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub name: &'static str,
    #[serde(serialize_with = "go_float")]
    pub start_ms: f64,
    #[serde(serialize_with = "go_float")]
    pub ms: f64,
}

/// A float as Go's encoding/json writes it: a whole number has no fraction.
pub fn go_float<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

fn ms(a: Instant, b: Instant) -> f64 {
    b.duration_since(a).as_micros() as f64 / 1000.0
}

/// Builds the timeline from the marks, as Go's tracer.phases does. start is the
/// start of the request; dns the lookup's start and end, when one ran; conn the
/// connection marks; end when the body ended. A phase is kept only when both marks are set and in order, and a
/// timeline with at most one phase is replaced by one "Total" phase.
pub fn phases(
    start: Instant,
    dns: Option<(Instant, Instant)>,
    conn: ConnMarks,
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
    // A send that times out in its TLS handshake has connected, but never finished connecting.
    let unfinished = conn
        .began
        .filter(|_| conn.conn_done.is_some())
        .map(|b| dns.map_or(b, |d| d.1.max(b)));
    let conn_start = conn.conn_start.or(unfinished);
    let first = dns.map(|d| d.0).or(conn_start).unwrap_or(start);
    add("Socket wait", Some(start), Some(first));
    add("DNS lookup", dns.map(|d| d.0), dns.map(|d| d.1));
    add("TCP connect", conn_start, conn.conn_done);
    add("TLS handshake", conn.tls_start, conn.tls_done);
    let send_from = conn.tls_done.or(conn.conn_done);
    // The write itself is not observable: the request counts as sent when the
    // connection is ready, so "Request sent" has no length. On a connection that failed
    // nothing is sent; what an earlier one sent (before a redirect) lies before it.
    add("Request sent", send_from, conn.wrote);
    add("Waiting (TTFB)", conn.wrote, conn.first_byte);
    add("Content download", conn.first_byte, Some(end));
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
    fn phases_follow_go_order_and_fall_back_to_total() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_millis(s);
        let conn = ConnMarks {
            conn_start: Some(at(15)),
            conn_done: Some(at(25)),
            tls_start: Some(at(25)),
            tls_done: Some(at(45)),
            wrote: Some(at(45)),
            first_byte: Some(at(60)),
            ..Default::default()
        };
        let got = phases(t0, Some((at(5), at(15))), conn, at(90));
        let names: Vec<&str> = got.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "Socket wait",
                "DNS lookup",
                "TCP connect",
                "TLS handshake",
                "Request sent",
                "Waiting (TTFB)",
                "Content download"
            ]
        );
        assert_eq!(got[2].ms, 10.0);
        assert_eq!(got[3].start_ms, 25.0);
        assert_eq!(got[3].ms, 20.0);
        assert_eq!(got[5].start_ms, 45.0);

        // Plain http without a lookup: no DNS and no TLS phase.
        let conn = ConnMarks {
            conn_start: Some(at(2)),
            conn_done: Some(at(6)),
            wrote: Some(at(6)),
            first_byte: Some(at(20)),
            ..Default::default()
        };
        let got = phases(t0, None, conn, at(40));
        let names: Vec<&str> = got.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "Socket wait",
                "TCP connect",
                "Request sent",
                "Waiting (TTFB)",
                "Content download"
            ]
        );

        // No marks at all: the total.
        let got = phases(t0, None, ConnMarks::default(), at(40));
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
