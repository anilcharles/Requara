import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { json, requestDoc, signedOutMe, stubFetch } from "../../test/helpers";

// The request editor's send flow, signed out: the page, api.ts and the
// personal workspace (IndexedDB) are real. Two things need a real browser and
// are replaced: Monaco (a plain element showing the text) and the engine
// (WebAssembly in a Web Worker), which is where the request would go out.
const { core, CoreError } = vi.hoisted(() => ({
  core: vi.fn(),
  CoreError: class CoreError extends Error {
    constructor(public status: number, message: string) {
      super(message);
    }
  },
}));
vi.mock("../../personal/core", () => ({
  core: (op: string, input: unknown, signal?: AbortSignal) => core(op, input, signal),
  CoreError,
  warmCore: () => {},
  engineStarted: () => true,
  onEngineStarted: () => () => {},
  MOCK_BASE: "https://mock.requara.local",
}));
vi.mock("../../components/CodeEditor", () => ({
  default: ({ value }: { value: string }) => <pre data-testid="code-editor">{value}</pre>,
}));

const ok = {
  status: 200, statusText: "OK", durationMs: 42, sizeBytes: 17, url: "https://x.test/users?limit=20", method: "GET",
  requestHeaders: [], headers: [{ key: "Content-Type", value: "application/json", enabled: true }], body: '{"users":["ada"]}',
  truncated: false, timeline: [], tests: null, logs: null,
};

type Api = typeof import("../../api");
let api: Api;

/** Opens the editor on a request saved in the personal workspace. */
async function open(saved: Record<string, unknown>) {
  const made = await api.post<{ id: string }>("/api/requests", saved);
  const { default: Requests } = await import("./Requests");
  const { App } = await import("../../ui/kit");
  const { TooltipProvider } = await import("../../ui");
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[`/requests/${made.id}`]}>
        <App>
          <TooltipProvider>
            <Routes>
              <Route path="/requests/:id?" element={<Requests />} />
            </Routes>
          </TooltipProvider>
        </App>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  const url = await screen.findByLabelText<HTMLInputElement>("Request URL");
  return { id: made.id, url };
}

const sendButton = () => screen.getByRole("button", { name: "Send" });
const responsePane = () => within(document.querySelector<HTMLElement>(".rq-resp-pane")!);
const sentToEngine = () => core.mock.calls.filter(([op]) => op === "send").map(([, input]) => input as { spec: Record<string, any>; vars: Record<string, string> });

beforeEach(async () => {
  core.mockReset();
  stubFetch({ "GET /api/me": signedOutMe() });
  // jsdom has no canvas; the editor falls back to an estimate for the title's width.
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.resetModules();
  api = await import("../../api");
});

describe("request editor: Send", () => {
  it("sends the request as edited, without saving it, and shows the response", async () => {
    core.mockResolvedValue({ result: ok });
    const { id, url } = await open({ name: "List users", url: "https://x.test/users", folder: "Scratch" });
    expect(url.value).toBe("https://x.test/users");
    expect(responsePane().getByText(/Send the request to see the response/)).toBeTruthy();
    expect(screen.getByText("Saved")).toBeTruthy();

    // Edit the address and add a query parameter in the Params table.
    fireEvent.change(url, { target: { value: "https://x.test/people" } });
    const blank = screen.getAllByRole("row").at(-1)!;
    fireEvent.change(within(blank).getByLabelText("Key"), { target: { value: "limit" } });
    fireEvent.change(within(screen.getAllByRole("row")[1]).getByLabelText("Value"), { target: { value: "20" } });
    await screen.findByText("Unsaved");

    fireEvent.click(sendButton());

    await waitFor(() => expect(sentToEngine()).toHaveLength(1));
    const [{ spec, vars }] = sentToEngine();
    expect(spec).toMatchObject({
      method: "GET",
      url: "https://x.test/people",
      params: [{ key: "limit", value: "20", description: "", enabled: true }],
      headers: [],
      bodyMode: "none",
      info: { requestName: "List users", requestId: id },
    });
    // The active environment's variables go with it.
    expect(vars).toEqual({ base_url: "https://api.github.com" });

    // The response: status, time, size and the body (pretty-printed JSON).
    expect(await responsePane().findByText("200 OK")).toBeTruthy();
    expect(responsePane().getByText("42 ms")).toBeTruthy();
    expect(responsePane().getByText("17 B")).toBeTruthy();
    expect(responsePane().getByTestId("code-editor").textContent).toBe(JSON.stringify({ users: ["ada"] }, null, 2));
    expect(sendButton().hasAttribute("disabled")).toBe(false);

    // Sending is not saving.
    expect(screen.getByText("Unsaved")).toBeTruthy();
    await expect(api.get(`/api/requests/${id}`)).resolves.toMatchObject({ url: "https://x.test/users", params: [] });
    // And it is in the history.
    await expect(api.get<unknown[]>("/api/history")).resolves.toEqual([expect.objectContaining({ requestId: id, status: 200 })]);
  });

  it("sends when Enter is pressed in the address field", async () => {
    core.mockResolvedValue({ result: ok });
    const { url } = await open({ name: "Ping", url: "https://x.test/ping" });
    fireEvent.keyDown(url, { key: "Enter" });
    expect(await responsePane().findByText("200 OK")).toBeTruthy();
    expect(sentToEngine()[0].spec.url).toBe("https://x.test/ping");
  });

  describe("while a request is in flight (design/interaction.md section 6)", () => {
    // Timers are faked only once the page is open: IndexedDB and the page's first load run on
    // real ones. setImmediate stays real for fake-indexeddb.
    const fakeTimers = () => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
    afterEach(() => vi.useRealTimers());
    /** Moves the clock on and lets the promises it settles run. */
    const tick = async (ms: number) => {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });
    };
    const progressShown = () => ({
      sending: !!responsePane().queryByText(/Sending…/),
      skeleton: !!responsePane().queryByTestId("response-skeleton"),
      spinner: !!document.querySelector(".rq-spin"),
    });
    const none = { sending: false, skeleton: false, spinner: false };
    const cancel = () => screen.getByRole("button", { name: "Cancel" });

    it("turns Send into Cancel at once, shows progress only after 150 ms, and sends only once", async () => {
      let finish!: (v: unknown) => void;
      core.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
      const { url } = await open({ name: "Slow", url: "https://x.test/slow" });
      expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
      fakeTimers();
      fireEvent.click(sendButton());
      await tick(0);

      // 0 ms: the slot holds Cancel, enabled and with no spinner; Send is gone from view.
      expect(cancel().hasAttribute("disabled")).toBe(false);
      expect(cancel().closest(".rq-send-slot")).toBeTruthy();
      // No X: the leading-icon slot is kept empty, so the label doesn't move when the spinner fills it.
      expect(cancel().querySelector("svg")).toBeNull();
      expect(cancel().querySelector(".rq-send-icon")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
      expect(progressShown()).toEqual(none);
      await tick(149);
      expect(progressShown()).toEqual(none);
      expect(responsePane().getByText(/Send the request to see the response/)).toBeTruthy();

      // 150 ms: the spinner in Cancel and in the meta line, "Sending…", and the six bars.
      await tick(1);
      expect(responsePane().getByText("Sending…")).toBeTruthy();
      expect(cancel().querySelector(".rq-spin")).toBeTruthy();
      expect(responsePane().getByTestId("response-skeleton").children).toHaveLength(6);
      expect(responsePane().queryByRole("button", { name: "Cancel" })).toBeNull();

      // No second send: not from the hidden Send, Enter or Cmd+Enter.
      fireEvent.click(document.querySelector<HTMLButtonElement>("button.rq-send:not(.rq-send--cancel)")!);
      fireEvent.keyDown(url, { key: "Enter" });
      fireEvent.keyDown(window, { key: "Enter", metaKey: true });
      finish({ result: ok });
      await tick(0);
      expect(responsePane().getByText("200 OK")).toBeTruthy();
      expect(progressShown()).toEqual(none);
      expect(sendButton().hasAttribute("disabled")).toBe(false);
      expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
      expect(sentToEngine()).toHaveLength(1);
    });

    it("moves focus to Cancel and back only when Send had keyboard focus", async () => {
      const slow = () => {
        let finish!: (v: unknown) => void;
        core.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
        return (v: unknown) => finish(v);
      };
      await open({ name: "Focus", url: "https://x.test/focus" });
      fakeTimers();

      // Keyboard: jsdom counts any focus as visible, as a browser does after Tab.
      let finish = slow();
      sendButton().focus();
      fireEvent.click(sendButton());
      await tick(0);
      expect(document.activeElement).toBe(cancel());
      finish({ result: ok });
      await tick(0);
      expect(document.activeElement).toBe(sendButton());

      // Mouse: the browser doesn't mark the clicked Send as focus-visible, so focus stays put.
      const matches = Element.prototype.matches;
      const spy = vi.spyOn(Element.prototype, "matches").mockImplementation(function (this: Element, sel: string) {
        return sel === ":focus-visible" ? false : matches.call(this, sel);
      });
      finish = slow();
      sendButton().focus();
      fireEvent.click(sendButton());
      await tick(0);
      expect(document.activeElement).not.toBe(cancel());
      finish({ result: ok });
      await tick(0);
      spy.mockRestore();
    });

    it("shows a response that comes back within 150 ms with no spinner or skeleton at any point", async () => {
      core.mockImplementation(() => new Promise((resolve) => setTimeout(() => resolve({ result: ok }), 100)));
      await open({ name: "Quick", url: "https://x.test/quick" });
      fakeTimers();
      fireEvent.click(sendButton());
      for (let t = 0; t < 100; t += 10) {
        await tick(10);
        expect(progressShown()).toEqual(none);
      }
      expect(responsePane().getByText("200 OK")).toBeTruthy();
      await tick(500);
      expect(progressShown()).toEqual(none);
      expect(responsePane().getByText("200 OK")).toBeTruthy();
    });

    /** A send that waits for finish(), and rejects as the real engine does when it is cancelled. */
    const slowSend = () => {
      const call: { finish: (v: unknown) => void } = { finish: () => {} };
      core.mockImplementationOnce((_op: string, _input: unknown, signal?: AbortSignal) => new Promise((resolve, reject) => {
        call.finish = resolve;
        signal?.addEventListener("abort", () => reject(new DOMException("The operation was aborted.", "AbortError")), { once: true });
      }));
      return call;
    };

    it("after Cancel says how long it ran, stops the clock and shows the idle text (#473)", async () => {
      await open({ name: "Cancel me", url: "https://x.test/slow" });
      const call = slowSend();
      fakeTimers();
      fireEvent.click(sendButton());
      await tick(3249);
      expect(responsePane().getByText("Sending… 3.2 s")).toBeTruthy();
      fireEvent.click(cancel());
      await tick(0);
      const text = responsePane().getByText("Cancelled after 3.2 s.");
      expect(text.style.color).toBe("var(--rq-dim)");
      expect(responsePane().getByText(/Send the request to see the response/)).toBeTruthy();
      expect(progressShown()).toEqual(none);
      expect(sendButton().hasAttribute("disabled")).toBe(false);
      expect(screen.queryByRole("alert")).toBeNull();
      // The time does not keep counting, and a late answer is not shown.
      await tick(5000);
      expect(responsePane().getByText("Cancelled after 3.2 s.")).toBeTruthy();
      call.finish({ result: ok });
      await tick(0);
      expect(responsePane().queryByText("200 OK")).toBeNull();
      expect(responsePane().getByText("Cancelled after 3.2 s.")).toBeTruthy();
    });

    it("after Cancel keeps the previous response undimmed, and the next send clears the cancelled text (#473)", async () => {
      core.mockResolvedValueOnce({ result: ok });
      await open({ name: "Cancel again", url: "https://x.test/again" });
      fireEvent.click(sendButton());
      expect(await responsePane().findByText("200 OK")).toBeTruthy();

      slowSend();
      fakeTimers();
      fireEvent.click(sendButton());
      await tick(2000);
      fireEvent.click(cancel());
      await tick(0);
      expect(responsePane().getByText("Cancelled after 2.0 s.")).toBeTruthy();
      expect(responsePane().getByTestId("response-content").style.opacity).toBe("1");
      expect(JSON.parse(responsePane().getByTestId("code-editor").textContent!)).toEqual(JSON.parse(ok.body));

      core.mockResolvedValueOnce({ result: { ...ok, status: 201, statusText: "Created" } });
      fireEvent.click(sendButton());
      await tick(0);
      expect(responsePane().getByText("201 Created")).toBeTruthy();
      expect(responsePane().queryByText(/Cancelled after/)).toBeNull();
    });

    it("keeps the previous response, dimmed to 0.4 after 150 ms, until the next one replaces it", async () => {
      core.mockResolvedValueOnce({ result: ok });
      await open({ name: "Again", url: "https://x.test/again" });
      fireEvent.click(sendButton());
      expect(await responsePane().findByText("200 OK")).toBeTruthy();
      const content = () => responsePane().getByTestId("response-content");
      // The tab counts are the previous response's data too; the labels and the meta are not.
      const headersCount = () => responsePane().getByTestId("response-count");
      const headersTab = () => responsePane().getByRole("tab", { name: /Headers/ });
      expect(content().style.opacity).toBe("1");
      expect(headersCount().textContent).toBe("1");
      expect(headersCount().style.opacity).toBe("1");

      let finish!: (v: unknown) => void;
      core.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
      fakeTimers();
      fireEvent.click(sendButton());
      await tick(100);
      expect(content().style.opacity).toBe("1");
      expect(responsePane().getByText("200 OK")).toBeTruthy();
      await tick(50);
      expect(content().style.opacity).toBe("0.4");
      expect(content().style.transition).toBe("opacity var(--rq-dur-1)");
      expect(headersCount().style.opacity).toBe("0.4");
      expect(headersCount().style.transition).toBe("opacity var(--rq-dur-1)");
      expect(headersTab().style.opacity).toBe("");
      expect(headersTab().hasAttribute("disabled")).toBe(false);
      expect(responsePane().getByText("Sending…")).toBeTruthy();
      expect(responsePane().queryByTestId("response-skeleton")).toBeNull();
      expect(responsePane().getByTestId("code-editor")).toBeTruthy();

      // The new response replaces it in one step: no fade back.
      finish({ result: { ...ok, status: 201, statusText: "Created" } });
      await tick(0);
      expect(responsePane().getByText("201 Created")).toBeTruthy();
      expect(content().style.opacity).toBe("1");
      expect(content().style.transition).toBe("none");
      expect(headersCount().style.opacity).toBe("1");
      expect(headersCount().style.transition).toBe("none");
    });
  });

  it("shows the response's headers on the Headers tab", async () => {
    core.mockResolvedValue({ result: ok });
    await open({ name: "Ping", url: "https://x.test/ping" });
    fireEvent.click(sendButton());
    await responsePane().findByText("200 OK");
    fireEvent.click(responsePane().getByRole("tab", { name: /Headers/ }));
    expect(responsePane().getByText("Content-Type")).toBeTruthy();
    expect(responsePane().getByText("application/json")).toBeTruthy();
  });

  it("shows an error status for a 500 answer", async () => {
    core.mockResolvedValue({ result: { ...ok, status: 500, statusText: "Internal Server Error", body: "boom" } });
    await open({ name: "Broken", url: "https://x.test/broken" });
    fireEvent.click(sendButton());
    expect(await responsePane().findByText("500 Internal Server Error")).toBeTruthy();
    expect(responsePane().getByTestId("code-editor").textContent).toBe("boom");
  });

  it("says the request didn't complete when nothing came back", async () => {
    core.mockResolvedValue({ result: { status: 0, statusText: "", durationMs: 3, sizeBytes: 0, url: "https://nowhere.test/", method: "GET", headers: null, requestHeaders: null, timeline: null, body: "", error: "Failed to fetch." } });
    await open({ name: "Nowhere", url: "https://nowhere.test/" });
    fireEvent.click(sendButton());
    expect(await responsePane().findByText("The request didn't complete")).toBeTruthy();
    expect(responsePane().getByText(/^Failed to fetch\. My workspace sends from this browser/)).toBeTruthy();
    expect(responsePane().getByText("Error")).toBeTruthy();
  });

  it("shows Requara's own refusal as a message and leaves the response empty", async () => {
    core.mockRejectedValue(new CoreError(400, "The URL isn't valid"));
    await open({ name: "Bad", url: "::" });
    fireEvent.click(sendButton());
    expect(await screen.findByText("The URL isn't valid")).toBeTruthy();
    expect(responsePane().getByText(/Send the request to see the response/)).toBeTruthy();
    await waitFor(() => expect(sendButton().hasAttribute("disabled")).toBe(false));
  });
});

// #548: a viewer (canEdit false) of a team workspace can't change the request Settings.
describe("request editor: Settings as a viewer or an editor", () => {
  /** Signed in with canEdit as given, on a saved request; every other server call answers empty. */
  async function openSignedIn(canEdit: boolean) {
    const saved = requestDoc({ id: "r1", settings: { followRedirects: true, verifySSL: true, encodeURL: true, timeoutMs: 5000 } });
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const path = String(input).split("?")[0];
      const method = (init.method ?? "GET").toUpperCase();
      if (path === "/api/me") return json({ id: "u1", email: "alex@example.com", name: "Alex", workspaceId: "ws1", prefs: {}, canEdit });
      if (method === "GET" && path === "/api/requests/r1") return json(saved);
      if (method === "GET" && path === "/api/environments") return json({ items: [], activeId: "" });
      // A send stays in flight until it is cancelled, so "Sending" stays on screen.
      if (method === "POST" && path === "/api/requests/r1/send")
        return new Promise<Response>((_, reject) =>
          init.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))),
        );
      if (method === "GET") return json([]);
      return json({});
    });
    vi.stubGlobal("fetch", fetchMock);
    vi.resetModules();
    const { default: Requests } = await import("./Requests");
    const { App } = await import("../../ui/kit");
    const { TooltipProvider } = await import("../../ui");
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter initialEntries={["/requests/r1"]}>
          <App>
            <TooltipProvider>
              <Routes>
                <Route path="/requests/:id?" element={<Requests />} />
              </Routes>
            </TooltipProvider>
          </App>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Request URL").value).toBe(saved.url));
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Settings" }));
    fireEvent.click(screen.getByRole("tab", { name: "Settings" }));
    await screen.findByText("Follow redirects");
    return { switches: screen.getAllByRole("switch"), timeout: screen.getByPlaceholderText<HTMLInputElement>(/^\d+$/) };
  }

  it("locks the three switches and the timeout for a viewer, and a click changes nothing", async () => {
    const { switches, timeout } = await openSignedIn(false);
    await waitFor(() => expect(switches.every((s) => s.hasAttribute("disabled"))).toBe(true));
    expect(switches).toHaveLength(3);
    for (const s of switches) {
      fireEvent.click(s);
      expect(s.getAttribute("aria-checked")).toBe("true");
    }
    expect(timeout.readOnly).toBe(true);
    expect(timeout.disabled).toBe(false);
    expect(timeout.value).toBe("5000");
    expect(screen.queryByText("Unsaved")).toBeNull();
  });

  it("keeps the switches and the timeout live for an editor", async () => {
    const { switches, timeout } = await openSignedIn(true);
    await waitFor(() => expect(screen.getByRole("button", { name: /^Method / }).hasAttribute("disabled")).toBe(false));
    expect(switches.some((s) => s.hasAttribute("disabled"))).toBe(false);
    expect(timeout.readOnly).toBe(false);
    fireEvent.click(switches[0]);
    expect(switches[0].getAttribute("aria-checked")).toBe("false");
    expect(await screen.findByText("Unsaved")).toBeTruthy();
  });

  // #711: an out-of-range timeout is checked on blur and on Send, never while typing, and is not saved or sent.
  it("shows the timeout error on blur, not while typing, and blocks Send", async () => {
    const { timeout } = await openSignedIn(true);
    fireEvent.change(timeout, { target: { value: "50" } });
    expect(timeout.getAttribute("aria-invalid")).toBeNull();
    expect(screen.queryByText(/Enter 100 to 300000 ms/)).toBeNull();
    fireEvent.blur(timeout);
    expect(timeout.getAttribute("aria-invalid")).toBe("true");
    expect(timeout.getAttribute("aria-describedby")).toBe("request-timeout-error");
    expect(screen.getByText(/Enter 100 to 300000 ms/).id).toBe("request-timeout-error");
    expect(timeout.value).toBe("50");
    fireEvent.change(timeout, { target: { value: "1500" } });
    expect(screen.queryByText(/Enter 100 to 300000 ms/)).toBeNull();
    expect(timeout.getAttribute("aria-invalid")).toBeNull();
  });

  // #712: letters are kept in the field and are invalid, not a silent default.
  it("keeps typed letters in the timeout and shows the error on blur", async () => {
    const { timeout } = await openSignedIn(true);
    fireEvent.change(timeout, { target: { value: "abc" } });
    expect(timeout.value).toBe("abc");
    fireEvent.blur(timeout);
    expect(timeout.getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByText(/Enter 100 to 300000 ms/)).toBeTruthy();
    fireEvent.change(timeout, { target: { value: "" } });
    expect(timeout.value).toBe("");
    expect(screen.queryByText(/Enter 100 to 300000 ms/)).toBeNull();
  });

  it("rejects a non-integer timeout, saves nothing, and a valid edit after the error writes it", async () => {
    const { timeout } = await openSignedIn(true);
    fireEvent.change(timeout, { target: { value: "12.5" } });
    fireEvent.blur(timeout);
    expect(timeout.getAttribute("aria-invalid")).toBe("true");
    expect(screen.queryByText("Unsaved")).toBeNull();
    fireEvent.change(timeout, { target: { value: "500" } });
    fireEvent.blur(timeout);
    expect(screen.queryByText(/Enter 100 to 300000 ms/)).toBeNull();
    expect(timeout.getAttribute("aria-invalid")).toBeNull();
    expect(timeout.value).toBe("500");
    expect(await screen.findByText("Unsaved")).toBeTruthy();
  });

  it("blocks Send with an out-of-range timeout and keeps the error on Settings", async () => {
    const { timeout } = await openSignedIn(true);
    fireEvent.change(timeout, { target: { value: "300001" } });
    fireEvent.blur(timeout);
    fireEvent.keyDown(window, { key: "Enter", metaKey: true });
    await waitFor(() => expect(screen.getByText(/Enter 100 to 300000 ms/)).toBeTruthy());
    await new Promise((r) => setTimeout(r, 400));
    expect(screen.queryByText(/Sending/)).toBeNull();
    // Control: the same shortcut sends once the timeout is valid, so the blocked result above is the guard's doing.
    fireEvent.change(timeout, { target: { value: "1500" } });
    fireEvent.blur(timeout);
    fireEvent.keyDown(window, { key: "Enter", metaKey: true });
    expect(await screen.findByText(/Sending…/)).toBeTruthy();
  });
});
