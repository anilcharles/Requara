// Set B: the signed-in app against a running server (REQUARA_E2E_URL), with
// Keycloak as the sign-in provider and the dev users from CONTRIBUTING.md "Develop".
import { expect, test as base, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";

export const SERVER = process.env.REQUARA_E2E_URL ?? "";
const PASSWORD = process.env.REQUARA_E2E_PASSWORD ?? "requara-dev";

/** The dev users in dev/infra/keycloak/acme-realm.json. */
export const USERS = {
  alex: { username: "alex.chen", email: "alex@acme.dev" },
  priya: { username: "priya.raman", email: "priya@acme.dev" },
  /** In no publisher group. */
  jonas: { username: "jonas.tan", email: "jonas@acme.dev" },
} as const;
export type User = keyof typeof USERS;

export const test = base.extend<{ server: void }>({
  // Without a server to talk to, every test is skipped and says why.
  server: [
    async ({}, use, testInfo) => {
      testInfo.skip(!SERVER, "Set B needs a running server: set REQUARA_E2E_URL (the address the app is opened at, for example http://localhost:5173; see e2e/README.md)");
      await use();
    },
    { auto: true },
  ],
});
export { expect };

/** A name no earlier run used, so the tests can repeat against the same server. */
export const unique = (what: string) => `${what} ${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

/** Signs in through Keycloak and lands in the app. */
export async function signIn(page: Page, who: User = "alex") {
  await page.goto("/signin");
  await page.getByRole("button", { name: /^Continue with / }).first().click();
  await page.locator("#username").fill(USERS[who].username);
  await page.locator("#password").fill(PASSWORD);
  await page.locator("#kc-login").click();
  await expect(page.getByRole("button", { name: "Account" })).not.toContainText("Not signed in");
}

/** A second person: their own browser session, signed in. */
export async function signedInAs(browser: Browser, who: User): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext({ baseURL: SERVER });
  const page = await context.newPage();
  await signIn(page, who);
  return { context, page };
}

// ----- the app, signed in -----

/** Creates a team workspace and switches to it. Every test works in its own. */
export async function newWorkspace(page: Page, what: string): Promise<string> {
  const name = unique(what);
  const switcher = page.getByRole("button", { name: /^Workspace: / });
  await switcher.click();
  await pick(page.getByRole("menuitem", { name: /^New team workspace/ }));
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").first().fill(name);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await expect(switcher).toContainText(name);
  return name;
}

export async function switchWorkspace(page: Page, name: string) {
  const switcher = page.getByRole("button", { name: /^Workspace: / });
  await switcher.click();
  await pick(page.getByRole("menuitem", { name }));
  await expect(switcher).toContainText(name);
}

// Picks an item of the workspace menu with the keyboard. Every run adds workspaces, and the menu
// does not scroll: past about twenty of them its last items are below the window and can't be clicked.
async function pick(item: Locator) {
  await expect(item).toBeAttached();
  await item.press("Enter");
}

const sidebar = (page: Page) => page.getByRole("complementary");
export const inSidebar = (page: Page, text: string) => sidebar(page).getByText(text, { exact: true });

export async function openCollections(page: Page) {
  await page.getByRole("navigation", { name: "Sections" }).getByRole("link", { name: "Collections" }).click();
}

/** Creates a collection from the sidebar's New menu; ends on its settings page. */
export async function newCollection(page: Page, name: string) {
  await openCollections(page);
  await sidebar(page).getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("menuitem", { name: "New collection" }).click();
  const dialog = page.getByRole("dialog", { name: "New collection" });
  await dialog.getByRole("textbox").fill(name);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page).toHaveURL(/\/collections\/.+/);
  await expect(page.getByRole("heading", { name })).toBeVisible();
}

/** Adds a request to a collection from its menu in the sidebar, names it, sets its URL and saves it. */
export async function addRequest(page: Page, collection: string, r: { name: string; url: string }) {
  await inSidebar(page, collection).hover();
  await sidebar(page).getByRole("button", { name: `${collection} actions` }).click();
  await page.getByRole("menuitem", { name: "Add request", exact: true }).click();
  await expect(page).toHaveURL(/\/requests\/.+/);
  const name = page.getByRole("textbox", { name: "Request name" });
  await expect(name).toHaveValue("Untitled request");
  await name.fill(r.name);
  await page.getByRole("textbox", { name: "Request URL" }).fill(r.url);
  await page.getByRole("button", { name: "More request actions" }).click();
  await page.getByRole("menuitem", { name: "Save", exact: true }).click();
  await expect(page.getByTestId("save-state")).toHaveText("Saved");
  await expect(inSidebar(page, r.name)).toBeVisible();
}

/** Sends the open request and returns the response pane once the status shows. */
export async function send(page: Page, status: string | RegExp = "200 OK") {
  await page.getByRole("button", { name: "Send", exact: true }).click();
  const pane = page.getByTestId("response-pane");
  await expect(pane).toContainText(status);
  return pane;
}

/** Creates an environment with these variables. */
export async function newEnvironment(page: Page, name: string, vars: Record<string, string>) {
  await page.getByRole("navigation", { name: "Sections" }).getByRole("link", { name: "Environments" }).click();
  await page.getByRole("button", { name: "New environment" }).click();
  const dialog = page.getByRole("dialog", { name: "New environment" });
  await dialog.getByRole("textbox").fill(name);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await expect(page).toHaveURL(/\/environments\/.+/);
  let i = 0;
  for (const [key, value] of Object.entries(vars)) {
    await page.getByPlaceholder("Add variable").nth(i).fill(key);
    await page.getByPlaceholder("Value", { exact: true }).nth(i).fill(value);
    i++;
  }
  const saveButton = page.locator("#root").getByRole("button", { name: "Save", exact: true });
  await saveButton.click();
  await expect(saveButton).toBeDisabled();
}

export async function useEnvironment(page: Page, name: string) {
  const button = page.getByRole("button", { name: /^Environment: / });
  await button.click();
  await page.getByRole("menuitem", { name }).click();
  await expect(button).toContainText(name);
}
