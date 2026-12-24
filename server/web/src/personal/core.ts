// The personal workspace's engine: the server's own code compiled to
// WebAssembly (server/api/rust/browser), run in a Web Worker so the page
// stays responsive. It downloads once (about 1.3 MB) and is then cached; the
// spec checks (lint, changes) are a second download on first use (about 15 MB).
let worker: Worker | null = null;
let nextId = 1;
let started = false;
const listeners = new Set<() => void>();

/** True once the engine has loaded in this page. */
export const engineStarted = () => started;

/** Calls fn when the engine has loaded; returns the unsubscribe (for useSyncExternalStore). */
export function onEngineStarted(fn: () => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}
const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();

export class CoreError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

function start(): Worker {
  if (worker) return worker;
  worker = new Worker("/core/worker.js");
  worker.onmessage = (e: MessageEvent<{ started?: true; id?: number; ok?: unknown; err?: { status: number; message: string } }>) => {
    if (e.data.started) {
      started = true;
      listeners.forEach((fn) => fn());
      return;
    }
    const p = pending.get(e.data.id!);
    if (!p) return;
    pending.delete(e.data.id!);
    if (e.data.err) p.reject(new CoreError(e.data.err.status, e.data.err.message));
    else p.resolve(e.data.ok);
  };
  worker.onerror = (e) => {
    // Same words as the worker's load error (public/core/worker.js): a failed load stays failed until reload (#491).
    const err = new CoreError(503, `Requara's engine couldn't load in this browser (${e.message || "unknown error"}). Reload the page to try again.`);
    pending.forEach((p) => p.reject(err));
    pending.clear();
    worker = null;
  };
  return worker;
}

/** Calls an engine operation; see server/api/rust/browser/src/ops.rs for the list. */
export function core<T = unknown>(op: string, input: unknown, signal?: AbortSignal): Promise<T> {
  const w = start();
  const id = nextId++;
  return new Promise<T>((resolve, reject) => {
    if (signal?.aborted) return reject(abortError());
    pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
    // The worker can't be interrupted mid-call; dropping the pending entry
    // means its answer is ignored when it comes.
    signal?.addEventListener("abort", () => {
      if (pending.delete(id)) reject(abortError());
    }, { once: true });
    w.postMessage({ id, op, input });
  });
}

const abortError = () => new DOMException("The send was cancelled", "AbortError");

/** Starts loading the engine in the background (first use is then quick). */
export const warmCore = () => void start();

/** Personal mock servers live at this address; only Requara's own sends reach them. */
export const MOCK_BASE = "https://mock.requara.local";
