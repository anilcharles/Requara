import { describe, expect, it } from "vitest";
// Vite's ?raw imports: the engine's worker file and the main-thread client as text.
import workerSrc from "../../public/core/worker.js?raw";
import coreSrc from "./core.ts?raw";

// A failed engine load stays failed until the page reloads (#491), so both
// load-failure paths (the worker's own load, and the worker script failing
// to start) must say to reload the page.
describe("engine load failure text (#491)", () => {
  it("the worker's load error tells the user to reload the page", () => {
    expect(workerSrc).toContain("Reload the page to try again.");
    expect(workerSrc).not.toContain("send again");
  });
  it("the main-thread error (the worker script failing) tells the user to reload the page", () => {
    expect(coreSrc).toContain("Reload the page to try again.");
    expect(coreSrc).not.toContain("send again");
  });
});
