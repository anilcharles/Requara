// The Docs screen (#1126): an API's reference page, signed out, on the engine in the browser.
import { expect, importOrdersApi, noWiderThan, openCollections, test } from "./support/app";

test("an imported API has a reference page, and the sidebar moves between its endpoints", async ({ page }) => {
  await importOrdersApi(page);
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Docs" }).click();
  await expect(page.getByRole("heading", { level: 2, name: "Create an order" })).toBeVisible();
  await expect(page).toHaveURL(/\/docs\/.+op=POST/);
  await page.getByRole("complementary").first().getByText("List orders").click();
  await expect(page.getByRole("heading", { level: 2, name: "List orders" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Parameters", exact: true })).toBeVisible();

  await page.getByRole("complementary").first().getByText("Create an order").click();
  await expect(page.getByRole("heading", { name: "Body parameters" })).toBeVisible();
  const request = page.getByRole("region", { name: "Request" });
  await expect(request).toContainText("curl");
  await request.getByRole("tab", { name: "Python" }).click();
  await expect(request).toContainText("requests");
  await page.getByRole("region", { name: "Response" }).getByRole("tab", { name: "400" }).click();

  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "OpenAPI (YAML)" }).click();
  expect((await download).suggestedFilename()).toBe("orders-api.yaml");

  await openCollections(page);
  await expect(page).toHaveURL(/\/requests/);
});

for (const width of [360, 800, 1100]) {
  test(`the reference page fits a ${width} px window`, async ({ page }) => {
    await importOrdersApi(page);
    await page.goto("/docs");
    await expect(page.getByRole("heading", { level: 2, name: "Create an order" })).toBeVisible();
    await page.setViewportSize({ width, height: 844 });
    await noWiderThan(page, width);
    await expect(page.getByRole("region", { name: "Request" }).locator("pre")).toBeAttached();
  });
}
