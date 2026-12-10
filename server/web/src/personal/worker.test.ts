import { describe, expect, it } from "vitest";
// Vite's ?raw import: the engine's worker file as text (no Node APIs in the build).
import workerSrc from "../../public/core/worker.js?raw";

// The engine's worker runs outside the app, so its load-failure text is checked
// against the file itself. A failed engine load stays failed until the page
// reloads (#491), so the text must say to reload.
describe("engine load failure text (#491)", () => {
  it("tells the user to reload the page, since the engine doesn't retry in the same page", () => {
    expect(workerSrc).toContain("Reload the page to try again.");
    expect(workerSrc).not.toContain("send again");
  });
});
