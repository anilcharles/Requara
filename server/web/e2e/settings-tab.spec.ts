// Settings is the last request tab, and it shows as selected while it is open (#426).
import { expect, newRequest, openApp, openRequestTab, requestTabs, TARGET, test } from "./support/app";

test("Settings is the last request tab and is selected while its panel is open (#426)", async ({ page }) => {
  await openApp(page);
  await newRequest(page, { name: "Settings tab", url: `${TARGET}/v1/users` });
  const tabs = requestTabs(page).getByRole("tab");
  await expect(tabs.last()).toHaveText("Settings");

  await openRequestTab(page, "Settings");
  await expect(tabs.last()).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("Follow redirects", { exact: true })).toBeVisible();

  // The More menu no longer has its own way in.
  await page.getByRole("button", { name: "More request actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Request settings" })).toHaveCount(0);
  await page.keyboard.press("Escape");

  // Another tab closes Settings.
  await openRequestTab(page, "Headers");
  await expect(tabs.last()).toHaveAttribute("aria-selected", "false");
  await expect(page.getByText("Follow redirects", { exact: true })).toHaveCount(0);
});
