import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { signedOutMe, stubFetch } from "../../test/helpers";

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
  core: (op: string, input: unknown) => core(op, input),
  CoreError,
  warmCore: () => {},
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

  it("shows Sending… with a Cancel button while it waits, and sends only once", async () => {
    let finish!: (v: unknown) => void;
    core.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
    await open({ name: "Slow", url: "https://x.test/slow" });
    fireEvent.click(sendButton());
    expect(await responsePane().findByText("Sending…")).toBeTruthy();
    expect(responsePane().getByRole("button", { name: "Cancel" })).toBeTruthy();
    const busy = document.querySelector<HTMLButtonElement>("button.rq-send")!;
    expect(busy.disabled).toBe(true);
    fireEvent.click(busy);
    fireEvent.keyDown(screen.getByLabelText("Request URL"), { key: "Enter" });
    finish({ result: ok });
    expect(await responsePane().findByText("200 OK")).toBeTruthy();
    expect(sentToEngine()).toHaveLength(1);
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
