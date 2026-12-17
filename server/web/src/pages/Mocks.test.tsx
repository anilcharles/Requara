import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Mock, MockCall } from "../api";
import { callsTo, json, signedInMe, stubFetch } from "../test/helpers";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";
import Mocks, { DeleteMockDialog } from "./Mocks";

const mock: Mock = { id: "m1", name: "Payments sandbox", apiId: "a1", apiName: "Payments", apiVersion: "1.0", slug: "pay", url: "http://x/mock/pay", enabled: true, latencyMs: 0, errorRate: 0, callsToday: 0 };

function setup() {
  const fetchMock = vi.fn(async () => new Response(null, { status: 204 }));
  vi.stubGlobal("fetch", fetchMock);
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <DeleteMockDialog mock={mock} onClose={onClose} />
    </QueryClientProvider>,
  );
  return { fetchMock, onClose };
}

afterEach(() => vi.unstubAllGlobals());

describe("deleting a mock server", () => {
  it("says the call history is deleted too", () => {
    setup();
    expect(screen.getByText(/call history is deleted too/)).toBeTruthy();
  });

  it("sends DELETE on confirm and closes", async () => {
    const { fetchMock, onClose } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const calls = fetchMock.mock.calls as unknown as [string, RequestInit?][];
    expect(calls.some(([u, init]) => String(u).includes("/api/mocks/m1") && init?.method === "DELETE")).toBe(true);
  });

  it("sends nothing on cancel", () => {
    const { fetchMock, onClose } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

/** The page's live stream, driven by the test. */
class Stream {
  static last: Stream;
  onopen?: () => void;
  onerror?: () => void;
  onmessage?: (e: { data: string }) => void;
  closed = false;
  constructor(public url: string) {
    Stream.last = this;
  }
  close() {
    this.closed = true;
  }
  call(c: MockCall) {
    act(() => this.onmessage!({ data: JSON.stringify({ type: "mock_call", data: c }) }));
  }
}
const call = (id: number, over: Partial<MockCall> = {}): MockCall => ({ id, method: "GET", path: `/pay/${id}`, status: 200, mockName: "Payments sandbox", createdAt: "2026-01-01T10:00:00Z", ...over });
const broken = () => json({ error: "Something went wrong" }, 500);

async function openPage(routes: Parameters<typeof stubFetch>[0] = {}) {
  localStorage.setItem("requara.workspace", "ws1");
  vi.stubGlobal("EventSource", Stream);
  const fetchMock = stubFetch({
    "GET /api/me": signedInMe,
    "GET /api/mocks": () => json([mock]),
    "GET /api/mocks/calls": () => json([call(1)]),
    "GET /api/apis": () => json({ items: [{ id: "a1", name: "Payments", version: "1.0" }] }),
    "PATCH /api/mocks/m1": () => new Response(null, { status: 204 }),
    "POST /api/mocks": () => json({ id: "m2", url: "" }, 201),
    ...routes,
  });
  const page = render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <App>
        <TooltipProvider>
        <Mocks />
        </TooltipProvider>
      </App>
    </QueryClientProvider>,
  );
  return { fetchMock, ...page };
}
const callsToday = (i = 0) => screen.getAllByText("Calls today")[i].nextSibling!.textContent;
const paths = () => screen.queryAllByText(/^\/pay/).map((e) => e.textContent);

describe("the live call list", () => {
  it("puts a new call on top, counts it, and shows Live", async () => {
    const { unmount } = await openPage();
    await screen.findByText("/pay/1");
    expect(screen.getByText("Reconnecting")).toBeTruthy();
    act(() => Stream.last.onopen!());
    expect(screen.getByText("Live")).toBeTruthy();
    Stream.last.call(call(2));
    await waitFor(() => expect(paths()).toEqual(["/pay/2", "/pay/1"]));
    expect(callsToday()).toBe("1");
    unmount();
    expect(Stream.last.closed).toBe(true);
  });

  it("keeps the newest 50", async () => {
    await openPage({ "GET /api/mocks/calls": () => json(Array.from({ length: 50 }, (_, i) => call(50 - i))) });
    await screen.findByText("/pay/50");
    Stream.last.call(call(51));
    await waitFor(() => expect(paths()[0]).toBe("/pay/51"));
    expect(paths()).toHaveLength(50);
  });

  it("shows a call once when the list already holds it", async () => {
    await openPage();
    await screen.findByText("/pay/1");
    Stream.last.call(call(1));
    Stream.last.call(call(2));
    await waitFor(() => expect(paths()).toEqual(["/pay/2", "/pay/1"]));
    expect(callsToday()).toBe("1");
  });

  it("loads the calls it missed when the stream comes back", async () => {
    let calls = [call(1)];
    let today = 1;
    await openPage({ "GET /api/mocks/calls": () => json(calls), "GET /api/mocks": () => json([{ ...mock, callsToday: today }]) });
    await screen.findByText("/pay/1");
    act(() => Stream.last.onopen!());
    act(() => Stream.last.onerror!());
    calls = [call(2), call(1)];
    today = 2;
    act(() => Stream.last.onopen!());
    await waitFor(() => expect(paths()).toEqual(["/pay/2", "/pay/1"]));
    await waitFor(() => expect(callsToday()).toBe("2"));
  });

  it("counts a call for one server when two have the same name", async () => {
    let today = 0;
    await openPage({ "GET /api/mocks": () => json([mock, { ...mock, id: "m2", slug: "pay-2", url: "http://x/mock/pay-2", callsToday: today }]) });
    await waitFor(() => expect(screen.getAllByText("Calls today")).toHaveLength(2));
    today = 1;
    Stream.last.call(call(2));
    await waitFor(() => expect(callsToday(1)).toBe("1"));
    expect(callsToday(0)).toBe("0");
  });
});

describe("when the page can't load", () => {
  it("says so for the servers and the calls, and retries each", async () => {
    let up = false;
    await openPage({ "GET /api/mocks": () => (up ? json([mock]) : broken()), "GET /api/mocks/calls": () => (up ? json([call(1)]) : broken()) });
    await waitFor(() => expect(screen.getAllByRole("alert").map((a) => a.textContent)).toEqual(["Couldn't load your mock serversSomething went wrongTry again", "Couldn't load recent mock callsSomething went wrongTry again"]));
    expect(screen.queryByText(/No calls yet/)).toBeNull();
    up = true;
    screen.getAllByRole("button", { name: "Try again" }).forEach((b) => fireEvent.click(b));
    expect(await screen.findByText("/pay/1")).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("puts the switch back when stopping a server fails", async () => {
    await openPage({ "PATCH /api/mocks/m1": broken });
    fireEvent.click(await screen.findByRole("switch", { name: "Stop" }));
    expect(await screen.findByText("Something went wrong")).toBeTruthy();
    await waitFor(() => expect(screen.getByRole("switch", { name: "Stop" })).toBeTruthy());
  });
});

describe("mock server settings", () => {
  const settings = async () => {
    fireEvent.click(await screen.findByRole("button", { name: "Mock settings" }));
    return within(await screen.findByRole("dialog"));
  };
  const patches = (f: ReturnType<typeof stubFetch>) => callsTo(f, "/api/mocks/m1").map((c) => c.body);

  it("saves after the New mock server dialog was opened first", async () => {
    const { fetchMock } = await openPage();
    await screen.findByText("/pay/1");
    fireEvent.click(screen.getByRole("button", { name: "New mock server" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const d = await settings();
    fireEvent.change(d.getByLabelText("Name"), { target: { value: " Renamed " } });
    fireEvent.click(d.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(patches(fetchMock)).toEqual([{ name: "Renamed", latencyMs: 0, errorRate: 0 }]));
  });

  it("reads an emptied number as 0, so it isn't kept at the old value", async () => {
    const { fetchMock } = await openPage({ "GET /api/mocks": () => json([{ ...mock, latencyMs: 250, errorRate: 10 }]) });
    const d = await settings();
    fireEvent.change(d.getByDisplayValue("250"), { target: { value: "" } });
    fireEvent.change(d.getByDisplayValue("10"), { target: { value: "" } });
    fireEvent.click(d.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(patches(fetchMock)).toEqual([{ name: "Payments sandbox", latencyMs: 0, errorRate: 0 }]));
  });

  it.each(["", "   "])("doesn't save a blank name (%j)", async (name) => {
    const { fetchMock } = await openPage();
    const d = await settings();
    fireEvent.change(d.getByLabelText("Name"), { target: { value: name } });
    fireEvent.click(d.getByRole("button", { name: "Save" }));
    expect(await d.findByText("Give it a name")).toBeTruthy();
    expect(patches(fetchMock)).toEqual([]);
  });

  it("shows the new name on the recent calls after a rename", async () => {
    let name = "Payments sandbox";
    await openPage({
      "GET /api/mocks/calls": () => json([call(1, { mockName: name })]),
      "GET /api/mocks": () => json([{ ...mock, name }]),
      "PATCH /api/mocks/m1": (_u, init) => ((name = JSON.parse(String(init.body)).name), new Response(null, { status: 204 })),
    });
    const d = await settings();
    fireEvent.change(d.getByLabelText("Name"), { target: { value: "Renamed" } });
    fireEvent.click(d.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(screen.getByText("/pay/1").closest("tr")!).getByText("Renamed")).toBeTruthy());
  });

  it("creates with a blank name, which the backend fills in, but not without an API", async () => {
    const { fetchMock } = await openPage();
    await screen.findByText("/pay/1");
    fireEvent.click(screen.getByRole("button", { name: "New mock server" }));
    const d = within(await screen.findByRole("dialog"));
    fireEvent.click(d.getByRole("button", { name: "Create" }));
    expect(await d.findByText("Pick the API to mock")).toBeTruthy();
    fireEvent.keyDown(screen.getByText("Pick an API").closest("button")!, { key: "Enter" });
    fireEvent.click(await screen.findByText("Payments 1.0", { selector: "[role^=menuitem], [role^=menuitem] *" }));
    fireEvent.click(d.getByRole("button", { name: "Create" }));
    await waitFor(() => expect(callsTo(fetchMock, "/api/mocks").filter((c) => c.init.method === "POST").map((c) => c.body)).toEqual([{ apiId: "a1", name: "", latencyMs: 0, errorRate: 0 }]));
  });
});
