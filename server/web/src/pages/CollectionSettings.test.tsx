import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RenameCollectionModal } from "../shell/CollectionActions";
import { App } from "../ui/kit";
import CollectionSettings from "./CollectionSettings";

type Doc = Record<string, any>;
const doc = (id: string, name: string): Doc => ({ id, kind: "collection", name, description: `About ${name}`, variables: [], auth: { type: "inherit" }, preScript: "", postScript: "" });

// Signed in to a team workspace; `server` is what it has stored.
async function open(opts: { canEdit?: boolean; path?: string } = {}) {
  const server: Record<string, Doc> = { [ids.a]: doc(ids.a, "Orders"), [ids.b]: doc(ids.b, "Users") };
  const puts: { id: string; body: Doc }[] = [];
  const hold: { get?: Promise<void>; put?: Promise<void>; putError?: string; getError?: boolean } = {};
  vi.stubGlobal("fetch", async (url: string, init: RequestInit = {}) => {
    const path = String(url);
    if (path === "/api/me") return Response.json({ id: "u1", workspaceId: "w1", canEdit: opts.canEdit ?? true, prefs: {} });
    const s = path.match(/^\/api\/collections\/([^/]+)\/settings$/)?.[1];
    const r = path.match(/^\/api\/collections\/([^/]+)$/)?.[1];
    if (r && init.method === "PATCH") {
      server[r] = { ...server[r], name: JSON.parse(String(init.body)).name };
      return new Response(null, { status: 204 });
    }
    if (s && init.method === "PUT") {
      const body = JSON.parse(String(init.body));
      puts.push({ id: s, body });
      await hold.put;
      if (hold.putError) return Response.json({ error: hold.putError }, { status: 500 });
      server[s] = { ...body, id: s };
      return Response.json(server[s]);
    }
    if (s) {
      await hold.get;
      if (hold.getError) return Response.json({ error: "The database is down" }, { status: 503 });
      return server[s] ? Response.json(server[s]) : Response.json({ error: "Collection not found" }, { status: 404 });
    }
    return Response.json([]);
  });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const renaming = { id: ids.a, name: "Orders", kind: "collection", version: "", status: "", folders: [] } as const;
  const router = createMemoryRouter(
    [
      { path: "/collections/:id", element: <CollectionSettings /> },
      { path: "/rename/:id", element: <><CollectionSettings /><RenameCollectionModal collection={{ ...renaming, folders: [] }} onClose={() => {}} /></> },
      { path: "*", element: <div>Elsewhere</div> },
    ],
    { initialEntries: [opts.path ?? `/collections/${ids.a}`] },
  );
  render(
    <QueryClientProvider client={qc}>
      <App>
        <RouterProvider router={router} />
      </App>
    </QueryClientProvider>,
  );
  return { server, puts, hold, router, qc };
}
// Unsaved edits are kept per collection, so each test has its own two.
let n = 0;
let ids = { a: "a0", b: "b0" };
const fresh = () => (ids = { a: `a${++n}`, b: `b${n}` });
const save = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
const box = () => screen.getByPlaceholderText("What this collection is for") as HTMLTextAreaElement;
const describeTab = async () => fireEvent.click(await screen.findByRole("tab", { name: "Description" }));
const type = (v: string) => fireEvent.change(box(), { target: { value: v } });

afterEach(() => {
  vi.unstubAllGlobals();
  fresh();
});

describe("saving collection settings", () => {
  it("enables Save only for a real change, and sends it", async () => {
    const { puts } = await open();
    await describeTab();
    expect(save().disabled).toBe(true);
    type("New");
    expect(save().disabled).toBe(false);
    type("About Orders");
    expect(save().disabled).toBe(true);
    type("New");
    fireEvent.click(save());
    await waitFor(() => expect(puts).toHaveLength(1));
    expect(puts[0]).toMatchObject({ id: ids.a, body: { name: "Orders", description: "New" } });
    await waitFor(() => expect(save().disabled).toBe(true));
  });

  it("keeps what is typed while a save is on its way", async () => {
    const { server, hold, puts } = await open();
    await describeTab();
    let done = () => {};
    hold.put = new Promise((r) => (done = r));
    type("First");
    fireEvent.click(save());
    await waitFor(() => expect(puts).toHaveLength(1));
    type("First and second");
    await act(async () => done());
    await waitFor(() => expect(server[ids.a].description).toBe("First"));
    await act(() => new Promise((r) => setTimeout(r, 30)));
    expect(box().value).toBe("First and second");
    expect(save().disabled).toBe(false);
  });

  it("keeps the edits and shows the error when saving fails", async () => {
    const { hold } = await open();
    await describeTab();
    hold.putError = "Couldn't save";
    type("New");
    fireEvent.click(save());
    await screen.findByText("Couldn't save");
    expect(box().value).toBe("New");
    expect(save().disabled).toBe(false);
  });

  it("lets a viewer read but not change them", async () => {
    await open({ canEdit: false });
    await describeTab();
    await waitFor(() => expect(box().disabled).toBe(true));
    expect(save().disabled).toBe(true);
  });
});

describe("unsaved collection settings", () => {
  it("never offers one collection's edits for another", async () => {
    const { hold, router } = await open();
    await describeTab();
    type("Only for Orders");
    hold.get = new Promise(() => {}); // Users is still loading
    await act(() => router.navigate(`/collections/${ids.b}`));
    expect(screen.queryByDisplayValue("Only for Orders")).toBeNull();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("are still there after leaving the page and coming back", async () => {
    const { router } = await open();
    await describeTab();
    type("Half done");
    await act(() => router.navigate("/history"));
    await act(() => router.navigate(`/collections/${ids.a}`));
    await describeTab();
    expect(box().value).toBe("Half done");
    expect(save().disabled).toBe(false);
  });

  it("survive a reload of the saved settings, which fills in the rest", async () => {
    const { server, qc, puts } = await open();
    await describeTab();
    type("Mine");
    server[ids.a] = { ...server[ids.a], preScript: "// from a teammate" };
    await act(() => qc.invalidateQueries({ queryKey: ["collection-settings"] }));
    await act(() => new Promise((r) => setTimeout(r, 30))); // the page hears of it a tick later
    expect(box().value).toBe("Mine");
    fireEvent.click(save());
    await waitFor(() => expect(puts).toHaveLength(1));
    expect(puts[0].body).toMatchObject({ description: "Mine", preScript: "// from a teammate" });
  });

  it("are gone once typed back, so a teammate's change shows", async () => {
    const { server, qc } = await open();
    await describeTab();
    type("X");
    type("About Orders");
    server[ids.a] = { ...server[ids.a], description: "From a teammate" };
    await act(() => qc.invalidateQueries({ queryKey: ["collection-settings"] }));
    await waitFor(() => expect(box().value).toBe("From a teammate"));
    expect(save().disabled).toBe(true);
  });

  it("include going back to the old value while a save is on its way", async () => {
    const { server, hold, puts } = await open();
    await describeTab();
    let done = () => {};
    hold.put = new Promise((r) => (done = r));
    type("First");
    fireEvent.click(save());
    await waitFor(() => expect(puts).toHaveLength(1));
    type("About Orders");
    await act(async () => done());
    await waitFor(() => expect(server[ids.a].description).toBe("First"));
    await act(() => new Promise((r) => setTimeout(r, 30)));
    expect(box().value).toBe("About Orders");
    expect(save().disabled).toBe(false);
  });

  it("stay on screen when reloading them fails", async () => {
    const { hold, qc } = await open();
    await describeTab();
    type("Mine");
    hold.getError = true;
    await act(() => qc.invalidateQueries({ queryKey: ["collection-settings"] }));
    expect(box().value).toBe("Mine");
  });

  it("don't undo a rename", async () => {
    const { puts } = await open({ path: `/rename/${ids.a}` });
    await screen.findByText("Rename collection");
    const name = screen.getByRole("dialog").querySelector("input")!;
    fireEvent.change(name, { target: { value: "Invoices" } });
    fireEvent.click(screen.getByRole("button", { name: "Rename", hidden: true }));
    await screen.findByRole("heading", { name: "Invoices", hidden: true });
    fireEvent.click(screen.getByRole("tab", { name: "Description", hidden: true }));
    type("New");
    fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
    await waitFor(() => expect(puts).toHaveLength(1));
    expect(puts[0].body.name).toBe("Invoices");
  });
});

describe("settings that can't be loaded", () => {
  it("says a collection isn't there", async () => {
    await open({ path: "/collections/gone" });
    expect(await screen.findByText(/Collection not found/)).toBeTruthy();
  });

  it("says what went wrong otherwise", async () => {
    const { hold, router } = await open({ path: "/elsewhere" });
    hold.getError = true;
    await act(() => router.navigate(`/collections/${ids.a}`));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Couldn't load this collection's settings");
    expect(alert.textContent).toContain("The database is down");
    hold.getError = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });
});
