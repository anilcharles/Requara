import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../api";
import { App } from "../ui/kit";
import CopyToTeamModal from "./CopyToTeam";

const snapshot = vi.hoisted(() => vi.fn());
vi.mock("../personal/backend", async (load) => ({ ...(await load<object>()), snapshot }));

const orders = { id: "c1", name: "Orders", description: "All of them", variables: [{ key: "v", value: "1", enabled: true }], auth: { type: "bearer", token: "{{token}}" }, preScript: "// pre", postScript: "// post" };
const request = (name: string, collectionId: string | null = null) => ({ id: name, name, collectionId, apiId: null, folder: "", method: "GET", url: "https://x.test" });
const variable = (key: string, value: string, kind = "default") => ({ key, value, kind, enabled: true });
const mine = () => ({
  apis: [{ id: "a1", name: "Payments", spec: { openapi: "3.1.0" } }],
  collections: [] as object[],
  scratch: [request("Ping"), request("Pong")],
  environments: [{ name: "Staging", color: "#3D8BFF", variables: [variable("host", "x.test"), variable("token", "hunter2", "secret")] }],
});

type Call = { method: string; path: string; body: any; workspace: string | null };
const teams = [{ id: "w1", name: "Readers", role: "viewer" }, { id: "w2", name: "Payments team", role: "editor" }, { id: "w3", name: "Orders team", role: "owner" }];
async function open(refuse: (c: Call) => string | undefined = () => undefined, list: () => Response = () => Response.json(teams)) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit = {}) => {
    const path = String(url);
    if (path === "/api/me") return Response.json({ id: "u1", workspaceId: "w1", prefs: {} });
    if (path === "/api/workspaces") return list();
    const c = { method: init.method ?? "GET", path, body: typeof init.body === "string" ? JSON.parse(init.body) : init.body, workspace: new Headers(init.headers).get("X-Workspace") };
    calls.push(c);
    const error = refuse(c);
    return error ? Response.json({ error }, { status: 500 }) : Response.json({ id: path === "/api/collections" ? "team-c" : "env9" }, { status: 201 });
  });
  await api("/api/me");
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <App>
        <CopyToTeamModal open onClose={onClose} />
      </App>
    </QueryClientProvider>,
  );
  return { calls, onClose };
}
const copy = async () => {
  await screen.findByText("API: Payments");
  const button = () => screen.getByRole("button", { name: /^(Copy|Try again)$/ }) as HTMLButtonElement;
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
};
const paths = (calls: Call[]) => calls.map((c) => c.path);

beforeEach(() => void snapshot.mockReset().mockResolvedValue(mine()));
afterEach(() => vi.unstubAllGlobals());

describe("copying to a team workspace", () => {
  it("copies everything to a workspace the person can edit, without secret values", async () => {
    const { calls, onClose } = await open();
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(paths(calls)).toEqual(["/api/apis/import", "/api/apis/env9/source", "/api/requests", "/api/requests", "/api/environments", "/api/environments/env9/variables"]);
    expect(new Set(calls.map((c) => c.workspace))).toEqual(new Set(["w2"]));
    expect(calls[5].body.map((v: { value: string }) => v.value)).toEqual(["x.test", ""]);
    expect(JSON.stringify(calls.map((c) => c.body))).not.toContain("hunter2");
  });

  it("copies only what is ticked", async () => {
    const { calls, onClose } = await open();
    fireEvent.click(await screen.findByRole("checkbox", { name: "API: Payments" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /Environment: Staging/ }));
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(paths(calls)).toEqual(["/api/requests", "/api/requests"]);
  });

  it("copies a collection whole: its settings, then its requests into it", async () => {
    snapshot.mockResolvedValue({ ...mine(), scratch: [], environments: [], collections: [{ ...orders, requests: [request("List", "c1"), request("Add", "c1")] }] });
    const { calls, onClose } = await open();
    expect(await screen.findByText("Collection: Orders (2 requests)")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: "API: Payments" }));
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["POST /api/collections", "PUT /api/collections/team-c/settings", "POST /api/requests", "POST /api/requests"]);
    const { id: _, ...settings } = orders;
    expect(calls[1].body).toEqual(settings);
    expect(calls.slice(2).map((c) => [c.body.name, c.body.collectionId])).toEqual([["List", "team-c"], ["Add", "team-c"]]);
  });
});

describe("an API that came from a file address", () => {
  it("takes the address to the copy", async () => {
    snapshot.mockResolvedValue({ ...mine(), scratch: [], environments: [], collections: [], apis: [{ id: "a1", name: "Payments", spec: {}, sourceUrl: "https://example.com/a.yaml", sourceSpec: { openapi: "3.0.3" } }] });
    const { calls, onClose } = await open();
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(calls.map((c) => c.method)).toEqual(["POST", "PUT"]);
    expect(calls[1].path).toMatch(/^\/api\/apis\/[^/]+\/source$/);
    expect(calls[1].body).toEqual({ url: "https://example.com/a.yaml", spec: { openapi: "3.0.3" } });
  });
});

describe("when some items fail", () => {
  it("copies only those on the next try", async () => {
    let broken = true;
    const { calls, onClose } = await open((c) => (broken && c.body?.name === "Pong" ? "Try again" : undefined));
    await copy();
    expect(await screen.findByText("Request Pong: Try again")).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy(); // it sends only what failed, so it says so
    broken = false;
    calls.length = 0;
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(calls.map((c) => c.body.name)).toEqual(["Pong"]);
  });

  it("sends no request of a collection that couldn't be made, and copies it all on the next try", async () => {
    snapshot.mockResolvedValue({ ...mine(), apis: [{ id: "a1", name: "Payments", spec: {} }], scratch: [], environments: [], collections: [{ ...orders, requests: [request("List", "c1")] }] });
    let broken = true;
    const { calls, onClose } = await open((c) => (broken && c.path === "/api/collections" ? "Try again" : undefined));
    await copy();
    const alert = (await screen.findByText("Some items weren't copied")).parentElement!;
    expect(alert.textContent).toBe("Some items weren't copiedCollection Orders: Try again");
    expect(paths(calls)).toEqual(["/api/apis/import", "/api/apis/env9/source", "/api/collections"]);
    broken = false;
    calls.length = 0;
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(paths(calls)).toEqual(["/api/collections", "/api/collections/team-c/settings", "/api/requests"]);
  });

  it("goes on in the same collection when only its settings or a request failed", async () => {
    snapshot.mockResolvedValue({ ...mine(), scratch: [], environments: [], collections: [{ ...orders, requests: [request("List", "c1"), request("Add", "c1")] }] });
    let broken = true;
    const { calls, onClose } = await open((c) => (broken && (c.path.endsWith("/settings") || c.body?.name === "Add") ? "Try again" : undefined));
    await copy();
    await screen.findByText("Collection Orders: Try again");
    await screen.findByText("Request Add: Try again");
    broken = false;
    calls.length = 0;
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(paths(calls)).toEqual(["/api/collections/team-c/settings", "/api/requests"]);
    expect(calls[1].body).toMatchObject({ name: "Add", collectionId: "team-c" });
  });

  it("doesn't make an environment twice when only its variables failed", async () => {
    let broken = true;
    const { calls, onClose } = await open((c) => (broken && c.path.endsWith("/variables") ? "Try again" : undefined));
    await copy();
    await screen.findByText("Environment Staging: Try again");
    broken = false;
    calls.length = 0;
    await copy();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(paths(calls)).toEqual(["/api/environments/env9/variables"]);
  });
});

describe("when the lists can't be loaded", () => {
  it("doesn't claim the person can't edit any workspace", async () => {
    await open(undefined, () => Response.json({ error: "The database is down" }, { status: 503 }));
    expect(await screen.findByText("The database is down")).toBeTruthy();
    expect(screen.queryByText(/You can't edit any team workspace/)).toBeNull();
  });

  it("says so when the person really can't", async () => {
    await open(undefined, () => Response.json([teams[0]]));
    expect(await screen.findByText(/You can't edit any team workspace/)).toBeTruthy();
  });

  it("shows why the personal workspace couldn't be read", async () => {
    snapshot.mockRejectedValue(new Error("This browser blocks storage"));
    await open();
    expect(await screen.findByText("This browser blocks storage")).toBeTruthy();
  });
});
