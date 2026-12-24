// The Design screen (#1126): edit an endpoint, see the checks and changes, publish and read the docs, signed out.
import { expect, importOrdersApi, noWiderThan, type Page, test } from "./support/app";

const summary = (page: Page) => page.getByRole("textbox", { name: "Summary" });
const saved = (page: Page) => expect(page.getByText("Draft saved")).toBeVisible();

test("an API is edited, published, changed again and read in the docs", async ({ page }) => {
  await importOrdersApi(page);
  await expect(page).toHaveURL(/\/design\/.+op=POST/);
  await expect(page.getByText("Never published. Everything here is new.")).toBeVisible();
  await expect(page.getByText(/ of \d+ rules passing/)).toBeVisible({ timeout: 60_000 }); // the lint engine downloads first

  await page.getByRole("button", { name: /^Publish/ }).click();
  const dialog = page.getByRole("dialog", { name: /^Publish/ });
  await expect(dialog.getByText(/Email workspace members/)).toHaveCount(0); // nobody else is in My workspace
  await dialog.getByRole("textbox", { name: "Version" }).fill("v1.0.0");
  await dialog.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByText("Orders API v1.0.0 is live. Docs are updated.")).toBeVisible();
  await expect(page.getByText("Published v1.0.0")).toBeVisible();

  await summary(page).fill("Place an order");
  await page.getByRole("button", { name: "+ Add field" }).click();
  await page.keyboard.type("coupon"); // the new row has the focus
  await saved(page);
  await expect(page.getByText("Unpublished changes")).toBeVisible();
  await expect(page.getByRole("complementary").first().getByText("Orders API")).toBeVisible();

  // Readers still see the published version; the preview shows the draft.
  await page.getByRole("button", { name: "Preview docs" }).click();
  await expect(page.getByRole("heading", { level: 2, name: "Place an order" })).toBeVisible();
  await expect(page.getByText("coupon", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Docs" }).click();
  await expect(page.getByRole("heading", { level: 2, name: "Create an order" })).toBeVisible();

  // Back in Design on the same endpoint, everything is as it was left.
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Design" }).click();
  await expect(summary(page)).toHaveValue("Place an order");
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(summary(page)).toHaveValue("Create an order");
  await expect(page.getByText("Published v1.0.0")).toBeVisible();
});

test("a new method and path keep the endpoint open, and the sidebar follows", async ({ page }) => {
  await importOrdersApi(page);
  await page.getByRole("button", { name: /^Method POST/ }).click();
  await page.getByRole("menuitem", { name: /PUT/ }).click();
  await page.getByRole("textbox", { name: "Path" }).fill("/v2/orders");
  await expect(page).toHaveURL(/op=PUT\+%2Fv2%2Forders/);
  await expect(page.getByRole("textbox", { name: "Path" })).toBeFocused();
  await expect(page.getByRole("treeitem", { name: /PUT/ })).toHaveAttribute("aria-selected", "true");
  await page.reload();
  await expect(page.getByRole("textbox", { name: "Path" })).toHaveValue("/v2/orders");
});

for (const width of [360, 800, 1100]) {
  test(`the editor fits a ${width} px window`, async ({ page }) => {
    await importOrdersApi(page);
    await expect(summary(page)).toBeVisible();
    await page.setViewportSize({ width, height: 844 });
    await noWiderThan(page, width);
    for (const name of ["Path", "Summary", "Name of customer", "Description of customer"]) {
      expect((await page.getByRole("textbox", { name }).boundingBox())!.width, name).toBeGreaterThan(100);
    }
  });
}
