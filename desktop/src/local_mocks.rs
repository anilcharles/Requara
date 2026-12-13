//! Signed-out mock servers (#926). They live on this computer: a list saved
//! in the config folder, and one listener on 127.0.0.1 per enabled mock. A
//! listener answers each request after the added latency, with the most recent
//! History response for that method and path (`Prefer: code=N` picks status N), or a
//! fixed JSON body when History has none.
//! Error injection answers 500 for the given share of requests. Each answered
//! request is kept in a short call log for the Recent mock calls panel.
//!
//! Mocks come back stopped at launch: nothing listens until the user turns one on.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::api::MockCall;
use crate::history::{Entry, History};

pub const FILE: &str = "mocks-v1.json";
/// How many calls the panel keeps, newest first.
const CALL_LOG_MAX: usize = 100;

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

/// The calls answered so far, newest first (capped), each with the mock's id, and the
/// calls each mock has taken on the current local day.
#[derive(Default)]
struct Log {
    entries: VecDeque<(String, MockCall)>,
    /// mock id -> (local day, calls that day).
    today: HashMap<String, (String, i64)>,
}

type CallLog = Arc<Mutex<Log>>;

/// What a listener writes to the call log for each request it answers.
#[derive(Clone)]
struct Sink {
    id: String,
    name: String,
    log: CallLog,
    version: Arc<AtomicU64>,
    /// The folder holding History, read on each call so new sends are served at once.
    history_dir: Option<PathBuf>,
    cache: HistoryCache,
}

/// The parsed History, with the modified time and size of the file it came from.
type HistoryCache = Arc<Mutex<Option<((std::time::SystemTime, u64), Arc<Vec<Entry>>)>>>;

impl Sink {
    /// History's entries, re-read only when the file changed.
    fn entries(&self) -> Arc<Vec<Entry>> {
        let Some(dir) = &self.history_dir else {
            return Arc::default();
        };
        let key = std::fs::metadata(dir.join(crate::history::FILE))
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        let Ok(mut c) = self.cache.lock() else {
            return Arc::default();
        };
        match (&*c, key) {
            (Some((k, e)), Some(now)) if *k == now => e.clone(),
            (_, Some(now)) => {
                let e = Arc::new(History::load_from(dir).entries);
                *c = Some((now, e.clone()));
                e
            }
            _ => Arc::default(),
        }
    }

    fn record(&self, method: String, path: String, status: u16) {
        let now = jiff::ZonedDateTime::now();
        let day = now.date().to_string();
        let call = MockCall {
            method,
            path,
            status: i64::from(status),
            mock_name: self.name.clone(),
            created_at: now.timestamp().to_string(),
        };
        if let Ok(mut log) = self.log.lock() {
            let count = match log.today.get(&self.id) {
                Some((d, n)) if *d == day => n + 1,
                _ => 1,
            };
            log.today.insert(self.id.clone(), (day, count));
            log.entries.push_front((self.id.clone(), call));
            log.entries.truncate(CALL_LOG_MAX);
        }
        self.version.fetch_add(1, Ordering::SeqCst);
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

/// The enabled mocks, each on its own port, and the log of their calls.
#[derive(Default)]
pub struct Servers {
    running: HashMap<String, Running>,
    log: CallLog,
    version: Arc<AtomicU64>,
    /// Where History is kept; saved responses are served from it.
    history_dir: Option<PathBuf>,
    history_cache: HistoryCache,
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
        let sink = Sink {
            id: mock.id.clone(),
            name: mock.name.clone(),
            log: self.log.clone(),
            version: self.version.clone(),
            history_dir: self.history_dir.clone(),
            cache: self.history_cache.clone(),
        };
        std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Exactly error_rate% of requests fail, spread evenly: a request
                        // fails when the running share crosses a whole request here.
                        let k = requests.fetch_add(1, Ordering::SeqCst) + 1;
                        let fail = k * error_rate / 100 > (k - 1) * error_rate / 100;
                        // One thread per connection: a slow client holds up no other.
                        let sink = sink.clone();
                        std::thread::spawn(move || answer(stream, latency, fail, &sink));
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

    /// Every logged call, newest first, with its mock's id.
    pub fn recent(&self) -> Vec<(String, MockCall)> {
        self.log
            .lock()
            .map(|log| log.entries.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The calls a mock has taken today (local day). Not capped by the panel's log.
    pub fn calls_today(&self, id: &str) -> i64 {
        let day = jiff::ZonedDateTime::now().date().to_string();
        self.log
            .lock()
            .ok()
            .and_then(|log| {
                log.today
                    .get(id)
                    .filter(|(d, _)| *d == day)
                    .map(|(_, n)| *n)
            })
            .unwrap_or(0)
    }

    /// Drops a mock's calls and its count (the mock was deleted, and its history goes with it).
    pub fn forget(&self, id: &str) {
        if let Ok(mut log) = self.log.lock() {
            log.entries.retain(|(mock, _)| mock != id);
            log.today.remove(id);
        }
    }

    /// Whether a call was logged since the last time this was asked.
    fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }
}

/// Reads the whole request (head and any body), waits for the latency, writes the
/// reply and logs the call before the connection closes.
fn answer(mut stream: TcpStream, latency_ms: u64, fail: bool, sink: &Sink) {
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
    let (method, path) = request_line(&buf[..head_end]);
    let prefer = prefer_code(&buf[..head_end]);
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
    let saved = if fail {
        None
    } else {
        saved_reply(&sink.entries(), &method, &path, prefer)
    };
    let (code, reply) = match saved {
        Some(e) => (e.status, saved_bytes(&e)),
        None => {
            let (status, code, body) = if fail {
                ("500 Internal Server Error", 500, "{\"error\":\"injected\"}")
            } else {
                ("200 OK", 200, "{\"mock\":true}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            (code, reply.into_bytes())
        }
    };
    let _ = stream.write_all(&reply);
    sink.record(method, path, code);
}

/// The N of a `Prefer: code=N` header, if the request has one.
fn prefer_code(head: &[u8]) -> Option<u16> {
    String::from_utf8_lossy(head).lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("prefer") {
            return None;
        }
        value
            .split([',', ';'])
            .find_map(|p| p.trim().strip_prefix("code=")?.trim().parse().ok())
    })
}

/// The path of a URL as saved in History ("{{base}}/orders?x=1" -> "/orders"), or of a
/// request target. Scheme, host, variable prefix, query and fragment are dropped.
fn path_of(url: &str) -> String {
    let mut s = url.trim();
    if let Some(i) = s.find("://") {
        s = &s[i + 3..];
        s = s.find('/').map_or("", |j| &s[j..]);
    } else if s.starts_with("{{") {
        s = s.find("}}").map_or(s, |i| &s[i + 2..]);
    }
    let s = s.split(['?', '#']).next().unwrap_or("");
    let s = s.trim_end_matches('/');
    if s.starts_with('/') {
        s.to_string()
    } else {
        format!("/{s}")
    }
}

/// The most recent History entry that answered this method and path (with status
/// `prefer` when given). Failed sends are never served.
fn saved_reply(entries: &[Entry], method: &str, path: &str, prefer: Option<u16>) -> Option<Entry> {
    let want = path_of(path);
    entries
        .iter() // newest first
        .find(|e| {
            e.status != 0
                && e.method.eq_ignore_ascii_case(method)
                && path_of(&e.url) == want
                && prefer.is_none_or(|c| e.status == c)
        })
        .cloned()
}

/// The saved response as HTTP bytes. Headers that describe the original transfer are
/// replaced by ones that fit this reply.
fn saved_bytes(e: &Entry) -> Vec<u8> {
    let text = if e.status_text.is_empty() {
        "OK"
    } else {
        e.status_text
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ')
    };
    let mut out = format!("HTTP/1.1 {} {text}\r\n", e.status);
    for (k, v) in &e.headers {
        let k = k.trim();
        let skip = [
            "content-length",
            "transfer-encoding",
            "connection",
            "content-encoding",
        ]
        .iter()
        .any(|n| k.eq_ignore_ascii_case(n));
        if !skip && !k.is_empty() && !k.contains(['\r', '\n', ':']) && !v.contains(['\r', '\n']) {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        e.body.len()
    ));
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(e.body.as_bytes());
    bytes
}

/// The method and path of a request head ("GET", "/orders"); empty when unreadable.
fn request_line(head: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(head);
    let mut parts = text.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    (method, path)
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
    /// The call-log version the page last drew.
    seen: Cell<u64>,
}

impl Local {
    /// Loads the saved list from the config folder. Every mock comes back stopped.
    pub fn load() -> Self {
        let mut l = Self::load_from(path());
        l.servers.history_dir = crate::settings::config_dir();
        l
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
            seen: Cell::new(0),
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
                calls_today: self.servers.calls_today(&m.id),
            })
            .collect()
    }

    /// The Recent mock calls panel's rows: every mock's calls, newest first.
    pub fn recent_calls(&self) -> Vec<MockCall> {
        self.servers
            .recent()
            .into_iter()
            .filter(|(id, _)| self.list.mocks.iter().any(|m| &m.id == id))
            .map(|(_, c)| c)
            .take(CALL_LOG_MAX)
            .collect()
    }

    /// Whether any call was logged since the last time this was asked.
    pub fn take_new_calls(&self) -> bool {
        let v = self.servers.version();
        if v == self.seen.get() {
            return false;
        }
        self.seen.set(v);
        true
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

    /// Stops a mock server, removes it and its call history.
    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        self.servers.stop(id);
        self.servers.forget(id);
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

    fn empty() -> Local {
        Local {
            list: MockList::default(),
            servers: Servers::default(),
            path: None,
            seen: Cell::new(0),
        }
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
        let mut l = empty();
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
    fn a_call_is_logged_with_its_method_path_and_status() {
        let mut l = empty();
        l.create("Orders", "Shop", "v1", 0, 0).unwrap();
        let port = l.rows()[0]
            .url
            .rsplit(':')
            .next()
            .unwrap()
            .parse::<u16>()
            .unwrap();
        call(port);
        let calls = l.recent_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "GET");
        assert_eq!(calls[0].path, "/orders");
        assert_eq!(calls[0].status, 200);
        assert_eq!(calls[0].mock_name, "Orders");
        assert_eq!(l.rows()[0].calls_today, 1);
        assert!(l.take_new_calls());
        assert!(!l.take_new_calls());
    }

    #[test]
    fn calls_today_counts_past_the_panel_cap_per_mock() {
        let mut l = empty();
        l.create("A", "Shop", "v1", 0, 0).unwrap();
        l.create("B", "Shop", "v1", 0, 0).unwrap();
        let (a, b) = (l.rows()[0].clone(), l.rows()[1].clone());
        let pa: u16 = a.url.rsplit(':').next().unwrap().parse().unwrap();
        let pb: u16 = b.url.rsplit(':').next().unwrap().parse().unwrap();
        for _ in 0..(CALL_LOG_MAX + 5) {
            call(pa);
        }
        call(pb);
        let rows = l.rows();
        assert_eq!(rows[0].calls_today, (CALL_LOG_MAX + 5) as i64);
        assert_eq!(rows[1].calls_today, 1);
        assert_eq!(l.recent_calls().len(), CALL_LOG_MAX);
    }

    #[test]
    fn deleting_a_mock_drops_its_calls() {
        let mut l = empty();
        l.create("Orders", "Shop", "v1", 0, 0).unwrap();
        let id = l.rows()[0].id.clone();
        let port = l.rows()[0]
            .url
            .rsplit(':')
            .next()
            .unwrap()
            .parse::<u16>()
            .unwrap();
        call(port);
        l.delete(&id).unwrap();
        assert!(l.recent_calls().is_empty());
    }

    fn entry(method: &str, url: &str, status: u16, body: &str) -> Entry {
        Entry {
            method: method.into(),
            url: url.into(),
            status,
            status_text: "Created".into(),
            headers: vec![
                ("content-type".into(), "text/plain".into()),
                ("content-length".into(), "999".into()),
            ],
            body: body.into(),
            ..Default::default()
        }
    }

    #[test]
    fn path_of_drops_host_variable_and_query() {
        assert_eq!(path_of("{{base}}/orders?x=1"), "/orders");
        assert_eq!(path_of("https://h.io/orders/"), "/orders");
        assert_eq!(path_of("/orders"), "/orders");
    }

    #[test]
    fn newest_match_wins_and_prefer_code_picks_a_status() {
        let h = vec![
            entry("GET", "{{b}}/orders", 404, "new"),
            entry("GET", "{{b}}/orders", 200, "mid"),
            entry("GET", "{{b}}/other", 200, "x"),
            entry("GET", "{{b}}/orders", 200, "old"),
        ];
        assert_eq!(
            saved_reply(&h, "GET", "/orders?a=1", None).unwrap().body,
            "new"
        );
        assert_eq!(
            saved_reply(&h, "GET", "/orders", Some(200)).unwrap().body,
            "mid"
        );
        assert!(saved_reply(&h, "POST", "/orders", None).is_none());
        assert!(saved_reply(&h, "GET", "/orders", Some(500)).is_none());
        assert_eq!(
            prefer_code(b"GET / HTTP/1.1\r\nPrefer: code=404\r\n\r\n"),
            Some(404)
        );
    }

    #[test]
    fn mock_answers_from_history_and_falls_back() {
        let dir = std::env::temp_dir().join(format!("rq-mocks-{}-hist", std::process::id()));
        let mut h = History::default();
        h.push(entry("GET", "{{b}}/orders", 200, "ok-body"));
        h.push(entry("GET", "{{b}}/orders", 418, "teapot"));
        h.save_to(&dir).unwrap();
        let mut s = Servers {
            history_dir: Some(dir.clone()),
            ..Default::default()
        };
        let port = s.start(&mock("m5")).unwrap();
        let r = call(port);
        assert!(r.starts_with("HTTP/1.1 418 Created"), "{r}");
        assert!(r.ends_with("teapot"), "{r}");
        assert!(r.contains("content-type: text/plain"), "{r}");
        assert!(r.contains("Content-Length: 6"), "{r}");
        assert!(!r.contains("999"), "{r}");
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"GET /orders HTTP/1.1\r\nPrefer: code=200\r\n\r\n")
            .unwrap();
        let mut r2 = String::new();
        c.read_to_string(&mut r2).unwrap();
        assert!(r2.ends_with("ok-body"), "{r2}");
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(b"GET /nothing HTTP/1.1\r\n\r\n").unwrap();
        let mut r3 = String::new();
        c.read_to_string(&mut r3).unwrap();
        assert!(r3.ends_with("{\"mock\":true}"), "{r3}");
        let mut h2 = h.clone();
        h2.push(entry("GET", "{{b}}/orders", 201, "fresh"));
        h2.save_to(&dir).unwrap();
        assert!(call(port).ends_with("fresh"));
        let _ = std::fs::remove_dir_all(dir);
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
