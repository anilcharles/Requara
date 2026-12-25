// Import: Postman, Bruno and Insomnia collection files and a cURL command (e2e/fixtures).
import { createEnvironment, expect, fixture, fixturePath, importUsersApi, nameBox, openApp, openImport, openRequestTab, send, TARGET, test, treeRequest, urlBox, useEnvironment } from "./support/app";

test("an imported Postman collection's requests open and send", async ({ page, target }) => {
  await openApp(page);
  // The collection's own base_url would lose to the first-use "Personal" environment's.
  await createEnvironment(page, "Production", { base_url: TARGET });
  await useEnvironment(page, "Production");
  await importUsersApi(page);

  for (const name of ["List users", "Create user", "Delete user"]) await expect(treeRequest(page, name)).toBeVisible();

  await treeRequest(page, "List users").click();
  await expect(nameBox(page)).toHaveValue("List users");
  // The query is in the Params table, not in the URL as well.
  await expect(urlBox(page)).toHaveValue("{{base_url}}/v1/users");
  await expect(page.getByRole("checkbox", { name: "Send limit" })).toBeChecked();
  await expect(page.getByRole("checkbox", { name: "Send role" })).toBeChecked();
  await expect(page.getByRole("checkbox", { name: "Send cursor" })).not.toBeChecked();
  await send(page);
  expect(target.last.method).toBe("GET");
  expect(target.last.url.href).toBe(`${TARGET}/v1/users?limit=20&role=admin`);
  expect(target.last.headers["x-client"]).toBe("requara-e2e");

  target.respond("POST", "/v1/users", { status: 201, json: { id: "usr_9x1c", name: "Katherine Johnson" } });
  await treeRequest(page, "Create user").click();
  await expect(nameBox(page)).toHaveValue("Create user");
  await send(page, "201 Created");
  expect(target.last.method).toBe("POST");
  expect(JSON.parse(target.last.body!)).toEqual({ name: "Katherine Johnson", role: "member" });
});

test("an imported Bruno collection brings its environment, and its request sends", async ({ page, target }) => {
  await openApp(page);
  const dialog = await openImport(page);
  await dialog.locator('input[type="file"]').setInputFiles(fixturePath("orders.bruno.yml"));
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Bruno Orders" })).toBeVisible();
  await useEnvironment(page, "Staging");
  await treeRequest(page, "List orders").click();
  await send(page);
  expect(target.last.url.href).toBe(`${TARGET}/v1/orders?limit=5`);
  // The folder's auth.
  expect(target.last.headers["authorization"]).toBe("Bearer bruno-token");
});

test("an imported Insomnia collection says what it left out, and its request sends", async ({ page, target }) => {
  target.respond("POST", "/v1/users", { status: 201, json: { id: "usr_1" } });
  await openApp(page);
  const dialog = await openImport(page);
  await dialog.locator('input[type="file"]').setInputFiles(fixturePath("users.insomnia.yaml"));
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  const left = page.getByRole("dialog", { name: "Not carried over" });
  await expect(left).toContainText("gRPC requests: Watch");
  await left.getByRole("button", { name: "OK" }).click();
  await expect(left).toBeHidden();
  await useEnvironment(page, "QA");
  await treeRequest(page, "Create user").click();
  await send(page, "201 Created");
  expect(JSON.parse(target.last.body!)).toEqual({ name: "Ada" });
});

test("an imported cURL command opens as a request and sends", async ({ page, target }) => {
  target.respond("POST", "/v1/users", { status: 201, json: { id: "usr_9x1c" } });
  await openApp(page);
  const dialog = await openImport(page);
  await dialog.getByRole("tab", { name: "cURL command" }).click();
  await dialog.getByRole("textbox").fill(fixture("create-user.curl.txt"));
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  await expect(dialog).toBeHidden();

  await expect(page).toHaveURL(/\/requests\/.+/);
  await expect(page.getByRole("button", { name: "Method POST" })).toBeVisible();
  await expect(urlBox(page)).toHaveValue(`${TARGET}/v1/users`);
  // A request with a body opens on its Body tab.
  await openRequestTab(page, "Params");
  await expect(page.getByRole("checkbox", { name: "Send notify" })).toBeChecked();

  await send(page, "201 Created");
  expect(target.last.method).toBe("POST");
  expect(target.last.url.href).toBe(`${TARGET}/v1/users?notify=true`);
  expect(target.last.headers["x-trace"]).toBe("e2e-curl");
  expect(target.last.headers["content-type"]).toContain("application/json");
  expect(JSON.parse(target.last.body!)).toEqual({ name: "Katherine Johnson", role: "member" });
});

test("a file that isn't a collection is refused with a message", async ({ page }) => {
  await openApp(page);
  const dialog = await openImport(page);
  await dialog.getByPlaceholder("…or paste the collection’s JSON or YAML").fill("this is not a collection");
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  await expect(dialog.getByRole("alert")).toBeVisible();
  await expect(dialog).toBeVisible();
});
