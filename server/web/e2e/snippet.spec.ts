// The code snippet for a request, in each language.
import type { Page } from "@playwright/test";
import { addRow, editorText, expect, newRequest, openApp, openRequestTab, send, squash, TARGET, test } from "./support/app";

// Found by role alone, then checked by its title: in Playwright's Firefox, reading the editor's
// lines through a dialog that is looked up by its name crashes the page.
const snippetDialog = (page: Page) => page.getByRole("dialog");
const openSnippet = async (page: Page) => {
  await page.getByRole("button", { name: "More request actions" }).click();
  await page.getByRole("menuitem", { name: "Code snippet" }).click();
  await expect(snippetDialog(page).getByRole("heading", { name: "Code snippet" })).toBeVisible();
};

test("the code snippet matches the request in each language", async ({ page }) => {
  await openApp(page);
  await newRequest(page, { name: "Create user", method: "POST", url: `${TARGET}/v1/users` });
  await addRow(page, "notify", "true");
  await openRequestTab(page, "Headers");
  await addRow(page, "X-Trace", "e2e-snippet");

  await openSnippet(page);
  const dialog = snippetDialog(page);
  const url = `${TARGET}/v1/users?notify=true`;
  const language = (name: string) => dialog.getByRole("tab", { name, exact: true });
  const code = () => editorText(dialog);
  // Long lines wrap in the editor, so these compare without white space.
  const has = async (text: string) => expect.poll(async () => squash(await code())).toContain(squash(text));

  await expect(language("cURL")).toHaveAttribute("aria-selected", "true");
  await expect.poll(code).toBe(`curl -X POST '${url}' \\\n  -H 'X-Trace: e2e-snippet'`);

  await language("JavaScript").click();
  await has(`await fetch("${url}", {`);
  await has('method: "POST",');
  await has('"X-Trace": "e2e-snippet",');

  await language("Python").click();
  await has(`url = "${url}"`);
  await has('"X-Trace": "e2e-snippet",');
  await has('requests.request("POST", url, headers=headers)');

  await language("Go").click();
  await has(`http.NewRequest("POST", "${url}", body)`);
  await has('req.Header.Set("X-Trace", "e2e-snippet")');

  await language("HTTPie").click();
  await expect.poll(code).toBe(`http POST '${url}' \\\n  'X-Trace:e2e-snippet'`);
});

test("the snippet follows the request when it changes", async ({ page }) => {
  await openApp(page);
  await newRequest(page, { name: "Delete user", method: "DELETE", url: `${TARGET}/v1/users/usr_3m9q` });
  const open = () => openSnippet(page);
  const dialog = snippetDialog(page);

  await open();
  await expect.poll(() => editorText(dialog)).toBe(`curl -X DELETE '${TARGET}/v1/users/usr_3m9q'`);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();

  await page.getByRole("textbox", { name: "Request URL" }).fill(`${TARGET}/v1/users/usr_8f2k`);
  await open();
  await expect.poll(() => editorText(dialog)).toBe(`curl -X DELETE '${TARGET}/v1/users/usr_8f2k'`);
});

test("a parameter that is in the URL and in Params is in the snippet once", async ({ page }) => {
  // #57, in the snippet.
  await openApp(page);
  await newRequest(page, { name: "Search users", url: `${TARGET}/v1/users?page=1` });
  await addRow(page, "page", "1");
  await addRow(page, "role", "admin");
  await openSnippet(page);
  await expect.poll(() => editorText(snippetDialog(page))).toBe(`curl -X GET '${TARGET}/v1/users?page=1&role=admin'`);
});

test("a query API key is in the snippet once, as it is sent", async ({ page, target }) => {
  // #113: the snippet used to add the key after the one already in the query.
  // The query is not in alphabetical order, so a sorted one would not pass, and the row and the
  // key have a space and a "!" in them: sent as "+" and "%21", and shown that way (#123).
  await openApp(page);
  await newRequest(page, { name: "List items", url: `${TARGET}/v1/items?role=admin&api_key=old&page=1` });
  await addRow(page, "filter", "new users!");
  await openRequestTab(page, "Auth");
  await page.getByRole("button", { name: /^Inherit/ }).click();
  await page.getByRole("menuitem", { name: "API key", exact: true }).click();
  await page.getByPlaceholder("X-API-Key").fill("api_key");
  await page.getByPlaceholder("{{api_key}}").fill("new key!");
  await page.getByRole("tab", { name: "Query", exact: true }).click();

  await send(page);
  expect(target.last.url.search).toBe("?role=admin&api_key=new+key%21&page=1&filter=new+users%21");

  await openSnippet(page);
  const dialog = snippetDialog(page);
  const shown = `${TARGET}/v1/items${target.last.url.search}`;
  const has = async (text: string) => expect.poll(async () => squash(await editorText(dialog))).toContain(squash(text));
  // The URL is long enough to wrap in the editor, so it is compared without white space.
  await expect.poll(async () => squash(await editorText(dialog))).toBe(squash(`curl -X GET '${shown}'`));
  for (const [name, text] of [
    ["JavaScript", `await fetch("${shown}", {`],
    ["Python", `url = "${shown}"`],
    ["Go", `http.NewRequest("GET", "${shown}", body)`],
    ["HTTPie", `http GET '${shown}'`],
  ]) {
    await dialog.getByRole("tab", { name, exact: true }).click();
    await has(text);
  }
});

test("a space or a quote typed in the URL's query is in the snippet as it is sent", async ({ page, target }) => {
  // #178: the snippet used to show the URL's own query as typed although it is sent percent-encoded.
  // Valid percent-encoding, ":" and "/" are sent as typed, and shown that way.
  await openApp(page);
  await newRequest(page, { name: "Search items", url: `${TARGET}/v1/search?q=a b"c<d>'e'é&at=a%20b:c/d#top` });
  await addRow(page, "role", "site admin");

  await send(page);
  expect(target.last.url.search).toBe("?q=a%20b%22c%3Cd%3E%27e%27%C3%A9&at=a%20b:c/d&role=site+admin");

  await openSnippet(page);
  const dialog = snippetDialog(page);
  const shown = `${TARGET}/v1/search${target.last.url.search}#top`;
  const has = async (text: string) => expect.poll(async () => squash(await editorText(dialog))).toContain(squash(text));
  for (const [name, text] of [
    ["cURL", `curl -X GET '${shown}'`],
    ["JavaScript", `await fetch("${shown}", {`],
    ["Python", `url = "${shown}"`],
    ["Go", `http.NewRequest("GET", "${shown}", body)`],
    ["HTTPie", `http GET '${shown}'`],
  ]) {
    await dialog.getByRole("tab", { name, exact: true }).click();
    await has(text);
  }
});

test("with Encode URL off, the snippet shows the query as written, as it is sent", async ({ page, target }) => {
  // #177: the snippet used to percent-encode the row and the key although they are sent as written.
  await openApp(page);
  await newRequest(page, { name: "Filter items", url: `${TARGET}/v1/items?page=1` });
  await addRow(page, "filter", "a:b/c");
  await openRequestTab(page, "Auth");
  await page.getByRole("button", { name: /^Inherit/ }).click();
  await page.getByRole("menuitem", { name: "API key", exact: true }).click();
  await page.getByPlaceholder("X-API-Key").fill("api_key");
  await page.getByPlaceholder("{{api_key}}").fill("k:1/2");
  await page.getByRole("tab", { name: "Query", exact: true }).click();
  await page.getByRole("button", { name: "More request actions" }).click();
  await page.getByRole("menuitem", { name: "Request settings" }).click();
  const encode = page.getByText("Encode URL automatically").locator("xpath=../..").getByRole("switch");
  await expect(encode).toHaveAttribute("aria-checked", "true");
  await encode.click();
  await expect(encode).toHaveAttribute("aria-checked", "false");

  await send(page);
  expect(target.last.url.search).toBe("?page=1&filter=a:b/c&api_key=k:1/2");

  await openSnippet(page);
  const dialog = snippetDialog(page);
  const shown = `${TARGET}/v1/items${target.last.url.search}`;
  const has = async (text: string) => expect.poll(async () => squash(await editorText(dialog))).toContain(squash(text));
  for (const [name, text] of [
    ["cURL", `curl -X GET '${shown}'`],
    ["JavaScript", `await fetch("${shown}", {`],
    ["Python", `url = "${shown}"`],
    ["Go", `http.NewRequest("GET", "${shown}", body)`],
    ["HTTPie", `http GET '${shown}'`],
  ]) {
    await dialog.getByRole("tab", { name, exact: true }).click();
    await has(text);
  }
});
