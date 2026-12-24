import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Monitor } from "../api";
import { callsTo, json, signedInMe, signedOutMe, stubFetch } from "../test/helpers";

vi.mock("../personal/core", () => ({ core: vi.fn(), CoreError: class extends Error {}, warmCore: () => {}, engineStarted: () => true, onEngineStarted: () => () => {}, MOCK_BASE: "https://mock.requara.local" }));

const mon = (id: string, name: string, over: Partial<Monitor> = {}): Monitor => ({
  id, name, target: "c1", targetName: "Checkout", environmentId: null, intervalMin: 60, enabled: true, notify: "",
  nextRunAt: "2026-01-02T10:00:00Z", lastRunAt: null, lastFailed: null, lastErrors: null, lastPassed: null, ...over,
});
const two = [mon("m1", "Health"), mon("m2", "Orders", { enabled: false, intervalMin: 5, lastRunAt: "2026-01-01T10:00:00Z", lastFailed: 1, lastErrors: 0, lastPassed: 2 })];
const run = { id: "run1", startedAt: "2026-01-01T10:00:00Z", durationMs: 1200, requests: 1, passed: 2, failed: 0, errors: 0, results: [{ requestId: "r1", name: "Ping", method: "GET", url: "", status: 0, durationMs: 3, tests: null, error: "connection refused" }] };

/** Renders the page in a pane of that width (the full layout by default). */
async function open(routes: Parameters<typeof stubFetch>[0] = {}, width = 1200) {
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(width);
  const fetchMock = stubFetch({
    "GET /api/me": signedInMe(), "GET /api/monitors": json(two), "GET /api/environments": json({ items: [], activeId: "" }),
    "GET /api/collections": json([{ id: "c1", name: "Checkout" }]), ...routes,
  });
  const api = await import("../api");
  await api.get("/api/me").catch(() => {});
  const { default: Monitors } = await import("./Monitors");
  const { App } = await import("../ui/kit");
  const { TooltipProvider } = await import("../ui");
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter><App><TooltipProvider><Monitors /></TooltipProvider></App></MemoryRouter>
    </QueryClientProvider>,
  );
  return fetchMock;
}
const row = (name: string) => within(screen.getByText(name).closest("tr")!);
const runButton = (name: string) => row(name).getByRole<HTMLButtonElement>("button", { name: "Run now" });

beforeEach(() => {
  // jsdom has no ResizeObserver; the width is read once on mount.
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  vi.resetModules();
});

describe("Monitors table layouts (#469)", () => {
  it.each([
    [944, 876, true, true],
    [943, 712, false, true],
    [776, 712, false, true],
    [775, 628, false, false],
    [599, 0, false, false],
  ])("at %i px", async (width, min, collection, buttons) => {
    await open({}, width);
    await screen.findByText("Health");
    expect(document.querySelector<HTMLElement>(".rq-mon-table")!.style.getPropertyValue("--rq-mon-min")).toBe(`${min}px`);
    expect(!!screen.queryByRole("columnheader", { name: "Collection" })).toBe(collection);
    expect(!!row("Health").queryByRole("button", { name: "Run now" })).toBe(buttons);
    expect(!!row("Health").queryByRole("button", { name: "More actions for Health" })).toBe(!buttons);
    expect(row("Health").getByRole("switch", { name: "Enabled: Health" })).toBeTruthy();
  });
});

describe("Monitors page", () => {
  it("shows schedule, last result and paused state", async () => {
    await open();
    await screen.findByText("Health");
    expect(row("Health").getByText("Hourly")).toBeTruthy();
    expect(row("Health").getByText("Not yet")).toBeTruthy();
    expect(row("Orders").getByText("Every 5 min")).toBeTruthy();
    expect(row("Orders").getByText("Paused")).toBeTruthy();
    expect(row("Orders").getByText(/Failed/)).toBeTruthy();
  });

  it("turns a monitor off", async () => {
    const m = await open({ "PATCH /api/monitors/m1": () => new Response(null, { status: 204 }) });
    fireEvent.click(await screen.findByRole("switch", { name: "Enabled: Health" }));
    await waitFor(() => expect(callsTo(m, "/api/monitors/m1")[0]?.body).toEqual({ enabled: false }));
  });

  it("deletes only after the dialog is confirmed", async () => {
    const m = await open({ "DELETE /api/monitors/m1": () => new Response(null, { status: 204 }) });
    fireEvent.click(await screen.findByRole("button", { name: "Delete Health" }));
    expect(screen.getByText("Delete Health?")).toBeTruthy();
    expect(callsTo(m, "/api/monitors/m1")).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(callsTo(m, "/api/monitors/m1")[0]?.init.method).toBe("DELETE"));
  });

  it("keeps Run now off for every monitor still running, not only the last one started", async () => {
    const done: Record<string, (r: Response) => void> = {};
    const hold = (id: string) => () => new Promise<Response>((r) => (done[id] = r));
    await open({ "POST /api/monitors/m1/run": hold("m1"), "POST /api/monitors/m2/run": hold("m2") });
    await screen.findByText("Health");
    fireEvent.click(runButton("Health"));
    await waitFor(() => expect(runButton("Health").disabled).toBe(true));
    fireEvent.click(runButton("Orders"));
    await waitFor(() => expect(runButton("Orders").disabled).toBe(true));
    expect(runButton("Health").disabled).toBe(true);
    done.m1(json(run));
    await screen.findByText("2 passed, 0 failed, 0 errors");
    await waitFor(() => expect(runButton("Health").disabled).toBe(false));
    expect(runButton("Orders").disabled).toBe(true);
    done.m2(json(run));
    await waitFor(() => expect(runButton("Orders").disabled).toBe(false));
  });

  it("opens the runs from the name, and a request with no tests still shows its error", async () => {
    await open({ "GET /api/monitors/m1/runs": json([run]) });
    fireEvent.click(await screen.findByRole("button", { name: "Health" }));
    const drawer = within(await screen.findByRole("dialog"));
    await drawer.findByText("Passed");
    fireEvent.click(drawer.getByRole("button", { name: /expand/i }));
    expect(drawer.getByText("connection refused")).toBeTruthy();
  });

  it("says the monitors didn't load instead of looking empty, and tries again", async () => {
    let up = false;
    await open({ "GET /api/monitors": () => (up ? json(two) : json({ error: "Something went wrong" }, 500)) });
    await screen.findByText("Couldn't load your monitors");
    expect(screen.queryByText("No monitors yet")).toBeNull();
    up = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByText("Health");
  });

  it("says the runs didn't load", async () => {
    await open({ "GET /api/monitors/m1/runs": json({ error: "Something went wrong" }, 500) });
    fireEvent.click(await screen.findByRole("button", { name: "Health" }));
    await screen.findByText("Couldn't load this monitor's runs");
  });

  it("explains where monitors run in My workspace", async () => {
    await open({ "GET /api/me": signedOutMe() });
    expect(screen.getByText("Monitors run on your organization's server")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "New monitor" })).toBeNull();
  });
});
