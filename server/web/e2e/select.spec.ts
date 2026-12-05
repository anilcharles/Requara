// A Select's list is never narrower than a menu, and other menus keep their own width (#99).
// Signed out no Select is wider than a menu; the wide case is in stack/select.spec.ts.
import { expect, openApp, openRequestTab, test } from "./support/app";
import type { Locator, Page } from "@playwright/test";

const FLOOR = 190; // .rq-menu's min-width

const openMenu = (page: Page) => page.locator('[role="menu"][data-state="open"]');
// The laid-out width: the box on screen is a little smaller while the menu animates in.
const width = (el: Locator) => el.evaluate((e) => (e as HTMLElement).offsetWidth);

test("under a narrow Select the list keeps the menu's own width", async ({ page }) => {
  await openApp(page);
  await openRequestTab(page, "Body");
  await page.getByRole("tablist", { name: "Body type" }).getByRole("tab", { name: "Form data" }).click();
  const field = page.getByRole("button", { name: "Text", exact: true });
  expect(await width(field)).toBeLessThan(FLOOR);

  await field.click();
  const menu = openMenu(page);
  expect(await width(menu)).toBe(FLOOR);

  await menu.getByRole("menuitem", { name: "File" }).click();
  await expect(page.getByRole("button", { name: "File", exact: true })).toBeVisible();
});

test("a menu that is not a Select keeps its own width", async ({ page }) => {
  await openApp(page);
  const trigger = page.getByRole("button", { name: "Workspace", exact: true });
  await trigger.click();
  const menu = openMenu(page);
  await expect(menu).toBeVisible();
  expect(await menu.evaluate((m) => m.classList.contains("rq-menu--match"))).toBe(false);
  expect(await menu.evaluate((m) => getComputedStyle(m).minWidth)).toBe(`${FLOOR}px`);
});
