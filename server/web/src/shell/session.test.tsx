import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { callsTo, signedInMe, stubFetch } from "../test/helpers";

vi.mock("../personal/core", () => ({
  core: vi.fn(async (op: string) => {
    throw new Error(`engine call not expected here: ${op}`);
  }),
  CoreError: class CoreError extends Error {},
  warmCore: () => {},
  MOCK_BASE: "https://mock.requara.local",
}));

// The theme a signed-out visitor chose lives in this browser (#727). Tests set it through this holder.
const local = vi.hoisted(() => ({ prefs: {} as Record<string, unknown> }));
vi.mock("../personal/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../personal/backend")>()),
  loadPrefs: async () => local.prefs,
}));

// api.ts remembers whether the server was offline, so each test loads it (and session.tsx) fresh.
async function load() {
  vi.resetModules();
  const api = await import("../api");
  const session = await import("./session");
  return { ...api, ...session };
}

const down = () => new Response("", { status: 503, statusText: "Service Unavailable" });
/** Lets pending work (fetch, IndexedDB, retry, invalidate) settle; only the interval is faked. */
const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 20)); });
/** Moves the faked 10 s interval on, then lets what it started settle. */
const tick = async (ms: number) => {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  await settle();
};
const online = async () => {
  act(() => { window.dispatchEvent(new Event("online")); });
  await settle();
};

describe("PrefsProvider: back from an outage in My workspace", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: () => {}, removeEventListener: () => {} }));
  });
  afterEach(() => vi.useRealTimers());

  async function start(answer: () => Response) {
    const fetchMock = stubFetch({ "GET /api/me": answer });
    const m = await load();
    m.selectWorkspace("personal");
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const invalidate = vi.spyOn(qc, "invalidateQueries");
    // The provider reads /api/me through api(); the outage is seen on the first load.
    await m.api("/api/me");
    expect(m.serverOffline()).toBe(true);
    const view = render(
      <QueryClientProvider client={qc}>
        <m.PrefsProvider>
          <span>app</span>
        </m.PrefsProvider>
      </QueryClientProvider>,
    );
    await settle();
    const meCalls = () => callsTo(fetchMock, "/api/me").length;
    return { ...m, view, invalidate, meCalls };
  }

  it("asks /api/me every 10 s while down, then invalidates once it answers and stops", async () => {
    let up = false;
    const t = await start(() => (up ? signedInMe() : down()));
    const before = t.meCalls();
    await tick(9_999);
    expect(t.meCalls()).toBe(before);
    await tick(1);
    expect(t.meCalls()).toBe(before + 1); // still down
    expect(t.invalidate).not.toHaveBeenCalled();
    up = true;
    await tick(10_000);
    expect(t.serverOffline()).toBe(false);
    expect(t.isSignedIn()).toBe(true);
    expect(t.invalidate).toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    const after = t.meCalls(); // includes the refetch the invalidation caused
    await tick(60_000);
    expect(t.meCalls()).toBe(after);
  });

  it("asks again at once when the browser comes back online", async () => {
    let up = false;
    const t = await start(() => (up ? signedInMe() : down()));
    up = true;
    const before = t.meCalls();
    await online(); // no timer moved
    expect(t.meCalls()).toBeGreaterThan(before);
    expect(t.serverOffline()).toBe(false);
    expect(t.invalidate).toHaveBeenCalled();
  });

  it("stops asking once the server answers signed out", async () => {
    let status = 503;
    const t = await start(() => (status === 503 ? down() : new Response("{}", { status })));
    status = 401;
    await tick(10_000);
    expect(t.serverOffline()).toBe(false);
    expect(t.invalidate).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0); // the interval is cleared
    const after = t.meCalls();
    await online();
    await tick(60_000);
    expect(t.meCalls()).toBe(after);
  });

  it("stops the timer and the online listener on unmount", async () => {
    const t = await start(down);
    expect(vi.getTimerCount()).toBe(1);
    t.view.unmount();
    expect(vi.getTimerCount()).toBe(0);
    const before = t.meCalls();
    await online();
    await tick(60_000);
    expect(t.meCalls()).toBe(before);
  });
});

describe("PrefsProvider: /signin keeps the theme the visitor chose (#727)", () => {
  beforeEach(() => {
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: () => {}, removeEventListener: () => {} }));
    window.history.pushState({}, "", "/signin");
    local.prefs = {};
  });
  afterEach(() => {
    window.history.pushState({}, "", "/");
    document.documentElement.removeAttribute("data-theme");
  });

  async function renderSignIn() {
    const m = await load();
    const Probe = () => <span>{m.usePrefs().isDark ? "dark" : "light"}</span>;
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <m.PrefsProvider>
          <Probe />
        </m.PrefsProvider>
      </QueryClientProvider>,
    );
    await settle();
  }

  it("a signed-out visitor who chose light sees light on /signin", async () => {
    local.prefs = { theme: "light" };
    await renderSignIn();
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("a signed-out visitor who chose dark sees dark on /signin", async () => {
    local.prefs = { theme: "dark" };
    await renderSignIn();
    expect(document.documentElement.dataset.theme).toBe("dark");
  });

  it("a visitor who has not chosen a theme gets the default (dark)", async () => {
    await renderSignIn();
    expect(document.documentElement.dataset.theme).toBe("dark");
  });
});

describe("PrefsProvider: no dark flash for a light user while /api/me loads (#998)", () => {
  beforeEach(() => {
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: () => {}, removeEventListener: () => {} }));
    window.history.pushState({}, "", "/requests");
  });
  afterEach(() => {
    window.history.pushState({}, "", "/");
    document.documentElement.removeAttribute("data-theme");
    localStorage.removeItem("requara.theme");
  });

  async function renderApp() {
    const m = await load();
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <m.PrefsProvider>
          <span />
        </m.PrefsProvider>
      </QueryClientProvider>,
    );
  }

  it("keeps the theme the boot script set until the preferences arrive, then remembers the user's", async () => {
    let answer: (r: Response) => void = () => {};
    stubFetch({ "GET /api/me": () => new Promise<Response>((r) => (answer = r)) });
    document.documentElement.dataset.theme = "light"; // what public/theme-boot.js set from the last visit
    await renderApp();
    await settle();
    expect(document.documentElement.dataset.theme).toBe("light"); // not the dark default while loading
    answer(new Response(JSON.stringify({ id: "u1", email: "alex@example.com", name: "Alex", workspaceId: "ws1", prefs: { theme: "light" } }), { status: 200, headers: { "content-type": "application/json" } }));
    await settle();
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(localStorage.getItem("requara.theme")).toBe("light");
  });

  it("switches to the user's theme once known, and remembers it for the next load", async () => {
    stubFetch({ "GET /api/me": () => Promise.resolve(new Response(JSON.stringify({ id: "u1", email: "a@b.c", name: "A", workspaceId: "ws1", prefs: { theme: "dark" } }), { status: 200, headers: { "content-type": "application/json" } })) });
    document.documentElement.dataset.theme = "light";
    await renderApp();
    await settle();
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(localStorage.getItem("requara.theme")).toBe("dark");
  });
});
