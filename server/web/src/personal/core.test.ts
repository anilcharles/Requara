import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// A stub Worker: records what the page posts and lets a test answer by hand.
class StubWorker {
  static last: StubWorker | null = null;
  posted: { id: number; op: string; input: unknown }[] = [];
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: ((e: { message: string }) => void) | null = null;
  constructor(public url: string) {
    StubWorker.last = this;
  }
  postMessage(msg: { id: number; op: string; input: unknown }) {
    this.posted.push(msg);
  }
  answer(id: number, ok: unknown) {
    this.onmessage?.({ data: { id, ok } });
  }
}

// core.ts keeps its worker and pending calls at module level, so each test
// loads a fresh copy.
async function load() {
  vi.resetModules();
  return import("./core");
}

const settle = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  StubWorker.last = null;
  vi.stubGlobal("Worker", StubWorker);
});
afterEach(() => vi.unstubAllGlobals());

describe("core", () => {
  it("resolves a normal call with the worker's answer", async () => {
    const { core } = await load();
    const p = core("ping", { a: 1 });
    const w = StubWorker.last!;
    expect(w.posted).toEqual([{ id: 1, op: "ping", input: { a: 1 } }]);
    w.answer(1, "pong");
    await expect(p).resolves.toBe("pong");
  });

  it("rejects with AbortError when aborted mid-call and drops the pending entry", async () => {
    const { core } = await load();
    const ctl = new AbortController();
    const p = core("send", {}, ctl.signal);
    ctl.abort();
    await expect(p).rejects.toMatchObject({ name: "AbortError" });
    // The entry is gone: a later call with a new id still works on its own.
    const q = core("ping", {});
    StubWorker.last!.answer(2, "ok");
    await expect(q).resolves.toBe("ok");
  });

  it("ignores a late worker answer after abort", async () => {
    const { core } = await load();
    const ctl = new AbortController();
    const p = core("send", {}, ctl.signal);
    const onResolve = vi.fn();
    const onReject = vi.fn();
    p.then(onResolve, onReject);
    ctl.abort();
    await settle();
    expect(() => StubWorker.last!.answer(1, "late")).not.toThrow();
    await settle();
    expect(onResolve).not.toHaveBeenCalled();
    expect(onReject).toHaveBeenCalledTimes(1);
    expect(onReject.mock.calls[0][0]).toMatchObject({ name: "AbortError" });
  });

  it("rejects at once without posting when the signal is already aborted", async () => {
    const { core } = await load();
    const ctl = new AbortController();
    ctl.abort();
    const p = core("send", {}, ctl.signal);
    await expect(p).rejects.toMatchObject({ name: "AbortError" });
    expect(StubWorker.last!.posted).toEqual([]);
  });
});
