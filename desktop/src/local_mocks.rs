//! Signed-out mock servers (#926). They live on this computer: a list saved
//! in the config folder, and one listener on 127.0.0.1 per enabled mock. A
//! listener answers each request with a JSON body after the added latency.
//! Error injection answers 500 for the given share of requests.
//!
//! Mocks come back stopped at launch: nothing listens until the user turns one on.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "mocks-v1.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalMock {
    pub id: String,
    pub name: String,
    pub api_name: String,
    #[serde(default)]
    pub api_version: String,
    pub enabled: bool,
    #[serde(default)]
    pub latency_ms: i64,
    #[serde(default)]
    pub error_rate: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MockList {
    #[serde(default)]
    pub mocks: Vec<LocalMock>,
}

/// Where the list is kept: the config folder, next to the workspace file.
pub fn path() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join(FILE))
}

impl MockList {
    /// The saved list, or an empty one when none is saved or it can't be read.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Saves the list; a write error is returned, not hidden.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut LocalMock> {
        self.mocks.iter_mut().find(|m| m.id == id)
    }
}

/// One running listener. Dropping it tells the accept loop to stop; it does not
/// wait, so a reply still in progress finishes on its own thread.
struct Running {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The enabled mocks, each on its own port.
#[derive(Default)]
pub struct Servers {
    running: HashMap<String, Running>,
}

impl Servers {
    /// Starts a listener for the mock unless it runs already; returns its port.
    pub fn start(&mut self, mock: &LocalMock) -> std::io::Result<u16> {
        if let Some(r) = self.running.get(&mock.id) {
            return Ok(r.port);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let latency = mock.latency_ms.clamp(0, 10_000) as u64;
        let error_rate = mock.error_rate.clamp(0, 100) as u64;
        let requests = Arc::new(AtomicU64::new(0));
        std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Exactly error_rate% of requests fail, spread evenly: a request
                        // fails when the running share crosses a whole request here.
                        let k = requests.fetch_add(1, Ordering::SeqCst) + 1;
                        let fail = k * error_rate / 100 > (k - 1) * error_rate / 100;
                        // One thread per connection: a slow client holds up no other.
                        std::thread::spawn(move || answer(stream, latency, fail));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        self.running.insert(mock.id.clone(), Running { port, stop });
        Ok(port)
    }

    pub fn stop(&mut self, id: &str) {
        self.running.remove(id);
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.contains_key(id)
    }

    pub fn port(&self, id: &str) -> Option<u16> {
        self.running.get(id).map(|r| r.port)
    }
}

/// Reads the whole request (head and any body), waits for the latency and writes the reply.
fn answer(mut stream: TcpStream, latency_ms: u64, fail: bool) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 64 * 1024 {
            break buf.len();
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break buf.len(),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    // Drain the body, so the socket isn't closed with unread data (which resets the client).
    let want = content_length(&buf[..head_end]);
    let mut have = buf.len() - head_end;
    while have < want {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => have += n,
        }
    }
    std::thread::sleep(Duration::from_millis(latency_ms));
    let body = if fail {
        "{\"error\":\"injected\"}"
    } else {
        "{\"mock\":true}"
    };
    let status = if fail {
        "500 Internal Server Error"
    } else {
        "200 OK"
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes());
}

/// The Content-Length of a request head, or 0 (capped at 1 MiB).
fn content_length(head: &[u8]) -> usize {
    String::from_utf8_lossy(head)
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0)
        .min(1 << 20)
}

/// The signed-out mock servers: the saved list, and a listener for each enabled one.
pub struct Local {
    list: MockList,
    servers: Servers,
    path: Option<PathBuf>,
}

impl Local {
    /// Loads the saved list from the config folder. Every mock comes back stopped.
    pub fn load() -> Self {
        Self::load_from(path())
    }

    pub fn load_from(path: Option<PathBuf>) -> Self {
        let mut list = path.as_deref().map(MockList::load).unwrap_or_default();
        for m in &mut list.mocks {
            m.enabled = false;
        }
        Self {
            list,
            servers: Servers::default(),
            path,
        }
    }

    /// The mocks as the page lists them. The URL is the local address while the mock runs.
    pub fn rows(&self) -> Vec<crate::api::Mock> {
        self.list
            .mocks
            .iter()
            .map(|m| crate::api::Mock {
                id: m.id.clone(),
                name: m.name.clone(),
                api_name: m.api_name.clone(),
                api_version: m.api_version.clone(),
                url: self
                    .servers
                    .port(&m.id)
                    .map(|p| format!("http://127.0.0.1:{p}"))
                    .unwrap_or_default(),
                enabled: m.enabled,
                latency_ms: m.latency_ms,
                error_rate: m.error_rate,
                calls_today: 0,
            })
            .collect()
    }

    /// Whether any mock is listening now.
    pub fn any_running(&self) -> bool {
        self.list
            .mocks
            .iter()
            .any(|m| self.servers.is_running(&m.id))
    }

    fn save(&self) -> Result<(), String> {
        match &self.path {
            Some(p) => self
                .list
                .save(p)
                .map_err(|e| format!("Could not save the mock servers: {e}")),
            None => Ok(()),
        }
    }

    /// Adds a mock server and starts it.
    pub fn create(
        &mut self,
        name: &str,
        api_name: &str,
        api_version: &str,
        latency_ms: i64,
        error_rate: i64,
    ) -> Result<(), String> {
        let m = LocalMock {
            id: crate::workspace::new_id("mock"),
            name: name.into(),
            api_name: api_name.into(),
            api_version: api_version.into(),
            enabled: true,
            latency_ms,
            error_rate,
        };
        self.servers
            .start(&m)
            .map_err(|e| format!("Could not start the mock server: {e}"))?;
        self.list.mocks.push(m);
        self.save()
    }

    /// Changes a mock's name and injection; a running one restarts with them.
    pub fn update(
        &mut self,
        id: &str,
        name: &str,
        latency_ms: i64,
        error_rate: i64,
    ) -> Result<(), String> {
        let m = self
            .list
            .find_mut(id)
            .ok_or_else(|| "This mock server is gone.".to_string())?;
        m.name = name.into();
        m.latency_ms = latency_ms;
        m.error_rate = error_rate;
        let m = m.clone();
        if self.servers.is_running(id) {
            self.servers.stop(id);
            self.servers
                .start(&m)
                .map_err(|e| format!("Could not restart the mock server: {e}"))?;
        }
        self.save()
    }

    /// Turns a mock on (it starts listening) or off (it stops).
    pub fn set_enabled(&mut self, id: &str, on: bool) -> Result<(), String> {
        let m = self
            .list
            .find_mut(id)
            .ok_or_else(|| "This mock server is gone.".to_string())?;
        m.enabled = on;
        let m = m.clone();
        if on {
            self.servers
                .start(&m)
                .map_err(|e| format!("Could not start the mock server: {e}"))?;
        } else {
            self.servers.stop(id);
        }
        self.save()
    }

    /// Stops a mock server and removes it.
    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        self.servers.stop(id);
        self.list.mocks.retain(|m| m.id != id);
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn mock(id: &str) -> LocalMock {
        LocalMock {
            id: id.into(),
            name: "Orders".into(),
            api_name: "Shop".into(),
            api_version: "v1".into(),
            enabled: true,
            latency_ms: 0,
            error_rate: 0,
        }
    }

    /// Sends one GET and returns the whole reply (the listener closes after it).
    fn call(port: u16) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"GET /orders HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut reply = String::new();
        c.read_to_string(&mut reply).unwrap();
        reply
    }

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("rq-mocks-{}-{name}", std::process::id()))
            .join(FILE)
    }

    #[test]
    fn list_round_trips_through_its_file() {
        let file = temp_file("round");
        let list = MockList {
            mocks: vec![mock("m1")],
        };
        list.save(&file).unwrap();
        assert_eq!(MockList::load(&file), list);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn enabled_mock_answers_and_stops() {
        let mut s = Servers::default();
        let port = s.start(&mock("m1")).unwrap();
        let reply = call(port);
        assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
        s.stop("m1");
        assert!(!s.is_running("m1"));
    }

    #[test]
    fn error_rate_answers_500_for_every_request_at_100() {
        let mut m = mock("m2");
        m.error_rate = 100;
        let mut s = Servers::default();
        let port = s.start(&m).unwrap();
        let reply = call(port);
        assert!(reply.starts_with("HTTP/1.1 500"), "{reply}");
    }

    #[test]
    fn local_mock_is_created_called_and_deleted() {
        let mut l = Local {
            list: MockList::default(),
            servers: Servers::default(),
            path: None,
        };
        l.create("Orders", "Shop", "v1", 0, 0).unwrap();
        let rows = l.rows();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].url.starts_with("http://127.0.0.1:"),
            "{}",
            rows[0].url
        );
        let port: u16 = rows[0].url.rsplit(':').next().unwrap().parse().unwrap();
        assert!(call(port).starts_with("HTTP/1.1 200 OK"));
        let id = rows[0].id.clone();
        l.set_enabled(&id, false).unwrap();
        assert!(l.rows()[0].url.is_empty());
        l.delete(&id).unwrap();
        assert!(l.rows().is_empty());
    }

    #[test]
    fn saved_mocks_come_back_stopped() {
        let file = temp_file("stopped");
        MockList {
            mocks: vec![mock("m3")],
        }
        .save(&file)
        .unwrap();
        let l = Local::load_from(Some(file.clone()));
        let rows = l.rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].enabled);
        assert!(rows[0].url.is_empty());
        assert!(!l.any_running());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn stop_does_not_wait_for_a_reply_in_progress() {
        let mut m = mock("m4");
        m.latency_ms = 2000;
        let mut s = Servers::default();
        let port = s.start(&m).unwrap();
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        s.stop("m4");
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "{:?}",
            started.elapsed()
        );
    }
}
