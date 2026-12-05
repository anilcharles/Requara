// Retakes the README's pictures of the web UI: `npm run screenshots` (after `npm run build`).
// Everything on screen comes from e2e/fixtures and the stubbed API, so two runs give the same files.
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createEnvironment, expect, importUsersApi, nameBox, openApp, responsePane, send, TARGET, test, treeRequest, urlBox, useEnvironment } from "./support/app";

const out = (name: string) => fileURLToPath(new URL(`../../../docs/screenshots/${name}`, import.meta.url));

test.use({ reducedMotion: "reduce" });

test("README screenshots: the List users request, dark and light", async ({ page, target }) => {
  // The one number that differs between runs is how long the send took: show the same one every time.
  await page.addInitScript(() => {
    const Native = window.Worker;
    window.Worker = class extends Native {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        this.addEventListener("message", (e) => {
          const result = (e as MessageEvent).data?.ok?.result;
          if (result && typeof result.durationMs === "number") result.durationMs = 11;
        });
      }
    };
  });

  await openApp(page);
  await createEnvironment(page, "Production", { base_url: TARGET, next_cursor: "c_20" });
  await useEnvironment(page, "Production");
  await importUsersApi(page);
  await treeRequest(page, "List users").click();
  await expect(nameBox(page)).toHaveValue("List users");

  // Only what the picture is about: one open tab, and the first-use "Scratch" folder closed.
  const tabs = page.getByRole("tablist", { name: "Open requests" });
  await tabs.getByRole("tab", { name: "Example request" }).hover(); // its close button shows on hover
  await tabs.getByRole("button", { name: "Close Example request" }).click();
  await expect(tabs.getByRole("tab")).toHaveCount(1);
  await page.getByRole("complementary").getByText("Scratch", { exact: true }).click();
  await expect(treeRequest(page, "Example request")).toBeHidden();

  // The query is in the Params rows only; next to them in the URL it would be sent twice (#57).
  await expect(urlBox(page)).toHaveValue("{{base_url}}/v1/users");

  await send(page);
  expect(target.last.url.href).toBe(`${TARGET}/v1/users?limit=20&role=admin`);
  await expect(responsePane(page)).toContainText("11 ms");
  await expect(responsePane(page).locator(".view-line").first()).toContainText("{");

  const shoot = async (file: string) => {
    await expect(page.locator(".rq-toast")).toHaveCount(0);
    await page.mouse.move(720, 700); // off every control: no hover or tooltip
    await page.evaluate(async () => {
      (document.activeElement as HTMLElement | null)?.blur();
      await document.fonts.ready;
    });
    // The page has settled when two shots in a row are the same picture.
    let shot = await page.screenshot({ animations: "disabled", caret: "hide" });
    for (let same = 0, tries = 0; same < 2; tries++) {
      expect(tries, "the page never stopped changing").toBeLessThan(20);
      await page.waitForTimeout(150);
      const next = await page.screenshot({ animations: "disabled", caret: "hide" });
      same = next.equals(shot) ? same + 1 : 0;
      shot = next;
    }
    writeFileSync(out(file), shot);
  };

  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await shoot("web-dark.png");

  await page.getByRole("button", { name: "Switch to light theme" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator(".monaco-editor").first()).toHaveClass(/\bvs\b/);
  await shoot("web-light.png");
});
