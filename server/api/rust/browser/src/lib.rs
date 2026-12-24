//! Requara's engine for the browser: the web app's personal workspace (no account, data in the
//! browser) runs the server's own code for OpenAPI import, the design editor, docs, mock
//! responses and sending requests with scripts and tests.
//!
//! server/web/public/core/worker.js loads it and is its host: page.rs has what the two say to
//! each other, ops.rs the operations, net.rs how a request goes out. Lint and change detection
//! are a WebAssembly module of their own (server/api/cmd/spec-wasm), as they are a helper of
//! their own on the server.

mod net;
mod ops;
mod page;
