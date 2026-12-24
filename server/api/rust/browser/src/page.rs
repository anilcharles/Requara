//! What the engine and the page's worker (server/web/public/core/worker.js) say to each other.
//!
//! The worker calls an operation with `call`, and gets its result through `settle`. An operation
//! that needs something of the browser (a fetch, a script run, a pause) says so with `ask` and
//! goes on when the worker has called `answer`. A message is JSON, with bytes beside it for a
//! body. There is one thread: operations take turns while they wait.
//!
//! The worker makes a buffer for each text it hands over with `buffer`; the function it hands it
//! to owns it from then on.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use requara_engine::sandbox::run::{EVAL_FLAGS, FILE_NAME};
use requara_engine::sandbox::wasmlimit::{
    MEMORY_LIMIT, QJS_WASM, STACK_LIMIT, WASM_PAGES, set_memory_max,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[cfg(target_arch = "wasm32")]
mod worker {
    #[link(wasm_import_module = "requara")]
    unsafe extern "C" {
        pub fn random(at: *mut u8, len: usize);
        /// The result of call id: its JSON, or when ok is 0 {status, message}.
        pub fn settle(id: u32, ok: u32, at: *const u8, len: usize);
        /// Asks for something; the worker answers later, with the same ticket.
        pub fn ask(ticket: u32, at: *const u8, len: usize, body: *const u8, body_len: usize);
        /// Why the engine is about to stop.
        pub fn panicked(at: *const u8, len: usize);
    }
}

/// The crate is built for other targets only to run its tests.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::missing_safety_doc)]
mod worker {
    pub unsafe fn settle(_: u32, _: u32, _: *const u8, _: usize) {}
    pub unsafe fn ask(_: u32, _: *const u8, _: usize, _: *const u8, _: usize) {}
}

/// Why an operation failed, with the HTTP status the web app shows it as.
#[derive(Debug)]
pub struct Failure {
    pub status: u16,
    pub message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            status: 400,
            message,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl From<serde_json::Error> for Failure {
    fn from(e: serde_json::Error) -> Self {
        e.to_string().into()
    }
}

type Task = Pin<Box<dyn Future<Output = ()>>>;

/// What the worker answered a ticket with.
type Reply = (Vec<u8>, Vec<u8>);

thread_local! {
    /// The operations that wait for an answer.
    static WAITING: RefCell<HashMap<u32, Task>> = RefCell::default();
    /// The tickets handed out: whose they are, and the answer once it is there.
    static TICKETS: RefCell<HashMap<u32, (u32, Option<Reply>)>> = RefCell::default();
    static NEXT_TICKET: Cell<u32> = const { Cell::new(1) };
    /// The operation that is running.
    static RUNNING: Cell<u32> = const { Cell::new(0) };
}

/// Runs task until it is done or waits for an answer.
fn go_on(id: u32, mut task: Task) {
    RUNNING.set(id);
    if task
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending()
    {
        WAITING.with_borrow_mut(|w| w.insert(id, task));
    }
}

struct Asked(u32);

impl Future for Asked {
    type Output = Reply;

    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Reply> {
        TICKETS.with_borrow_mut(|t| {
            if t.get(&self.0).is_some_and(|(_, reply)| reply.is_none()) {
                return Poll::Pending;
            }
            let reply = t.remove(&self.0).and_then(|(_, reply)| reply);
            Poll::Ready(reply.unwrap_or_default())
        })
    }
}

/// Asks the worker for something and waits for its answer and the bytes beside it.
pub async fn ask<T: DeserializeOwned>(what: Value, body: &[u8]) -> Result<(T, Vec<u8>), String> {
    let ticket = NEXT_TICKET.get();
    NEXT_TICKET.set(ticket.wrapping_add(1));
    TICKETS.with_borrow_mut(|t| t.insert(ticket, (RUNNING.get(), None)));
    let what = what.to_string();
    // SAFETY: the worker copies both texts before it returns.
    unsafe { worker::ask(ticket, what.as_ptr(), what.len(), body.as_ptr(), body.len()) };
    let (reply, body) = Asked(ticket).await;
    let reply = serde_json::from_slice(&reply).map_err(|e| e.to_string())?;
    Ok((reply, body))
}

/// Room for len bytes, which the worker fills and hands to call or answer.
#[unsafe(no_mangle)]
extern "C" fn buffer(len: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; len].into_boxed_slice()).cast()
}

/// The bytes of a buffer the worker has filled.
///
/// # Safety
/// at and len must be those of one `buffer` call, handed over once.
unsafe fn take(at: *mut u8, len: usize) -> Vec<u8> {
    unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(at, len)) }.into_vec()
}

/// Starts the operation named op with its input (JSON).
///
/// # Safety
/// op and input must be buffers the worker hands over (see `buffer`).
#[unsafe(no_mangle)]
unsafe extern "C" fn call(id: u32, op: *mut u8, op_len: usize, input: *mut u8, input_len: usize) {
    let (op, input) = unsafe { (take(op, op_len), take(input, input_len)) };
    #[cfg(target_arch = "wasm32")]
    std::panic::set_hook(Box::new(|info| {
        let why = info.to_string();
        unsafe { worker::panicked(why.as_ptr(), why.len()) };
    }));
    let task = async move {
        let done = crate::ops::run(&String::from_utf8_lossy(&op), &input).await;
        let (ok, text) = match done {
            Ok(out) => (1, out),
            Err(e) => (
                0,
                serde_json::json!({"status": e.status, "message": e.message}).to_string(),
            ),
        };
        // SAFETY: the worker copies the text before it returns.
        unsafe { worker::settle(id, ok, text.as_ptr(), text.len()) };
    };
    go_on(id, Box::pin(task));
}

/// The worker's answer to a ticket: the operation that asked goes on.
///
/// # Safety
/// reply and body must be buffers the worker hands over (see `buffer`).
#[unsafe(no_mangle)]
unsafe extern "C" fn answer(
    ticket: u32,
    reply: *mut u8,
    reply_len: usize,
    body: *mut u8,
    body_len: usize,
) {
    let reply = unsafe { (take(reply, reply_len), take(body, body_len)) };
    let owner = TICKETS.with_borrow_mut(|t| {
        t.get_mut(&ticket).map(|(owner, slot)| {
            *slot = Some(reply);
            *owner
        })
    });
    let task = owner.and_then(|id| Some((id, WAITING.with_borrow_mut(|w| w.remove(&id))?)));
    if let Some((id, task)) = task {
        go_on(id, task);
    }
}

/// Bytes for the worker to read once and give back with `release`: the address in the high 32
/// bits, the length in the low ones.
fn hand_over(bytes: Vec<u8>) -> u64 {
    let len = bytes.len() as u64;
    let at = Box::into_raw(bytes.into_boxed_slice()).cast::<u8>();
    ((at as u64) << 32) | len
}

/// # Safety
/// at and len must be those of one `hand_over`, given back once.
#[unsafe(no_mangle)]
unsafe extern "C" fn release(at: *mut u8, len: usize) {
    drop(unsafe { take(at, len) });
}

/// QuickJS (qjs.wasm) for the scripts, with its memory cap set. sandbox.js runs it.
#[unsafe(no_mangle)]
extern "C" fn script_engine() -> u64 {
    hand_over(set_memory_max(QJS_WASM, WASM_PAGES).unwrap_or_default())
}

/// What sandbox.js runs a script with, as JSON.
#[unsafe(no_mangle)]
extern "C" fn script_limits() -> u64 {
    let limits = serde_json::json!({
        "memoryBytes": MEMORY_LIMIT, "stackBytes": STACK_LIMIT, "flags": EVAL_FLAGS,
        "fileName": FILE_NAME,
    });
    hand_over(limits.to_string().into_bytes())
}

/// getrandom's source here (.cargo/config.toml): the browser's crypto.getRandomValues.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    unsafe { worker::random(dest, len) };
    Ok(())
}
