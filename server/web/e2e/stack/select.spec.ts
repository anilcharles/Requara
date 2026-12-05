// A Select's list is as wide as its field (#99): the workspace picker in
// "Copy to a team workspace", which fills the dialog. Nothing is copied.
import { expect, newWorkspace, signIn, test } from "./support";

test("the Copy to team workspace picker's list is as wide as the field", async ({ page }) => {
  await signIn(page);
  await page.goto("/requests");
  // Two team workspaces of its own to copy to, so one of them is not the one already chosen.
  const workspaces = [await newWorkspace(page, "Select"), await newWorkspace(page, "Select")];
  // The copy is offered from My workspace. Choosing it is kept in this browser, not on the server.
  await page.getByRole("button", { name: "Workspace", exact: true }).click();
  await page.getByRole("menuitem", { name: /^My workspace/ }).click();
  await page.getByRole("button", { name: "Copy to team workspace" }).click();

  const dialog = page.getByRole("dialog");
  const field = dialog.locator(".rq-select");
  // The laid-out width: the box on screen is a little smaller while the menu animates in.
  const fieldWidth = await field.evaluate((e) => (e as HTMLElement).offsetWidth);
  expect(fieldWidth).toBeGreaterThan(190);

  await field.click();
  const menu = page.locator('[role="menu"][data-state="open"]');
  await expect(menu).toBeVisible();
  expect(await menu.evaluate((e) => (e as HTMLElement).offsetWidth)).toBeGreaterThanOrEqual(fieldWidth);
  // It still scrolls inside the window when the workspaces don't fit (#95).
  expect(await menu.evaluate((m) => m.getBoundingClientRect().bottom <= window.innerHeight)).toBe(true);

  // Pick the one that is not chosen yet, so the field has to change.
  const chosen = await field.innerText();
  const name = workspaces.find((w) => !chosen.includes(w))!;
  await menu.getByRole("menuitem", { name }).click();
  await expect(field).toContainText(name);
  await dialog.getByRole("button", { name: "Cancel" }).click();
});
