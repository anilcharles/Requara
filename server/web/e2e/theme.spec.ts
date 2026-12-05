// Light and dark.
import { expect, openApp, test } from "./support/app";

test("the theme switches, applies and survives a reload", async ({ page }) => {
  await openApp(page);
  const html = page.locator("html");
  const canvas = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

  // Dark by default.
  await expect(html).toHaveAttribute("data-theme", "dark");
  const dark = await canvas();

  await page.getByRole("button", { name: "Switch to light theme" }).click();
  await expect(html).toHaveAttribute("data-theme", "light");
  await expect.poll(canvas).not.toBe(dark);
  const light = await canvas();

  await page.reload();
  await expect(page.getByRole("button", { name: "Switch to dark theme" })).toBeVisible();
  await expect(html).toHaveAttribute("data-theme", "light");
  expect(await canvas()).toBe(light);

  await page.getByRole("button", { name: "Switch to dark theme" }).click();
  await expect(html).toHaveAttribute("data-theme", "dark");
  await expect.poll(canvas).toBe(dark);
  await page.reload();
  await expect(html).toHaveAttribute("data-theme", "dark");
});
