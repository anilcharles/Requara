//! Runs one piece of JavaScript in QuickJS under wasmtime: the same qjs.wasm the
//! Go server embeds, with the same memory cap, stack cap and 2 s limit. Each
//! run gets a fresh instance, as the Go sandbox gets a fresh runtime. The
//! calls into the module follow fastschema/qjs (eval.go, options.go,
//! handle.go, value.go), which is what the Go sandbox uses.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail};
use wasmtime::StoreLimits;
use wasmtime::{Config, Engine, Instance, Linker, Memory, Module, Store, Val, ValType};
use wasmtime_wasi::{FsPerms, WasiCtxBuilder, p1::WasiP1Ctx};

/// What a run's store holds: the WASI context and the second memory guard (the
/// wasmtime store limit, besides the memory maximum set on the module).
pub struct Host {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

use super::wasmlimit::{MEMORY_LIMIT, WASM_PAGES, set_memory_max};

/// qjs.wasm, as the Go server embeds it.
const QJS_WASM: &[u8] = include_bytes!("../../../internal/sandbox/qjs.wasm");

/// The stack cap passed to New_QJS (512 KB, as sandbox.go's stackLimit).
const STACK_LIMIT: i32 = 512 << 10;

/// The wall-clock limit of one run (sandbox.go's timeLimit).
pub const TIME_LIMIT: Duration = Duration::from_secs(2);

/// JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_STRICT: fastschema/qjs's default flags.
const EVAL_FLAGS: i32 = 1 << 3;

/// The file name the script is evaluated under (sandbox.go's eval).
const FILE_NAME: &str = "script.js";

/// How one evaluation ended when it did not return a value.
#[derive(Debug, PartialEq)]
pub enum EvalError {
    /// The 2 s limit ended the run.
    TimedOut,
    /// The script threw, or the engine failed; the text is what Go reports.
    Failed(String),
    /// The sandbox could not start (no engine, no empty root). Go returns this
    /// as an error of the run, not as the script's own error.
    Start(String),
}

/// qjs.wasm compiled once, as bytes wasmtime can load into any engine with the same config.
struct Compiled {
    precompiled: Vec<u8>,
}

fn config() -> Config {
    let mut cfg = Config::new();
    cfg.epoch_interruption(true);
    cfg
}

static COMPILED: OnceLock<std::result::Result<Compiled, String>> = OnceLock::new();
static EMPTY_ROOT: OnceLock<std::result::Result<tempfile::TempDir, String>> = OnceLock::new();

fn compiled() -> std::result::Result<&'static Compiled, String> {
    COMPILED
        .get_or_init(|| {
            let bytes = set_memory_max(QJS_WASM, WASM_PAGES).map_err(str::to_string)?;
            let engine = Engine::new(&config()).map_err(|e| format!("start sandbox: {e:#}"))?;
            let module =
                Module::new(&engine, &bytes).map_err(|e| format!("start sandbox: {e:#}"))?;
            let precompiled = module
                .serialize()
                .map_err(|e| format!("start sandbox: {e:#}"))?;
            Ok(Compiled { precompiled })
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// An empty directory nobody can write to, mounted as the script's "/" (sandbox.go's emptyRoot).
/// A fresh, uniquely named directory (as Go's MkdirTemp makes one), so a
/// symlink or directory planted at a predictable path is never used.
pub(crate) fn empty_root() -> std::result::Result<PathBuf, String> {
    EMPTY_ROOT
        .get_or_init(|| {
            let dir = tempfile::Builder::new()
                .prefix("requara-sandbox-")
                .tempdir()
                .map_err(|e| e.to_string())?;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500))
                .map_err(|e| e.to_string())?;
            Ok(dir)
        })
        .as_ref()
        .map(|d| d.path().to_path_buf())
        .map_err(Clone::clone)
}

/// Compiles the module once, outside any script's time limit (sandbox.go's warm).
pub fn warm() {
    let _ = compiled();
}

/// Evaluates code in a fresh QuickJS runtime and returns the string it evaluates to.
pub fn eval(code: &str) -> std::result::Result<String, EvalError> {
    let c = compiled().map_err(EvalError::Start)?;
    let root = empty_root().map_err(|e| EvalError::Start(format!("start sandbox: {e}")))?;
    let mut wasi = WasiCtxBuilder::new();
    wasi.preopened_dir(&root, "/", FsPerms::ReadOnly)
        .map_err(|e| EvalError::Start(format!("start sandbox: {e:#}")))?;
    // Each run has its own engine, so the epoch its timer ticks belongs to this
    // run alone: a shared engine would let one run's limit stop another run.
    let engine =
        Engine::new(&config()).map_err(|e| EvalError::Start(format!("start sandbox: {e:#}")))?;
    // SAFETY: the bytes were produced by wasmtime's serialize from this same
    // module and config, in this process.
    let module = unsafe { Module::deserialize(&engine, &c.precompiled) }
        .map_err(|e| EvalError::Start(format!("start sandbox: {e:#}")))?;
    let limits = wasmtime::StoreLimitsBuilder::new()
        .memory_size(WASM_PAGES as usize * (64 << 10))
        .build();
    let mut store = Store::new(
        &engine,
        Host {
            wasi: wasi.build_p1(),
            limits,
        },
    );
    store.limiter(|h| &mut h.limits);
    store.set_epoch_deadline(1);

    // The timer ticks the engine once the limit passes; a run that ends first
    // drops the sender and the timer stops.
    let timed_out = Arc::new(AtomicBool::new(false));
    let (done, timer) = mpsc::channel::<()>();
    {
        let flag = timed_out.clone();
        let engine = engine.clone();
        thread::spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = timer.recv_timeout(TIME_LIMIT) {
                flag.store(true, Ordering::SeqCst);
                engine.increment_epoch();
            }
        });
    }
    let result = run_in(&mut store, &engine, &module, code);
    drop(done);
    match result {
        Ok(s) => Ok(s),
        Err(_) if timed_out.load(Ordering::SeqCst) => Err(EvalError::TimedOut),
        Err(e) => Err(EvalError::Failed(format!("{e:#}"))),
    }
}

/// The raw 64-bit value of a call's first result: pointers are i32, JS values i64.
fn raw(v: &Val) -> Result<u64> {
    Ok(match v {
        Val::I32(x) => *x as u32 as u64,
        Val::I64(x) => *x as u64,
        other => bail!("unexpected wasm result {other:?}"),
    })
}

struct Qjs<'a> {
    store: &'a mut Store<Host>,
    instance: Instance,
    memory: Memory,
}

impl Qjs<'_> {
    fn call(&mut self, name: &str, args: &[Val]) -> Result<u64> {
        let func = self
            .instance
            .get_func(&mut *self.store, name)
            .with_context(|| format!("WASM function {name} not found"))?;
        let ty = func.ty(&*self.store);
        let mut results: Vec<Val> = ty.results().map(|t| zero(&t)).collect::<Result<_>>()?;
        func.call(&mut *self.store, args, &mut results)
            .map_err(|e| anyhow!("failed to call {name}: {e:?}"))?;
        match results.first() {
            Some(v) => raw(v),
            None => Ok(0),
        }
    }

    fn bytes(&self, addr: u64, len: u64) -> Result<Vec<u8>> {
        let data = self.memory.data(&*self.store);
        let start = addr as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| anyhow!("memory read past the end"))?;
        data.get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| anyhow!("memory read past the end"))
    }

    /// A C string (malloc'd, NUL-terminated) for text, as fastschema/qjs writes it.
    fn new_string(&mut self, text: &str) -> Result<u64> {
        let ptr = self.call("malloc", &[Val::I32((text.len() + 1) as i32)])?;
        if ptr == 0 {
            bail!("out of memory");
        }
        self.memory
            .write(&mut *self.store, ptr as usize, text.as_bytes())?;
        self.memory
            .write(&mut *self.store, ptr as usize + text.len(), &[0])?;
        Ok(ptr)
    }

    /// The text of a JS value: QJS_ToCString returns a packed (address, size)
    /// pointer, as value.go's String reads it.
    fn read_text(&mut self, ctx: u64, val: u64) -> Result<String> {
        let packed_ptr = self.call(
            "QJS_ToCString",
            &[Val::I32(ctx as i32), Val::I64(val as i64)],
        )?;
        if packed_ptr == 0 {
            return Ok(String::new());
        }
        let packed = self.bytes(packed_ptr, 8)?;
        let packed = u64::from_le_bytes(packed.try_into().expect("8 bytes"));
        let (addr, size) = (packed >> 32, packed & 0xffff_ffff);
        Ok(String::from_utf8_lossy(&self.bytes(addr, size)?).into_owned())
    }
}

/// The zero value of a wasm type, for the results a call writes.
fn zero(t: &ValType) -> Result<Val> {
    Ok(match t {
        ValType::I32 => Val::I32(0),
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(0),
        ValType::F64 => Val::F64(0),
        other => bail!("unsupported wasm result type {other}"),
    })
}

fn run_in(store: &mut Store<Host>, engine: &Engine, module: &Module, code: &str) -> Result<String> {
    let mut linker: Linker<Host> = Linker::new(engine);
    wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |h| &mut h.wasi)?;
    // The module's host import (fastschema/qjs's function proxy) is never
    // called by the sandbox, so it gets a stub that returns zeros.
    for import in module.imports() {
        if let ("env", wasmtime::ExternType::Func(ft)) = (import.module(), import.ty()) {
            let results: Vec<ValType> = ft.results().collect();
            linker.func_new(
                import.module(),
                import.name(),
                ft.clone(),
                move |_, _, out| {
                    for (slot, t) in out.iter_mut().zip(&results) {
                        *slot = zero(t).map_err(|e| wasmtime::Error::msg(format!("{e:#}")))?;
                    }
                    Ok(())
                },
            )?;
        }
    }
    let instance = linker.instantiate(&mut *store, module)?;
    let memory = instance
        .get_memory(&mut *store, "memory")
        .ok_or_else(|| anyhow!("qjs.wasm has no memory export"))?;
    let mut q = Qjs {
        store,
        instance,
        memory,
    };

    let qjs = q.call(
        "New_QJS",
        &[
            Val::I32(MEMORY_LIMIT as i32),
            Val::I32(STACK_LIMIT),
            Val::I32(0),
            Val::I32(0),
        ],
    )?;
    if qjs == 0 {
        bail!("failed to create QJS runtime");
    }
    let ctx = q.call("QJS_GetContext", &[Val::I32(qjs as i32)])?;

    let file = q.new_string(FILE_NAME)?;
    let code_ptr = q.new_string(code)?;
    let opts = q.call(
        "QJS_CreateEvalOption",
        &[
            Val::I32(code_ptr as i32),
            Val::I32(0),
            Val::I32(0),
            Val::I32(file as i32),
            Val::I32(EVAL_FLAGS),
        ],
    )?;
    let value = q.call("QJS_Eval", &[Val::I32(ctx as i32), Val::I32(opts as i32)])?;

    let has_exception = q.call("JS_HasException", &[Val::I32(ctx as i32)])? as u32 != 0;
    let is_error = q.call(
        "QJS_IsError",
        &[Val::I32(ctx as i32), Val::I64(value as i64)],
    )? as u32
        != 0;
    if has_exception || is_error {
        // A thrown exception is taken from the context; an Error value returned
        // without one is the value itself (Go reports "Error: x" for it).
        let thrown = if has_exception {
            q.call("JS_GetException", &[Val::I32(ctx as i32)])?
        } else {
            value
        };
        bail!("{}", q.read_text(ctx, thrown)?);
    }
    q.read_text(ctx, value)
}
