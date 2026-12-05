// Collections in a team workspace: create one, add a request, give it variables.
// The requests go to the server under test itself (its public /api/version and /healthz).
import { addRequest, expect, inSidebar, newCollection, newWorkspace, send, signIn, test, unique } from "./support";

test("create a collection, add a request to it and send it", async ({ page }) => {
  await signIn(page);
  await newWorkspace(page, "E2E collections");
  const collection = unique("Orders");
  await newCollection(page, collection);
  await addRequest(page, collection, { name: "Server version", url: `${new URL(page.url()).origin}/api/version` });

  const pane = await send(page);
  await expect(pane).toContainText('"name": "requara"');

  // Saved on the server: still there after a reload.
  await page.reload();
  await expect(inSidebar(page, collection)).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Request name" })).toHaveValue("Server version");
});

test("a collection's variables resolve in its requests", async ({ page }) => {
  await signIn(page);
  await newWorkspace(page, "E2E variables");
  const collection = unique("Billing");
  await newCollection(page, collection);

  // Variables tab of the collection's settings.
  const origin = new URL(page.url()).origin;
  await page.getByPlaceholder("Add parameter").fill("server");
  await page.getByRole("textbox", { name: "Value" }).first().fill(origin);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();

  await addRequest(page, collection, { name: "Version by variable", url: "{{server}}/api/version" });
  const pane = await send(page);
  await expect(pane).toContainText('"name": "requara"');
});
