// Runs scripts in QuickJS (qjs.wasm) for the Rust engine (server/api/rust/browser), as
// server/api/rust/engine/src/sandbox/engine.rs does on the server: a fresh instance for each run,
// a memory cap (set in the module the engine gives), a stack cap, and nothing of the page or the
// network within reach. It is a worker of worker.js, which ends it when a run takes too long.
//
// The first message is {module, limits}; it answers {ready: true}. Each one after that is
// {code}, as UTF-8, and is answered with {value} (the text it evaluates to, as UTF-8) or {error}.
/** What the module asks of its system: a clock, and nothing else to read or write. */
function system(memory) {
  const OK = 0, BADF = 8, NOENT = 44, NOSYS = 52;
  const view = () => new DataView(memory().buffer);
  const none = (countAt, sizeAt) => {
    view().setUint32(countAt, 0, true);
    view().setUint32(sizeAt, 0, true);
    return OK;
  };
  return {
    args_get: () => OK,
    args_sizes_get: none,
    environ_get: () => OK,
    environ_sizes_get: none,
    clock_time_get: (id, _precision, at) => {
      const ms = id === 0 ? Date.now() : performance.now();
      view().setBigUint64(at, BigInt(Math.round(ms * 1e6)), true);
      return OK;
    },
    fd_close: () => BADF,
    fd_fdstat_get: (fd, at) => {
      if (fd > 2) return BADF;
      new Uint8Array(memory().buffer, at, 24).fill(0);
      view().setUint8(at, 2); // a character device
      return OK;
    },
    fd_fdstat_set_flags: () => BADF,
    fd_prestat_get: () => BADF, // no folders
    fd_prestat_dir_name: () => BADF,
    fd_read: () => BADF,
    fd_readdir: () => BADF,
    fd_seek: () => BADF,
    // Output goes nowhere, but counts as written.
    fd_write: (_fd, parts, count, at) => {
      let n = 0;
      for (let i = 0; i < count; i++) n += view().getUint32(parts + i * 8 + 4, true);
      view().setUint32(at, n, true);
      return OK;
    },
    path_create_directory: () => NOENT,
    path_filestat_get: () => NOENT,
    path_filestat_set_times: () => NOENT,
    path_open: () => NOENT,
    path_remove_directory: () => NOENT,
    path_rename: () => NOENT,
    path_unlink_file: () => NOENT,
    poll_oneoff: () => NOSYS,
    proc_exit: (code) => {
      throw new Error(`the script's engine stopped (${code})`);
    },
  };
}

let engine;

self.onmessage = async ({ data }) => {
  if (data.module) {
    engine = { module: await WebAssembly.compile(data.module), limits: data.limits };
    self.postMessage({ ready: true });
  } else {
    self.postMessage(await run(data.code).catch((e) => ({ error: said(e) })));
  }
};

/** Endless recursion runs through QuickJS's stack, or the browser's, before QuickJS sees it. */
function said(e) {
  const deep = e instanceof RangeError || (e instanceof WebAssembly.RuntimeError && /out of bounds/.test(e.message));
  return deep ? "Maximum call stack size exceeded" : String(e?.message ?? e);
}

async function run(code) {
  const { memoryBytes, stackBytes, flags, fileName } = engine.limits;
  let memory;
  const { exports: q } = await WebAssembly.instantiate(engine.module, {
    env: { jsFunctionProxy: () => 0n },
    wasi_snapshot_preview1: system(() => memory),
  });
  memory = q.memory;
  const bytes = (at, length) => new Uint8Array(memory.buffer, at, length);
  const put = (text) => {
    const at = q.malloc(text.length + 1);
    if (!at) throw new Error("out of memory");
    bytes(at, text.length).set(text);
    bytes(at + text.length, 1)[0] = 0;
    return at;
  };
  /** The text of a value: QJS_ToCString gives a pointer to its address and size. */
  const text = (ctx, value) => {
    const packed = q.QJS_ToCString(ctx, value);
    if (!packed) return new Uint8Array();
    const both = new DataView(memory.buffer).getBigUint64(packed, true);
    return bytes(Number(both >> 32n), Number(both & 0xffffffffn)).slice();
  };
  const runtime = q.New_QJS(memoryBytes, stackBytes, 0, 0);
  if (!runtime) throw new Error("failed to create QJS runtime");
  const ctx = q.QJS_GetContext(runtime);
  const file = put(new TextEncoder().encode(fileName));
  const value = q.QJS_Eval(ctx, q.QJS_CreateEvalOption(put(code), 0, 0, file, flags));
  const threw = q.JS_HasException(ctx);
  if (!threw && !q.QJS_IsError(ctx, value)) return { value: text(ctx, value) };
  return { error: new TextDecoder().decode(text(ctx, threw ? q.JS_GetException(ctx) : value)) };
}
