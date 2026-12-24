//! The HTTP server around a router, for the server and requara-agent, with Go's limits on how long a client may hold a
//! connection (internal/api/httpserver.go):
//!
//! - header: the request line and headers, counted from the connection's start for its first
//!   request and from the first byte for the next ones. A client that is too slow is
//!   disconnected without an answer, as Go does.
//! - read: the whole request. A body still arriving when the time is up ends with
//!   TooSlow, which the routes answer with Go's 408. The limit ends once the body
//!   has arrived, so a long send and the event streams are not cut short. There is no write
//!   limit, as in Go.
//! - idle: a keep-alive connection waiting for its next request.
//!
//! Go's http.Server speaks HTTP/1.1 only without TLS; so does this one.

use std::{
    convert::Infallible,
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{Request, Response, StatusCode},
};
use futures::future::BoxFuture;
use http_body::{Frame, SizeHint};
use hyper::body::Incoming;
use hyper_util::{rt::TokioIo, server::graceful::GracefulShutdown};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::{Instant, Sleep},
};
use tower::ServiceExt;

/// Go's bodyCutShort: the connection closed or failed before the body arrived.
pub const BODY_CUT_SHORT: &str = "The request was cut short before all of it arrived";
/// Go's bodyTooSlow: the body did not arrive within the server's read limit.
pub const BODY_TOO_SLOW: &str = "The request took too long to arrive";

/// The error a request body gives when the server's read limit ends it.
#[derive(Debug)]
pub struct TooSlow;

impl std::fmt::Display for TooSlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the request body did not arrive within the read limit")
    }
}

impl std::error::Error for TooSlow {}

/// Whether e, or an error it wraps, is the read limit's TooSlow.
pub fn is_too_slow(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if err.is::<TooSlow>() {
            return true;
        }
        cur = err.source();
    }
    false
}

/// Go's bodyReadFailure for a body that is not too large: 408 with BODY_TOO_SLOW when the
/// read limit ended it, else 400 with BODY_CUT_SHORT. The error itself goes to the log only.
pub fn read_failure(e: &(dyn std::error::Error + 'static)) -> (StatusCode, &'static str) {
    let (status, msg) = if is_too_slow(e) {
        (StatusCode::REQUEST_TIMEOUT, BODY_TOO_SLOW)
    } else {
        (StatusCode::BAD_REQUEST, BODY_CUT_SHORT)
    };
    tracing::warn!(status = status.as_u16(), err = %e, "request body not read");
    (status, msg)
}

/// How long a client may take; Limits::default() is the server's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub header: Duration,
    pub read: Duration,
    pub idle: Duration,
}

impl Default for Limits {
    /// Ten minutes of read covers a 16 MB upload at 27 KB/s, slower than any link a person
    /// would upload a file over (Go's readTimeout).
    fn default() -> Self {
        Self {
            header: Duration::from_secs(10),
            read: Duration::from_secs(10 * 60),
            idle: Duration::from_secs(2 * 60),
        }
    }
}

/// Serves router on listener until shutdown resolves, then waits for the open requests to end.
/// The caller bounds that wait, as Go's Shutdown is bounded by its context.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    limits: Limits,
    shutdown: impl Future<Output = ()> + Send,
) -> io::Result<()> {
    let graceful = GracefulShutdown::new();
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(c) => c,
                Err(e) => {
                    // Too many open files and the like: Go waits and accepts again.
                    tracing::warn!(err = %e, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            _ = &mut shutdown => break,
        };
        let _ = stream.set_nodelay(true);
        let conn = Arc::new(Conn::new(limits));
        let io = TokioIo::new(Timed {
            io: stream,
            conn: conn.clone(),
            sleep: Box::pin(tokio::time::sleep(limits.header)),
            linger: None,
        });
        let svc = Service {
            router: router.clone(),
            conn,
            read: limits.read,
            peer,
        };
        let c = graceful.watch(
            hyper::server::conn::http1::Builder::new()
                .keep_alive(true)
                .serve_connection(io, svc),
        );
        tokio::spawn(async move {
            if let Err(e) = c.await {
                tracing::debug!(err = %e, "connection ended");
            }
        });
    }
    drop(listener);
    graceful.shutdown().await;
    Ok(())
}

/// One connection's state: the requests in progress, and while there are none, when the
/// connection gives up waiting.
struct Conn {
    limits: Limits,
    active: AtomicUsize,
    wait: Mutex<Wait>,
}

struct Wait {
    deadline: Instant,
    /// Idle between requests: the next byte starts the header limit.
    idle: bool,
    waker: Option<Waker>,
}

impl Conn {
    fn new(limits: Limits) -> Self {
        Self {
            limits,
            active: AtomicUsize::new(0),
            wait: Mutex::new(Wait {
                deadline: Instant::now() + limits.header,
                idle: false,
                waker: None,
            }),
        }
    }
}

/// A request in progress, until its answer has been sent (or dropped).
struct Active(Arc<Conn>);

impl Active {
    fn new(conn: Arc<Conn>) -> Self {
        conn.active.fetch_add(1, Ordering::SeqCst);
        Self(conn)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        if self.0.active.fetch_sub(1, Ordering::SeqCst) == 1 {
            let mut w = self.0.wait.lock().unwrap();
            w.deadline = Instant::now() + self.0.limits.idle;
            w.idle = true;
            if let Some(waker) = w.waker.take() {
                waker.wake();
            }
        }
    }
}

/// The connection's socket: while no request is in progress, a read that waits past the
/// deadline reads as the end of the connection, which hyper closes.
struct Timed {
    io: TcpStream,
    conn: Arc<Conn>,
    sleep: Pin<Box<Sleep>>,
    /// Set once the connection is being closed (poll_shutdown).
    linger: Option<Pin<Box<Sleep>>>,
}

/// Go's rstAvoidanceDelay.
const LINGER: Duration = Duration::from_millis(500);

impl AsyncRead for Timed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let before = buf.filled().len();
        match Pin::new(&mut this.io).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                if buf.filled().len() > before {
                    let mut w = this.conn.wait.lock().unwrap();
                    if w.idle && this.conn.active.load(Ordering::SeqCst) == 0 {
                        w.idle = false;
                        w.deadline = Instant::now() + this.conn.limits.header;
                    }
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => {
                // The waker is kept under the lock that Active's drop takes, so the end of a
                // request always wakes this read to start the idle limit.
                let mut w = this.conn.wait.lock().unwrap();
                w.waker = Some(cx.waker().clone());
                if this.conn.active.load(Ordering::SeqCst) > 0 {
                    return Poll::Pending;
                }
                let deadline = w.deadline;
                drop(w);
                if this.sleep.deadline() != deadline {
                    this.sleep.as_mut().reset(deadline);
                }
                match this.sleep.as_mut().poll(cx) {
                    Poll::Ready(()) => Poll::Ready(Ok(())),
                    Poll::Pending => Poll::Pending,
                }
            }
        }
    }
}

impl AsyncWrite for Timed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    /// Go's closeWriteAndWait: the answer is followed by the end of the stream, then what the
    /// client still sends is read and dropped for up to half a second, so a close does not
    /// reset the connection before the client has read the answer (a 408 to a client still
    /// sending its body).
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.linger.is_none() {
            if let Err(e) = std::task::ready!(Pin::new(&mut this.io).poll_shutdown(cx)) {
                return Poll::Ready(Err(e));
            }
            this.linger = Some(Box::pin(tokio::time::sleep(LINGER)));
        }
        let mut scratch = [0u8; 4096];
        loop {
            let mut buf = ReadBuf::new(&mut scratch);
            match Pin::new(&mut this.io).poll_read(cx, &mut buf) {
                Poll::Ready(Ok(())) if !buf.filled().is_empty() => continue,
                Poll::Ready(_) => return Poll::Ready(Ok(())),
                Poll::Pending => break,
            }
        }
        match this.linger.as_mut().map(|s| s.as_mut().poll(cx)) {
            Some(Poll::Pending) => Poll::Pending,
            _ => Poll::Ready(Ok(())),
        }
    }
}

/// Hands each request to the router with the peer's address (ConnectInfo), its body under
/// the read limit, and its answer holding the request as in progress until sent.
#[derive(Clone)]
struct Service {
    router: Router,
    conn: Arc<Conn>,
    read: Duration,
    peer: SocketAddr,
}

impl hyper::service::Service<Request<Incoming>> for Service {
    type Response = Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<Response<Body>, Infallible>>;

    fn call(&self, req: Request<Incoming>) -> Self::Future {
        let active = Active::new(self.conn.clone());
        let deadline = Instant::now() + self.read;
        let mut req = req.map(|inner| {
            Body::new(ReadLimit {
                inner,
                sleep: Box::pin(tokio::time::sleep_until(deadline)),
                state: Reading::Open,
            })
        });
        req.extensions_mut().insert(ConnectInfo(self.peer));
        let router = self.router.clone();
        Box::pin(async move {
            let res = match router.oneshot(req).await {
                Ok(res) => res,
                Err(never) => match never {},
            };
            Ok(res.map(|inner| {
                Body::new(Held {
                    inner,
                    _active: active,
                })
            }))
        })
    }
}

#[derive(PartialEq)]
enum Reading {
    Open,
    /// The whole body arrived: no limit any more.
    Done,
    /// The limit ended it.
    TimedOut,
}

/// A request body that ends with TooSlow when it has not all arrived by the deadline.
struct ReadLimit {
    inner: Incoming,
    sleep: Pin<Box<Sleep>>,
    state: Reading,
}

impl http_body::Body for ReadLimit {
    type Data = Bytes;
    type Error = axum::BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = &mut *self;
        if this.state == Reading::TimedOut {
            return Poll::Ready(None);
        }
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(frame) => {
                if frame.is_none() || this.inner.is_end_stream() {
                    this.state = Reading::Done;
                }
                Poll::Ready(frame.map(|f| f.map_err(Into::into)))
            }
            Poll::Pending if this.state == Reading::Done => Poll::Pending,
            Poll::Pending => match this.sleep.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    this.state = Reading::TimedOut;
                    Poll::Ready(Some(Err(Box::new(TooSlow))))
                }
                Poll::Pending => Poll::Pending,
            },
        }
    }

    fn is_end_stream(&self) -> bool {
        self.state == Reading::TimedOut || self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// An answer that keeps its request in progress until it is sent or dropped.
struct Held {
    inner: Body,
    _active: Active,
}

impl http_body::Body for Held {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn limits(header: u64, read: u64, idle: u64) -> Limits {
        Limits {
            header: Duration::from_millis(header),
            read: Duration::from_millis(read),
            idle: Duration::from_millis(idle),
        }
    }

    /// A server with a route that reads its body, on a free port.
    async fn start(l: Limits) -> SocketAddr {
        let router = Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route(
                "/echo",
                post(|body: Body| async move {
                    match axum::body::to_bytes(body, usize::MAX).await {
                        Ok(b) => (axum::http::StatusCode::OK, b.len().to_string()),
                        Err(e) => {
                            let (s, m) = crate::read_failure(&e);
                            (s, m.to_string())
                        }
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, router, l, std::future::pending()));
        addr
    }

    /// Everything the server sends until it closes the connection; fails after `within`.
    async fn until_closed(c: &mut TcpStream, within: Duration) -> String {
        let mut out = Vec::new();
        tokio::time::timeout(within, c.read_to_end(&mut out))
            .await
            .expect("the server kept the connection open")
            .unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn the_limits_are_gos() {
        let l = Limits::default();
        assert_eq!(l.header, Duration::from_secs(10));
        assert_eq!(l.read, Duration::from_secs(600));
        assert_eq!(l.idle, Duration::from_secs(120));
        // 16 MB at 32 KB/s must fit in the read limit (TestHTTPServerLimits).
        assert!(l.read >= Duration::from_secs((16 << 20) / (32 << 10)));
    }

    #[tokio::test]
    async fn a_body_that_stalls_is_answered_408_and_the_connection_closed() {
        let addr = start(limits(5000, 300, 5000)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"POST /echo HTTP/1.1\r\nHost: t\r\nContent-Length: 1000\r\n\r\n{\"name\":\"")
            .await
            .unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.starts_with("HTTP/1.1 408"), "{got}");
        assert!(
            got.ends_with("The request took too long to arrive"),
            "{got}"
        );
    }

    #[tokio::test]
    async fn a_body_that_trickles_is_ended_by_the_limit() {
        let addr = start(limits(5000, 300, 5000)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"POST /echo HTTP/1.1\r\nHost: t\r\nContent-Length: 1000\r\n\r\n")
            .await
            .unwrap();
        let (mut r, mut w) = c.into_split();
        let trickle = tokio::spawn(async move {
            while w.write_all(b"a").await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        // The server closes while the client is still sending: the end may come as a reset,
        // but only after the whole answer.
        let mut out = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), r.read_to_end(&mut out))
            .await
            .expect("the server kept the connection open");
        trickle.abort();
        let got = String::from_utf8_lossy(&out);
        assert!(got.starts_with("HTTP/1.1 408"), "{got}");
        assert!(
            got.ends_with("The request took too long to arrive"),
            "{got}"
        );
    }

    #[tokio::test]
    async fn a_body_cut_short_is_400() {
        let addr = start(limits(5000, 5000, 5000)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"POST /echo HTTP/1.1\r\nHost: t\r\nContent-Length: 1000\r\n\r\nabc")
            .await
            .unwrap();
        c.shutdown().await.unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.starts_with("HTTP/1.1 400"), "{got}");
        assert!(
            got.ends_with("The request was cut short before all of it arrived"),
            "{got}"
        );
    }

    #[tokio::test]
    async fn a_slow_steady_body_inside_the_limit_passes() {
        let addr = start(limits(5000, 3000, 5000)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(
            b"POST /echo HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 5000\r\n\r\n",
        )
        .await
        .unwrap();
        for _ in 0..5 {
            c.write_all(&[b'a'; 1000]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let got = until_closed(&mut c, Duration::from_secs(10)).await;
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
        assert!(got.ends_with("5000"), "{got}");
    }

    #[tokio::test]
    async fn a_long_answer_outlives_the_read_limit() {
        let router = Router::new().route(
            "/slow",
            post(|body: Body| async move {
                let _ = axum::body::to_bytes(body, usize::MAX).await;
                tokio::time::sleep(Duration::from_millis(800)).await;
                "late but whole"
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(
            listener,
            router,
            limits(5000, 200, 5000),
            std::future::pending(),
        ));
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(
            b"POST /slow HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}",
        )
        .await
        .unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
        assert!(got.ends_with("late but whole"), "{got}");
    }

    #[tokio::test]
    async fn an_idle_connection_is_closed() {
        let addr = start(limits(5000, 5000, 200)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\n\r\n")
            .await
            .unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    }

    #[tokio::test]
    async fn a_kept_alive_connection_serves_the_next_request_inside_the_idle_limit() {
        let addr = start(limits(200, 5000, 2000)).await;
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let n = c.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"HTTP/1.1 200"));
        // Longer than the header limit, shorter than the idle limit: still open.
        tokio::time::sleep(Duration::from_millis(600)).await;
        c.write_all(b"GET /healthz HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
    }

    #[tokio::test]
    async fn headers_that_do_not_arrive_end_the_connection_without_an_answer() {
        let addr = start(limits(200, 5000, 5000)).await;
        // Nothing at all.
        let mut c = TcpStream::connect(addr).await.unwrap();
        assert_eq!(until_closed(&mut c, Duration::from_secs(5)).await, "");
        // Part of the headers.
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /healthz HTTP/1.1\r\nHo").await.unwrap();
        assert_eq!(until_closed(&mut c, Duration::from_secs(5)).await, "");
    }

    #[tokio::test]
    async fn the_peer_address_reaches_the_routes() {
        let router = Router::new().route(
            "/peer",
            get(|ConnectInfo(p): ConnectInfo<SocketAddr>| async move { p.ip().to_string() }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(
            listener,
            router,
            Limits::default(),
            std::future::pending(),
        ));
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /peer HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.ends_with("127.0.0.1"), "{got}");
    }

    #[tokio::test]
    async fn shutdown_lets_the_open_request_finish() {
        let router = Router::new().route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                "done"
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router, Limits::default(), async {
            let _ = rx.await;
        }));
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /slow HTTP/1.1\r\nHost: t\r\n\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        tx.send(()).unwrap();
        let got = until_closed(&mut c, Duration::from_secs(5)).await;
        assert!(got.ends_with("done"), "{got}");
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
