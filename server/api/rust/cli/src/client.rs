//! Calls to the Requara server, with the messages Go's net/http gives when one fails.

use std::error::Error as StdError;
use std::io;
use std::net::ToSocketAddrs;
use std::time::Duration;

use reqwest::Method;
use reqwest::blocking::Client as Http;

use crate::json::{self, Value};

pub type Result<T> = std::result::Result<T, String>;

/// A run of a large collection may take long.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub struct Client {
    base: String,
    key: String,
    workspace: String,
    /// Sent as X-Requara-Client ("mcp"); empty sends none.
    client_name: &'static str,
    http: Http,
}

impl Client {
    pub fn new(
        server: &str,
        key: String,
        workspace: String,
        client_name: &'static str,
    ) -> Result<Self> {
        let base = server.trim_end_matches('/').to_string();
        let mut http = Http::builder().timeout(TIMEOUT).user_agent("requara-cli");
        if is_loopback(&base) {
            // As Go's client: a proxy setting doesn't apply to this computer.
            http = http.no_proxy();
        }
        Ok(Self {
            base,
            key,
            workspace,
            client_name,
            http: http.build().map_err(|e| root_cause(&e))?,
        })
    }

    /// One call: the parsed answer, or null when there is none.
    pub fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let url = format!("{}{path}", self.base);
        if !url.contains("://") {
            let msg = "unsupported protocol scheme \"\"";
            return Err(url_error(&method, &url, msg));
        }
        let mut req = self
            .http
            .request(method.clone(), &url)
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", "application/json");
        if !self.workspace.is_empty() {
            req = req.header("X-Workspace", &self.workspace);
        }
        if !self.client_name.is_empty() {
            req = req.header("X-Requara-Client", self.client_name);
        }
        if let Some(body) = body {
            req = req.body(body.compact());
        }
        let resp = req
            .send()
            .map_err(|e| url_error(&method, &url, &reason(&e)))?;
        let status = resp.status();
        let raw = resp.bytes();
        if status.is_client_error() || status.is_server_error() {
            let said = raw.ok().and_then(|raw| json::parse(&raw).ok());
            let said = said.unwrap_or_default();
            let said = match said.text("error") {
                "" => format!(
                    "{} {}",
                    status.as_u16(),
                    status.canonical_reason().unwrap_or("")
                ),
                s => s.to_string(),
            };
            return Err(format!("{method} {path}: {said}"));
        }
        // An answer cut off halfway isn't an empty one.
        let raw = raw.map_err(|e| {
            let msg = format!("the answer was cut off: {}", reason(&e));
            url_error(&method, &url, &msg)
        })?;
        if raw.trim_ascii().is_empty() {
            return Ok(Value::Null);
        }
        json::parse(&raw).map_err(|e| e.to_string())
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None)
    }
}

/// An answer that should be an array of objects (or null, which is none). item is the name of
/// the Go type of one, for the message.
pub fn array(v: Value, item: &str) -> Result<Vec<Value>> {
    match v {
        Value::Null => Ok(vec![]),
        Value::Arr(items) => {
            let odd = |v: &&Value| !matches!(v, Value::Obj(_) | Value::Null);
            match items.iter().find(odd) {
                Some(v) => Err(wrong_type(v, item)),
                None => Ok(items),
            }
        }
        v => Err(wrong_type(&v, &format!("[]{item}"))),
    }
}

/// Go's message for a value of the wrong kind.
pub fn wrong_type(v: &Value, go_type: &str) -> String {
    format!(
        "json: cannot unmarshal {} into Go value of type {go_type}",
        v.kind()
    )
}

fn is_loopback(base: &str) -> bool {
    reqwest::Url::parse(base).is_ok_and(|u| match u.host_str() {
        Some("localhost") => true,
        Some(h) => h
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    })
}

/// Go's url.Error: `Get "http://…": why`.
fn url_error(method: &Method, url: &str, msg: &str) -> String {
    let m = method.as_str();
    let op = format!("{}{}", &m[..1], m[1..].to_ascii_lowercase());
    format!("{op} \"{url}\": {msg}")
}

fn reason(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "context deadline exceeded (Client.Timeout exceeded while awaiting headers)".into();
    }
    let mut cause: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = cause {
        if let Some(rustls::Error::InvalidCertificate(c)) = e.downcast_ref::<rustls::Error>() {
            return format!("tls: failed to verify certificate: {c}");
        }
        if let Some(e) = e.downcast_ref::<io::Error>()
            && e.kind() == io::ErrorKind::ConnectionRefused
        {
            let to = err.url().and_then(|u| {
                let port = u.port_or_known_default()?;
                let host = u.host_str()?.trim_matches(['[', ']']);
                (host, port).to_socket_addrs().ok()?.next()
            });
            let to = to.map(|a| format!(" {a}")).unwrap_or_default();
            return format!("dial tcp{to}: connect: connection refused");
        }
        cause = match e.downcast_ref::<io::Error>().and_then(io::Error::get_ref) {
            Some(inner) => Some(inner),
            None => e.source(),
        };
    }
    root_cause(err)
}

/// The innermost message: reqwest's own only says that sending failed.
fn root_cause(err: &reqwest::Error) -> String {
    let mut e: &dyn StdError = err;
    while let Some(next) = e.source() {
        e = next;
    }
    e.to_string()
}

/// Go's url.PathEscape.
pub fn path_escape(s: &str) -> String {
    escape(s, b"$&+=:@")
}

/// Go's url.QueryEscape.
pub fn query_escape(s: &str) -> String {
    escape(s, b" ").replace(' ', "+")
}

fn escape(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that reads one request, answers with these bytes and hangs up.
    fn answering(raw: &'static str) -> Client {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0; 4096]);
            let _ = s.write_all(raw.as_bytes());
        });
        Client::new(&base, "k".into(), String::new(), "").unwrap()
    }

    #[test]
    fn an_answer_that_is_cut_off_is_an_error() {
        let c = answering("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"failed\": 1");
        let e = c.get("/x").unwrap_err();
        assert!(e.contains("the answer was cut off"), "{e}");
        let c = answering("HTTP/1.1 204 No Content\r\n\r\n");
        assert_eq!(c.get("/x"), Ok(Value::Null));
    }

    #[test]
    fn escapes_as_go_does() {
        assert_eq!(
            path_escape("a/b c$&+=:@,;?é"),
            "a%2Fb%20c$&+=:@%2C%3B%3F%C3%A9"
        );
        assert_eq!(query_escape("a b&c=d~+"), "a+b%26c%3Dd~%2B");
    }

    #[test]
    fn a_proxy_is_not_used_for_this_computer() {
        for base in [
            "http://localhost:8080",
            "http://127.0.0.1",
            "http://[::1]:1",
        ] {
            assert!(is_loopback(base), "{base}");
        }
        for base in ["https://requara.example", "10.0.0.1", "http://10.0.0.1"] {
            assert!(!is_loopback(base), "{base}");
        }
    }
}
