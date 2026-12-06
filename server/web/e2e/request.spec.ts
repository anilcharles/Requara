// A request from start to finish: create it, send it, read the response, save it.
import { addRow, editorText, expect, nameBox, newRequest, openApp, openRequestTab, openResponseTab, responsePane, save, savedChip, send, TARGET, test, treeRequest, urlBox } from "./support/app";

test("create a request, send it and see the response's status, body and headers", async ({ page, target }) => {
  target.respond("GET", "/v1/users", { headers: { "x-ratelimit-remaining": "59" }, json: { data: [{ id: "usr_8f2k", name: "Ada Lovelace" }], total: 1 } });
  await openApp(page);
  await newRequest(page, { name: "List users", url: `${TARGET}/v1/users` });
  await openRequestTab(page, "Headers");
  await addRow(page, "X-Client", "requara-e2e");
  await send(page, "200 OK");

  expect(target.calls).toHaveLength(1);
  expect(target.last.method).toBe("GET");
  expect(target.last.url.pathname).toBe("/v1/users");
  expect(target.last.headers["x-client"]).toBe("requara-e2e");

  const pane = responsePane(page);
  const body = JSON.parse(await editorText(pane));
  expect(body).toEqual({ data: [{ id: "usr_8f2k", name: "Ada Lovelace" }], total: 1 });

  await openResponseTab(page, "Headers");
  await expect(pane).toContainText("x-ratelimit-remaining");
  await expect(pane).toContainText("59");
  await expect(pane).toContainText("req_e2e_0001");
});

test("a response that is an error shows its status and body", async ({ page, target }) => {
  target.respond("GET", "/v1/users/nobody", { status: 404, json: { error: "No such user" } });
  await openApp(page);
  await newRequest(page, { name: "Missing user", url: `${TARGET}/v1/users/nobody` });
  await send(page, "404 Not Found");
  expect(await editorText(responsePane(page))).toContain("No such user");
});

test("a saved request is still there after a reload", async ({ page, target }) => {
  await openApp(page);
  await newRequest(page, { name: "Create user", method: "POST", url: `${TARGET}/v1/users` });
  await addRow(page, "notify", "true");
  await expect(savedChip(page)).toHaveText("Unsaved");
  await save(page);
  await expect(treeRequest(page, "Create user")).toBeVisible();

  await page.reload();
  await expect(nameBox(page)).toHaveValue("Create user");
  await expect(urlBox(page)).toHaveValue(`${TARGET}/v1/users`);
  await expect(page.getByRole("button", { name: "Method POST" })).toBeVisible();
  await expect(page.getByRole("checkbox", { name: "Send notify" })).toBeChecked();
  await expect(savedChip(page)).toHaveText("Saved");
  await expect(treeRequest(page, "Create user")).toBeVisible();

  // It still sends, as saved.
  await send(page);
  expect(target.last.method).toBe("POST");
  expect(target.last.url.search).toBe("?notify=true");
});

test("scrolling a long response body draws no line on top of another (#325)", async ({ page, target }) => {
  const data = Array.from({ length: 60 }, (_, i) => ({ id: `usr_${i}`, name: `User ${i}`, tags: ["a", "b"] }));
  target.respond("GET", "/v1/users", { json: { data, total: data.length } });
  await openApp(page);
  await newRequest(page, { name: "Long list", url: `${TARGET}/v1/users` });
  await send(page, "200 OK");

  const pane = responsePane(page);
  const editor = pane.locator(".monaco-editor").first();
  await editor.hover();
  await page.mouse.wheel(0, 900);
  await expect.poll(() => pane.locator(".view-line").first().evaluate((el) => el.closest(".monaco-scrollable-element")?.querySelector(".lines-content")?.getAttribute("style") ?? "")).toMatch(/top: -\d/);

  // No pinned lines (Monaco's sticky scroll) over the scrolled ones.
  await expect(pane.locator(".sticky-widget .sticky-line-content")).toHaveCount(0);
  // Every drawn line sits at its own height.
  const boxes = await pane.locator(".view-line").evaluateAll((els) => els.map((e) => e.getBoundingClientRect()).filter((r) => r.height > 0).map((r) => [r.top, r.bottom]));
  boxes.sort((a, b) => a[0] - b[0]);
  for (let i = 1; i < boxes.length; i++) expect(boxes[i][0]).toBeGreaterThanOrEqual(boxes[i - 1][1] - 0.5);
});

test("an unsaved method change shows in the tab and the sidebar at once, and back to GET when reverted (#336)", async ({ page }) => {
  await openApp(page);
  await newRequest(page, { name: "Untitled request", method: "POST", url: `${TARGET}/v1/users` });
  await expect(savedChip(page)).toHaveText("Unsaved");

  const tab = page.getByRole("tablist", { name: "Open requests" }).getByRole("tab", { selected: true });
  await expect(tab.locator(".rq-mlabel")).toHaveText("POST");
  const row = treeRequest(page, "Untitled request").locator("xpath=..");
  await expect(row.locator(".rq-mlabel")).toHaveText("POST");

  // Back to the saved method: no unsaved change, GET everywhere.
  await page.getByRole("button", { name: "Method POST" }).click();
  await page.getByRole("menuitem", { name: "GET", exact: true }).click();
  await urlBox(page).fill("");
  await expect(tab.locator(".rq-mlabel")).toHaveText("GET");
  await expect(row.locator(".rq-mlabel")).toHaveText("GET");

  // Saved as DELETE, it stays DEL after the draft is gone.
  await page.getByRole("button", { name: "Method GET" }).click();
  await page.getByRole("menuitem", { name: "DELETE", exact: true }).click();
  await expect(row.locator(".rq-mlabel")).toHaveText("DEL");
  await save(page);
  await expect(savedChip(page)).toHaveText("Saved");
  await expect(tab.locator(".rq-mlabel")).toHaveText("DEL");
  await expect(row.locator(".rq-mlabel")).toHaveText("DEL");
});
