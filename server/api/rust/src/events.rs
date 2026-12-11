//! The live events hub (internal/events/hub.go): mock calls and other updates fanned
//! out to the browsers of one workspace over Server-Sent Events. A slow subscriber
//! loses events rather than holding up the others.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use serde::Serialize;
use tokio::sync::mpsc;

/// How many events a subscriber may hold unread before new ones are dropped for it.
pub const BUFFER: usize = 32;

/// One event as the browser gets it: {"type": …, "data": …}.
#[derive(Serialize, Debug, Clone)]
pub struct Event<T> {
    #[serde(rename = "type")]
    pub kind: String,
    pub data: T,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    // workspace id -> subscriber id -> its channel
    subs: HashMap<String, HashMap<u64, mpsc::Sender<Vec<u8>>>>,
}

/// A subscription to one workspace. Dropping it, or calling stop, removes it.
pub struct Subscription {
    pub rx: mpsc::Receiver<Vec<u8>>,
    hub: Arc<Hub>,
    workspace: String,
    id: u64,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while the lock was held leaves the map usable; keep serving.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn subscribe(self: &Arc<Self>, workspace: &str) -> Subscription {
        let (tx, rx) = mpsc::channel(BUFFER);
        let mut inner = self.lock();
        inner.next_id += 1;
        let id = inner.next_id;
        inner
            .subs
            .entry(workspace.to_string())
            .or_default()
            .insert(id, tx);
        Subscription {
            rx,
            hub: Arc::clone(self),
            workspace: workspace.to_string(),
            id,
        }
    }

    /// Sends the event to every subscriber of the workspace. An event that cannot be
    /// encoded is skipped, and a full subscriber misses it: Publish never waits.
    pub fn publish<T: Serialize>(&self, workspace: &str, e: &Event<T>) {
        let Ok(bytes) = serde_json::to_vec(e) else {
            return;
        };
        let inner = self.lock();
        if let Some(subs) = inner.subs.get(workspace) {
            for tx in subs.values() {
                let _ = tx.try_send(bytes.clone());
            }
        }
    }

    fn unsubscribe(&self, workspace: &str, id: u64) {
        let mut inner = self.lock();
        if let Some(subs) = inner.subs.get_mut(workspace) {
            subs.remove(&id);
        }
    }

    /// Subscribers of a workspace, for tests.
    #[cfg(test)]
    fn count(&self, workspace: &str) -> usize {
        self.lock().subs.get(workspace).map_or(0, HashMap::len)
    }
}

impl Subscription {
    /// Removes the subscription. Calling it again does nothing.
    pub fn stop(&self) {
        self.hub.unsubscribe(&self.workspace, self.id);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::Error as _;
    use serde_json::{Value, json};

    fn receive(rx: &mut mpsc::Receiver<Vec<u8>>) -> Value {
        let b = rx.try_recv().expect("nothing arrived");
        serde_json::from_slice(&b).expect("not JSON")
    }

    #[test]
    fn subscribe_publish() {
        let h = Hub::new();
        let mut a = h.subscribe("ws-1");
        let mut b = h.subscribe("ws-1");
        let mut other = h.subscribe("ws-2");
        h.publish(
            "ws-1",
            &Event {
                kind: "mock.call".into(),
                data: json!({"path": "/v1/users"}),
            },
        );
        for rx in [&mut a.rx, &mut b.rx] {
            let e = receive(rx);
            assert_eq!(e["type"], "mock.call");
            assert_eq!(e["data"]["path"], "/v1/users");
        }
        assert!(
            other.rx.try_recv().is_err(),
            "another workspace hears nothing"
        );
    }

    #[test]
    fn publish_without_subscribers() {
        Hub::new().publish(
            "nobody",
            &Event {
                kind: "x".into(),
                data: (),
            },
        );
    }

    /// The Go test's chan with no encoding: a value whose Serialize fails.
    struct Unencodable;
    impl Serialize for Unencodable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(S::Error::custom("cannot encode"))
        }
    }

    #[test]
    fn publish_skips_what_cannot_be_encoded() {
        let h = Hub::new();
        let mut sub = h.subscribe("ws");
        h.publish(
            "ws",
            &Event {
                kind: "bad".into(),
                data: Unencodable,
            },
        );
        assert!(sub.rx.try_recv().is_err());
    }

    #[test]
    fn unsubscribe() {
        let h = Hub::new();
        let mut a = h.subscribe("ws");
        let b = h.subscribe("ws");
        a.stop();
        a.stop(); // a second call is harmless
        h.publish(
            "ws",
            &Event {
                kind: "after".into(),
                data: (),
            },
        );
        assert!(a.rx.try_recv().is_err());
        assert_eq!(h.count("ws"), 1, "one subscriber left");
        drop(b);
        assert_eq!(h.count("ws"), 0);
    }

    #[test]
    fn slow_subscriber_does_not_block_others() {
        let h = Hub::new();
        let mut slow = h.subscribe("ws"); // never read
        let mut fast = h.subscribe("ws");
        const N: usize = 200; // far more than the buffer
        let mut got = 0;
        for i in 0..N {
            h.publish(
                "ws",
                &Event {
                    kind: "tick".into(),
                    data: i,
                },
            );
            // The fast reader keeps up, as the Go test makes it.
            while fast.rx.try_recv().is_ok() {
                got += 1;
            }
        }
        assert_eq!(got, N, "the fast subscriber gets every event");
        let mut held = 0;
        while slow.rx.try_recv().is_ok() {
            held += 1;
        }
        assert_eq!(
            held, BUFFER,
            "the slow subscriber keeps its buffer; the rest dropped"
        );
    }

    #[test]
    fn concurrent_use() {
        let h = Hub::new();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let h = Arc::clone(&h);
                std::thread::spawn(move || {
                    for j in 0..100 {
                        let mut sub = h.subscribe("ws");
                        h.publish(
                            "ws",
                            &Event {
                                kind: "x".into(),
                                data: j,
                            },
                        );
                        let _ = sub.rx.try_recv();
                        sub.stop();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(h.count("ws"), 0, "no subscribers left");
    }
}
