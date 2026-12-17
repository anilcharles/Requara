import { describe, expect, it, vi } from "vitest";
import { callsTo, json, signedInMe, signedOutMe, stubFetch } from "./test/helpers";

// The personal workspace's engine is WebAssembly in a Web Worker; not loaded in unit tests.
vi.mock("./personal/core", () => ({
  core: vi.fn(async (op: string) => {
    throw new Error(`engine call not expected here: ${op}`);
  }),
  CoreError: class CoreError extends Error {},
  warmCore: () => {},
  MOCK_BASE: "https://mock.requara.local",
}));

// api.ts remembers whether someone is signed in, so each test loads it fresh.
async function load() {
  vi.resetModules();
  return import("./api");
}

describe("serverApi: the request it makes", () => {
  it("defaults to GET with the X-Requested-With header and the session cookie", async () => {
    const fetchMock = stubFetch({ "GET /api/version": json({ version: "1.2.3" }) });
    const { serverApi } = await load();
    await expect(serverApi("/api/version")).resolves.toEqual({ version: "1.2.3" });
    const [call] = callsTo(fetchMock, "/api/version");
    expect(call.init.method).toBeUndefined();
    expect(call.headers.get("X-Requested-With")).toBe("requara");
    expect(call.init.credentials).toBe("same-origin");
    expect(call.init.body).toBeUndefined();
    expect(call.headers.has("Content-Type")).toBe(false);
  });

  it("sends json as a JSON body with its Content-Type, with the method given", async () => {
    const fetchMock = stubFetch({ "PUT /api/requests/r1": json({ id: "r1" }) });
    const { serverApi } = await load();
    await serverApi("/api/requests/r1", { method: "PUT", json: { name: "List users", params: [] } });
    const [call] = callsTo(fetchMock, "/api/requests/r1");
    expect(call.init.method).toBe("PUT");
    expect(call.headers.get("Content-Type")).toBe("application/json");
    expect(call.init.body).toBe('{"name":"List users","params":[]}');
  });

  it("keeps the caller's headers, body and signal", async () => {
    const fetchMock = stubFetch({ "POST /api/apis/import": json({ id: "a1" }) });
    const { serverApi } = await load();
    const form = new FormData();
    const ctl = new AbortController();
    await serverApi("/api/apis/import", { method: "POST", body: form, headers: { "X-Extra": "1" }, signal: ctl.signal });
    const [call] = callsTo(fetchMock, "/api/apis/import");
    expect(call.init.body).toBe(form);
    expect(call.headers.get("X-Extra")).toBe("1");
    expect(call.headers.get("X-Requested-With")).toBe("requara");
    // The browser sets the multipart Content-Type itself.
    expect(call.headers.has("Content-Type")).toBe(false);
    expect(call.init.signal).toBe(ctl.signal);
  });

  it("sends json: null and json: false, but not json: undefined", async () => {
    const fetchMock = stubFetch({ "POST /api/x": json({}) });
    const { serverApi } = await load();
    await serverApi("/api/x", { method: "POST", json: null });
    await serverApi("/api/x", { method: "POST", json: false });
    await serverApi("/api/x", { method: "POST", json: undefined });
    expect(callsTo(fetchMock, "/api/x").map((c) => c.init.body)).toEqual(["null", "false", undefined]);
  });
});

describe("serverApi: the answer", () => {
  it("returns undefined for 204", async () => {
    stubFetch({ "DELETE /api/requests/r1": new Response(null, { status: 204 }) });
    const { serverApi } = await load();
    await expect(serverApi("/api/requests/r1", { method: "DELETE" })).resolves.toBeUndefined();
  });

  it("returns text when the answer isn't JSON", async () => {
    stubFetch({ "GET /api/apis/a1/spec": new Response("openapi: 3.1.0\n", { headers: { "Content-Type": "application/yaml" } }) });
    const { serverApi } = await load();
    await expect(serverApi("/api/apis/a1/spec")).resolves.toBe("openapi: 3.1.0\n");
  });

  it("turns a non-2xx answer into an ApiError with the status and the server's message", async () => {
    stubFetch({ "POST /api/environments": json({ error: "An environment with that name already exists" }, 409, "Conflict") });
    const { serverApi, ApiError } = await load();
    const err: unknown = await serverApi("/api/environments", { method: "POST", json: { name: "Dev" } }).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err).toBeInstanceOf(Error);
    expect(err).toMatchObject({ status: 409, message: "An environment with that name already exists" });
  });

  it("uses the status text when the error isn't JSON, or is JSON without an error field", async () => {
    stubFetch({
      "GET /api/a": new Response("<html>bad gateway</html>", { status: 502, statusText: "Bad Gateway" }),
      "GET /api/b": json({ detail: "nope" }, 500, "Internal Server Error"),
    });
    const { serverApi } = await load();
    await expect(serverApi("/api/a")).rejects.toMatchObject({ status: 502, message: "Bad Gateway" });
    await expect(serverApi("/api/b")).rejects.toMatchObject({ status: 500, message: "Internal Server Error" });
  });

  it("never gives an empty message: HTTP/2 has no status text", async () => {
    stubFetch({ "GET /api/apis": new Response("<html>Bad gateway</html>", { status: 502 }) });
    const { serverApi } = await load();
    await expect(serverApi("/api/apis")).rejects.toMatchObject({ status: 502, message: "The server answered 502" });
  });

  it("lets a network failure through as it is", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    const { serverApi, ApiError } = await load();
    const err = await serverApi("/api/version").catch((e) => e);
    expect(err).toBeInstanceOf(TypeError);
    expect(err).not.toBeInstanceOf(ApiError);
  });
});

describe("api: signed in, in a team workspace", () => {
  const team = (over: Parameters<typeof stubFetch>[0] = {}) => stubFetch({ "GET /api/me": signedInMe(), ...over });

  it("asks the server, after finding out once who is signed in", async () => {
    const fetchMock = team({ "GET /api/collections": json([{ id: "c1" }]) });
    const { api, isSignedIn, personalActive } = await load();
    expect(isSignedIn()).toBe(false);
    await expect(api("/api/collections")).resolves.toEqual([{ id: "c1" }]);
    await api("/api/collections");
    expect(isSignedIn()).toBe(true);
    expect(personalActive()).toBe(false);
    expect(callsTo(fetchMock, "/api/me")).toHaveLength(1);
    expect(callsTo(fetchMock, "/api/collections")).toHaveLength(2);
  });

  it("post, put, patch and del use their method and send JSON", async () => {
    const fetchMock = team({
      "POST /api/requests": json({ id: "r1" }, 201),
      "PUT /api/requests/r1": json({ id: "r1" }),
      "PATCH /api/collections/c1": new Response(null, { status: 204 }),
      "DELETE /api/requests/r1": new Response(null, { status: 204 }),
    });
    const { post, put, patch, del } = await load();
    await post("/api/requests", { name: "New" });
    await post("/api/requests");
    await put("/api/requests/r1", { name: "Renamed" });
    await patch("/api/collections/c1", { name: "Users" });
    await del("/api/requests/r1");
    expect(callsTo(fetchMock, "/api/requests").map((c) => [c.init.method, c.init.body])).toEqual([
      ["POST", '{"name":"New"}'],
      ["POST", "{}"],
    ]);
    expect(callsTo(fetchMock, "/api/requests/r1").map((c) => [c.init.method, c.init.body])).toEqual([
      ["PUT", '{"name":"Renamed"}'],
      ["DELETE", undefined],
    ]);
    expect(callsTo(fetchMock, "/api/collections/c1")[0].init.method).toBe("PATCH");
  });

  it("names the workspace the page shows, so a switch in another tab can't move its saves", async () => {
    // As the server does: the workspace the header names, else the saved preference.
    let preference = "ws1";
    const fetchMock = team({
      "GET /api/me": (_url, init) => json({ id: "u1", workspaceId: new Headers(init.headers).get("X-Workspace") ?? preference, prefs: {} }),
      "POST /api/requests": json({ id: "r1" }, 201),
      "GET /api/version": json({ version: "1.2.3" }),
    });
    const { api, post, selectWorkspace } = await load();
    await api("/api/me");
    preference = "ws2"; // the other tab
    await post("/api/requests", { name: "New" });
    await expect(api("/api/me")).resolves.toMatchObject({ workspaceId: "ws1" });
    selectWorkspace("ws2");
    await post("/api/requests", { name: "New" });
    expect(callsTo(fetchMock, "/api/requests").map((c) => c.headers.get("X-Workspace"))).toEqual(["ws1", "ws2"]);
    await api("/api/version");
    expect(callsTo(fetchMock, "/api/version")[0].headers.has("X-Workspace")).toBe(false);
  });

  it("opens another workspace when the person was removed from this one", async () => {
    team({ "GET /api/me": (_url, init) => (new Headers(init.headers).has("X-Workspace") ? json({ error: "You're not a member of that workspace" }, 403) : json({ id: "u1", workspaceId: "ws3", prefs: {} })) });
    const { api, selectWorkspace } = await load();
    selectWorkspace("ws1");
    await expect(api("/api/me")).resolves.toMatchObject({ workspaceId: "ws3" });
  });

  it("stays in its workspace when another tab switches; a new page opens the other one", async () => {
    const fetchMock = team({ "POST /api/requests": json({ id: "r1" }, 201) });
    const tab = await load();
    tab.selectWorkspace("ws1");
    await tab.api("/api/me");
    localStorage.setItem("requara.workspace", "personal"); // the other tab
    expect(tab.personalActive()).toBe(false);
    await tab.post("/api/requests", { name: "For the team" });
    expect(callsTo(fetchMock, "/api/requests")).toHaveLength(1);
    expect((await load()).personalActive()).toBe(true);
  });

  it("with My workspace picked, the first /api/me has its environment, and a preference can be set at once", async () => {
    team({ "PATCH /api/me/preferences": json({ theme: "light" }) });
    const page = await load();
    page.selectWorkspace("personal");
    const me = await page.api<{ prefs: { activeEnvironmentId?: string } }>("/api/me");
    expect(me.prefs.activeEnvironmentId).toBeTruthy();
    const next = await load();
    await expect(next.patch("/api/me/preferences", { theme: "light" })).resolves.toMatchObject({ theme: "light", activeEnvironmentId: me.prefs.activeEnvironmentId });
  });

  it("lists My workspace before the team's workspaces", async () => {
    team({ "GET /api/workspaces": json([{ id: "ws1", name: "Platform", role: "editor" }]) });
    const { api } = await load();
    await api("/api/me");
    await expect(api("/api/workspaces")).resolves.toEqual([
      { id: "personal", name: "My workspace", role: "owner" },
      { id: "ws1", name: "Platform", role: "editor" },
    ]);
  });

  it("passes a server error on as an ApiError", async () => {
    team({ "GET /api/requests/gone": json({ error: "Request not found" }, 404) });
    const { api } = await load();
    await expect(api("/api/requests/gone")).rejects.toMatchObject({ status: 404, message: "Request not found" });
  });

  it("answers from this browser once My workspace is picked, except what only the server has", async () => {
    const fetchMock = team({ "GET /api/version": json({ version: "1.2.3" }) });
    const { api, selectWorkspace, personalActive } = await load();
    await api("/api/me");
    selectWorkspace("personal");
    expect(personalActive()).toBe(true);
    const envs = await api<{ items: { name: string }[] }>("/api/environments");
    expect(envs.items.map((e) => e.name)).toEqual(["Personal", "Globals"]);
    await expect(api("/api/version")).resolves.toEqual({ version: "1.2.3" });
    expect(fetchMock.mock.calls.map(([u]) => String(u))).toEqual(["/api/me", "/api/version"]);
  });
});

describe("api: signed out", () => {
  const signedOut = () => stubFetch({ "GET /api/me": signedOutMe() });

  it("/api/me is the personal owner, who can edit", async () => {
    signedOut();
    const { api, isSignedIn, personalActive } = await load();
    const me = await api<{ id: string; workspaceId: string; canEdit: boolean; memberRole: string; prefs: { activeEnvironmentId?: string } }>("/api/me");
    expect(me).toMatchObject({ id: "personal", workspaceId: "personal", canEdit: true, memberRole: "owner", name: "You" });
    expect(me.prefs.activeEnvironmentId).toBeTruthy();
    expect(isSignedIn()).toBe(false);
    expect(personalActive()).toBe(true);
  });

  it("answers from this browser without calling the server again", async () => {
    const fetchMock = signedOut();
    const { api, post } = await load();
    const made = await post<{ id: string; name: string }>("/api/requests", { name: "Ping", url: "https://x.test/ping" });
    await expect(api(`/api/requests/${made.id}`)).resolves.toMatchObject({ name: "Ping", url: "https://x.test/ping", method: "GET" });
    await expect(api("/api/workspaces")).resolves.toEqual([{ id: "personal", name: "My workspace", role: "owner" }]);
    expect(fetchMock.mock.calls.map(([u]) => String(u))).toEqual(["/api/me"]);
  });

  it("turns a personal-workspace error into an ApiError", async () => {
    signedOut();
    const { api, post, ApiError } = await load();
    const err = await api("/api/requests/nope").catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err).toMatchObject({ status: 404, message: "Request not found" });
    await expect(post("/api/collections", { name: " " })).rejects.toMatchObject({ status: 400, message: "Give the collection a name" });
    await expect(api("/api/nothing/here")).rejects.toMatchObject({ status: 404, message: "Not available in your personal workspace" });
  });

  it("answers the organization-only calls itself", async () => {
    const fetchMock = signedOut();
    const { api } = await load();
    await expect(api("/api/instance")).resolves.toEqual({ org: "", allowWorkspaceCreation: false, historyEnabled: true });
    await expect(api("/api/me/sessions")).resolves.toEqual([]);
    await expect(api("/api/admin/users")).rejects.toMatchObject({ status: 403, message: "Sign in to your organization first" });
    expect(fetchMock.mock.calls.map(([u]) => String(u))).toEqual(["/api/me"]);
  });

  it("keeps every preference in this browser", async () => {
    const fetchMock = signedOut();
    const { api, patch } = await load();
    await patch("/api/me/preferences", { theme: "light", activeEnvironmentId: "env-9" });
    const me = await api<{ prefs: Record<string, unknown> }>("/api/me");
    expect(me.prefs).toMatchObject({ theme: "light", activeEnvironmentId: "env-9" });
    expect(fetchMock.mock.calls.every(([u]) => String(u) === "/api/me")).toBe(true);
  });

  it("a server that is down is an error, not 'signed out'", async () => {
    stubFetch({ "GET /api/me": new Response("", { status: 503, statusText: "Service Unavailable" }) });
    const { api } = await load();
    await expect(api("/api/me")).rejects.toMatchObject({ status: 503 });
  });

  describe("with My workspace picked (\"Continue without signing in\")", () => {
    const down = {
      "a 5xx": () => new Response("", { status: 502, statusText: "Bad Gateway" }),
      "a network error": () => {
        throw new TypeError("NetworkError when attempting to fetch resource.");
      },
    };
    for (const [name, answer] of Object.entries(down)) {
      it(`a server that is down (${name}) opens My workspace`, async () => {
        const fetchMock = stubFetch({ "GET /api/me": answer });
        const { api, post, isSignedIn, personalActive, selectWorkspace } = await load();
        selectWorkspace("personal");
        await expect(api("/api/me")).resolves.toMatchObject({ id: "personal", workspaceId: "personal", canEdit: true });
        expect(isSignedIn()).toBe(false);
        expect(personalActive()).toBe(true);
        // It keeps working from this browser, without asking the server again.
        const made = await post<{ id: string }>("/api/requests", { name: "Ping", url: "https://x.test/ping" });
        await expect(api(`/api/requests/${made.id}`)).resolves.toMatchObject({ name: "Ping" });
        await expect(api("/api/instance")).resolves.toMatchObject({ org: "" });
        expect(fetchMock.mock.calls.map(([u]) => String(u))).toEqual(["/api/me"]);
      });
    }

    it("comes back signed in once /api/me answers again, without a reload", async () => {
      let up = false;
      stubFetch({ "GET /api/me": () => (up ? signedInMe() : new Response("", { status: 503, statusText: "Service Unavailable" })) });
      const { api, isSignedIn, retryServer, serverOffline, selectWorkspace } = await load();
      selectWorkspace("personal");
      await api("/api/me");
      expect(isSignedIn()).toBe(false);
      expect(serverOffline()).toBe(true);
      await expect(retryServer()).resolves.toBe(false); // still down
      up = true;
      await expect(retryServer()).resolves.toBe(true);
      expect(isSignedIn()).toBe(true);
      expect(serverOffline()).toBe(false);
      await expect(api("/api/me")).resolves.toMatchObject({ workspaceId: "personal" });
    });

    for (const status of [401, 403]) {
      it(`a server back but not signed in (${status}) stays signed out and is no longer offline`, async () => {
        let up = false;
        stubFetch({ "GET /api/me": () => (up ? json({ error: "no" }, status) : new Response("", { status: 503 })) });
        const { api, isSignedIn, retryServer, serverOffline, selectWorkspace } = await load();
        selectWorkspace("personal");
        await api("/api/me");
        expect(serverOffline()).toBe(true);
        up = true;
        await expect(retryServer()).resolves.toBe(false);
        expect(isSignedIn()).toBe(false);
        expect(serverOffline()).toBe(false);
        await expect(retryServer()).resolves.toBe(false); // not asked again
      });
    }

    it("overlapping retries share one /api/me call", async () => {
      let up = false;
      const fetchMock = stubFetch({ "GET /api/me": () => (up ? signedInMe() : new Response("", { status: 503 })) });
      const { api, retryServer, selectWorkspace } = await load();
      selectWorkspace("personal");
      await api("/api/me");
      up = true;
      const [a, b] = [retryServer(), retryServer()];
      await expect(Promise.all([a, b])).resolves.toEqual([true, true]);
      expect(callsTo(fetchMock, "/api/me")).toHaveLength(2); // the first load and one retry
    });

    it("a 4xx other than 401 is still an error", async () => {
      stubFetch({ "GET /api/me": json({ error: "forbidden" }, 403) });
      const { api, selectWorkspace } = await load();
      selectWorkspace("personal");
      await expect(api("/api/me")).rejects.toMatchObject({ status: 403 });
    });
  });
});
