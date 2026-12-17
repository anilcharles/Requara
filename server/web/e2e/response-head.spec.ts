// The response head keeps the status whole while the tab row can still give way (#1043): the tabs
// scroll and fade first, down to 96 px; only then does the status reason cut.
import { expect, newRequest, openApp, openRequestTab, pickMethod, responsePane, send, TARGET, test } from "./support/app";
import type { Page } from "@playwright/test";

const status = (page: Page) => responsePane(page).locator(".rq-resp-meta .rq-status-text");
const cut = (page: Page) => status(page).evaluate((e) => e.scrollWidth > e.clientWidth);
const tabsWidth = (page: Page) => responsePane(page).locator(".rq-resp-head > .rq-tabs").evaluate((e) => e.clientWidth);

test.use({ viewport: { width: 1440, height: 900 } });

test("201 Created stays whole beside Body, Headers, Cookies and Tests; the tab row fades instead", async ({ page, target }) => {
  target.respond("POST", "/v1/shipments", {
    status: 201,
    headers: Object.fromEntries(Array.from({ length: 6 }, (_, i) => [`x-trace-${i}`, "abc"])),
    json: { id: "shp_1" },
  });
  await openApp(page);
  await newRequest(page, { name: "Create a shipment", url: `${TARGET}/v1/shipments` });
  await pickMethod(page, "POST");
  await openRequestTab(page, "Scripts");
  await page.locator(".monaco-editor .view-lines").first().click();
  await page.keyboard.insertText(["a", "b", "c", "d"].map((n) => `pm.test("${n}", () => {});`).join("\n"));
  await send(page, "201 Created");
  await expect(responsePane(page).getByRole("tab", { name: /^Tests/ })).toBeVisible();

  expect(await cut(page)).toBe(false);
  await expect(responsePane(page).locator(".rq-resp-head")).toHaveAttribute("data-clip", "1"); // the tabs gave way, not the status

  // Narrower, the tabs give way down to their 96 px; only then does the status reason cut, and
  // the timing and size stay whole inside the pane.
  await page.setViewportSize({ width: 1024, height: 800 });
  await expect.poll(() => tabsWidth(page)).toBeLessThan(200);
  // The status is cut only once the tabs are at their minimum.
  if (await cut(page)) expect(await tabsWidth(page)).toBe(96);
  else expect(await tabsWidth(page)).toBeGreaterThanOrEqual(96);
  const head = responsePane(page).locator(".rq-resp-head");
  const overflow = await head.evaluate((h) => h.querySelector(".rq-resp-meta")!.getBoundingClientRect().right - h.getBoundingClientRect().right);
  expect(overflow).toBeLessThanOrEqual(0.5);
});
