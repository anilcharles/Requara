//! The SMTP sender the email job uses. It does what Go's net/smtp.SendMail does, so the two
//! send the same mail: EHLO (HELO when the server refuses it), STARTTLS when the server offers
//! it (certificates checked against the system roots), MAIL with BODY=8BITMIME and SMTPUTF8
//! when the server lists them, RCPT, DATA with the body's line endings and dots escaped, QUIT.
//! Go sends 8-bit text whether or not the server says 8BITMIME, and so does this. A sender or
//! recipient with a CR or LF is refused before anything is sent, so it cannot add commands.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

/// How long any one step may take before the send fails.
const STEP: Duration = Duration::from_secs(60);

/// Sends one message: from is the envelope sender, to the recipient, msg the raw message.
pub async fn send(addr: &str, from: &str, to: &str, msg: &[u8]) -> Result<()> {
    check_line(from)?;
    check_line(to)?;
    let (host, port) = split_host_port(addr)?;
    let tcp = tokio::time::timeout(STEP, TcpStream::connect((host, port)))
        .await
        .context("smtp connect timed out")?
        .context("smtp connect")?;
    let mut io = BufReader::new(tcp);
    reply_code(&mut io, 220).await.context("smtp greeting")?;
    let caps = hello(&mut io).await?;
    if caps.iter().any(|c| c == "STARTTLS") {
        command(&mut io, "STARTTLS", 220).await?;
        let name = ServerName::try_from(host.to_string()).context("smtp server name")?;
        let tls = tokio::time::timeout(
            STEP,
            TlsConnector::from(tls_config()?).connect(name, io.into_inner()),
        )
        .await
        .context("starttls timed out")?
        .context("starttls")?;
        let mut io = BufReader::new(tls);
        let caps = hello(&mut io).await?;
        return transaction(&mut io, &caps, from, to, msg).await;
    }
    transaction(&mut io, &caps, from, to, msg).await
}

/// Go refuses a line with a CR or LF in it: an address like that would add SMTP commands.
pub fn check_line(line: &str) -> Result<()> {
    if line.contains(['\r', '\n']) {
        bail!("smtp: A line must not contain CR or LF");
    }
    Ok(())
}

/// EHLO, or HELO when the server refuses EHLO (as Go's Hello does). Returns the extension
/// keywords in upper case; HELO gives none.
async fn hello<S: AsyncRead + AsyncWrite + Unpin>(io: &mut BufReader<S>) -> Result<Vec<String>> {
    match command(io, "EHLO localhost", 250).await {
        Ok(lines) => Ok(lines
            .iter()
            .skip(1) // the first line is the server's name, not a keyword
            .map(|l| l.split(' ').next().unwrap_or_default().to_ascii_uppercase())
            .collect()),
        Err(_) => {
            command(io, "HELO localhost", 250).await?;
            Ok(Vec::new())
        }
    }
}

/// The MAIL command with the body parameters the server lists, as Go's Mail adds them.
pub fn mail_command(from: &str, caps: &[String]) -> String {
    let mut cmd = format!("MAIL FROM:<{from}>");
    if caps.iter().any(|c| c == "8BITMIME") {
        cmd.push_str(" BODY=8BITMIME");
    }
    if caps.iter().any(|c| c == "SMTPUTF8") {
        cmd.push_str(" SMTPUTF8");
    }
    cmd
}

async fn transaction<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut BufReader<S>,
    caps: &[String],
    from: &str,
    to: &str,
    msg: &[u8],
) -> Result<()> {
    command(io, &mail_command(from, caps), 250).await?;
    // Go's Rcpt accepts any 25x reply, such as 251 (user not local; will forward).
    let rcpt = format!("RCPT TO:<{to}>");
    write(io, format!("{rcpt}\r\n").as_bytes()).await?;
    let (code, lines) = reply(io).await?;
    if !(250..=259).contains(&code) {
        bail!(
            "smtp RCPT TO: {code} {}",
            lines.first().map_or("", String::as_str)
        );
    }
    command(io, "DATA", 354).await?;
    write(io, &dot_stuffed(msg)).await?;
    reply_code(io, 250).await.context("smtp data")?;
    command(io, "QUIT", 221).await?;
    Ok(())
}

/// The message as the DATA section takes it: lines end in CRLF (a bare LF gets its CR, as
/// Go's textproto does), a line starting with a dot gets a second dot, and the section ends
/// with a line holding a single dot.
pub fn dot_stuffed(msg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(msg.len() + 8);
    let mut at_line_start = true;
    let mut prev = 0u8;
    for &b in msg {
        if b == b'\n' {
            if prev != b'\r' {
                out.push(b'\r');
            }
            out.push(b'\n');
            at_line_start = true;
        } else {
            if at_line_start && b == b'.' {
                out.push(b'.');
            }
            out.push(b);
            at_line_start = false;
        }
        prev = b;
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

// ring's provider is the one sqlx and the rest of the server use. rustls deprecates it for
// its post-quantum note only; STARTTLS to a mail server does not need that.
#[allow(deprecated)]
fn tls_config() -> Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .context("tls versions")?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

/// host and port of addr, as Go's net.SplitHostPort reads them: [v6]:port keeps no brackets.
pub fn split_host_port(addr: &str) -> Result<(&str, u16)> {
    let (host, port) = if let Some(rest) = addr.strip_prefix('[') {
        let (h, p) = rest
            .split_once("]:")
            .context("smtp address needs host:port")?;
        (h, p)
    } else {
        let (h, p) = addr
            .rsplit_once(':')
            .context("smtp address needs host:port")?;
        if h.contains(':') {
            bail!("smtp address has too many colons; put an IPv6 address in brackets");
        }
        (h, p)
    };
    Ok((host, port.parse().context("smtp port")?))
}

/// Sends one command and checks the reply code. The reply's text lines come back.
async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut BufReader<S>,
    cmd: &str,
    want: u16,
) -> Result<Vec<String>> {
    write(io, format!("{cmd}\r\n").as_bytes()).await?;
    let (code, lines) = reply(io).await?;
    if code != want {
        bail!(
            "smtp {}: {code} {}",
            cmd.split(' ').next().unwrap_or_default(),
            lines.first().map_or("", String::as_str)
        );
    }
    Ok(lines)
}

async fn reply_code<S: AsyncRead + Unpin>(io: &mut BufReader<S>, want: u16) -> Result<()> {
    let (code, lines) = reply(io).await?;
    if code != want {
        bail!("smtp {code} {}", lines.first().map_or("", String::as_str));
    }
    Ok(())
}

/// One reply: its code, and its text lines (a multi-line reply has a dash after the code).
async fn reply<S: AsyncRead + Unpin>(io: &mut BufReader<S>) -> Result<(u16, Vec<String>)> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = tokio::time::timeout(STEP, io.read_line(&mut line))
            .await
            .context("smtp reply timed out")?
            .context("smtp reply")?;
        if n == 0 {
            bail!("smtp connection closed");
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.len() < 3 {
            bail!("smtp reply is not a reply");
        }
        let digits = line
            .as_bytes()
            .get(..3)
            .filter(|d| d.iter().all(u8::is_ascii_digit));
        let Some(digits) = digits else {
            bail!("smtp reply does not start with a three-digit code");
        };
        let code = digits
            .iter()
            .fold(0u16, |c, d| c * 10 + u16::from(d - b'0'));
        let more = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line.get(4..).unwrap_or_default().to_string());
        if !more {
            return Ok((code, lines));
        }
    }
}

async fn write<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut BufReader<S>,
    bytes: &[u8],
) -> Result<()> {
    let w = io.get_mut();
    let sent = tokio::time::timeout(STEP, async {
        w.write_all(bytes).await?;
        w.flush().await
    })
    .await
    .context("smtp write timed out")?;
    sent.context("smtp write")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_section_is_crlf_and_dot_stuffed_as_go_writes_it() {
        assert_eq!(
            dot_stuffed(b"a\nb\r\n.c\n..d"),
            b"a\r\nb\r\n..c\r\n...d\r\n.\r\n".to_vec()
        );
        assert_eq!(dot_stuffed(b"x\r\n"), b"x\r\n.\r\n".to_vec());
        assert_eq!(dot_stuffed(b"no newline"), b"no newline\r\n.\r\n".to_vec());
    }

    #[test]
    fn split_host_port_reads_the_address() {
        assert_eq!(
            split_host_port("127.0.0.1:2525").unwrap(),
            ("127.0.0.1", 2525)
        );
        assert!(split_host_port("nohost").is_err());
        assert!(split_host_port("h:x").is_err());
    }

    #[test]
    fn lines_with_cr_or_lf_are_refused_as_go_refuses_them() {
        assert!(check_line("ada@example.test").is_ok());
        for bad in [
            "a@x.test\r\nRCPT TO:<evil@x.test>",
            "a@x.test\n",
            "a@x.test\r",
        ] {
            assert_eq!(
                check_line(bad).unwrap_err().to_string(),
                "smtp: A line must not contain CR or LF"
            );
        }
    }

    #[test]
    fn ipv6_addresses_lose_their_brackets() {
        assert_eq!(split_host_port("[::1]:25").unwrap(), ("::1", 25));
        assert!(split_host_port("::1:25").is_err());
        assert!(split_host_port("[::1]25").is_err());
    }

    #[test]
    fn mail_command_adds_the_body_parameters_the_server_lists() {
        assert_eq!(mail_command("a@x.test", &[]), "MAIL FROM:<a@x.test>");
        let caps = vec!["8BITMIME".to_string(), "SMTPUTF8".to_string()];
        assert_eq!(
            mail_command("a@x.test", &caps),
            "MAIL FROM:<a@x.test> BODY=8BITMIME SMTPUTF8"
        );
    }
}
