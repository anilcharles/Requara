import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { json, stubFetch } from "../test/helpers";
import { AppLayout } from "./Layouts";
import { ownerMe, renderShell, twoWorkspaces } from "./testing";

const req = (id: string, name: string, method: string) => ({ id, name, method, operationKey: "" });
const collections = [
  { id: "c1", kind: "collection", name: "Payments", folders: [{ name: "Charges", requests: [req("r1", "List charges", "GET"), req("r2", "Create charge", "POST")] }, { name: "Refunds", requests: [req("r3", "Refund", "DELETE")] }] },
  { id: "c2", kind: "api", name: "Users", folders: [{ name: "", requests: [req("r4", "List users", "GET")] }] },
];
async function setup(at = "/requests/r1", over: Parameters<typeof stubFetch>[0] = {}) {
  stubFetch({
    "GET /api/me": ownerMe(),
    "GET /api/workspaces": twoWorkspaces(),
    "GET /api/instance": json({ org: "Acme", allowWorkspaceCreation: true, historyEnabled: true }),
    "GET /api/environments": json({ items: [], activeId: "" }),
    "GET /api/collections": json(collections),
    ...over,
  });
  await renderShell(
    <Routes>
      <Route element={<AppLayout />}>
        <Route path="*" element={<div><p>the page</p><div role="textbox" data-testid="editor" tabIndex={0} /></div>} />
      </Route>
    </Routes>,
    at,
  );
}
const item = (name: string | RegExp) => screen.findByRole("treeitem", { name });

describe("page structure", () => {
  it("puts the page in one main landmark with one h1 naming it", async () => {
    await setup("/environments");
    const main = await screen.findByRole("main");
    expect(within(main).getByText("the page")).toBeTruthy();
    expect(screen.getAllByRole("heading", { level: 1 }).map((h) => h.textContent)).toEqual(["Environments"]);
    expect(screen.getByRole("link", { name: "Environments" }).getAttribute("aria-current")).toBe("page");
  });

  it.each([["/requests/r1", "Collections"], ["/apis", "APIs"], ["/design/a1", "Design"], ["/docs/a1", "Docs"], ["/history", "History"], ["/mocks", "Mock servers"], ["/monitors", "Monitors"], ["/collections/c1", "Collection settings"], ["/runner/c1", "Collection runner"], ["/settings/keys", "Settings"], ["/admin/users", "Admin console"]])("%s is headed %s", async (path, title) => {
    await setup(path);
    expect((await screen.findByRole("heading", { level: 1 })).textContent).toBe(title);
  });
});

describe("collections tree", () => {
  it("picks an API's endpoints in Docs, and opens other requests as usual", async () => {
    const api = { id: "a1", kind: "api", name: "Orders", folders: [{ name: "", requests: [{ ...req("r8", "List orders", "GET"), operationKey: "GET /orders" }, { ...req("r9", "Create order", "POST"), operationKey: "POST /orders" }] }] };
    await setup("/docs/a1?op=GET+%2Forders&source=draft", { "GET /api/collections": json([...collections, api]) });
    await waitFor(async () => expect((await item(/List orders/)).getAttribute("aria-selected")).toBe("true"));
    fireEvent.click(await item(/Create order/));
    expect(screen.getByTestId("where").textContent).toBe("/docs/a1?op=POST+%2Forders&source=draft");
    expect((await item(/Create order/)).getAttribute("aria-selected")).toBe("true");
    fireEvent.click(await item(/List charges/));
    expect(screen.getByTestId("where").textContent).toBe("/requests/r1");
  });

  it("is a tree: levels, what is open, and the selected request", async () => {
    await setup();
    expect(await screen.findByRole("tree", { name: "Collections" })).toBeTruthy();
    const payments = await item("Payments");
    expect([payments.getAttribute("aria-level"), payments.getAttribute("aria-expanded")]).toEqual(["1", "true"]);
    expect((await item(/List charges/)).getAttribute("aria-selected")).toBe("true");
    expect((await item("Users")).getAttribute("aria-expanded")).toBe("false");
  });

  it("moves with the arrow keys; Right opens, Left closes or goes to the parent", async () => {
    await setup();
    const payments = await item("Payments");
    payments.focus();
    const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    press("ArrowDown");
    expect(document.activeElement).toBe(await item("Charges"));
    press("ArrowRight");
    expect(document.activeElement).toBe(await item(/List charges/));
    press("ArrowLeft");
    expect(document.activeElement).toBe(await item("Charges"));
    press("ArrowLeft");
    expect((await item("Charges")).getAttribute("aria-expanded")).toBe("false");
    press("End");
    expect(document.activeElement).toBe(await item("Users"));
    press("ArrowRight");
    expect((await item("Users")).getAttribute("aria-expanded")).toBe("true");
    press("ArrowRight");
    expect(document.activeElement?.textContent).toContain("List users");
    press("ArrowLeft");
    expect(document.activeElement).toBe(await item("Users"));
    press("Home");
    expect(document.activeElement).toBe(payments);
  });

  it("opens a request with Enter and toggles a collection with Space", async () => {
    await setup("/history");
    fireEvent.keyDown(await item(/Create charge/), { key: "Enter" });
    expect(screen.getByTestId("where").textContent).toBe("/requests/r2");
    fireEvent.keyDown(await item("Payments"), { key: " " });
    expect((await item("Payments")).getAttribute("aria-expanded")).toBe("false");
  });

  it("Enter on a collection's actions button opens its menu and leaves the collection open", async () => {
    await setup();
    const actions = await screen.findByRole("button", { name: "Payments actions" });
    expect(getComputedStyle(actions).visibility).not.toBe("hidden"); // Tab can reach it
    fireEvent.keyDown(actions, { key: "Enter" });
    const rename = await screen.findByRole("menuitem", { name: /Rename/ });
    fireEvent.keyDown(rename, { key: "Escape" });
    expect((await item("Payments")).getAttribute("aria-expanded")).toBe("true");
  });

  it("shows the collection whose page is open", async () => {
    await setup("/runner/c2");
    await waitFor(async () => expect((await item("Users")).getAttribute("aria-expanded")).toBe("true"));
    expect((await item("Users")).getAttribute("aria-selected")).toBe("true");
  });

  it("goes to an API's Design and Docs from its menu", async () => {
    await setup();
    for (const [name, path] of [["Open in Design", "/design/c2"], ["Open docs", "/docs/c2"]]) {
      fireEvent.keyDown(await screen.findByRole("button", { name: "Users actions" }), { key: "Enter" });
      fireEvent.click(await screen.findByRole("menuitem", { name }));
      expect(screen.getByTestId("where").textContent).toBe(path);
    }
    fireEvent.keyDown(await screen.findByRole("button", { name: "Payments actions" }), { key: "Enter" });
    await screen.findByRole("menuitem", { name: "Run collection" });
    expect(screen.queryByRole("menuitem", { name: "Open in Design" })).toBeNull();
  });

  const without = (id: string) => json(collections.map((c) => ({ ...c, folders: c.folders.map((f) => ({ ...f, requests: f.requests.filter((r) => r.id !== id) })) })));
  const deleteFromRow = async (name: string) => {
    fireEvent.keyDown(await screen.findByRole("button", { name: `${name} actions` }), { key: "Enter" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByRole("treeitem", { name: new RegExp(name) })).toBeNull());
  };

  it("deletes the open request and goes to the last tab that is left", async () => {
    localStorage.setItem("requara.openTabs", JSON.stringify(["r3", "r2", "of another workspace", "r1"]));
    let gone = "";
    await setup("/requests/r1", { "GET /api/collections": () => without(gone), "DELETE /api/requests/r1": () => ((gone = "r1"), new Response(null, { status: 204 })) });
    await deleteFromRow("List charges");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/requests/r2"));
  });

  it("stays where it is when another request is deleted", async () => {
    let gone = "";
    await setup("/requests/r1", { "GET /api/collections": () => without(gone), "DELETE /api/requests/r2": () => ((gone = "r2"), new Response(null, { status: 204 })) });
    await deleteFromRow("Create charge");
    expect(screen.getByTestId("where").textContent).toBe("/requests/r1");
  });

  it("stays on the open request when another collection is deleted", async () => {
    let left = collections;
    const mine = { ...collections[1], id: "c3", kind: "collection", name: "Old" };
    await setup("/requests/r1", { "GET /api/collections": () => json(left === collections ? [...collections, mine] : left), "DELETE /api/collections/c3": () => ((left = [...collections]), new Response(null, { status: 204 })) });
    fireEvent.keyDown(await screen.findByRole("button", { name: "Old actions" }), { key: "Enter" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByRole("treeitem", { name: "Old" })).toBeNull());
    expect(screen.getByTestId("where").textContent).toBe("/requests/r1");
  });

  it("offers a viewer nothing to create or import", async () => {
    await setup("/requests/r1", { "GET /api/me": ownerMe({ memberRole: "viewer", canEdit: false }) });
    await item(/List charges/);
    expect(screen.getByRole("button", { name: "Filter collections" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "New" })).toBeNull();
  });

  it("doesn't send a viewer without collections to a button they don't have", async () => {
    await setup("/apis", { "GET /api/me": ownerMe({ memberRole: "viewer", canEdit: false }), "GET /api/collections": json([]) });
    expect(await screen.findByText("No collections yet.")).toBeTruthy();
  });

  it("offers a viewer no way to delete a request", async () => {
    await setup("/requests/r1", { "GET /api/me": ownerMe({ memberRole: "viewer", canEdit: false }) });
    await item(/List charges/);
    expect(screen.queryByRole("button", { name: "List charges actions" })).toBeNull();
  });

  it("says the collections couldn't be loaded, not that there are none", async () => {
    let calls = 0;
    await setup("/history", { "GET /api/collections": () => (calls++ ? json(collections) : json({ error: "database is down" }, 500)) });
    expect(await screen.findByText("Couldn't load your collections")).toBeTruthy();
    expect(screen.getByText("database is down")).toBeTruthy();
    expect(screen.queryByText(/No collections yet/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText("Couldn't load your collections")).toBeNull());
  });
});

describe("the filter", () => {
  const box = () => screen.queryByRole("textbox", { name: "Filter collections" });

  it("opens with /, filters by request name, and Esc closes it", async () => {
    await setup("/history");
    await item("Payments");
    fireEvent.keyDown(document.body, { key: "/" });
    fireEvent.change(box()!, { target: { value: "refund" } });
    await waitFor(() => expect(screen.queryByText("List charges")).toBeNull());
    expect(await item(/Refund$/)).toBeTruthy();
    fireEvent.keyDown(box()!, { key: "Escape" });
    expect(box()).toBeNull();
  });

  it("leaves / alone behind a dialog", async () => {
    await setup("/history", { "GET /api/search": json([]) });
    await item("Payments");
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const search = await screen.findByPlaceholderText("Jump to a page, request or API…");
    fireEvent.keyDown(search.closest('[role="dialog"]')!, { key: "/" });
    expect(box()).toBeNull();
  });

  it("leaves / alone in an editor that is not an input (Monaco's edit context is a div)", async () => {
    await setup("/history");
    await item("Payments");
    const typed = fireEvent.keyDown(screen.getByTestId("editor"), { key: "/" });
    expect(typed).toBe(true); // not prevented: the editor gets the character
    expect(box()).toBeNull();
  });

  it("keeps the filter when Esc closes search on top of it", async () => {
    await setup("/history", { "GET /api/search": json([]) });
    await item("Payments");
    fireEvent.keyDown(document.body, { key: "/" });
    fireEvent.change(box()!, { target: { value: "refund" } });
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const search = await screen.findByPlaceholderText("Jump to a page, request or API…");
    fireEvent.keyDown(search, { key: "Escape" });
    await waitFor(() => expect(screen.queryByPlaceholderText("Jump to a page, request or API…")).toBeNull());
    expect((box() as HTMLInputElement).value).toBe("refund");
  });
});

describe("in a narrow window (#1110)", () => {
  afterEach(() => vi.unstubAllGlobals());
  const narrow = () => vi.stubGlobal("matchMedia", (media: string) => ({ matches: media.includes("max-width"), media, addEventListener: () => {}, removeEventListener: () => {} }));

  it("the sidebar is a menu over the page, and picking a request closes it", async () => {
    narrow();
    await setup("/history");
    await screen.findByText("the page");
    expect(screen.queryByRole("complementary")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Menu" }));
    expect(await screen.findByRole("dialog", { name: "Menu" })).toBeTruthy();
    fireEvent.click(await item(/List charges/));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByTestId("where").textContent).toBe("/requests/r1");
  });

  it("Share is in the More menu on a phone", async () => {
    narrow();
    await setup();
    await screen.findByText("the page");
    expect(screen.queryByRole("button", { name: "Share" })).toBeNull();
    fireEvent.keyDown(screen.getByRole("button", { name: "More" }), { key: "Enter" });
    expect(await screen.findByRole("menuitem", { name: "Share" })).toBeTruthy();
  });
});
