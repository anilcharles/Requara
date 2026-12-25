// Runs Requara's engine off the main thread for the personal workspace: OpenAPI import, design
// edits, docs, mock responses and sending requests with scripts. The engine is Rust compiled to
// WebAssembly (server/api/rust/browser, whose page.rs has the other side of this file). It asks
// this worker for what only a browser can do: a fetch, a script run, a pause.
//
// Lint and change detection need a second, larger module in Go (server/spec-tools/wasm). It is
// loaded when one of them is first asked for.
const RELOAD = "Reload the page to try again.";
const utf8 = new TextEncoder();
const text = new TextDecoder();
const none = new Uint8Array();
const failure = (status, message) => ({ status, message });

// ----- the Rust engine -----

const compiled = WebAssembly.compileStreaming(fetch("requara-core.wasm"));
let running; // the engine's instance, as a promise
let nextCall = 1;

/** Starts the engine; one that stopped is replaced by a new one. */
function engine() {
  running ??= (async () => {
    const calls = new Map(); // the operations in progress
    let stopped = "";
    const bytes = (at, length) => new Uint8Array(e.memory.buffer, at, length);
    /** Copies data into the engine; it owns the copy. */
    const give = (data) => {
      const at = e.buffer(data.length);
      bytes(at, data.length).set(data);
      return [at, data.length];
    };
    /** Copies and releases what a function of the engine returns: an address and a length. */
    const receive = (packed) => {
      const at = Number(packed >> 32n), length = Number(packed & 0xffffffffn);
      const data = bytes(at, length).slice();
      e.release(at, length);
      return data;
    };
    /** Runs a function of the engine. When it breaks (a bug, or a document nested too deeply), its
     * memory can't be trusted any more: every operation in progress fails, and the next one gets
     * a new engine. */
    const enter = (fn) => {
      if (stopped) return;
      try {
        fn();
      } catch (err) {
        stopped = stopped || String(err?.message ?? err);
        running = undefined;
        calls.forEach((c) => c.reject(failure(500, `Requara's engine stopped: ${stopped}`)));
        calls.clear();
      }
    };
    const { exports: e } = await WebAssembly.instantiate(await compiled, {
      requara: {
        date_now: () => Date.now(),
        performance_now: () => performance.now(),
        random: (at, length) => {
          // getRandomValues gives at most 64 KB at a time.
          for (let i = 0; i < length; i += 65536) crypto.getRandomValues(bytes(at + i, Math.min(65536, length - i)));
        },
        settle: (id, ok, at, length) => {
          const out = JSON.parse(text.decode(bytes(at, length)));
          if (ok) calls.get(id)?.resolve(out);
          else calls.get(id)?.reject(out);
          calls.delete(id);
        },
        ask: (ticket, at, length, bodyAt, bodyLength) => {
          const what = JSON.parse(text.decode(bytes(at, length)));
          const body = bytes(bodyAt, bodyLength).slice();
          answers[what.kind](what, body)
            .catch((err) => [{ error: words(err) }])
            .then(([reply, data = none]) => enter(() => e.answer(ticket, ...give(utf8.encode(JSON.stringify(reply))), ...give(data))));
        },
        panicked: (at, length) => {
          stopped = text.decode(bytes(at, length));
          console.error(stopped);
        },
      },
    });
    scripts.engine ??= receive(e.script_engine());
    scripts.limits ??= JSON.parse(text.decode(receive(e.script_limits())));
    return {
      call: (op, input) =>
        new Promise((resolve, reject) => {
          const id = nextCall++;
          calls.set(id, { resolve, reject });
          enter(() => e.call(id, ...give(utf8.encode(op)), ...give(utf8.encode(JSON.stringify(input)))));
        }),
    };
  })();
  return running;
}

/** An error in the browser's words, with its cause. */
const words = (err) => String(err) + (err?.cause === undefined ? "" : `: ${err.cause}`);

// ----- what the engine asks for -----

const fetches = new Map(); // answers whose body is still being read
let nextFetch = 1;

/** Ends a fetch: its timer, and with stop the request itself. */
function end(id, stop) {
  const f = fetches.get(id);
  if (!f) return;
  clearTimeout(f.timer);
  fetches.delete(id);
  if (stop) f.control.abort();
}

const answers = {
  /** Sends a request and gives the head of its answer; "read" gives the body. */
  async fetch({ method, url, headers, limitMs }, body) {
    const id = nextFetch++;
    const f = { control: new AbortController(), late: false };
    f.timer = setTimeout(() => {
      f.late = true;
      f.control.abort();
    }, limitMs);
    fetches.set(id, f);
    try {
      const res = await fetch(url, {
        method, headers, body: body.length ? body : undefined, credentials: "same-origin", signal: f.control.signal,
      });
      f.reader = res.body?.getReader();
      return [{ fetch: id, status: res.status, headers: [...res.headers], url: res.redirected ? res.url : "" }];
    } catch (err) {
      end(id);
      return [f.late ? { late: true } : { error: words(err) }];
    }
  },

  /** The next piece of a body. */
  async read({ fetch: id }) {
    const f = fetches.get(id);
    if (!f?.reader) {
      end(id);
      return [{ done: true }];
    }
    try {
      const { done, value } = await f.reader.read();
      if (done) end(id);
      return [{ done }, value];
    } catch (err) {
      end(id);
      return [f.late ? { late: true } : { error: err?.message ?? String(err) }];
    }
  },

  async close({ fetch: id }) {
    end(id, true);
    return [{}];
  },

  async wait({ ms }) {
    await new Promise((go) => setTimeout(go, ms));
    return [{}];
  },

  /** Runs a script in a sandbox worker, which is ended when the time is up. */
  async script({ limitMs }, code) {
    const box = scripts.idle.pop() ?? (await sandbox());
    let timer;
    const done = await Promise.race([
      box.ask({ code }),
      new Promise((late) => (timer = setTimeout(late, limitMs, { timedOut: true }))),
    ]);
    clearTimeout(timer);
    if (done.timedOut) box.worker.terminate();
    else scripts.idle.push(box);
    const { value, ...rest } = done;
    return [rest, value];
  },
};

const scripts = { engine: undefined, limits: undefined, idle: [] };

/** A new sandbox worker, ready for a script. */
async function sandbox() {
  const worker = new Worker("sandbox.js");
  const ask = (message) =>
    new Promise((resolve, reject) => {
      worker.onmessage = (e) => resolve(e.data);
      worker.onerror = (e) => reject(new Error(e.message || "the script sandbox couldn't start"));
      worker.postMessage(message);
    });
  await ask({ module: scripts.engine, limits: scripts.limits });
  return { worker, ask };
}

// ----- lint and change detection -----

let checks;

function startChecks() {
  checks ??= new Promise((resolve, reject) => {
    importScripts("wasm_exec.js");
    self.addEventListener("requara-checks-ready", () => resolve(self.requaraChecks), { once: true });
    const go = new Go();
    WebAssembly.instantiateStreaming(fetch("requara-checks.wasm"), go.importObject)
      .then(({ instance }) => go.run(instance))
      .catch(reject);
  });
  return checks;
}

/** Runs a check: "lint" on a document, "diff" on {published, draft}. */
const check = async (name, input) => JSON.parse(await (await start(startChecks())).run(name, JSON.stringify(input)));

/** The operations that need the checks; the engine does the rest. */
const withChecks = {
  lint: ({ doc }) => check("lint", doc),
  changes: async ({ published, draft, ...versions }) =>
    (await start(engine())).call("changes", { ...versions, published, draft, changes: published ? ((await check("diff", { published, draft })) ?? []) : null }),
  // What an update from an API's OpenAPI file would change, listed as for publishing.
  sourceCheck: async (input) => {
    const e = await start(engine());
    const plan = await e.call("sourcePlan", input);
    const ends = { draft: input.draft, merged: plan.merged };
    const changes = plan.upToDate ? [] : await e.call("sourceListed", { ...ends, changes: (await check("diff", { published: ends.draft, draft: ends.merged })) ?? [] });
    return { ...plan, changes };
  },
};

// ----- the page -----

const start = (loading) =>
  loading.catch((err) => {
    throw failure(503, `Requara's engine couldn't load in this browser (${err?.message || String(err)}). ${RELOAD}`);
  });

// Tell the page when the engine is up, so a send that waits for it can say so (#491).
engine().then(() => self.postMessage({ started: true }), () => {});

self.onmessage = async ({ data: { id, op, input } }) => {
  try {
    const ok = await (withChecks[op]?.(input) ?? start(engine()).then((e) => e.call(op, input)));
    self.postMessage({ id, ok });
  } catch (err) {
    self.postMessage({ id, err: failure(err?.status ?? 500, err?.message ?? String(err)) });
  }
};
