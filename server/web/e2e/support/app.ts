// What every set A test starts from: the signed-out app with nothing behind
// it, and a stubbed API for the requests to go to.
import { expect, test as base, type Locator, type Page, type Request } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** The API the tests send to. It doesn't exist: every call is answered by the `target` fixture. */
export const TARGET = "https://api.requara.test";

export const fixturePath = (name: string) => fileURLToPath(new URL(`../fixtures/${name}`, import.meta.url));
export const fixture = (name: string) => readFileSync(fixturePath(name), "utf8");

export type Call = { method: string; url: URL; headers: Record<string, string>; body: string | null };
type Reply = { status?: number; headers?: Record<string, string>; json?: unknown; body?: string };

/** The stubbed API: records what the app sent and answers it. */
export class Target {
  readonly calls: Call[] = [];
  private replies: { method: string; path: string; reply: Reply }[] = [];

  /** Answers `method path` with `reply` from now on (otherwise: 200 with the List users fixture). */
  respond(method: string, path: string, reply: Reply) {
    this.replies.unshift({ method, path, reply });
  }

  replyFor(req: Request): Reply {
    const path = new URL(req.url()).pathname;
    return this.replies.find((r) => r.method === req.method() && r.path === path)?.reply ?? { json: JSON.parse(fixture("list-users.json")) };
  }

  /** The most recent call. */
  get last(): Call {
    const c = this.calls[this.calls.length - 1];
    if (!c) throw new Error("The stubbed API was never called");
    return c;
  }
}

// The app's sends come from a web page, so the stub answers as an API that allows other origins.
const cors = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "*",
  "access-control-allow-headers": "*",
  "access-control-expose-headers": "*",
};

export const test = base.extend<{ target: Target; sealed: void }>({
  // Nothing but the built UI and the stub is reachable: the server's own
  // routes say "signed out" (vite preview would otherwise pass them to
  // whatever listens on :8080), and any other address fails the test.
  sealed: [
    async ({ context, baseURL }, use) => {
      const origin = new URL(baseURL!).origin;
      const strays: string[] = [];
      await context.route(
        (url) => url.origin !== origin && url.origin !== TARGET && !["data:", "blob:"].includes(url.protocol),
        (route) => {
          strays.push(route.request().url());
          return route.abort();
        },
      );
      await context.route(
        (url) => url.origin === origin && /^\/(api|auth|mock|scim)(\/|$)/.test(url.pathname),
        (route) => route.fulfill({ status: 401, json: { error: "not signed in" } }),
      );
      await use();
      expect(strays, "requests to addresses other than the app and the stubbed API").toEqual([]);
    },
    { auto: true },
  ],

  target: async ({ context }, use) => {
    const target = new Target();
    await context.route(`${TARGET}/**`, async (route) => {
      const req = route.request();
      if (req.method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
      target.calls.push({ method: req.method(), url: new URL(req.url()), headers: await req.allHeaders(), body: req.postData() });
      const reply = target.replyFor(req);
      return route.fulfill({
        status: reply.status ?? 200,
        headers: { ...cors, "x-request-id": "req_e2e_0001", ...reply.headers },
        ...(reply.json !== undefined ? { json: reply.json } : { body: reply.body ?? "" }),
      });
    });
    await use(target);
  },
});

export { expect, type Page };

// ----- the request page -----

export const urlBox = (page: Page) => page.getByRole("textbox", { name: "Request URL" });
export const nameBox = (page: Page) => page.getByRole("textbox", { name: "Request name" });
export const savedChip = (page: Page) => page.getByTestId("save-state");
export const requestTabs = (page: Page) => page.getByRole("tablist", { name: "Request", exact: true });
const responseTabs = (page: Page) => page.getByRole("tablist", { name: "Response" });
/** The response side: everything right of the divider. */
export const responsePane = (page: Page) => page.getByTestId("response-pane");

/** Opens the app (signed out) on the request page. */
export async function openApp(page: Page) {
  await page.goto("/requests");
  await expect(urlBox(page)).toBeVisible();
}

/** Creates a request from the + in the tab bar and gives it a name, method and URL. */
export async function newRequest(page: Page, r: { name: string; method?: string; url: string }) {
  const before = page.url();
  await page.getByTestId("open-requests").getByRole("button", { name: "New request" }).click();
  await expect(page).not.toHaveURL(before);
  await expect(nameBox(page)).toHaveValue("Untitled request");
  await nameBox(page).fill(r.name);
  if (r.method && r.method !== "GET") await pickMethod(page, r.method);
  await urlBox(page).fill(r.url);
}

/**
 * Picks a method from the method menu and waits until the menu has finished closing: it is gone
 * and focus is back on the method button. Radix keeps a closing menu mounted for a moment and
 * moves focus back to its trigger after that, so a step that starts sooner (opening the menu
 * again, on a busy CI machine) can land while the old menu is still closing and be lost (#408).
 */
export async function pickMethod(page: Page, method: string) {
  await page.getByRole("button", { name: /^Method / }).click();
  await page.getByRole("menuitem", { name: method, exact: true }).click();
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(page.getByRole("button", { name: `Method ${method}`, exact: true })).toBeFocused();
}

export async function openRequestTab(page: Page, name: "Params" | "Headers" | "Body" | "Auth" | "Scripts" | "Settings") {
  await requestTabs(page).getByRole("tab", { name: new RegExp(`^${name}`) }).click();
}

/** Adds a row to the Params or Headers table that is showing. */
export async function addRow(page: Page, key: string, value: string) {
  const table = page.getByRole("table");
  const rows = table.getByRole("row");
  const n = await rows.count(); // header row + filled rows + the blank row
  await rows.nth(n - 1).getByRole("textbox").first().fill(key);
  await expect(rows).toHaveCount(n + 1);
  await rows.nth(n - 1).getByRole("textbox", { name: "Value" }).fill(value);
}

/** Sends the open request and waits for the response's status line. */
export async function send(page: Page, status: string | RegExp = "200 OK") {
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(responsePane(page)).toContainText(status);
}

export async function openResponseTab(page: Page, name: "Body" | "Headers" | "Cookies" | "Timeline") {
  await responseTabs(page).getByRole("tab", { name: new RegExp(`^${name}`) }).click();
}

export async function save(page: Page) {
  await page.getByRole("button", { name: "More request actions" }).click();
  await page.getByRole("menuitem", { name: "Save", exact: true }).click();
  await expect(savedChip(page)).toHaveText("Saved");
}

/** A request in the sidebar's tree. */
export const treeRequest = (page: Page, name: string) => page.getByRole("complementary").getByText(name, { exact: true });

/** The text a Monaco editor shows (it draws spaces as non-breaking spaces). */
export async function editorText(editor: Locator): Promise<string> {
  const lines = editor.locator(".view-line");
  await expect(lines.first()).toBeVisible();
  // Monaco positions lines absolutely; the DOM order isn't the reading order.
  const all = await lines.evaluateAll((els) =>
    els
      .map((el) => ({ top: parseFloat((el as HTMLElement).style.top || "0"), text: el.textContent ?? "" }))
      .sort((a, b) => a.top - b.top)
      .map((l) => l.text),
  );
  return all.join("\n").replace(/\u00a0/g, " ");
}

/** Text without its white space, for comparing code whatever way the editor wrapped it. */
export const squash = (s: string) => s.replace(/\s+/g, "");

// ----- import -----

export async function openImport(page: Page) {
  await page.getByRole("complementary").getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("menuitem", { name: /^Import collection or cURL/ }).click();
  const dialog = page.getByRole("dialog", { name: "Import" });
  await expect(dialog).toBeVisible();
  return dialog;
}

/** Imports the Users API collection (e2e/fixtures) from its file. */
export async function importUsersApi(page: Page) {
  const dialog = await openImport(page);
  await dialog.locator('input[type="file"]').setInputFiles(fixturePath("users-api.postman_collection.json"));
  await expect(dialog.getByPlaceholder("…or paste the collection’s JSON or YAML")).toHaveValue(/Users API/);
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  await expect(page).toHaveURL(/\/collections\//);
  await expect(page.getByRole("heading", { name: "Users API" })).toBeVisible();
}

/** Imports the Orders API (e2e/fixtures/orders-api.yaml) on the APIs page. */
export async function importOrdersApi(page: Page) {
  await page.goto("/apis");
  await page.getByRole("button", { name: "Import OpenAPI" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.locator('input[type="file"]').setInputFiles(fixturePath("orders-api.yaml"));
  await dialog.getByRole("button", { name: "Import", exact: true }).click();
  await expect(dialog).toBeHidden();
}

/** Nothing in the page's main part reaches past the right edge of a window this wide. */
export async function noWiderThan(page: Page, width: number) {
  const wide = await page.locator("main").evaluate(
    (main, width) =>
      [main, ...main.querySelectorAll<HTMLElement>("*")]
        // Tabs and code scroll sideways in their own box.
        .filter((e) => !e.closest(".monaco-editor, .rq-sr-only, .rq-tabs, pre") && e.getBoundingClientRect().right > width + 1)
        .map((e) => `${e.tagName}.${e.className}`),
    width,
  );
  expect(wide).toEqual([]);
}

// ----- environments -----

/** Creates an environment with these variables on the Environments page. */
export async function createEnvironment(page: Page, name: string, vars: Record<string, string>) {
  await page.getByRole("navigation", { name: "Sections" }).getByRole("link", { name: "Environments" }).click();
  await page.getByRole("button", { name: "New environment" }).click();
  const dialog = page.getByRole("dialog", { name: "New environment" });
  await dialog.getByRole("textbox").fill(name);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await expect(page).toHaveURL(/\/environments\/.+/);
  const main = page.locator("#root");
  let i = 0;
  for (const [key, value] of Object.entries(vars)) {
    await main.getByPlaceholder("Add variable").nth(i).fill(key);
    await main.getByPlaceholder("Value", { exact: true }).nth(i).fill(value);
    i++;
  }
  await main.getByRole("button", { name: "Save", exact: true }).click();
  await expect(main.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
}

/** Picks the active environment in the top bar. */
export async function useEnvironment(page: Page, name: string) {
  const button = page.getByRole("button", { name: /^Environment: / });
  await button.click();
  await page.getByRole("menuitem", { name }).click();
  await expect(button).toContainText(name);
}

export async function openCollections(page: Page) {
  await page.getByRole("navigation", { name: "Sections" }).getByRole("link", { name: "Collections" }).click();
}
