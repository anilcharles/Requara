// On a phone (#1110): the sidebar is a menu over the page, the request page stacks, and nothing is off screen.
import { createEnvironment, expect, importUsersApi, openApp, responsePane, send, TARGET, test, treeRequest, urlBox, useEnvironment } from "./support/app";

const PHONE = { width: 390, height: 844 };

test("the menu opens over the page, and the request page is usable", async ({ page, target }) => {
  await openApp(page);
  await createEnvironment(page, "Production", { base_url: TARGET });
  await useEnvironment(page, "Production");
  await importUsersApi(page);

  await page.setViewportSize(PHONE);
  await expect(page.getByRole("complementary")).toBeHidden();
  await page.getByRole("button", { name: "Menu", exact: true }).click();
  await treeRequest(page, "List users").click();
  await expect(page.getByRole("dialog")).toHaveCount(0); // going somewhere closes it

  await send(page);
  expect(target.last.url.pathname).toBe("/v1/users");
  const url = (await urlBox(page).boundingBox())!;
  const button = (await page.getByRole("button", { name: "Send", exact: true }).boundingBox())!;
  const params = (await page.getByRole("table").boundingBox())!;
  const response = (await responsePane(page).boundingBox())!;
  expect(url.width).toBeGreaterThan(150);
  expect(button.x + button.width).toBeLessThanOrEqual(PHONE.width);
  expect(response.y).toBeGreaterThanOrEqual(params.y + params.height);
  expect(response.width).toBeGreaterThan(300);
});

for (const width of [360, 390, 800]) {
  test(`no page is wider than a ${width} px window`, async ({ page }) => {
    await openApp(page);
    await page.setViewportSize({ width, height: 844 });
    for (const path of ["/requests", "/apis", "/history", "/environments", "/mocks", "/monitors", "/settings/profile", "/settings/preferences"]) {
      await page.goto(path);
      await expect(page.getByRole("heading", { level: 1 })).toBeAttached();
      await expect(page.locator("main").getByRole("button").first()).toBeVisible();
      const wide = await page.locator("main").evaluate((main) =>
        [main, ...main.querySelectorAll<HTMLElement>("*")]
          .filter((e) => !e.closest(".monaco-editor, .rq-sr-only") && e.getBoundingClientRect().right > innerWidth + 1)
          // Tabs scroll sideways in their strip.
          .filter((e) => !e.closest(".rq-tabs"))
          .map((e) => `${e.tagName}.${e.className}`),
      );
      expect(wide, path).toEqual([]);
    }
  });
}

test("environment values can be read at 390, 800 and 960 px", async ({ page }) => {
  await openApp(page);
  await createEnvironment(page, "Production", { base_url: TARGET });
  for (const width of [390, 800, 960]) {
    await page.setViewportSize({ width, height: 700 });
    const value = page.getByRole("textbox", { name: "Value of base_url" });
    await expect.poll(async () => (await value.boundingBox())!.width, { message: `${width} px` }).toBeGreaterThan(190);
    await expect(page.getByRole("button", { name: "Delete variable" })).toBeInViewport();
  }
});
