import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Docs as DocsData, DocsOperation } from "../../api";
import { ownerMe, renderShell } from "../../shell/testing";
import { callsTo, json, stubFetch } from "../../test/helpers";
import Docs from "./Docs";

const operation = (over: Partial<DocsOperation> = {}): DocsOperation => ({
  key: "GET /v1/orders", method: "GET", path: "/v1/orders", summary: "List orders", description: "Every order.", operationId: "", tag: "Orders", deprecated: false,
  params: [{ name: "limit", in: "query", type: "integer", required: true, description: "How many" }], fields: [], requestExample: "",
  responses: [{ status: "200", description: "The orders", example: '[{"id":"ord_1"}]' }, { status: "404", description: "None", example: "" }],
  samples: { Python: "requests.get(…)", cURL: "curl https://api.example.com/v1/orders", Node: "fetch(…)" },
  ...over,
});
const create = operation({
  key: "POST /v1/orders", method: "POST", summary: "Create an order", params: [],
  fields: [{ name: "customer", type: "object", required: true, description: "Who buys", depth: 0 }, { name: "tier", type: "string", enum: ["free", "pro"], required: false, description: "", depth: 1 }],
});
const docsOf = (over: Partial<DocsData> = {}) => json({ id: "a1", name: "Orders API", version: "v1.0.0", draft: false, baseUrl: "https://api.example.com", description: "", mockUrl: "", operations: [operation(), create], ...over });
const collections = json([{ id: "c1", kind: "collection", name: "Mine", folders: [] }, { id: "a1", kind: "api", name: "Orders API", folders: [] }]);

async function setup(at: string, routes: Parameters<typeof stubFetch>[0] = {}) {
  const calls = stubFetch({ "GET /api/me": ownerMe(), "GET /api/collections": collections, "GET /api/apis/a1/docs": docsOf(), ...routes });
  await renderShell(
    <Routes>
      <Route path="/docs/:id?" element={<Docs />} />
      <Route path="*" element={null} />
    </Routes>,
    at,
  );
  return calls;
}
const where = () => screen.getByTestId("where").textContent;
const title = (name: string) => screen.findByRole("heading", { level: 2, name });
const panel = (name: string) => within(screen.getByRole("region", { name }));
afterEach(() => vi.restoreAllMocks());

describe("the docs of an API", () => {
  it("shows the endpoint in the address: its URL, body fields and responses", async () => {
    await setup("/docs/a1?op=POST+%2Fv1%2Forders");
    await title("Create an order");
    expect(screen.getByText("https://api.example.com/v1/orders")).toBeTruthy();
    expect(screen.getByText("customer")).toBeTruthy();
    expect(screen.getByText("pro")).toBeTruthy();
    expect(screen.getByText("The orders")).toBeTruthy();
    expect(screen.queryByText("Parameters")).toBeNull();
    expect(screen.queryByText(/Preview of unpublished changes/)).toBeNull();
  });

  it("goes to the same endpoint in Design", async () => {
    await setup("/docs/a1?op=POST+%2Fv1%2Forders");
    await title("Create an order");
    fireEvent.click(screen.getByRole("button", { name: "Open in Design" }));
    expect(where()).toBe("/design/a1?op=POST+%2Fv1%2Forders");
  });

  it("opens the first API and its first endpoint when the address names none", async () => {
    await setup("/docs");
    await title("List orders");
    await waitFor(() => expect(where()).toBe("/docs/a1?op=GET+%2Fv1%2Forders"));
    expect(screen.getByText("integer · query")).toBeTruthy();
  });

  it("shows samples with cURL first, and the response of the picked status", async () => {
    await setup("/docs/a1?op=GET+%2Fv1%2Forders");
    await title("List orders");
    expect(panel("Request").getAllByRole("tab").map((t) => t.textContent)).toEqual(["cURL", "Node", "Python"]);
    expect(panel("Request").getByText(/^curl/)).toBeTruthy();
    fireEvent.click(panel("Request").getByRole("tab", { name: "Python" }));
    expect(panel("Request").getByText("requests.get(…)")).toBeTruthy();
    expect(panel("Response").getByText('[{"id":"ord_1"}]')).toBeTruthy();
    fireEvent.click(panel("Response").getByRole("tab", { name: "404" }));
    expect(panel("Response").getByText("(no body)")).toBeTruthy();
  });

  it("says so when it shows the draft, and asks the server for it", async () => {
    const calls = await setup("/docs/a1?op=GET+%2Fv1%2Forders&source=draft", { "GET /api/apis/a1/docs": docsOf({ draft: true }) });
    expect(await screen.findByText(/Preview of unpublished changes/)).toBeTruthy();
    expect(callsTo(calls, "/api/apis/a1/docs")[0].url).toContain("source=draft");
  });

  it("says when the endpoint isn't in the published version", async () => {
    await setup("/docs/a1?op=GET+%2Fv1%2Fnew");
    expect(await screen.findByText(/GET \/v1\/new isn't in v1\.0\.0/)).toBeTruthy();
    await title("List orders");
  });

  it("downloads the document from this tab's workspace, and says why when it can't", async () => {
    const saved: string[] = [];
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x", revokeObjectURL: () => {} }));
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      saved.push(this.download);
    });
    const calls = await setup("/docs/a1?op=GET+%2Fv1%2Forders", {
      "GET /api/apis/a1/spec": (url) => (url.includes("json") ? json({ error: "API not found" }, 404) : new Response("openapi: 3.1.0", { headers: { "Content-Disposition": 'attachment; filename="orders-api.yaml"' } })),
    });
    await title("List orders");
    fireEvent.click(screen.getByRole("button", { name: "OpenAPI (YAML)" }));
    await waitFor(() => expect(saved).toEqual(["orders-api.yaml"]));
    expect(callsTo(calls, "/api/apis/a1/spec")[0].headers.get("X-Workspace")).toBe("ws1");
    fireEvent.click(screen.getByRole("button", { name: "JSON" }));
    expect(await screen.findByText("Couldn't download the spec: API not found")).toBeTruthy();
    expect(saved).toHaveLength(1);
  });

  it("says why the docs couldn't load, and tries again", async () => {
    let down = true;
    await setup("/docs/a1", { "GET /api/apis/a1/docs": () => (down ? json({ error: "API not found" }, 404) : docsOf()) });
    expect(within(await screen.findByRole("alert")).getByText("API not found")).toBeTruthy();
    down = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await title("List orders");
  });

  it("says there is nothing to show without endpoints, and without APIs", async () => {
    await setup("/docs/a1", { "GET /api/apis/a1/docs": docsOf({ operations: [] }) });
    expect(await screen.findByText("No endpoints to document yet.")).toBeTruthy();
  });

  it("offers the APIs page when the workspace has no API", async () => {
    await setup("/docs", { "GET /api/collections": json([]) });
    fireEvent.click(await screen.findByRole("button", { name: "Go to APIs" }));
    expect(where()).toBe("/apis");
  });
});
