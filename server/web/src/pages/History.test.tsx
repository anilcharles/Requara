import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryItem } from "../api";
import { callsTo, json, signedInMe, stubFetch } from "../test/helpers";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";
import History from "./History";

// The response pane has its own tests, and its code editor doesn't run in jsdom.
vi.mock("./requests/ResponsePane", () => ({ default: ({ result }: { result: { body: string } }) => <div data-testid="pane">{result.body}</div> }));

const item = (over: Partial<HistoryItem> = {}): HistoryItem => ({
  id: "h1", requestId: "r1", method: "GET", url: "https://x.test/users", status: 200, durationMs: 12, sizeBytes: 2, envName: "Dev", error: "", createdAt: new Date().toISOString(), ...over,
});
const broken = () => json({ error: "Something went wrong" }, 500);

type Routes_ = Parameters<typeof stubFetch>[0];
function open(routes: Routes_) {
  const fetchMock = stubFetch({
    "GET /api/me": signedInMe,
    "GET /api/environments": () => json({ activeId: "", items: [{ id: "e1", name: "Dev", isGlobal: false }, { id: "g", name: "Global", isGlobal: true }] }),
    ...routes,
  });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <App>
        <TooltipProvider>
        <MemoryRouter initialEntries={["/history"]}>
          <Routes>
            <Route path="/history" element={<History />} />
            <Route path="/requests/:id" element={<div>the request screen</div>} />
          </Routes>
        </MemoryRouter>
        </TooltipProvider>
      </App>
    </QueryClientProvider>,
  );
  return fetchMock;
}
const search = () => screen.getByPlaceholderText("Filter by URL or status");
const clearButton = () => screen.getByRole("button", { name: "Clear history" }) as HTMLButtonElement;
async function pick(current: string, option: string) {
  const trigger = screen.getByText(current).closest("button")!;
  fireEvent.keyDown(trigger, { key: "Enter" });
  fireEvent.click(await screen.findByText(option));
}

beforeEach(() => localStorage.setItem("requara.workspace", "ws1"));

describe("History list", () => {
  it("groups the requests by day and marks a failed send", async () => {
    const old = new Date(Date.now() - 24 * 3600_000).toISOString();
    open({ "GET /api/history": () => json([item(), item({ id: "h2", status: 0, error: "no such host", url: "https://nohost.test/a" }), item({ id: "h3", url: "https://x.test/old", createdAt: old })]) });
    await screen.findByText("https://x.test/users");
    expect(screen.getAllByText("Today")).toHaveLength(1);
    expect(screen.getAllByText("Yesterday")).toHaveLength(1);
    expect(screen.getByText("Failed")).toBeTruthy();
  });

  it("sends every filter together", async () => {
    const f = open({ "GET /api/history": () => json([item()]) });
    await screen.findByText("https://x.test/users");
    fireEvent.change(search(), { target: { value: "a&b" } });
    await pick("All methods", "POST");
    await pick("All statuses", "Failed to send");
    await pick("All environments", "Dev");
    await waitFor(() => expect(callsTo(f, "/api/history").at(-1)!.url).toBe("/api/history?q=a%26b&method=POST&status=error&env=Dev"));
  });

  it("says nothing was sent only when the history is empty", async () => {
    open({ "GET /api/history": () => json([]) });
    expect(await screen.findByText(/Nothing sent yet/)).toBeTruthy();
    expect(clearButton().disabled).toBe(true);
  });

  it("says the filter matches nothing, keeps Clear history on, and clears the filters", async () => {
    open({ "GET /api/history": (url) => json(url.includes("q=zzz") ? [] : [item()]) });
    await screen.findByText("https://x.test/users");
    fireEvent.change(search(), { target: { value: "zzz" } });
    expect(await screen.findByText("No requests match “zzz”.")).toBeTruthy();
    expect(screen.queryByText(/Nothing sent yet/)).toBeNull();
    expect(clearButton().disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(await screen.findByText("https://x.test/users")).toBeTruthy();
    expect((search() as HTMLInputElement).value).toBe("");
  });

  it("says the history didn't load, and retries", async () => {
    let up = false;
    open({ "GET /api/history": () => (up ? json([item()]) : broken()) });
    expect((await screen.findByRole("alert")).textContent).toContain("Couldn't load your historySomething went wrong");
    expect(screen.queryByText(/Nothing sent yet/)).toBeNull();
    up = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("https://x.test/users")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("clearing the history", () => {
  const confirm = async () => {
    await screen.findByText("https://x.test/users");
    fireEvent.click(clearButton());
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Clear" }));
  };

  it("asks first, then deletes and shows the empty list", async () => {
    let rows = [item()];
    const f = open({ "GET /api/history": () => json(rows), "DELETE /api/history": () => ((rows = []), new Response(null, { status: 204 })) });
    await screen.findByText("https://x.test/users");
    fireEvent.click(clearButton());
    expect((await screen.findByRole("dialog")).textContent).toContain("This deletes every request you sent");
    expect(callsTo(f, "/api/history").some((c) => c.init.method === "DELETE")).toBe(false);
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Clear" }));
    expect(await screen.findByText(/Nothing sent yet/)).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("says so when it fails, and keeps the list", async () => {
    open({ "GET /api/history": () => json([item()]), "DELETE /api/history": broken });
    await confirm();
    expect(await screen.findByText("Couldn't clear your history. Something went wrong.")).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByText("https://x.test/users")).toBeTruthy();
  });
});

describe("the response panel", () => {
  const result = { status: 200, statusText: "OK", durationMs: 12, sizeBytes: 2, requestHeaders: [], headers: [], body: "the body", truncated: false, timeline: [], tests: null, logs: null, url: "https://x.test/users", method: "GET" };
  const openRow = async () => fireEvent.keyDown((await screen.findByText("https://x.test/users")).closest("tr")!, { key: "Enter" });

  it("opens from the keyboard, and goes to the request", async () => {
    open({ "GET /api/history": () => json([item()]), "GET /api/history/h1": () => json({ requestId: "r1", result }) });
    await openRow();
    expect((await screen.findByTestId("pane")).textContent).toBe("the body");
    fireEvent.click(screen.getByRole("button", { name: "Open request" }));
    expect(await screen.findByText("the request screen")).toBeTruthy();
  });

  it("offers no Open request for a deleted request", async () => {
    open({ "GET /api/history": () => json([item()]), "GET /api/history/h1": () => json({ requestId: null, result }) });
    await openRow();
    await screen.findByTestId("pane");
    expect(screen.queryByRole("button", { name: "Open request" })).toBeNull();
  });

  it("says the entry is gone (cleared in another tab, say) instead of opening empty", async () => {
    open({ "GET /api/history": () => json([item()]), "GET /api/history/h1": () => json({ error: "Not found" }, 404) });
    await openRow();
    expect((await screen.findByRole("alert")).textContent).toBe("This request isn't in the history anymore.");
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("retries when the response didn't load", async () => {
    let up = false;
    open({ "GET /api/history": () => json([item()]), "GET /api/history/h1": () => (up ? json({ requestId: "r1", result }) : broken()) });
    await openRow();
    expect((await screen.findByRole("alert")).textContent).toContain("Couldn't load this requestSomething went wrong");
    up = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByTestId("pane")).toBeTruthy();
  });
});
