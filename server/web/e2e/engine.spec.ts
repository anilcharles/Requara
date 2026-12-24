// The browser engine (server/api/rust/browser): scripts in their sandbox, and OpenAPI documents.
import type { Page } from "@playwright/test";
import { expect, newRequest, openApp, openRequestTab, responsePane, send, TARGET, test, treeRequest, urlBox } from "./support/app";

const OPENAPI = `openapi: 3.0.3
info: { title: Orders API, version: 1.0.0 }
servers: [{ url: "${TARGET}" }]
paths:
  /v1/orders:
    get:
      summary: List orders
      parameters: [{ name: limit, in: query, schema: { type: integer }, example: 20 }]
      responses: { "200": { description: The orders } }
`;

/** Types a script in the Scripts tab. */
async function writeScript(page: Page, when: "Before request" | "After response", code: string) {
  await openRequestTab(page, "Scripts");
  await page.getByRole("tablist", { name: "Script", exact: true }).getByRole("tab", { name: when }).click();
  await page.getByRole("textbox", { name: "Editor content" }).first().focus();
  await page.keyboard.insertText(code);
}

/** Asks the engine itself, for what no screen shows. */
const ask = (page: Page, op: string, input: unknown) =>
  page.evaluate(
    ([op, input]) =>
      new Promise<any>((resolve) => {
        const worker = new Worker("/core/worker.js");
        worker.onmessage = (e) => {
          if (e.data.started) return;
          worker.terminate();
          resolve(e.data.ok ?? e.data.err);
        };
        worker.postMessage({ id: 1, op, input });
      }),
    [op, input] as const,
  );

test("scripts change the request, send their own and test the response", async ({ page, target }) => {
  target.respond("GET", "/v1/token", { json: { token: "t-123" } });
  target.respond("GET", "/v1/users", { json: { total: 2 } });
  await openApp(page);
  await newRequest(page, { name: "List users", url: `${TARGET}/v1/users` });
  await writeScript(page, "Before request", `pm.sendRequest("${TARGET}/v1/token", (err, res) => pm.request.headers.add({ key: "X-Token", value: res.json().token }));`);
  await writeScript(page, "After response", `pm.test("has two users", () => pm.expect(pm.response.json().total).to.equal(2)); pm.test("has three users", () => pm.expect(pm.response.json().total).to.equal(3));`);
  await send(page);
  expect(target.calls.map((c) => c.url.pathname)).toEqual(["/v1/token", "/v1/users"]);
  expect(target.last.headers["x-token"]).toBe("t-123");
  await responsePane(page).getByRole("tab", { name: /^Tests/ }).click();
  await expect(responsePane(page)).toContainText("has two users");
  await expect(responsePane(page)).toContainText("expected 2 to equal 3");
});

test("a script that never ends is stopped, and the next request still sends", async ({ page, target }) => {
  target.respond("GET", "/v1/users", { json: { total: 2 } });
  await openApp(page);
  await newRequest(page, { name: "Endless", url: `${TARGET}/v1/users` });
  await writeScript(page, "Before request", "while (true) {}");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByText(/script timed out after 2s/).first()).toBeVisible();
  await newRequest(page, { name: "After it", url: `${TARGET}/v1/users` });
  await send(page);
});

test("an OpenAPI document imports, and its docs, lint and changes are found", async ({ page, target }) => {
  target.respond("GET", "/v1/orders", { json: [{ id: "ord_1" }] });
  await page.goto("/apis");
  await page.getByRole("button", { name: "Import OpenAPI" }).click();
  await page.locator('input[type="file"]').setInputFiles({ name: "orders.yaml", mimeType: "text/yaml", buffer: Buffer.from(OPENAPI) });
  await page.getByRole("dialog").getByRole("button", { name: "Import", exact: true }).click();
  await expect(page).toHaveURL(/\/design\//);
  await page.goto("/requests");
  await treeRequest(page, "List orders").click();
  await expect(urlBox(page)).toHaveValue(/\/v1\/orders/);
  await send(page);
  expect(target.last.url.pathname).toBe("/v1/orders");

  const { doc } = await ask(page, "parse", { data: OPENAPI });
  expect((await ask(page, "docs", { doc })).operations[0]).toMatchObject({ method: "GET", path: "/v1/orders", summary: "List orders" });
  expect(JSON.stringify(await ask(page, "lint", { doc }))).toContain("/v1/orders");
  const changed = structuredClone(doc);
  delete changed.paths["/v1/orders"];
  expect(await ask(page, "changes", { draft: changed, published: doc, publishedVersion: "v1.0.0", draftVersion: "v1.0.0" })).toMatchObject({ breaking: true });
});
