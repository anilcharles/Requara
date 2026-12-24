//! Requara's engine: what it does with requests and OpenAPI documents, with no database and no
//! server. The server uses it, and the web app's personal workspace runs it in the browser as
//! WebAssembly, so both behave the same.
//!
//! The `net` feature adds the network client with its guard; `native` (the default) adds that, the
//! script sandbox under wasmtime and the spec-tools child process. Without them the crate builds
//! for wasm32.

pub mod clock;
pub mod core;
pub mod runner;
pub mod sandbox;
pub mod spec;
