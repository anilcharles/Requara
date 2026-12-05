// Environments in a team workspace: create two, use their variables, switch between them.
import { addRequest, expect, newCollection, newEnvironment, newWorkspace, send, signIn, test, unique, useEnvironment } from "./support";

test("variables resolve from the active environment and follow a switch", async ({ page }) => {
  await signIn(page);
  await newWorkspace(page, "E2E environments");
  const origin = new URL(page.url()).origin;
  const staging = unique("Staging");
  const production = unique("Production");
  // The same variable points at two different pages of the server under test.
  await newEnvironment(page, staging, { server: origin, path: "api/version" });
  await newEnvironment(page, production, { server: origin, path: "auth/providers" });

  const collection = unique("Status");
  await newCollection(page, collection);
  await addRequest(page, collection, { name: "By environment", url: "{{server}}/{{path}}" });

  await useEnvironment(page, staging);
  let pane = await send(page);
  await expect(pane).toContainText('"name": "requara"');

  await useEnvironment(page, production);
  pane = await send(page);
  await expect(pane).toContainText('"providers"');
  await expect(pane).not.toContainText('"name": "requara"');

  // The choice is kept.
  await page.reload();
  await expect(page.getByRole("button", { name: "Environment", exact: true })).toContainText(production);
});
