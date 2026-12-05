// The code snippet for a request, in each language.
import type { Page } from "@playwright/test";
import { addRow, editorText, expect, newRequest, openApp, openRequestTab, squash, TARGET, test } from "./support/app";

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
