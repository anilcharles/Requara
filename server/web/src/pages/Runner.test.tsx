import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import Runner, { parseCSV } from "./Runner";

// Signed in to a team workspace: every call goes through fetch, which these tests answer.
type Sent = { id: string; body: any; signal?: AbortSignal | null };
type Answer = Record<string, unknown> | "hang" | "fail";
const ok = { status: 200, durationMs: 10, tests: [] };
const collections = [
  { id: "c1", kind: "collection", name: "Orders", folders: [{ name: "", requests: [{ id: "r1", name: "List orders", method: "GET" }, { id: "r2", name: "Add order", method: "POST" }, { id: "ws", name: "Live", method: "WS" }] }] },
  { id: "c2", kind: "collection", name: "Users", folders: [{ name: "", requests: [{ id: "r3", name: "List users", method: "GET" }] }] },
];

async function open(answers: Record<string, Answer> = {}, cols: () => Response = () => Response.json(collections)) {
  const sent: Sent[] = [];
  vi.stubGlobal("fetch", (url: string, init: RequestInit = {}) => {
    const path = String(url);
    if (path === "/api/me") return Promise.resolve(Response.json({ id: "u1", workspaceId: "w1", canEdit: true, prefs: {} }));
    if (path === "/api/collections") return Promise.resolve(cols());
    if (path.startsWith("/api/environments")) return Promise.resolve(Response.json({ activeId: "e1", items: [{ id: "e1", name: "Staging", isGlobal: false }] }));
    const id = path.match(/^\/api\/requests\/([^/]+)\/send$/)?.[1];
    if (!id) return Promise.resolve(Response.json({}));
    sent.push({ id, body: JSON.parse(String(init.body)), signal: init.signal });
    const a = answers[id] ?? ok;
    if (a === "fail") return Promise.resolve(Response.json({ error: "Request not found" }, { status: 404 }));
    if (a === "hang") return new Promise<Response>((_, reject) => init.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError"))));
    return Promise.resolve(Response.json({ result: a }));
  });
  const router = createMemoryRouter([{ path: "/runner/:id", element: <Runner /> }, { path: "*", element: <div>Elsewhere</div> }], { initialEntries: ["/runner/c1"] });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { sent, router };
}
const start = async () => fireEvent.click(await screen.findByRole("button", { name: "Run Orders" }));
const ended = () => screen.findByRole("button", { name: "Export results" });
const stat = (title: string) => screen.getByText(title).parentElement!.textContent;
const numbers = () => screen.getAllByRole("spinbutton");
const pause = (ms = 60) => act(() => new Promise((r) => setTimeout(r, ms)));
const upload = (name: string, text: string) => fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [new File([text], name)] } });

afterEach(() => vi.unstubAllGlobals());

describe("running a collection", () => {
  it("sends the HTTP requests in order with the active environment", async () => {
    const { sent } = await open();
    await start();
    await ended();
    expect(sent.map((s) => s.id)).toEqual(["r1", "r2"]);
    expect(sent[0].body.environmentId).toBe("e1");
    expect(screen.getByText(/2 of 2 requests/)).toBeTruthy();
  });

  it("leaves out an unchecked request", async () => {
    const { sent } = await open();
    fireEvent.click(await screen.findByRole("checkbox", { name: /List orders/ }));
    await start();
    await ended();
    expect(sent.map((s) => s.id)).toEqual(["r2"]);
  });

  it("sends each row of a data file", async () => {
    const { sent } = await open();
    await screen.findByRole("button", { name: "Run Orders" });
    upload("skus.csv", "sku\nA1\nB2\n");
    await screen.findByText("skus.csv: 2 rows");
    await start();
    await ended();
    expect(sent.map((s) => s.body.data.sku)).toEqual(["A1", "A1", "B2", "B2"]);
  });

  it("keeps the finished run's totals when the settings change after it", async () => {
    await open();
    await start();
    await ended();
    fireEvent.change(numbers()[0], { target: { value: "5" } });
    expect(screen.getByText(/2 of 2 requests/)).toBeTruthy();
    expect(screen.queryByText("#1")).toBeNull();
  });
});

describe("stopping a run", () => {
  it("cancels a request that doesn't answer", async () => {
    const { sent } = await open({ r1: "hang" });
    await start();
    await waitFor(() => expect(sent).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await screen.findByRole("button", { name: "Run Orders" });
    expect(sent).toHaveLength(1);
  });

  it("doesn't wait for the delay between iterations", async () => {
    const { sent } = await open();
    await screen.findByRole("button", { name: "Run Orders" });
    fireEvent.change(numbers()[0], { target: { value: "2" } });
    fireEvent.change(numbers()[1], { target: { value: "60000" } });
    await start();
    await waitFor(() => expect(sent).toHaveLength(2));
    await pause();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await screen.findByRole("button", { name: "Run Orders" });
    expect(sent).toHaveLength(2);
  });

  it("stops sending when the page is left", async () => {
    const { sent, router } = await open();
    await screen.findByRole("button", { name: "Run Orders" });
    fireEvent.change(numbers()[0], { target: { value: "3" } });
    fireEvent.change(numbers()[1], { target: { value: "300" } });
    await start();
    await waitFor(() => expect(sent).toHaveLength(2));
    await act(() => router.navigate("/history"));
    await pause(450);
    expect(sent).toHaveLength(2);
  });

  it("doesn't show one collection's results under another", async () => {
    const { router } = await open();
    await start();
    await ended();
    await act(() => router.navigate("/runner/c2"));
    await screen.findByRole("button", { name: "Run Users" });
    expect(screen.getByText("Results show up here")).toBeTruthy();
  });
});

describe("failures in a run", () => {
  it("counts and shows a script that throws", async () => {
    await open({ r1: { ...ok, scriptError: "Tests: boom is not defined" } });
    await start();
    await ended();
    expect(screen.getByText("Tests: boom is not defined")).toBeTruthy();
    expect(stat("Errors")).toBe("Errors1");
  });

  it("goes on after an error, and stops at the first one when asked", async () => {
    const { sent } = await open({ r1: "fail" });
    await start();
    await ended();
    expect(screen.getByText("Request not found")).toBeTruthy();
    expect(sent).toHaveLength(2);
    fireEvent.click(screen.getByRole("checkbox", { name: "Stop at the first failure" }));
    await start();
    await ended();
    expect(sent).toHaveLength(3);
  });

  it("averages only the requests that got a response", async () => {
    await open({ r1: "fail", r2: { ...ok, durationMs: 40 } });
    await start();
    await ended();
    expect(stat("Avg response")).toBe("Avg response40ms");
  });

  it("says why when the collections can't be loaded", async () => {
    let down = true;
    await open({}, () => (down ? Response.json({ error: "The database is down" }, { status: 503 }) : Response.json(collections)));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't load this collection");
    expect(screen.getByRole("heading", { name: "Run collection" })).toBeTruthy();
    expect(alert.textContent).toContain("The database is down");
    down = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Run Orders" })).toBeTruthy();
  });
});

describe("data files", () => {
  it("reads quotes, escaped quotes, commas and CRLF", () => {
    expect(parseCSV('a, b\r\n"x, ""y""",2\r\n\r\n3')).toEqual([{ a: 'x, "y"', b: "2" }, { a: "3", b: "" }]);
  });

  it.each(["[null]", "[1, 2]", '{"a": 1}'])("refuses JSON that isn't an array of objects: %s", async (text) => {
    await open();
    await screen.findByRole("button", { name: "Run Orders" });
    upload("rows.json", text);
    expect(await screen.findByText("A JSON data file is an array of objects")).toBeTruthy();
  });
});

describe("with a keyboard or screen reader", () => {
  it("names the settings and links each result to its request", async () => {
    await open();
    await start();
    await ended();
    expect(screen.getByRole("button", { name: "Environment Staging" })).toBeTruthy();
    expect(screen.getByRole("spinbutton", { name: "Iterations" })).toBeTruthy();
    expect(screen.getByRole("spinbutton", { name: "Delay" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "List orders" }).getAttribute("href")).toBe("/requests/r1");
  });
});
