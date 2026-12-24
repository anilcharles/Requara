// Design and Docs on a server (#1126): an owner edits and publishes; what others may do follows their role.
import { fileURLToPath } from "node:url";
import { expect, newWorkspace, signedInAs, signIn, switchWorkspace, test, USERS } from "./support";

const SPEC = fileURLToPath(new URL("../fixtures/orders-api.yaml", import.meta.url));

test("an API is edited and published, a viewer only reads it, and an editor can't publish", async ({ page, browser }) => {
  await signIn(page, "alex");
  const workspace = await newWorkspace(page, "E2E design");
  await page.goto("/apis");
  await page.getByRole("button", { name: "Import OpenAPI" }).click();
  await page.locator('input[type="file"]').setInputFiles(SPEC);
  await page.getByRole("dialog").getByRole("button", { name: "Import", exact: true }).click();

  // The owner publishes a first version, then a change to it.
  const publish = async (version: string) => {
    await page.getByRole("button", { name: /^Publish v/ }).click();
    const dialog = page.getByRole("dialog", { name: `Publish ${version}?` });
    await dialog.getByRole("checkbox", { name: "Email workspace members the changelog" }).uncheck();
    await dialog.getByRole("button", { name: "Publish", exact: true }).click();
    await expect(page.getByText(`Orders API ${version} is live. Docs are updated.`)).toBeVisible();
  };
  await expect(page.getByText(/ of \d+ rules passing/)).toBeVisible();
  await publish("v1.0.0");
  await page.getByRole("button", { name: "+ Add field" }).click();
  await page.keyboard.type("coupon");
  await expect(page.getByText(/coupon/).first()).toBeVisible();
  await expect(page.getByText("Non-breaking. Safe to ship as a minor version.")).toBeVisible();
  await publish("v1.1.0");
  await page.getByRole("textbox", { name: "Summary" }).fill("Place an order");
  await expect(page.getByText("Draft saved")).toBeVisible();
  const design = page.url();

  // As the workspace's Share dialog does.
  const headers = { "X-Requested-With": "requara" };
  const invite = (role: string) => page.request.post("/api/members/invite", { headers, data: { email: USERS.jonas.email, role } });
  expect((await invite("viewer")).ok()).toBe(true);

  const other = await signedInAs(browser, "jonas");
  try {
    await switchWorkspace(other.page, workspace);
    await other.page.goto(design);
    await expect(other.page.getByRole("textbox", { name: "Summary" })).toHaveValue("Place an order");
    await expect(other.page.getByRole("textbox", { name: "Summary" })).toBeDisabled();
    await expect(other.page.getByRole("button", { name: /^Publish/ })).toBeDisabled();
    // The published version, without the draft's new summary.
    await other.page.goto(design.replace("/design/", "/docs/"));
    await expect(other.page.getByRole("heading", { level: 2, name: "Create an order" })).toBeVisible();
    await expect(other.page.getByText("coupon", { exact: true })).toBeVisible();
    const download = other.page.waitForEvent("download");
    await other.page.getByRole("button", { name: "JSON" }).click();
    expect((await download).suggestedFilename()).toBe("orders-api.json");

    const me = await (await other.page.request.get("/api/me", { headers })).json();
    expect((await page.request.patch(`/api/members/${me.id}`, { headers, data: { role: "editor" } })).ok()).toBe(true);
    await other.page.goto(design);
    await other.page.getByRole("textbox", { name: "Summary" }).fill("Order now");
    await expect(other.page.getByText("Draft saved")).toBeVisible();
    await expect(other.page.getByRole("button", { name: /^Publish/ })).toBeDisabled();
    await expect(other.page.getByText(/Publishing needs a publisher role/)).toBeVisible();
  } finally {
    await other.context.close();
  }

  await page.reload();
  await expect(page.getByRole("textbox", { name: "Summary" })).toHaveValue("Order now");
});
