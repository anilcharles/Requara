import { beforeEach, describe, expect, it, vi } from "vitest";

// The engine (Go compiled to WebAssembly, in a Web Worker) is replaced: these
// tests cover what the browser side stores and what it hands to the engine.
const { core, CoreError } = vi.hoisted(() => ({
  core: vi.fn(),
  CoreError: class CoreError extends Error {
    constructor(public status: number, message: string) {
      super(message);
    }
  },
}));
vi.mock("./core", () => ({
  core: (op: string, input: unknown, signal?: AbortSignal) => core(op, input, signal),
  CoreError,
  warmCore: () => {},
  MOCK_BASE: "https://mock.requara.local",
}));

type Backend = typeof import("./backend");
let backend: Backend;
/** Loads the backend as a newly opened page would: empty memory, the same IndexedDB. */
async function openPage() {
  vi.resetModules();
  backend = await import("./backend");
}
/** Lets fake-indexeddb finish the writes queued so far. */
const flush = () => new Promise((r) => setTimeout(r, 20));

async function call<T = any>(method: string, path: string, body?: unknown, want?: number): Promise<T> {
  const { status, data } = await backend.handle(method, path, body);
  if (want !== undefined) expect({ status, data }).toMatchObject({ status: want });
  else if (status >= 400) throw new Error(`${method} ${path} answered ${status}: ${JSON.stringify(data)}`);
  return data as T;
}

type Collection = { id: string; kind: string; name: string; folders: { name: string; requests: { id: string; name: string; method: string }[] }[] };
type Env = { id: string; name: string; isGlobal: boolean; count: number; color: string };

beforeEach(async () => {
  core.mockReset();
  await openPage();
});

describe("first use", () => {
  it("starts with Globals, a Personal environment and one example request", async () => {
    const envs = await call<{ items: Env[]; activeId: string }>("GET", "/api/environments");
    expect(envs.items.map((e) => [e.name, e.isGlobal, e.count])).toEqual([
      ["Personal", false, 1],
      ["Globals", true, 0],
    ]);
    expect(envs.activeId).toBe(envs.items[0].id);
    const cols = await call<Collection[]>("GET", "/api/collections");
    expect(cols).toHaveLength(1);
    expect(cols[0]).toMatchObject({ id: "scratch", kind: "scratch", name: "Scratch" });
    expect(cols[0].folders).toEqual([{ name: "", requests: [expect.objectContaining({ name: "Example request", method: "GET" })] }]);
  });

  it("seeds once, not again on the next page load", async () => {
    await call("GET", "/api/collections");
    await flush();
    await openPage();
    const cols = await call<Collection[]>("GET", "/api/collections");
    expect(cols[0].folders[0].requests).toHaveLength(1);
    expect((await call<{ items: Env[] }>("GET", "/api/environments")).items).toHaveLength(2);
  });

  it("answers 404 for a path it doesn't have", async () => {
    await call("GET", "/api/billing", undefined, 404);
    await call("PATCH", "/api/requests/x", {}, 404);
  });
});

describe("requests", () => {
  it("creates a request with defaults and answers 201", async () => {
    const r = await call("POST", "/api/requests", {}, 201);
    expect(r).toMatchObject({
      apiId: null, collectionId: null, kind: "http", name: "Untitled request", method: "GET", url: "", params: [], headers: [],
      bodyMode: "none", body: "", auth: { type: "inherit" }, preScript: "", postScript: "", settings: {}, formData: [], bodyFile: null, messages: [],
    });
    expect(r.id).toMatch(/^[0-9a-f-]{36}$/);
    expect(Number.isNaN(Date.parse(r.updatedAt))).toBe(false);
  });

  it("creates a request with what was given, upper-casing the method", async () => {
    const r = await call("POST", "/api/requests", {
      name: "Create user", method: "post", url: "{{base_url}}/users", folder: "Users",
      params: [{ key: "dry", value: "1", enabled: true }], headers: [{ key: "X-A", value: "b", enabled: false }],
      bodyMode: "json", body: '{"name":"Ada"}', auth: { type: "bearer", token: "t" },
    });
    expect(r).toMatchObject({
      name: "Create user", method: "POST", url: "{{base_url}}/users", folder: "Users", bodyMode: "json", body: '{"name":"Ada"}',
      params: [{ key: "dry", value: "1", enabled: true }], headers: [{ key: "X-A", value: "b", enabled: false }], auth: { type: "bearer", token: "t" },
    });
    await expect(call("GET", `/api/requests/${r.id}`)).resolves.toEqual(r);
  });

  it("refuses a request for a collection that doesn't exist", async () => {
    expect(await call("POST", "/api/requests", { collectionId: "nope" }, 400)).toEqual({ error: "Collection not found" });
  });

  it("saves edits and keeps where the request lives", async () => {
    const made = await call("POST", "/api/requests", { name: "Old", url: "https://x.test/a", folder: "Users" });
    const edited = {
      ...made, name: "New", method: "patch", url: "https://x.test/b?x=1", params: [{ key: "x", value: "1", enabled: true }],
      bodyMode: "raw", body: "hello", folder: "",
      // Not the caller's to change:
      id: "other", apiId: "api-9", collectionId: "col-9",
    };
    const saved = await call("PUT", `/api/requests/${made.id}`, edited, 200);
    expect(saved).toMatchObject({ id: made.id, apiId: null, collectionId: null, name: "New", method: "PATCH", url: "https://x.test/b?x=1", bodyMode: "raw", body: "hello", folder: "Users" });
    expect(saved.params).toEqual([{ key: "x", value: "1", enabled: true }]);
    expect(Date.parse(saved.updatedAt)).toBeGreaterThanOrEqual(Date.parse(made.updatedAt));
    await expect(call("GET", `/api/requests/${made.id}`)).resolves.toEqual(saved);
  });

  it("answers 404 when reading or saving a request that isn't there", async () => {
    expect(await call("GET", "/api/requests/nope", undefined, 404)).toEqual({ error: "Request not found" });
    await call("PUT", "/api/requests/nope", { name: "x", method: "GET" }, 404);
  });

  it("lists loose requests under Scratch, by folder, in the order they were made", async () => {
    await call("POST", "/api/requests", { name: "B", folder: "Scratch" });
    await call("POST", "/api/requests", { name: "A", folder: "Scratch" });
    await call("POST", "/api/requests", { name: "In a folder", folder: "Billing" });
    await call("POST", "/api/requests", { name: "Socket", kind: "websocket", folder: "Billing" });
    const [scratch] = await call<Collection[]>("GET", "/api/collections");
    expect(scratch.folders.map((f) => [f.name, f.requests.map((r) => `${r.method} ${r.name}`)])).toEqual([
      ["Billing", ["GET In a folder", "WS Socket"]],
      ["", ["GET Example request", "GET B", "GET A"]],
    ]);
  });

  it("deletes a request", async () => {
    const r = await call("POST", "/api/requests", { name: "Gone soon" });
    await call("DELETE", `/api/requests/${r.id}`, undefined, 204);
    await call("GET", `/api/requests/${r.id}`, undefined, 404);
    const cols = await call<Collection[]>("GET", "/api/collections");
    expect(cols.flatMap((c) => c.folders.flatMap((f) => f.requests.map((x) => x.name)))).toEqual(["Example request"]);
  });

  it("finds requests by name or URL", async () => {
    await call("POST", "/api/requests", { name: "List invoices", url: "https://x.test/invoices" });
    const hits = await call<{ kind: string; title: string }[]>("GET", "/api/search?q=INVOICE");
    expect(hits).toEqual([expect.objectContaining({ kind: "request", title: "List invoices", method: "GET" })]);
  });

  it("is still there after the page is reloaded (IndexedDB)", async () => {
    const r = await call("POST", "/api/requests", { name: "Kept", url: "https://x.test/kept" });
    await call("PUT", `/api/requests/${r.id}`, { ...r, name: "Kept and renamed" });
    const gone = await call("POST", "/api/requests", { name: "Deleted" });
    await call("DELETE", `/api/requests/${gone.id}`);
    await flush();
    await openPage();
    await expect(call("GET", `/api/requests/${r.id}`)).resolves.toMatchObject({ name: "Kept and renamed", url: "https://x.test/kept" });
    await call("GET", `/api/requests/${gone.id}`, undefined, 404);
  });
});

describe("collections", () => {
  it("creates a collection, with a name", async () => {
    expect(await call("POST", "/api/collections", { name: "  " }, 400)).toEqual({ error: "Give the collection a name" });
    const c = await call("POST", "/api/collections", { name: " Billing " }, 200);
    expect(c).toEqual({ id: expect.any(String), name: "Billing" });
  });

  it("lists collections in the order they were made, with their requests, before Scratch", async () => {
    const a = await call("POST", "/api/collections", { name: "Users" });
    const b = await call("POST", "/api/collections", { name: "Billing" });
    await call("POST", "/api/requests", { collectionId: a.id, name: "List users" });
    await call("POST", "/api/requests", { collectionId: a.id, name: "Create user", method: "POST", folder: "Admin" });
    const cols = await call<Collection[]>("GET", "/api/collections");
    expect(cols.map((c) => [c.kind, c.name])).toEqual([["collection", "Users"], ["collection", "Billing"], ["scratch", "Scratch"]]);
    expect(cols[0].id).toBe(a.id);
    expect(cols[0].folders.map((f) => [f.name, f.requests.map((r) => `${r.method} ${r.name}`)])).toEqual([
      ["", ["GET List users"]],
      ["Admin", ["POST Create user"]],
    ]);
    expect(cols[1]).toMatchObject({ id: b.id, folders: [] });
    expect(backend.collectionRequestIds(a.id)).toHaveLength(2);
  });

  it("renames a collection", async () => {
    const c = await call("POST", "/api/collections", { name: "Users" });
    await call("PATCH", `/api/collections/${c.id}`, { name: "" }, 400);
    await call("PATCH", `/api/collections/${c.id}`, { name: " People " }, 204);
    await call("PATCH", "/api/collections/nope", { name: "x" }, 404);
    expect((await call<Collection[]>("GET", "/api/collections"))[0].name).toBe("People");
  });

  it("deletes a collection with its requests, and nothing else", async () => {
    const c = await call("POST", "/api/collections", { name: "Users" });
    const inside = await call("POST", "/api/requests", { collectionId: c.id, name: "List users" });
    const loose = await call("POST", "/api/requests", { name: "Loose" });
    await call("DELETE", `/api/collections/${c.id}`, undefined, 204);
    await call("GET", `/api/requests/${inside.id}`, undefined, 404);
    await call("GET", `/api/requests/${loose.id}`, undefined, 200);
    expect((await call<Collection[]>("GET", "/api/collections")).map((x) => x.name)).toEqual(["Scratch"]);
  });

  it("reads and saves a collection's settings", async () => {
    const c = await call("POST", "/api/collections", { name: "Users", description: "People API" });
    expect(await call("GET", `/api/collections/${c.id}/settings`)).toEqual({
      id: c.id, kind: "collection", name: "Users", description: "People API", variables: [], auth: { type: "inherit" }, preScript: "", postScript: "",
    });
    const saved = await call("PUT", `/api/collections/${c.id}/settings`, {
      name: "Users v2", description: "", variables: [{ key: "host", value: "x.test", enabled: true }], auth: { type: "bearer", token: "{{t}}" }, preScript: "// pre", postScript: "// post",
    });
    expect(saved).toEqual({
      id: c.id, kind: "collection", name: "Users v2", description: "", variables: [{ key: "host", value: "x.test", enabled: true }], auth: { type: "bearer", token: "{{t}}" }, preScript: "// pre", postScript: "// post",
    });
    await expect(call("GET", `/api/collections/${c.id}/settings`)).resolves.toEqual(saved);
    await call("GET", "/api/collections/nope/settings", undefined, 404);
  });
});

describe("environments", () => {
  it("creates an environment; the name is needed and must be new", async () => {
    expect(await call("POST", "/api/environments", { name: "" }, 400)).toEqual({ error: "Give the environment a name" });
    const made = await call("POST", "/api/environments", { name: "Staging", color: "#22AA66" }, 201);
    expect(await call("POST", "/api/environments", { name: "Staging" }, 409)).toEqual({ error: "An environment with that name already exists" });
    const { items, activeId } = await call<{ items: Env[]; activeId: string }>("GET", "/api/environments");
    expect(items.map((e) => e.name)).toEqual(["Personal", "Staging", "Globals"]);
    expect(items[1]).toEqual({ id: made.id, name: "Staging", color: "#22AA66", isGlobal: false, count: 0 });
    // The one picked before stays active.
    expect(activeId).toBe(items[0].id);
  });

  it("gives a new environment the accent colour when none is picked", async () => {
    const made = await call("POST", "/api/environments", { name: "Dev" });
    const { items } = await call<{ items: Env[] }>("GET", "/api/environments");
    expect(items.find((e) => e.id === made.id)?.color).toBe("#3D8BFF");
  });

  it("follows the active environment saved in the preferences", async () => {
    const made = await call("POST", "/api/environments", { name: "Staging" });
    backend.setPrefs({ activeEnvironmentId: made.id });
    expect((await call<{ activeId: string }>("GET", "/api/environments")).activeId).toBe(made.id);
    // Globals can't be the active one.
    const globals = (await call<{ items: Env[] }>("GET", "/api/environments")).items.find((e) => e.isGlobal)!;
    backend.setPrefs({ activeEnvironmentId: globals.id });
    const again = await call<{ items: Env[]; activeId: string }>("GET", "/api/environments");
    expect(again.activeId).toBe(again.items[0].id);
  });

  it("saves an environment's variables, in order, and never gives a secret back", async () => {
    const env = await call("POST", "/api/environments", { name: "Staging" });
    const saved = await call("PUT", `/api/environments/${env.id}/variables`, [
      { key: " base_url ", value: "https://staging.x.test", kind: "default", enabled: true },
      { key: "token", value: "s3cret", kind: "secret", enabled: true },
      { key: "", value: "dropped", kind: "default", enabled: true },
      { key: "off", value: "1", kind: "weird", enabled: false },
    ]);
    expect(saved).toEqual([
      { id: expect.any(String), key: "base_url", value: "https://staging.x.test", kind: "default", enabled: true, hasValue: true },
      { id: expect.any(String), key: "token", value: "", kind: "secret", enabled: true, hasValue: true },
      { id: expect.any(String), key: "off", value: "1", kind: "default", enabled: false, hasValue: true },
    ]);
    await expect(call("GET", `/api/environments/${env.id}/variables`)).resolves.toEqual(saved);
    const { items } = await call<{ items: Env[] }>("GET", "/api/environments");
    expect(items.find((e) => e.id === env.id)?.count).toBe(3);
  });

  it("keeps a secret's value when it is saved again untouched, and replaces it otherwise", async () => {
    const env = await call("POST", "/api/environments", { name: "Staging" });
    const path = `/api/environments/${env.id}/variables`;
    await call("PUT", path, [{ key: "token", value: "s3cret", kind: "secret", enabled: true }]);
    core.mockResolvedValue({ result: { status: 200, url: "https://x.test", method: "GET" } });
    const r = await call("POST", "/api/requests", { url: "https://x.test" });
    const secretsSent = async () => {
      await call("POST", `/api/requests/${r.id}/send`, { environmentId: env.id });
      return core.mock.lastCall![1].secrets;
    };

    await call("PUT", path, [{ key: "token", value: "", kind: "secret", enabled: true, keep: true }]);
    expect(await secretsSent()).toEqual(["s3cret"]);
    await call("PUT", path, [{ key: "token", value: "new", kind: "secret", enabled: true }]);
    expect(await secretsSent()).toEqual(["new"]);
  });

  it("refuses the same variable twice and changes nothing", async () => {
    const env = await call("POST", "/api/environments", { name: "Staging" });
    const path = `/api/environments/${env.id}/variables`;
    await call("PUT", path, [{ key: "a", value: "1", kind: "default", enabled: true }]);
    expect(await call("PUT", path, [{ key: "a", value: "2", enabled: true }, { key: "a", value: "3", enabled: true }], 400)).toEqual({ error: "Variable a appears twice" });
    expect((await call<{ key: string; value: string }[]>("GET", path)).map((v) => [v.key, v.value])).toEqual([["a", "1"]]);
  });

  it("answers 404 for an environment that isn't there", async () => {
    await call("GET", "/api/environments/nope/variables", undefined, 404);
    await call("PUT", "/api/environments/nope/variables", [], 404);
  });
});

describe("sending (the engine is stubbed)", () => {
  const ok = { status: 200, statusText: "OK", url: "https://x.test/users", method: "GET", durationMs: 12, sizeBytes: 2, body: "{}", headers: [] };
  beforeEach(() => {
    core.mockResolvedValue({ result: { ...ok } });
  });
  const sent = () => core.mock.lastCall![1] as { spec: Record<string, any>; vars: Record<string, string>; secrets: string[] };

  it("sends the saved request with the active environment's variables", async () => {
    const r = await call("POST", "/api/requests", { name: "List users", url: "{{base_url}}/users", params: [{ key: "limit", value: "20", enabled: true }] });
    const out = await call("POST", `/api/requests/${r.id}/send`, {}, 200);
    expect(core).toHaveBeenCalledTimes(1);
    expect(core.mock.lastCall![0]).toBe("send");
    expect(sent().spec).toMatchObject({
      method: "GET", url: "{{base_url}}/users", params: [{ key: "limit", value: "20", enabled: true }], headers: [], bodyMode: "none", body: "",
      auth: { type: "none" }, info: { requestName: "List users", requestId: r.id },
    });
    expect(sent().vars).toEqual({ base_url: "https://api.github.com" });
    expect(out).toMatchObject({ result: ok, environment: "Personal", historyId: expect.any(String) });
  });

  it("sends the unsaved draft instead of what is stored, without saving it", async () => {
    const r = await call("POST", "/api/requests", { name: "List users", url: "https://x.test/users" });
    const draft = { ...r, method: "POST", url: "https://x.test/users?draft=1", bodyMode: "json", body: '{"a":1}', id: "spoofed" };
    await call("POST", `/api/requests/${r.id}/send`, { draft });
    expect(sent().spec).toMatchObject({ method: "POST", url: "https://x.test/users?draft=1", bodyMode: "json", body: '{"a":1}', info: { requestId: r.id } });
    await expect(call("GET", `/api/requests/${r.id}`)).resolves.toMatchObject({ method: "GET", url: "https://x.test/users" });
  });

  it("inherits auth: the collection's, else Bearer {{secret_key}} when the environment has it", async () => {
    const col = await call("POST", "/api/collections", { name: "Users" });
    await call("PUT", `/api/collections/${col.id}/settings`, { auth: { type: "basic", username: "ada", password: "pw" }, variables: [{ key: "base_url", value: "https://col.test", enabled: true }, { key: "only_col", value: "c", enabled: true }] });
    const inCol = await call("POST", "/api/requests", { collectionId: col.id, url: "{{base_url}}" });
    await call("POST", `/api/requests/${inCol.id}/send`, {});
    expect(sent().spec.auth).toEqual({ type: "basic", username: "ada", password: "pw" });
    // The environment's own value wins over the collection's.
    expect(sent().vars).toEqual({ base_url: "https://api.github.com", only_col: "c" });

    const loose = await call("POST", "/api/requests", { url: "https://x.test" });
    const envs = await call<{ activeId: string }>("GET", "/api/environments");
    await call("PUT", `/api/environments/${envs.activeId}/variables`, [{ key: "secret_key", value: "sk_1", kind: "secret", enabled: true }]);
    await call("POST", `/api/requests/${loose.id}/send`, {});
    expect(sent().spec.auth).toEqual({ type: "bearer", token: "{{secret_key}}" });
    expect(sent().secrets).toEqual(["sk_1"]);
  });

  it("records the send in the history, newest first", async () => {
    const r = await call("POST", "/api/requests", { url: "https://x.test/users" });
    const first = await call("POST", `/api/requests/${r.id}/send`, {});
    core.mockResolvedValue({ result: { ...ok, status: 500, statusText: "Internal Server Error" } });
    await new Promise((res) => setTimeout(res, 5));
    await call("POST", `/api/requests/${r.id}/send`, {});
    const hist = await call<{ id: string; status: number; requestId: string; envName: string }[]>("GET", "/api/history");
    expect(hist.map((h) => h.status)).toEqual([500, 200]);
    expect(hist[1]).toMatchObject({ id: first.historyId, requestId: r.id, envName: "Personal", method: "GET", url: "https://x.test/users" });
    expect((await call<unknown[]>("GET", "/api/history?status=5xx")).length).toBe(1);
    expect(await call("GET", `/api/history/${first.historyId}`)).toMatchObject({ requestId: r.id, result: ok });
    await call("DELETE", "/api/history", undefined, 204);
    expect(await call("GET", "/api/history")).toEqual([]);
  });

  it("stops a send when its signal is aborted: no result, no history entry", async () => {
    // The engine answers late, as a slow endpoint would, unless the send is cancelled.
    core.mockImplementation((_op: string, _input: unknown, signal?: AbortSignal) =>
      new Promise((resolve, reject) => {
        const t = setTimeout(() => resolve({ result: { ...ok } }), 200);
        signal?.addEventListener("abort", () => { clearTimeout(t); reject(new DOMException("cancelled", "AbortError")); });
      }),
    );
    const r = await call("POST", "/api/requests", { url: "https://x.test/slow" });
    const ctl = new AbortController();
    const sending = backend.handle("POST", `/api/requests/${r.id}/send`, {}, ctl.signal);
    setTimeout(() => ctl.abort(), 20);
    await expect(sending).rejects.toMatchObject({ name: "AbortError" });
    await new Promise((res) => setTimeout(res, 250));
    expect(await call("GET", "/api/history")).toEqual([]);
  });

  it("stores variables a script set in the environment that was used", async () => {
    core.mockResolvedValue({ result: { ...ok }, envChanges: { next_cursor: "abc", base_url: "https://changed.test" } });
    const r = await call("POST", "/api/requests", { url: "https://x.test/users" });
    await call("POST", `/api/requests/${r.id}/send`, {});
    const { activeId } = await call<{ activeId: string }>("GET", "/api/environments");
    const vars = await call<{ key: string; value: string; kind: string }[]>("GET", `/api/environments/${activeId}/variables`);
    expect(vars.map((v) => [v.key, v.value, v.kind])).toEqual([
      ["base_url", "https://changed.test", "default"],
      ["next_cursor", "abc", "script"],
    ]);
  });

  it("keeps the real cookie value in the jar and answers only the masked one", async () => {
    const cookie = { domain: "x.test", path: "/", name: "session", secure: true, httpOnly: true };
    core.mockResolvedValue({
      result: { ...ok, cookies: [{ ...cookie, value: "••••••••" }] },
      jarCookies: [{ ...cookie, value: "sk_real" }],
    });
    const r = await call("POST", "/api/requests", { url: "https://x.test/users" });
    const out = await call("POST", `/api/requests/${r.id}/send`, {});
    expect(out.result.cookies).toEqual([{ ...cookie, value: "••••••••" }]);
    expect(JSON.stringify(out)).not.toContain("sk_real");
    expect(await call("GET", "/api/cookies")).toEqual([{ ...cookie, value: "sk_real" }]);
    // The next send hands the engine the real value from the jar.
    await call("POST", `/api/requests/${r.id}/send`, {});
    expect(sent().spec.cookies).toEqual([{ id: "x.test|/|session", ...cookie, value: "sk_real" }]);
  });

  it("explains CORS when the browser couldn't reach the API", async () => {
    core.mockResolvedValue({ result: { status: 0, url: "https://x.test/users", method: "GET", error: "Failed to fetch." } });
    const r = await call("POST", "/api/requests", { url: "https://x.test/users" });
    const out = await call("POST", `/api/requests/${r.id}/send`, {});
    expect(out.result.error).toMatch(/^Failed to fetch\. My workspace sends from this browser/);
  });

  it("answers 404 for a request that isn't there, without calling the engine", async () => {
    await call("POST", "/api/requests/nope/send", {}, 404);
    expect(core).not.toHaveBeenCalled();
  });

  it("passes the engine's own error and status on", async () => {
    core.mockRejectedValue(new CoreError(422, "The URL isn't valid"));
    const r = await call("POST", "/api/requests", { url: "::" });
    expect(await call("POST", `/api/requests/${r.id}/send`, {}, 422)).toEqual({ error: "The URL isn't valid" });
  });
});

describe("preferences", () => {
  it("merges what is set and keeps it across a reload", async () => {
    const before = await backend.loadPrefs();
    expect(before.activeEnvironmentId).toBeTruthy();
    expect(backend.setPrefs({ theme: "light" })).toEqual({ ...before, theme: "light" });
    await flush();
    await openPage();
    expect(await backend.loadPrefs()).toEqual({ ...before, theme: "light" });
  });
});

describe("when IndexedDB is not available (private browsing)", () => {
  it("works from memory for the rest of the visit", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("indexedDB", { open: () => { throw new Error("denied"); } });
    await openPage();
    const r = await call("POST", "/api/requests", { name: "In memory" });
    await expect(call("GET", `/api/requests/${r.id}`)).resolves.toMatchObject({ name: "In memory" });
    expect(console.warn).toHaveBeenCalled();
  });
});

describe("environment variables, PATCH", () => {
  type Var = { key: string; value: string; kind: string; enabled: boolean; hasValue: boolean };
  async function env() {
    const { id } = await call<{ id: string }>("POST", "/api/environments", { name: "Patch" });
    await call("PUT", `/api/environments/${id}/variables`, [
      { key: "a", value: "1", kind: "default", enabled: true },
      { key: "b", value: "2", kind: "default", enabled: false },
      { key: "s", value: "hidden", kind: "secret", enabled: true },
    ]);
    return id;
  }
  const list = (id: string) => call<Var[]>("GET", `/api/environments/${id}/variables`);
  const short = (vs: Var[]) => vs.map((v) => [v.key, v.value, v.kind, v.enabled]);

  it("changes only what it names, in place; new keys go last and start enabled", async () => {
    const id = await env();
    await call("PATCH", `/api/environments/${id}/variables`, { set: { b: "two", c: "3" }, script: { a: "x" } });
    expect(short(await list(id))).toEqual([["a", "x", "script", true], ["b", "two", "default", false], ["s", "", "secret", true], ["c", "3", "default", true]]);
  });

  it("keeps a stored secret on an empty value and refuses an empty new secret", async () => {
    const id = await env();
    await call("PATCH", `/api/environments/${id}/variables`, { secrets: { s: "" } });
    expect((await list(id)).find((v) => v.key === "s")).toMatchObject({ hasValue: true });
    await call("PATCH", `/api/environments/${id}/variables`, { secrets: { a: "" } }, 400);
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "1" }, secrets: { a: "x" } }, 400);
  });

  it("removes, renames (swaps too), and sets enabled, in that order", async () => {
    const id = await env();
    await call("PATCH", `/api/environments/${id}/variables`, { remove: ["s"], rename: { a: "b", b: "a" }, set: { a: "new" }, enabled: { a: true, gone: false } });
    expect(short(await list(id))).toEqual([["b", "1", "default", true], ["a", "new", "default", true]]);
  });

  it("answers 409 to a rename onto a name that stays, and changes nothing", async () => {
    const id = await env();
    const before = await list(id);
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "changed" }, rename: { b: "a" } }, 409);
    expect(await list(id)).toEqual(before);
    await call("PATCH", `/api/environments/${id}/variables`, { rename: { a: "c", b: "c" } }, 409);
    await call("PATCH", `/api/environments/${id}/variables`, { rename: { missing: "z" } });
    expect(await list(id)).toEqual(before);
  });
});
