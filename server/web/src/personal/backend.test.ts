import { beforeEach, describe, expect, it, vi } from "vitest";

// The engine (WebAssembly, in a Web Worker) is replaced: these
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

describe("an API's requests", () => {
  it("follow their endpoints' names and keys, and keep a name someone gave them", async () => {
    let names: unknown[] = [];
    core.mockImplementation(async (op: string, input: any) => {
      if (op === "blank") return { description: "", version: "1.0.0", doc: { v: 1 } };
      if (op === "requestsFor") return ["GET /pets", "POST /pets"].filter((k) => !input.existing.includes(k)).map((k) => ({ folder: "", name: k === "GET /pets" ? "List pets" : "Add a pet", method: k.split(" ")[0], url: "{{base_url}}/pets", params: [], headers: [], body: "", operationKey: k }));
      if (op === "updateOperation") return { doc: { v: 2 }, key: input.edit.newKey ?? input.edit.key };
      if (op === "renamed") return names;
      throw new Error(`unexpected ${op}`);
    });
    const { id } = await call<{ id: string }>("POST", "/api/apis", { name: "Pets" });
    const requests = async () => (await call<Collection[]>("GET", "/api/collections")).find((c) => c.id === id)!.folders.flatMap((f) => f.requests).map((r) => `${r.method} ${r.name}`);
    expect((await requests()).sort()).toEqual(["GET List pets", "POST Add a pet"]);

    names = [{ key: "PUT /pets", from: "Add a pet", to: "Put a pet" }, { key: "GET /pets", from: "Another name", to: "All pets" }];
    await call("PUT", `/api/apis/${id}/operation`, { key: "POST /pets", newKey: "PUT /pets" });
    expect((await requests()).sort()).toEqual(["GET List pets", "PUT Put a pet"]);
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
    const told = vi.fn();
    backend.onWorkspaceNotKept(told);
    const r = await call("POST", "/api/requests", { name: "In memory" });
    expect(told).toHaveBeenCalledTimes(1);
    expect(backend.workspaceKept()).toBe(false); // the sidebar says so for the rest of the visit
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

describe("two open tabs", () => {
  /** The second tab; `backend` stays the first. */
  async function secondTab() {
    const first = backend;
    await openPage();
    const second = backend;
    backend = first;
    await second.loadPrefs();
    return second;
  }
  const settled = () => new Promise((r) => setTimeout(r, 60));

  it("opened together for the first time, they set up one workspace", async () => {
    const first = backend;
    await openPage();
    await Promise.all([first.loadPrefs(), backend.loadPrefs()]);
    for (const tab of [first, backend]) {
      const { data } = (await tab.handle("GET", "/api/environments", undefined)) as { data: { items: Env[]; activeId: string } };
      expect(data.items.map((e) => e.name)).toEqual(["Personal", "Globals"]);
      expect(data.activeId).toBe((await tab.loadPrefs()).activeEnvironmentId);
    }
    await openPage();
    expect((await call<{ items: Env[] }>("GET", "/api/environments")).items).toHaveLength(2);
  });

  it("a variable saved in one tab survives a save in the other, with no duplicates", async () => {
    const { id } = await call("POST", "/api/environments", { name: "Shared" });
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "1" } });
    const second = await secondTab();
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "2", b: "new" } });
    await settled();
    await second.handle("PATCH", `/api/environments/${id}/variables`, { set: { c: "3" } });
    await settled();
    await openPage();
    const vars = await call<{ key: string; value: string }[]>("GET", `/api/environments/${id}/variables`);
    expect(vars.map((v) => [v.key, v.value])).toEqual([["a", "2"], ["b", "new"], ["c", "3"]]);
  });

  it("what one tab creates and deletes, the other sees", async () => {
    const second = await secondTab();
    const r = await call("POST", "/api/requests", { name: "From tab 1" });
    await settled();
    await expect(second.handle("GET", `/api/requests/${r.id}`, undefined)).resolves.toMatchObject({ status: 200, data: { name: "From tab 1" } });
    await call("DELETE", `/api/requests/${r.id}`);
    await settled();
    await expect(second.handle("GET", `/api/requests/${r.id}`, undefined)).resolves.toMatchObject({ status: 404 });
  });

  it("both saving the same request at once end up with what is stored", async () => {
    const r = await call("POST", "/api/requests", { name: "Start" });
    const second = await secondTab();
    for (let i = 0; i < 10; i++) {
      await Promise.all([call("PUT", `/api/requests/${r.id}`, { ...r, name: `one ${i}` }), second.handle("PUT", `/api/requests/${r.id}`, { ...r, name: `two ${i}` })]);
    }
    await settled();
    const names = [];
    for (const tab of [backend, second]) names.push(((await tab.handle("GET", `/api/requests/${r.id}`, undefined)).data as { name: string }).name);
    await openPage();
    const { name } = await call("GET", `/api/requests/${r.id}`);
    expect(names).toEqual([name, name]);
  });

  it("doesn't block a newer version's database upgrade", async () => {
    await call("GET", "/api/environments");
    await new Promise<void>((resolve, reject) => {
      const req = indexedDB.open("requara-personal", 3);
      req.onsuccess = () => (req.result.close(), resolve());
      req.onerror = () => reject(req.error);
      setTimeout(() => reject(new Error("still blocked")), 500);
    });
    // This page can no longer save, and says so instead of losing the change.
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect(await call("POST", "/api/collections", { name: "Late" }, 507)).toMatchObject({ error: expect.stringContaining("Reload the page") });
  });
});

describe("when the browser's storage is full", () => {
  /** Puts larger than `limit` characters fail as they do over quota. */
  function fillStorage(limit = 0) {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const put = IDBObjectStore.prototype.put;
    return vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(function (this: IDBObjectStore, v: unknown) {
      const req = put.call(this, v);
      if (JSON.stringify(v).length > limit) {
        const tx = this.transaction;
        Object.defineProperty(tx, "error", { value: new DOMException("full", "QuotaExceededError") });
        tx.abort();
      }
      return req;
    });
  }
  const full = { error: expect.stringContaining("storage for Requara is full") };

  it("says a save failed, and keeps what was stored before", async () => {
    const r = await call("POST", "/api/requests", { name: "Before", url: "https://x.test" });
    const spy = fillStorage();
    expect(await call("PUT", `/api/requests/${r.id}`, { ...r, name: "After" }, 507)).toMatchObject(full);
    spy.mockRestore();
    expect(await call("GET", `/api/requests/${r.id}`)).toMatchObject({ name: "Before" });
    await call("PUT", `/api/requests/${r.id}`, { ...r, name: "After" });
    await openPage();
    expect(await call("GET", `/api/requests/${r.id}`)).toMatchObject({ name: "After" });
  });

  it("doesn't lose an environment's variables when saving them fails", async () => {
    const { id } = await call("POST", "/api/environments", { name: "Kept" });
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "1" }, secrets: { token: "s3cret" } });
    const spy = fillStorage();
    await call("PATCH", `/api/environments/${id}/variables`, { set: { a: "2" } }, 507);
    spy.mockRestore();
    await openPage();
    const vars = await call<{ key: string; value: string; hasValue: boolean }[]>("GET", `/api/environments/${id}/variables`);
    expect(vars.map((v) => [v.key, v.value, v.hasValue])).toEqual([["a", "1", true], ["token", "", true]]);
  });

  it("goes back to what is stored when two saves in a row fail", async () => {
    const r = await call("POST", "/api/requests", { name: "Stored" });
    const spy = fillStorage();
    await Promise.all(["A", "B"].map((name) => call("PUT", `/api/requests/${r.id}`, { ...r, name }, 507)));
    spy.mockRestore();
    expect(await call("GET", `/api/requests/${r.id}`)).toMatchObject({ name: "Stored" });
  });

  it("blames only the save that failed, not one made beside it", async () => {
    const r = await call("POST", "/api/requests", { name: "R" });
    const spy = fillStorage(2000);
    const [big, small] = await Promise.all([
      backend.handle("PUT", `/api/requests/${r.id}`, { ...r, body: "x".repeat(5000) }),
      backend.handle("POST", "/api/collections", { name: "Small" }),
    ]);
    spy.mockRestore();
    expect([big.status, small.status]).toEqual([507, 200]);
    await openPage();
    expect((await call<Collection[]>("GET", "/api/collections")).map((c) => c.name)).toContain("Small");
  });

  it("imports a collection whole or not at all", async () => {
    await call("GET", "/api/environments");
    core.mockResolvedValue({ name: "Big", requests: [{ name: "small", method: "GET", url: "/" }, { name: "large", method: "POST", url: "/", body: "x".repeat(5000) }] });
    const spy = fillStorage(2000);
    expect(await call("POST", "/api/collections/import", { format: "postman", data: "{}" }, 507)).toMatchObject(full);
    spy.mockRestore();
    for (const reload of [false, true]) {
      if (reload) await openPage();
      expect((await call<Collection[]>("GET", "/api/collections")).map((c) => c.name)).toEqual(["Scratch"]);
    }
  });

  it("still answers a send, keeps the script's variable and reports the lost history entry once", async () => {
    const told = vi.fn();
    backend.onSendNotSaved(told);
    const r = await call("POST", "/api/requests", { url: "https://x.test" });
    const result = { status: 200, url: "https://x.test", body: "x".repeat(5000) };
    core.mockResolvedValue({ result, envChanges: { token: "t1" } });
    const spy = fillStorage(2000);
    const send = async () => {
      expect(await call("POST", `/api/requests/${r.id}/send`, {})).toMatchObject({ result: { body: result.body } });
      await flush();
    };
    for (let i = 0; i < 3; i++) await send();
    expect(told.mock.calls).toEqual([[full.error]]);
    spy.mockRestore();
    await send(); // stored, so the next failure is news again
    const again = fillStorage(2000);
    await send();
    again.mockRestore();
    expect(told).toHaveBeenCalledTimes(2);
    await call("DELETE", "/api/history");
    await openPage();
    expect(await call("GET", "/api/history")).toEqual([]);
    const { activeId } = await call<{ activeId: string }>("GET", "/api/environments");
    expect(await call("GET", `/api/environments/${activeId}/variables`)).toContainEqual(expect.objectContaining({ key: "token", value: "t1" }));
  });
});

describe("a server on plain http, where crypto.randomUUID is missing", () => {
  it("still makes ids", async () => {
    vi.stubGlobal("crypto", { getRandomValues: crypto.getRandomValues.bind(crypto) });
    try {
      await openPage();
      const a = await call("POST", "/api/requests", { name: "A" });
      const b = await call("POST", "/api/requests", { name: "B" });
      expect(a.id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
      expect(b.id).not.toBe(a.id);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("mock servers", () => {
  async function anApi(name: string) {
    core.mockImplementation(async (op: string) => (op === "blank" ? { description: "", version: "v1.0.0", doc: { paths: {} } } : []));
    return (await call<{ id: string }>("POST", "/api/apis", { name })).id;
  }

  it("deletes a mock server with its calls, and only those", async () => {
    const apiId = await anApi("Pets");
    const gone = await call("POST", "/api/mocks", { apiId, name: "Gone" });
    const kept = await call("POST", "/api/mocks", { apiId, name: "Kept" });
    const r = await call("POST", "/api/requests", { url: "https://mock.requara.local/gone/x" });
    core.mockResolvedValue({ result: { status: 200, url: "" }, mockCalls: ["gone", "kept"].map((slug) => ({ slug, method: "GET", path: "/x", status: 200 })) });
    await call("POST", `/api/requests/${r.id}/send`, {});
    await call("DELETE", `/api/mocks/${gone.id}`, undefined, 204);
    expect((await call<{ id: string }[]>("GET", "/api/mocks")).map((m) => m.id)).toEqual([kept.id]);
    expect((await call<{ mockName: string }[]>("GET", "/api/mocks/calls")).map((c) => c.mockName)).toEqual(["Kept"]);
    await call("DELETE", `/api/mocks/${gone.id}`, undefined, 404);
  });

  it("gives every mock server its own address", async () => {
    const apiId = await anApi("Pets");
    const urls = [];
    for (const name of ["Pets 2", "Pets", "Pets"]) urls.push((await call("POST", "/api/mocks", { apiId, name })).url);
    expect(new Set(urls).size).toBe(3);
  });
});

describe("import, export and delete", () => {
  const postman = {
    name: "Users API", auth: { type: "inherit" },
    requests: [{ folder: "Users", name: "List", method: "GET", url: "/users", examples: ["one", "two", "three", "four"].map((name) => ({ name, status: 200 })) }, { name: "Ping", method: "GET", url: "/ping" }],
  };

  it("exports an imported collection's examples in the file's order, after a reload too", async () => {
    core.mockResolvedValue(postman);
    const { id } = await call("POST", "/api/collections/import", { format: "postman", data: "{}" });
    await openPage();
    core.mockReset();
    core.mockResolvedValue({ text: "{}" });
    await backend.exportCollection(id);
    const [op, sent] = core.mock.calls[0];
    expect(op).toBe("exportPostman");
    expect(sent.requests.map((r: any) => [r.folder, r.name])).toEqual([["Users", "List"], ["", "Ping"]]);
    expect(sent.requests[0].examples.map((e: any) => e.name)).toEqual(["one", "two", "three", "four"]);
  });

  it("imports and exports settings, files and WebSocket requests", async () => {
    const socket = { kind: "websocket", name: "Live", method: "GET", url: "wss://a.test", messages: [{ id: "m1", name: "ping", body: "ping" }] };
    const put = { name: "Put", method: "PUT", url: "/b", bodyMode: "binary", bodyFile: { name: "b.bin" }, settings: { timeoutMs: 500 } };
    core.mockResolvedValue({ name: "Shop", auth: { type: "inherit" }, requests: [put, socket] });
    const { id } = await call("POST", "/api/collections/import", { format: "files", data: "" });
    core.mockReset();
    core.mockResolvedValue({ data: "zip", leftOut: "Left out: something." });
    expect(await backend.exportCollection(id, "files")).toEqual({ name: "Shop", text: "zip", leftOut: "Left out: something." });
    expect(core.mock.calls[0][1].requests).toMatchObject([put, socket]);
  });

  it("makes the environments that came with a collection, numbering a name that is taken", async () => {
    const environments = [{ name: "Personal", variables: [{ key: "base_url", value: "https://x.test", secret: false, enabled: true }, { key: "token", value: "", secret: true, enabled: true }] }];
    core.mockResolvedValue({ name: "Shop", auth: { type: "inherit" }, requests: [], environments, leftOut: ["gRPC requests: Watch"] });
    const r = await call("POST", "/api/collections/import", { format: "postman", data: "{}" });
    expect(r).toMatchObject({ environments: 1, leftOut: ["gRPC requests: Watch"] });
    const made = (await call("GET", "/api/environments")).items.find((e: any) => e.name === "Personal (2)");
    const vars = await call("GET", `/api/environments/${made.id}/variables`);
    expect(vars.items ?? vars).toMatchObject([
      { key: "base_url", value: "https://x.test", kind: "default" },
      { key: "token", kind: "secret", hasValue: false },
    ]);
  });

  it("leaves no API behind when making its requests fails", async () => {
    core.mockImplementation(async (op: string) => {
      if (op === "parse") return { name: "Pets", description: "", version: "v1", doc: { paths: {} }, operations: 1 };
      throw new CoreError(400, "bad spec");
    });
    const body = new FormData();
    body.append("file", new File(["{}"], "pets.json"));
    await call("POST", "/api/apis/import", body, 400);
    expect((await call<{ items: unknown[] }>("GET", "/api/apis")).items).toEqual([]);
  });

  it("deletes examples with their collection, and its history no longer links to the request", async () => {
    core.mockResolvedValue(postman);
    const { id } = await call("POST", "/api/collections/import", { format: "postman", data: "{}" });
    const col = (await call<Collection[]>("GET", "/api/collections")).find((c) => c.id === id)!;
    const requestId = col.folders[0].requests[0].id;
    core.mockResolvedValue({ result: { status: 200, url: "https://x.test", method: "GET" } });
    const { historyId } = await call("POST", `/api/requests/${requestId}/send`, {});
    expect(await call("GET", `/api/history/${historyId}`)).toMatchObject({ requestId });
    await call("DELETE", `/api/collections/${id}`);
    expect(await call("GET", `/api/requests/${requestId}/examples`)).toEqual([]);
    expect(await call("GET", `/api/history/${historyId}`)).toMatchObject({ requestId: null });
    expect((await call<{ requestId: string | null }[]>("GET", "/api/history"))[0].requestId).toBeNull();
  });
});

describe("updating an API from its OpenAPI file", () => {
  const url = "https://example.com/openapi.json";
  const doc = (v: string) => ({ openapi: "3.0.3", info: { title: "Pets", version: v }, paths: {} });

  /** An API imported from url, with an engine that takes the file as it is. */
  async function imported() {
    let file = doc("1.0.0");
    vi.stubGlobal("fetch", async () => new Response(JSON.stringify(file)));
    core.mockImplementation(async (op: string, input: any) => {
      if (op === "parse") return { doc: JSON.parse(input.data), name: "Pets", version: "v1.0.0", description: "", operations: 0 };
      if (op === "requestsFor") return [];
      if (op === "renamed") return [];
      const same = JSON.stringify(input.draft) === JSON.stringify(input.file);
      return { upToDate: same, merged: input.file, overwritten: [], editsKnown: true, changes: [], token: JSON.stringify(input.file) };
    });
    const { id } = await call<{ id: string }>("POST", "/api/apis/import", { url });
    return { id, set: (v: string) => void (file = doc(v)) };
  }

  it("keeps the address, and applies only what was seen", async () => {
    const { id, set } = await imported();
    expect((await call("GET", `/api/apis/${id}`)).sourceUrl).toBe(url);
    set("2.0.0");
    const seen = await call("POST", `/api/apis/${id}/source/check`, { url: "" });
    expect(seen).toMatchObject({ upToDate: false, url });
    set("3.0.0");
    await call("POST", `/api/apis/${id}/source/apply`, { token: seen.token }, 409);
    const again = await call("POST", `/api/apis/${id}/source/check`, { url: "" });
    await call("POST", `/api/apis/${id}/source/apply`, { token: again.token }, 200);
    expect((await call("GET", `/api/apis/${id}`)).draftVersion).toBe("v3.0.0");
    expect((await backend.snapshot()).apis[0]).toMatchObject({ sourceUrl: url, sourceSpec: doc("3.0.0"), spec: doc("3.0.0") });
  });

  it("offers the file's content again after it is discarded", async () => {
    const { id, set } = await imported();
    const engine = core.getMockImplementation()!;
    core.mockImplementation(async (op: string, input: any) => {
      if (op === "changes") return { changes: [], suggestedVersion: "v1.0.0" };
      if (op === "publish") return { doc: input.doc };
      return engine(op, input);
    });
    await call("POST", `/api/apis/${id}/publish`, {});
    set("2.0.0");
    const seen = await call("POST", `/api/apis/${id}/source/check`, { url: "" });
    await call("POST", `/api/apis/${id}/source/apply`, { token: seen.token });
    await call("POST", `/api/apis/${id}/discard`);
    expect((await backend.snapshot()).apis[0].sourceSpec).toEqual(doc("1.0.0"));
  });

  it("refuses an address it must not keep, and a file it can't read", async () => {
    const { id } = await imported();
    await call("POST", `/api/apis/${id}/source/check`, { url: "https://me:secret@example.com/a.json" }, 400);
    vi.stubGlobal("fetch", async () => new Response("no", { status: 404 }));
    await call("POST", `/api/apis/${id}/source/check`, { url: "https://example.com/gone.json" }, 400);
    expect((await call("GET", `/api/apis/${id}`)).sourceUrl).toBe(url);
  });
});
