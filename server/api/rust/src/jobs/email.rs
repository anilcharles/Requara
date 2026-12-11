//! The email worker (internal/jobs/jobs.go emailWorker): one plain-text message, sent to the
//! SMTP server. The message bytes are built here as the Go worker builds them.

use anyhow::Result;
use chrono::{DateTime, FixedOffset};

use super::{args::EmailArgs, smtp};

/// The raw message: the headers, a blank line, then the body. now is the Date header.
pub fn message(
    from: &str,
    to: &str,
    subject: &str,
    body: &str,
    now: DateTime<FixedOffset>,
) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nContent-Type: text/plain; charset=utf-8\r\nDate: {}\r\n\r\n{body}",
        now.format("%a, %d %b %Y %H:%M:%S %z")
    )
    .into_bytes()
}

/// The address the mail is sent from: the one inside <…> when the From has one.
pub fn envelope_from(from: &str) -> &str {
    match from.find('<') {
        Some(i) => from[i..].trim_matches(|c| c == '<' || c == '>'),
        None => from,
    }
}

/// Sends the email to the SMTP server at addr.
pub async fn send(
    addr: &str,
    from: &str,
    args: &EmailArgs,
    now: DateTime<FixedOffset>,
) -> Result<()> {
    let msg = message(from, &args.to, &args.subject, &args.body, now);
    smtp::send(addr, envelope_from(from), &args.to, &msg).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Cases {
        envelope_from: Vec<EnvCase>,
        messages: Vec<MsgCase>,
    }
    #[derive(Deserialize)]
    struct EnvCase {
        from: String,
        want: String,
    }
    #[derive(Deserialize)]
    struct MsgCase {
        name: String,
        from: String,
        to: String,
        subject: String,
        body: String,
        now: String,
        want: String,
    }

    fn cases() -> Cases {
        serde_json::from_str(include_str!("../../fixtures/jobs/cases.json")).unwrap()
    }

    #[test]
    fn envelope_from_is_the_address_in_brackets() {
        for c in cases().envelope_from {
            assert_eq!(envelope_from(&c.from), c.want, "{:?}", c.from);
        }
    }

    /// The bytes match the Go fixtures exactly, Date header included.
    #[test]
    fn message_matches_the_go_bytes() {
        for c in cases().messages {
            let now = DateTime::parse_from_rfc3339(&c.now).unwrap();
            let got = message(&c.from, &c.to, &c.subject, &c.body, now);
            assert_eq!(String::from_utf8(got).unwrap(), c.want, "{}", c.name);
        }
    }
}
