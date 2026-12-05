// Environments: {{variables}} resolve from the active one.
import { addRow, createEnvironment, expect, newRequest, openApp, openCollections, openRequestTab, send, TARGET, test, useEnvironment } from "./support/app";

test("variables in the URL and a header resolve from the active environment, and follow a switch", async ({ page, target }) => {
  await openApp(page);
  await createEnvironment(page, "Staging", { api_url: `${TARGET}/staging`, api_token: "stg-123" });
  await createEnvironment(page, "Production", { api_url: `${TARGET}/prod`, api_token: "prod-456" });

  await openCollections(page);
  await newRequest(page, { name: "Who am I", url: "{{api_url}}/v1/me" });
  await openRequestTab(page, "Headers");
  await addRow(page, "X-Token", "{{api_token}}");

  await useEnvironment(page, "Staging");
  await send(page);
  expect(target.last.url.href).toBe(`${TARGET}/staging/v1/me`);
  expect(target.last.headers["x-token"]).toBe("stg-123");

  await useEnvironment(page, "Production");
  await send(page);
  expect(target.calls).toHaveLength(2);
  expect(target.last.url.href).toBe(`${TARGET}/prod/v1/me`);
  expect(target.last.headers["x-token"]).toBe("prod-456");
});

test("the active environment and its variables survive a reload", async ({ page, target }) => {
  await openApp(page);
  await createEnvironment(page, "Staging", { api_url: `${TARGET}/staging` });
  await useEnvironment(page, "Staging");

  await page.reload();
  await expect(page.getByRole("button", { name: "Environment", exact: true })).toContainText("Staging");
  await expect(page.getByPlaceholder("Add variable").first()).toHaveValue("api_url");

  await openCollections(page);
  await newRequest(page, { name: "Health", url: "{{api_url}}/health" });
  await send(page);
  expect(target.last.url.href).toBe(`${TARGET}/staging/health`);
});
