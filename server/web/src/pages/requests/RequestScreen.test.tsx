import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState, type ReactNode } from "react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Example, RequestDoc } from "../../api";
import { json, requestDoc } from "../../test/helpers";

// The request screen signed in to a team workspace, with the server's answers stubbed. Monaco needs
// a real browser: a box with its text stands in, taking the shortcuts CodeEditor takes.
vi.mock("../../components/CodeEditor", () => ({
  default: ({ value, onSubmit, onSave }: { value: string; onSubmit?: () => void; onSave?: () => void }) => (
    <pre
      data-testid="code-editor"
      onKeyDown={(e) => {
        const run = e.key === "Enter" ? onSubmit : onSave;
        if (!run) return;
        e.nativeEvent.stopImmediatePropagation();
        run();
      }}
    >
      {value}
    </pre>
  ),
}));

const answer = {
  status: 200, statusText: "OK", durationMs: 42, sizeBytes: 2, url: "https://x.test/", method: "GET",
  requestHeaders: [], headers: [], body: "{}", truncated: false, timeline: [], tests: null, logs: null,
};
type Server = { docs: RequestDoc[]; examples: Example[]; canEdit: boolean; folder?: string; get: (d: RequestDoc) => Response; put: (d: RequestDoc) => Promise<Response>; del: () => Response };
let server: Server;
let collectionsDown = false;
let calls: { method: string; path: string; body: any }[];
const called = (method: string, path: string) => calls.filter((c) => c.method === method && c.path === path);

beforeEach(() => {
  localStorage.clear();
  calls = [];
  collectionsDown = false;
  server = { docs: [requestDoc({ id: "r1", name: "List users" }), requestDoc({ id: "r2", name: "Pay", method: "POST" })], examples: [], canEdit: true, get: (d) => json(d), put: async (d) => json(d), del: () => json({}) };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const path = String(input).split("?")[0];
    const method = (init.method ?? "GET").toUpperCase();
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method, path, body });
    if (path === "/api/me") return json({ id: "u1", email: "alex@example.com", name: "Alex", workspaceId: "ws1", prefs: {}, canEdit: server.canEdit });
    if (path === "/api/environments") return json({ items: [], activeId: "" });
    if (path === "/api/collections" && collectionsDown) return json({ error: "Something went wrong" }, 500);
    if (path === "/api/collections") return json([{ id: "a0", kind: "api", name: "Ledger API", folders: [] }, { id: "c1", kind: "collection", name: "Users", folders: [{ name: server.folder ?? "Scratch", requests: server.docs.map((d) => ({ id: d.id, name: d.name, method: d.kind === "websocket" ? "WS" : d.method, operationKey: "" })) }] }]);
    if (path.endsWith("/send")) return json({ result: answer, environment: "" });
    if (path.endsWith("/examples")) return json(server.examples);
    if (method === "DELETE") return server.del();
    const doc = server.docs.find((d) => path === `/api/requests/${d.id}`);
    if (doc) return method === "PUT" ? server.put(body) : server.get(doc);
    return json([]);
  }));
  Element.prototype.scrollIntoView = () => {}; // jsdom has none
  vi.resetModules();
});

async function openScreen(id = "r1", prefs: Record<string, unknown> = {}) {
  const { default: Requests } = await import("./Requests");
  const { App } = await import("../../ui/kit");
  const { TooltipProvider } = await import("../../ui");
  const { TopbarSlot } = await import("../../shell/topbar");
  const { PrefsContext } = await import("../../shell/session");
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  function Shell({ children }: { children: ReactNode }) {
    const [slot, setSlot] = useState<HTMLElement | null>(null);
    return <TopbarSlot.Provider value={slot}><div ref={setSlot} />{children}</TopbarSlot.Provider>;
  }
  render(
    <QueryClientProvider client={client}>
      <PrefsContext.Provider value={{ prefs, setPrefs: () => {}, isDark: true } as never}>
        <MemoryRouter initialEntries={[`/requests/${id}`]}>
          <App>
            <TooltipProvider>
              <Shell>
                <Routes>
                  <Route path="/requests/:id?" element={<Requests />} />
                </Routes>
              </Shell>
            </TooltipProvider>
          </App>
        </MemoryRouter>
      </PrefsContext.Provider>
    </QueryClientProvider>,
  );
  return client;
}
const url = () => screen.findByLabelText<HTMLInputElement>("Request URL");
const chip = () => screen.getByTestId("save-state").textContent;
const strip = () => within(screen.getByTestId("open-requests"));

describe("with no request open", () => {
  it("says the collections didn't load instead of \"No requests yet\", and tries again (#1011)", async () => {
    collectionsDown = true;
    await openScreen("");
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't load your collections");
    expect(alert.textContent).toContain("Something went wrong");
    expect(screen.queryByText("No requests yet")).toBeNull();
    collectionsDown = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await url()).toBeTruthy();
  });

  it("says \"No requests yet\" when there are none", async () => {
    server.docs = [];
    await openScreen("");
    expect(await screen.findByText("No requests yet")).toBeTruthy();
  });

  it("opens the first request there is, also when the first API has none", async () => {
    await openScreen("");
    expect((await url()).value).toBeTruthy();
  });

  it("an API without requests is named, and gets its first one here (#1116)", async () => {
    await openScreen("?api=a0");
    expect(await screen.findByText("Ledger API has no requests yet")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add request" }));
    await waitFor(() => expect(calls.find((c) => c.method === "POST" && c.path === "/api/requests")?.body).toMatchObject({ apiId: "a0", folder: "" }));
  });

  it("doesn't offer a viewer to add one", async () => {
    server.canEdit = false;
    await openScreen("?api=a0");
    await screen.findByText("Someone who can edit this workspace can add them.");
    expect(screen.queryByRole("button", { name: "Add request" })).toBeNull();
    expect(screen.queryByRole("button", { name: "New request" })).toBeNull();
  });
});

describe("shortcuts", () => {
  it("⌘↵ in the address field sends once, not twice", async () => {
    await openScreen("r2");
    fireEvent.keyDown(await url(), { key: "Enter", metaKey: true });
    expect(await screen.findByText("200 OK")).toBeTruthy();
    expect(called("POST", "/api/requests/r2/send")).toHaveLength(1);
  });

  it("⌘S in the script editor saves", async () => {
    server.docs[0].postScript = "// mine";
    await openScreen();
    fireEvent.change(await url(), { target: { value: "https://x.test/b" } });
    fireEvent.click(screen.getByRole("tab", { name: "Scripts" }));
    fireEvent.keyDown(screen.getByText("// mine"), { key: "s", metaKey: true });
    await waitFor(() => expect(called("PUT", "/api/requests/r1")).toHaveLength(1));
    await waitFor(() => expect(chip()).toBe("Saved"));
  });

  it("with 'Send with ⌘↵' off, ⌘↵ sends neither from the body editor nor from the address field", async () => {
    server.docs[1] = requestDoc({ id: "r2", method: "POST", bodyMode: "json", body: '{"a":1}' });
    await openScreen("r2", { sendWithCmdEnter: false });
    fireEvent.keyDown(await url(), { key: "Enter", metaKey: true });
    fireEvent.keyDown(screen.getByText('{"a":1}'), { key: "Enter", metaKey: true });
    await act(async () => void (await new Promise((r) => setTimeout(r, 30))));
    expect(called("POST", "/api/requests/r2/send")).toHaveLength(0);
  });

  it("⌘↵ on a WebSocket request sends no HTTP request, and its tab keeps WS after an edit", async () => {
    server.docs[0] = requestDoc({ id: "r1", name: "Live", kind: "websocket", url: "wss://x.test/live" });
    await openScreen();
    fireEvent.change(await screen.findByLabelText("WebSocket URL"), { target: { value: "wss://x.test/other" } });
    fireEvent.keyDown(window, { key: "Enter", metaKey: true });
    await act(async () => void (await new Promise((r) => setTimeout(r, 30))));
    expect(called("POST", "/api/requests/r1/send")).toHaveLength(0);
    const tab = await strip().findByRole("tab", { name: "Live, unsaved changes" });
    expect(tab.textContent).toBe("WSLive");
  });
});

describe("a WebSocket request's breadcrumb", () => {
  it("names no Scratch folder for a request in a collection without one", async () => {
    server.folder = "";
    server.docs[0] = requestDoc({ id: "r1", name: "Live", kind: "websocket", url: "wss://x.test/live" });
    await openScreen();
    const crumbs = (await screen.findByLabelText("Request name")).closest("nav")!;
    expect(crumbs.textContent).toContain("Users");
    expect(crumbs.textContent).not.toContain("Scratch");
  });
});

describe("saving and loading", () => {
  it("keeps what is typed while a save is running", async () => {
    let finish!: () => void;
    server.put = (d) => new Promise((r) => (finish = () => r(json({ ...d, updatedAt: "2026-02-02T00:00:00Z" }))));
    await openScreen();
    fireEvent.change(await url(), { target: { value: "https://x.test/first" } });
    await waitFor(() => expect(chip()).toBe("Unsaved"));
    fireEvent.keyDown(window, { key: "s", metaKey: true });
    await waitFor(() => expect(called("PUT", "/api/requests/r1")).toHaveLength(1));
    fireEvent.change(await url(), { target: { value: "https://x.test/first/second" } });
    await act(async () => finish());
    await screen.findByText("Saved", { selector: ".rq-toast span" });
    expect((await url()).value).toBe("https://x.test/first/second");
    expect(chip()).toBe("Unsaved");
  });

  it("says why a request couldn't be loaded, and only a 404 means it is gone", async () => {
    server.get = () => json({ error: "database is down" }, 500);
    await openScreen();
    expect(await screen.findByText(/couldn't be loaded: database is down/)).toBeTruthy();
    expect(screen.queryByText(/doesn't exist anymore/)).toBeNull();
  });

  it("says a deleted request doesn't exist anymore", async () => {
    server.get = () => json({ error: "Request not found" }, 404);
    await openScreen();
    expect(await screen.findByText("This request doesn't exist anymore.")).toBeTruthy();
  });

  it("keeps the open request on screen when a later refresh fails", async () => {
    const client = await openScreen();
    fireEvent.change(await url(), { target: { value: "https://x.test/mine" } });
    server.get = () => json({ error: "bad gateway" }, 502);
    await act(() => client.refetchQueries({ queryKey: ["request", "r1"] }));
    expect((await url()).value).toBe("https://x.test/mine");
  });
});

describe("open tabs", () => {
  it("a tab list that owns only tabs, with the other buttons outside it (A-07)", async () => {
    localStorage.setItem("requara.openTabs", '["r2"]');
    await openScreen();
    await url();
    const list = strip().getByRole("tablist", { name: "Open requests" });
    const tabs = await strip().findAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(list.getAttribute("aria-owns")).toBe(tabs.map((t) => t.id).join(" "));
    expect(list.querySelector("button")).toBeNull();
    expect(strip().getByRole("button", { name: "New request" })).toBeTruthy();
  });

  it("closing a tab moves focus to the open one, and keeps the tabs of other workspaces", async () => {
    localStorage.setItem("requara.openTabs", '["elsewhere","r2","r1"]');
    await openScreen();
    await url();
    // As from the keyboard: the close button shows once focus is in its tab.
    (await strip().findByRole("tab", { name: /List users/ })).focus();
    const close = await strip().findByRole("button", { name: "Close List users" });
    close.focus();
    fireEvent.click(close);
    await waitFor(() => expect(document.activeElement).toBe(strip().getByRole("tab", { name: /Pay/ })));
    expect(JSON.parse(localStorage.getItem("requara.openTabs")!)).toEqual(["elsewhere", "r2"]);
  });

  it("asks before closing a tab with unsaved changes", async () => {
    localStorage.setItem("requara.openTabs", '["r2","r1"]');
    await openScreen();
    fireEvent.change(await url(), { target: { value: "https://x.test/mine" } });
    fireEvent.click(await strip().findByRole("button", { name: "Close List users" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(strip().queryByRole("tab", { name: /List users/ })).toBeNull());
  });
});

describe("names and locks", () => {
  it("names every control on Settings", async () => {
    await openScreen();
    await url();
    fireEvent.click(screen.getByRole("tab", { name: "Settings" }));
    for (const n of ["Follow redirects", "Verify SSL certificates", "Encode URL automatically"]) expect(screen.getByRole("switch", { name: n })).toBeTruthy();
    for (const n of ["Request timeout", "Proxy", "Client certificate", "Client certificate key", "CA certificates"]) expect(screen.getByLabelText(n)).toBeTruthy();
  });

  it("a viewer can't change the body type or the body", async () => {
    server.canEdit = false;
    server.docs[0] = requestDoc({ id: "r1", bodyMode: "json", body: '{"a":1}' });
    await openScreen();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Method/ }).hasAttribute("disabled")).toBe(true));
    const types = within(screen.getByRole("tablist", { name: "Body type" }));
    fireEvent.click(types.getByRole("tab", { name: "Raw" }));
    expect(types.getByRole("tab", { selected: true }).textContent).toBe("JSON");
    expect(screen.getByRole("button", { name: "Beautify" }).hasAttribute("disabled")).toBe(true);
    expect(chip()).toBe("Saved");
  });
});

describe("examples", () => {
  const example = { id: "e1", name: "200 OK", status: 200, headers: [{ key: "X-Id", value: "7", enabled: true }], body: '{"ok":true}' } as unknown as Example;
  async function openExample() {
    server.examples = [example];
    await openScreen();
    await url();
    const more = screen.getByRole("button", { name: "More request actions" });
    await waitFor(() => expect(called("GET", "/api/requests/r1/examples")).toHaveLength(1));
    fireEvent.pointerDown(more, { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByRole("menuitem", { name: /^200 OK/ }));
    return within(await screen.findByRole("dialog"));
  }

  it("shows a saved example and deletes it", async () => {
    const dialog = await openExample();
    expect(dialog.getByText("X-Id:")).toBeTruthy();
    expect(JSON.parse(dialog.getByTestId("code-editor").textContent!)).toEqual({ ok: true });
    fireEvent.click(dialog.getByRole("button", { name: "Delete example" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(called("DELETE", "/api/examples/e1")).toHaveLength(1);
  });

  it("says why an example couldn't be deleted, and stays open", async () => {
    server.del = () => json({ error: "You can't edit this workspace" }, 403);
    const dialog = await openExample();
    fireEvent.click(dialog.getByRole("button", { name: "Delete example" }));
    expect(await screen.findByText("You can't edit this workspace")).toBeTruthy();
    expect(screen.getByRole("dialog")).toBeTruthy();
  });
});
