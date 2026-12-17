import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { get, type ApiSummary } from "../api";
import { callsTo, json, signedInMe, stubFetch } from "../test/helpers";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";
import Apis from "./Apis";
import { IMPORT_TOO_LARGE, MAX_IMPORT_FILE } from "./apiImport";

const summary = (over: Partial<ApiSummary> = {}): ApiSummary =>
  ({ id: "a1", name: "Payments", description: "Cards", status: "published", version: "v1.0.0", draftVersion: "v1.0.0", owner: "Alex", updatedAt: "2026-01-01T00:00:00Z", endpoints: 4, hasDraftChanges: false, calls24h: 10, p95Ms: 120, errorRate: 0, ...over }) as ApiSummary;
const listOf = (...items: ApiSummary[]) => json({ items, counts: { all: items.length } });
const collections = (id: string, request: string) => json([{ id, name: "Payments", folders: [{ name: "x", requests: [{ id: request }] }] }]);

/** The page signed in to a team workspace, with the server's answers stubbed. */
async function setup(routes: Parameters<typeof stubFetch>[0] = {}, entries = ["/apis"]) {
  const fetchMock = stubFetch({ "GET /api/me": signedInMe(), "GET /api/apis": listOf(summary()), "GET /api/collections": collections("a1", "r1"), ...routes });
  await get("/api/me"); // the api client learns that someone is signed in
  const router = createMemoryRouter([{ path: "/apis", element: <Apis /> }, { path: "*", element: <p>elsewhere</p> }], { initialEntries: entries });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <App>
          <RouterProvider router={router} />
        </App>
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { fetchMock, router };
}
const button = (name: string) => screen.getByRole("button", { name });
const dialog = () => screen.getByRole("dialog");
const inDialog = (name: string) => within(dialog()).getByRole("button", { name });
const pick = (file: File) => fireEvent.change(dialog().querySelector("input[type=file]")!, { target: { files: [file] } });
const urlBox = () => within(dialog()).getByRole("textbox", { name: "OpenAPI file URL" });

describe("the APIs list", () => {
  it("has a second-level title in the page title size", async () => {
    await setup();
    expect(screen.getByRole("heading", { level: 2, name: "APIs" }).style.fontSize).toBe("20px");
  });

  it("says the list couldn't load, and Try again loads it", async () => {
    let down = true;
    await setup({ "GET /api/apis": () => (down ? json({ error: "Something went wrong" }, 500) : listOf(summary())) });
    const alert = await screen.findByRole("alert");
    expect(within(alert).getByText("Couldn't load APIs")).toBeTruthy();
    expect(within(alert).getByText("Something went wrong")).toBeTruthy();
    expect(screen.queryByText("No APIs here yet")).toBeNull();
    expect(screen.queryByRole("table")).toBeNull();
    down = false;
    fireEvent.click(button("Try again"));
    expect(await screen.findByText("Payments")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("counts one API and one endpoint in the singular, and more in the plural", async () => {
    await setup({ "GET /api/apis": listOf(summary({ endpoints: 1 })) });
    expect(await screen.findByText("1 API and 1 endpoint")).toBeTruthy();
  });

  it("counts the APIs the filter shows, not all of them", async () => {
    await setup({ "GET /api/apis": (url: string) => (url.includes("status=published") ? json({ items: [summary({ endpoints: 1 })], counts: { all: 2, published: 1 } }) : json({ items: [summary(), summary({ id: "a2", status: "draft" })], counts: { all: 2, published: 1 } })) });
    await screen.findByText("2 APIs and 8 endpoints");
    fireEvent.click(screen.getByRole("tab", { name: /^Published/ }));
    expect(await screen.findByText("1 API and 1 endpoint shown")).toBeTruthy();
  });

  it("keeps the subtitle line while the list loads, so the header doesn't move", async () => {
    await setup({ "GET /api/apis": () => new Promise(() => {}) });
    expect(screen.getByRole("heading", { name: "APIs" }).nextElementSibling!.textContent).toBe("\u00a0");
  });

  it("shows the selected filter's count in the dim colour, readable on the selected background", async () => {
    await setup();
    await screen.findByText("Payments");
    const count = (tab: RegExp) => screen.getByRole("tab", { name: tab }).querySelector<HTMLElement>("span span")!.style.color;
    expect(count(/^All/)).toBe("var(--rq-dim)");
    expect(count(/^Draft/)).toBe("var(--rq-mute)");
    fireEvent.click(screen.getByRole("tab", { name: /^Draft/ }));
    expect(count(/^Draft/)).toBe("var(--rq-dim)");
  });

  it("marks unpublished changes on a published API, not on a draft", async () => {
    await setup({ "GET /api/apis": listOf(summary({ hasDraftChanges: true }), summary({ id: "a2", name: "New", status: "draft", hasDraftChanges: true })) });
    await screen.findByText("2 APIs and 8 endpoints");
    expect(screen.getAllByText("unpublished changes")).toHaveLength(1);
  });

  it("searches name, description and owner, and names a search with no match", async () => {
    await setup({ "GET /api/apis": listOf(summary(), summary({ id: "a2", name: "Ledger", description: "Books", owner: "Sam" })) });
    await screen.findByText("Ledger");
    const search = screen.getByPlaceholderText("Search APIs");
    fireEvent.change(search, { target: { value: "sam" } });
    expect(screen.queryByText("Payments")).toBeNull();
    expect(screen.getByText("Ledger")).toBeTruthy();
    fireEvent.change(search, { target: { value: "zzz" } });
    expect(screen.getByText("No APIs match “zzz”")).toBeTruthy();
  });

  it("sorts by name and by traffic", async () => {
    await setup({ "GET /api/apis": listOf(summary({ name: "Mid", calls24h: 5 }), summary({ id: "a2", name: "Alpha", calls24h: 1 }), summary({ id: "a3", name: "Zed", calls24h: 9 })) });
    await screen.findByText("Mid");
    const names = () => screen.getAllByText(/^(Mid|Alpha|Zed)$/).map((e) => e.textContent);
    expect(names()).toEqual(["Mid", "Alpha", "Zed"]);
    fireEvent.click(screen.getByRole("tab", { name: "Name" }));
    expect(names()).toEqual(["Alpha", "Mid", "Zed"]);
    fireEvent.click(screen.getByRole("tab", { name: "Traffic" }));
    expect(names()).toEqual(["Zed", "Mid", "Alpha"]);
  });
});

describe("opening an API", () => {
  it("opens its first request", async () => {
    const { router } = await setup();
    fireEvent.click(await screen.findByText("Payments"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/requests/r1"));
  });

  it("says why when the request can't be found out", async () => {
    const { router } = await setup({ "GET /api/collections": json({ error: "Collections are down" }, 500) });
    fireEvent.click(await screen.findByText("Payments"));
    expect(await screen.findByText("Collections are down")).toBeTruthy();
    expect(router.state.location.pathname).toBe("/apis");
  });

  it("from the command palette (?open=), leaves no entry that Back would open again", async () => {
    const { router } = await setup({}, ["/history", "/apis?open=a1"]);
    await waitFor(() => expect(router.state.location.pathname).toBe("/requests/r1"));
    await router.navigate(-1);
    expect(router.state.location.pathname).toBe("/history");
  });
});

describe("the New API dialog", () => {
  it("starts empty after a cancel, and Back then leaves the page", async () => {
    const { router } = await setup({}, ["/history", "/apis"]);
    fireEvent.click(button("New API"));
    fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "Typo" } });
    fireEvent.click(screen.getByRole("radio", { name: "REST resource template" }));
    fireEvent.click(inDialog("Cancel"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(button("New API"));
    expect(((await screen.findByLabelText("Name")) as HTMLInputElement).value).toBe("");
    expect(screen.getByRole("radio", { name: "Blank" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(inDialog("Cancel"));
    await waitFor(() => expect(router.state.location.search).toBe(""));
    await router.navigate(-1);
    expect(router.state.location.pathname).toBe("/history");
  });

  it("opened by a link from elsewhere, Cancel leaves the list and Back the page it came from", async () => {
    const { router } = await setup({}, ["/history", "/apis?new=1"]);
    fireEvent.click(inDialog("Cancel"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(router.state.location.pathname + router.state.location.search).toBe("/apis");
    await router.navigate(-1);
    expect(router.state.location.pathname).toBe("/history");
  });

  it("after creating, Back from the new API returns to the list, not the dialog", async () => {
    const { router } = await setup({ "POST /api/apis": json({ id: "a2" }, 201), "GET /api/collections": collections("a2", "r2") }, ["/history", "/apis"]);
    fireEvent.click(button("New API"));
    fireEvent.change(await screen.findByLabelText("Name"), { target: { value: "Ledger" } });
    fireEvent.click(inDialog("Create API"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/requests/r2"));
    await router.navigate(-1);
    expect(router.state.location.pathname + router.state.location.search).toBe("/apis");
  });

  it("asks for a name, then creates the API and opens it", async () => {
    const { fetchMock, router } = await setup({ "POST /api/apis": json({ id: "a2" }, 201), "GET /api/collections": collections("a2", "r2") });
    fireEvent.click(button("New API"));
    fireEvent.click(inDialog("Create API"));
    expect(screen.getByText("Give it a name")).toBeTruthy();
    expect(callsTo(fetchMock, "/api/apis").filter((c) => c.init.method === "POST")).toHaveLength(0);
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Ledger" } });
    fireEvent.click(screen.getByRole("radio", { name: "REST resource template" }));
    fireEvent.click(inDialog("Create API"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/requests/r2"));
    const sent = callsTo(fetchMock, "/api/apis").filter((c) => c.init.method === "POST");
    expect(sent.map((c) => c.body)).toEqual([{ name: "Ledger", version: "v1.0.0", startFrom: "template" }]);
  });
});

describe("the Import OpenAPI dialog", () => {
  const refuse = { "POST /api/apis/import": json({ error: "missing version field" }, 400) };
  const openImport = () => fireEvent.click(button("Import OpenAPI"));

  it("shows why an import failed, until another file is picked or the URL changes", async () => {
    await setup(refuse);
    openImport();
    pick(new File(["hello: world"], "bad.yaml"));
    fireEvent.click(inDialog("Import"));
    expect(await screen.findByText("missing version field")).toBeTruthy();
    pick(new File(["openapi: 3.0.3"], "good.yaml"));
    expect(screen.getByText("good.yaml")).toBeTruthy();
    expect(screen.queryByText("missing version field")).toBeNull();

    fireEvent.click(inDialog("Remove good.yaml"));
    fireEvent.change(urlBox(), { target: { value: "https://example.com/a.yaml" } });
    fireEvent.click(inDialog("Import"));
    expect(await screen.findByText("missing version field")).toBeTruthy();
    fireEvent.change(urlBox(), { target: { value: "https://example.com/b.yaml" } });
    expect(screen.queryByText("missing version field")).toBeNull();
  });

  it("starts empty after a cancel", async () => {
    await setup(refuse);
    openImport();
    pick(new File(["hello: world"], "bad.yaml"));
    fireEvent.click(inDialog("Import"));
    await screen.findByText("missing version field");
    fireEvent.click(inDialog("Cancel"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    openImport();
    expect(dialog()).toBeTruthy();
    expect(screen.queryByText("missing version field")).toBeNull();
    expect(screen.queryByText("bad.yaml")).toBeNull();
  });

  it("needs a file or a URL that isn't only spaces", async () => {
    await setup();
    openImport();
    const ok = () => inDialog("Import") as HTMLButtonElement;
    expect(ok().disabled).toBe(true);
    fireEvent.change(urlBox(), { target: { value: "   " } });
    expect(ok().disabled).toBe(true);
    fireEvent.change(urlBox(), { target: { value: "https://example.com/a.yaml" } });
    expect(ok().disabled).toBe(false);
  });

  it("never sends a file over the limit", async () => {
    const { fetchMock } = await setup();
    openImport();
    const big = new File(["x"], "big.yaml");
    Object.defineProperty(big, "size", { value: MAX_IMPORT_FILE + 1 });
    pick(big);
    fireEvent.click(inDialog("Import"));
    expect(await screen.findByText(IMPORT_TOO_LARGE)).toBeTruthy();
    expect(callsTo(fetchMock, "/api/apis/import")).toHaveLength(0);
  });

  it("sends the file, says what came in and opens it", async () => {
    const { fetchMock, router } = await setup({ "POST /api/apis/import": json({ id: "a3", name: "Pets", operations: 1 }, 201), "GET /api/collections": collections("a3", "r3") });
    openImport();
    pick(new File(["openapi: 3.0.3"], "pets.yaml"));
    fireEvent.click(inDialog("Import"));
    expect(await screen.findByText("Imported Pets with 1 endpoint")).toBeTruthy();
    await waitFor(() => expect(router.state.location.pathname).toBe("/requests/r3"));
    expect(((callsTo(fetchMock, "/api/apis/import")[0].init.body as FormData).get("file") as File).name).toBe("pets.yaml");
  });
});
