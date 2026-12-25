import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Link, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChangeReport, OperationDetail } from "../../api";
import { ownerMe, renderShell } from "../../shell/testing";
import { callsTo, json, stubFetch } from "../../test/helpers";
import Design from "./Design";

const create: OperationDetail = {
  key: "POST /v1/orders", method: "POST", path: "/v1/orders", summary: "Create an order", description: "", operationId: "", tag: "", deprecated: false, new: false,
  params: [], responses: [{ status: "201", description: "The new order", example: "" }],
  fields: [
    { name: "customer", type: "object", required: true, description: "Who buys", depth: 0 },
    { name: "email", type: "string", format: "email", example: "a@b.c", required: true, description: "", depth: 1 },
    { name: "tier", type: "string", enum: ["free", "pro"], required: false, description: "", depth: 0, new: true },
  ],
};
const list: OperationDetail = { ...create, key: "GET /v1/orders", method: "GET", summary: "List orders", fields: [] };
const report = (over: Partial<ChangeReport> = {}) => json({ from: "v1.0.0", suggestedVersion: "v1.1.0", breaking: false, changes: [{ kind: "added", text: "Added tier", operation: "POST /v1/orders", breaking: false }], ...over });
const published = json({ id: "a1", name: "Orders API", version: "v1.0.0" });
type Routes_ = Parameters<typeof stubFetch>[0];

async function setup(routes: Routes_ = {}, at = "/design/a1?op=POST+%2Fv1%2Forders") {
  const calls = stubFetch({
    "GET /api/me": ownerMe(),
    "GET /api/apis/a1": published,
    "GET /api/apis/a1/operations": json([list, create]),
    "GET /api/apis/a1/operation": (url) => json(decodeURIComponent(url).endsWith("GET /v1/orders") ? list : create),
    "PUT /api/apis/a1/operation": (_url, init) => {
      const b = JSON.parse(String(init.body));
      return json({ key: `${b.method} ${b.path}` });
    },
    "GET /api/apis/a1/lint": json({ issues: [{ rule: "info-contact", severity: "info", message: "Add a contact", path: "" }, { rule: "operation-description", severity: "warn", message: "Describe it", path: "" }], passed: ["a", "b"], rules: 4 }),
    "GET /api/apis/a1/changes": report(),
    ...routes,
  });
  await renderShell(
    <>
      <Link to="/design/a1?op=GET+%2Fv1%2Forders">other endpoint</Link>
      <Link to="/elsewhere">elsewhere</Link>
      <Routes>
        <Route path="/design/:id?" element={<Design />} />
        <Route path="*" element={null} />
      </Routes>
    </>,
    at,
  );
  return calls;
}
const ready = (name = "Create an order") => screen.findByRole("heading", { level: 2, name });
const box = (name: string) => screen.getByRole<HTMLInputElement>("textbox", { name });
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const type = (name: string, value: string) => fireEvent.change(box(name), { target: { value } });
const where = () => screen.getByTestId("where").textContent;
const saves = (calls: Awaited<ReturnType<typeof setup>>) => callsTo(calls, "/api/apis/a1/operation").filter((c) => c.init.method === "PUT").map((c) => c.body);
const tick = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

beforeEach(() => void vi.useFakeTimers({ shouldAdvanceTime: true }));
afterEach(() => void vi.useRealTimers());

describe("editing an endpoint", () => {
  it("saves once, a moment after the last edit, and leaves fields that weren't touched out of it", async () => {
    const calls = await setup();
    await ready();
    type("Summary", "Create");
    await tick(500);
    type("Summary", "Create one");
    await tick(500);
    expect(saves(calls)).toEqual([]);
    await tick(300);
    expect(saves(calls)).toEqual([{ key: "POST /v1/orders", method: "POST", path: "/v1/orders", summary: "Create one", description: "" }]);
    expect(await screen.findByText("Draft saved")).toBeTruthy();
    expect(callsTo(calls, "/api/apis/a1/changes").length).toBeGreaterThan(1);
  });

  it("sends the fields with what the table doesn't show, and values of an enum as a list", async () => {
    const calls = await setup();
    await ready();
    type("Values of tier", "free, pro, , team ");
    await tick(800);
    expect(saves(calls)[0].fields).toEqual([
      { name: "customer", type: "object", required: true, description: "Who buys", depth: 0 },
      { name: "email", type: "string", format: "email", example: "a@b.c", required: true, description: "", depth: 1 },
      { name: "tier", type: "string", enum: ["free", "pro", "team"], required: false, description: "", depth: 0 },
    ]);
  });

  it("keeps a new field to itself until it has a name", async () => {
    const calls = await setup();
    await ready();
    fireEvent.click(button("+ Add field"));
    await tick(800);
    expect(saves(calls)).toEqual([]);
    type("Name of field 4", "note");
    await tick(800);
    expect(saves(calls)[0].fields.map((f: { name: string }) => f.name)).toEqual(["customer", "email", "tier", "note"]);
  });

  it("nests under an object, and moves out what was in a removed one", async () => {
    const calls = await setup();
    await ready();
    expect(button("Nest customer in the field above").disabled).toBe(true);
    fireEvent.click(button("Nest tier in the field above"));
    await tick(800);
    expect(saves(calls)[0].fields[2].depth).toBe(1);
    fireEvent.click(button("Remove customer"));
    await tick(800);
    expect(saves(calls)[1].fields.map((f: { name: string; depth: number }) => [f.name, f.depth])).toEqual([["email", 0], ["tier", 0]]);
  });

  it("says what is wrong instead of saving it", async () => {
    const calls = await setup();
    await ready();
    type("Path", "v1/orders");
    await tick(800);
    expect(within(screen.getByRole("alert")).getByText("Paths start with /")).toBeTruthy();
    type("Path", "/v1/orders");
    type("Name of email", "");
    await tick(800);
    expect(within(screen.getByRole("alert")).getByText("Every field needs a name")).toBeTruthy();
    type("Name of field 2", "email");
    await tick(800);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(saves(calls)).toEqual([]);
  });

  it("follows a new path: the address and the next save use the new key, and the editor stays", async () => {
    const calls = await setup();
    await ready();
    const path = box("Path");
    type("Path", "/v2/orders");
    await tick(800);
    await waitFor(() => expect(where()).toBe("/design/a1?op=POST+%2Fv2%2Forders"));
    expect(box("Path")).toBe(path);
    type("Summary", "Second");
    await tick(800);
    expect(saves(calls).map((b) => b.key)).toEqual(["POST /v1/orders", "POST /v2/orders"]);
    expect(callsTo(calls, "/api/apis/a1/operation").filter((c) => c.init.method !== "PUT")).toHaveLength(1);
  });

  it("saves the last edit when another endpoint is opened at once, before loading that one", async () => {
    const calls = await setup();
    await ready();
    type("Summary", "Quick");
    fireEvent.click(screen.getByText("other endpoint"));
    await ready("List orders");
    const order = calls.mock.calls.filter(([u]) => String(u).startsWith("/api/apis/a1/operation?") || String(u) === "/api/apis/a1/operation").map(([, i]) => i?.method ?? "GET");
    expect(order).toEqual(["GET", "PUT", "GET"]);
    expect(where()).toBe("/design/a1?op=GET+%2Fv1%2Forders");
  });

  it("shows why a save was refused, and says so again when the page is left", async () => {
    await setup({ "PUT /api/apis/a1/operation": json({ error: "GET /v1/orders already exists" }, 409) });
    await ready();
    type("Path", "/v1/x");
    await tick(800);
    expect(within(screen.getByRole("alert")).getByText("GET /v1/orders already exists")).toBeTruthy();
    fireEvent.click(screen.getByText("elsewhere"));
    expect(await screen.findByText(/The last edit to Create an order wasn't saved/)).toBeTruthy();
  });

  it("is read-only for someone who can't edit or publish", async () => {
    const calls = await setup({ "GET /api/me": ownerMe({ memberRole: "viewer", canEdit: false, canPublish: false }) });
    await ready();
    for (const name of ["Path", "Summary", "Description", "Name of customer", "Description of customer", "Values of tier"]) expect(box(name).disabled, name).toBe(true);
    for (const name of [/^Method/, "+ Add field", "Remove tier", "Discard", "Publish v1.1.0"]) expect(button(name).disabled, String(name)).toBe(true);
    expect(screen.getByText(/Publishing needs a publisher role/)).toBeTruthy();
    fireEvent.click(button("Preview docs"));
    await waitFor(() => expect(where()).toBe("/docs/a1?op=POST+%2Fv1%2Forders&source=draft"));
    expect(saves(calls)).toEqual([]);
  });

  it("opens the first endpoint when the address names none, and offers it when the named one is gone", async () => {
    await setup({}, "/design/a1");
    await ready("List orders");
    await waitFor(() => expect(where()).toBe("/design/a1?op=GET+%2Fv1%2Forders"));
  });

  it("offers the first endpoint when the named one is gone", async () => {
    await setup({ "GET /api/apis/a1/operation": (url) => (url.includes("gone") ? json({ error: "unknown operation" }, 404) : json(list)) }, "/design/a1?op=GET+%2Fgone");
    expect(within(await screen.findByRole("alert")).getByText("unknown operation")).toBeTruthy();
    fireEvent.click(button("Open the first one"));
    await ready("List orders");
  });
});

describe("checks and changes", () => {
  it("lists the findings, the worst first, and what changed", async () => {
    await setup();
    await ready();
    expect(await screen.findByText("1 warning")).toBeTruthy();
    expect(screen.getByText("2 of 4 rules passing")).toBeTruthy();
    expect(screen.getByText("Describe it").compareDocumentPosition(screen.getByText("Add a contact"))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(screen.getByText("Changes since v1.0.0")).toBeTruthy();
    expect(screen.getByText("Added tier")).toBeTruthy();
    expect(screen.getByText("Non-breaking. Safe to ship as a minor version.")).toBeTruthy();
    expect(screen.getByText("Unpublished changes")).toBeTruthy();
  });

  it("has nothing to publish or discard without changes", async () => {
    await setup({ "GET /api/apis/a1/changes": report({ changes: [], suggestedVersion: "v1.0.1" }) });
    await ready();
    expect(await screen.findByText("Published v1.0.0")).toBeTruthy();
    expect(button(/^Publish/).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });

  it("discards after asking, without saving the edit back, and loads the endpoint again", async () => {
    const calls = await setup({ "POST /api/apis/a1/discard": () => new Response(null, { status: 204 }) });
    await ready();
    type("Summary", "Changed");
    await tick(800);
    fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
    expect(screen.getByText("Discard 1 unpublished change across Orders API? You can't undo this.")).toBeTruthy();
    fireEvent.click(button("Discard"));
    await waitFor(() => expect(box("Summary").value).toBe("Create an order"));
    await tick(800);
    expect(saves(calls)).toHaveLength(1);
  });
});

describe("publishing", () => {
  const publish = async (routes: Routes_ = {}) => {
    const calls = await setup(routes);
    await ready();
    await screen.findByText("Added tier");
    await waitFor(() => expect(button("Publish v1.1.0").disabled).toBe(false));
    return calls;
  };
  const sent = (calls: Awaited<ReturnType<typeof setup>>) => callsTo(calls, "/api/apis/a1/publish").map((c) => c.body);

  it("saves the last edit first, then publishes the version with or without the email", async () => {
    const calls = await publish({ "POST /api/apis/a1/publish": json({ version: "v1.2.0", changes: [] }) });
    type("Summary", "Last words");
    fireEvent.click(button("Publish v1.1.0"));
    const dialog = within(await screen.findByRole("dialog", { name: "Publish v1.1.0?" }));
    expect(saves(calls)).toHaveLength(1);
    expect(dialog.getByText("1 non-breaking change will go live for everyone using this API.")).toBeTruthy();
    fireEvent.change(dialog.getByLabelText("Version"), { target: { value: "v1.2.0" } });
    fireEvent.click(dialog.getByRole("checkbox"));
    await waitFor(() => expect(dialog.getByRole<HTMLButtonElement>("button", { name: "Publish" }).disabled).toBe(false));
    fireEvent.click(dialog.getByRole("button", { name: "Publish" }));
    expect(await screen.findByText("Orders API v1.2.0 is live. Docs are updated.")).toBeTruthy();
    expect(sent(calls)).toEqual([{ version: "v1.2.0", notify: false }]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps the dialog open and says why when the version is taken", async () => {
    await publish({ "POST /api/apis/a1/publish": json({ error: "v1.1.0 is already published. Pick a new version." }, 409) });
    fireEvent.click(button("Publish v1.1.0"));
    const dialog = within(await screen.findByRole("dialog"));
    fireEvent.click(dialog.getByRole("button", { name: "Publish" }));
    expect(await dialog.findByText("Couldn't publish: v1.1.0 is already published. Pick a new version.")).toBeTruthy();
  });

  it("doesn't publish past an edit that couldn't be saved", async () => {
    await publish();
    type("Path", "nope");
    fireEvent.click(button("Publish v1.1.0"));
    await tick(50);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText("Paths start with /")).toBeTruthy();
  });
});

describe("updating from the OpenAPI file", () => {
  const found = { upToDate: false, token: "t1", url: "https://example.com/a.yaml", changes: [{ kind: "added", text: "Added owners", operation: "GET /owners", breaking: false }], overwritten: ["POST /v1/orders: summary"], editsKnown: true };
  const open = async (routes: Routes_ = {}) => {
    const calls = await setup({ "GET /api/apis/a1": json({ id: "a1", name: "Orders API", version: "v1.0.0", sourceUrl: "https://example.com/a.yaml" }), ...routes });
    await ready();
    await waitFor(() => expect(button("Update from file").disabled).toBe(false));
    fireEvent.click(button("Update from file"));
    return { calls, dialog: within(await screen.findByRole("dialog", { name: "Update from OpenAPI file" })) };
  };

  it("shows what differs and the edits it replaces, then applies what was seen", async () => {
    const { calls, dialog } = await open({ "POST /api/apis/a1/source/check": json(found), "POST /api/apis/a1/source/apply": json({ applied: true }) });
    const apply = () => dialog.getByRole<HTMLButtonElement>("button", { name: "Apply to draft" });
    expect(apply().disabled).toBe(true);
    fireEvent.click(dialog.getByRole("button", { name: "Check for updates" }));
    expect(await dialog.findByText("Added owners")).toBeTruthy();
    expect(dialog.getByText("POST /v1/orders: summary")).toBeTruthy();
    fireEvent.click(apply());
    await waitFor(() => expect(callsTo(calls, "/api/apis/a1/source/apply").map((c) => c.body)).toEqual([{ token: "t1" }]));
  });

  it("has nothing to apply when the draft is up to date", async () => {
    const { dialog } = await open({ "POST /api/apis/a1/source/check": json({ ...found, upToDate: true, changes: [], overwritten: [] }) });
    fireEvent.click(dialog.getByRole("button", { name: "Check for updates" }));
    expect(await dialog.findByText("Up to date. The file has nothing the draft doesn't.")).toBeTruthy();
    expect(dialog.getByRole<HTMLButtonElement>("button", { name: "Apply to draft" }).disabled).toBe(true);
  });
});
