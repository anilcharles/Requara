import { describe, expect, it } from "vitest";
import css from "./ui.css?raw";

// jsdom does not evaluate media queries, so these tests guard the CSS text that
// design/interaction.md section 10 asks for. The motion itself is checked in Firefox.
const REDUCE = "@media (prefers-reduced-motion: reduce) {";

function reduceBlock() {
  const at = css.lastIndexOf(REDUCE);
  expect(at).toBeGreaterThan(-1);
  // The block is the last thing in the file; it must come after the base rules.
  return css.slice(at);
}

function keyframes(name: string) {
  const at = css.indexOf(`@keyframes ${name} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}\n", at) + 1);
}

describe("reduced motion", () => {
  it("swaps the overlay enter animations for a plain fade", () => {
    const block = reduceBlock();
    for (const sel of [".rq-menu", ".rq-dialog", ".rq-drawer", ".rq-toast"]) {
      expect(block).toMatch(new RegExp(`\\${sel}[,\\s][^{]*\\{ animation-name: rq-fade; \\}`));
    }
    expect(keyframes("rq-fade")).not.toContain("transform");
  });

  it("covers every element that animates with a translate or scale", () => {
    const moving = ["rq-pop", "rq-slide"];
    const block = reduceBlock();
    const re = /([^{}]+)\{[^}]*animation:\s*([\w-]+)/g;
    for (const m of css.slice(0, css.lastIndexOf(REDUCE)).matchAll(re)) {
      if (!moving.includes(m[2])) continue;
      const sel = m[1].trim().split(/\s+/).pop()!;
      expect(block, `${sel} uses ${m[2]}`).toContain(sel);
    }
  });

  it("stops the spinner", () => {
    expect(reduceBlock()).toContain(".rq-spin { animation: none; }");
  });

  it("removes the edge-fade transition from dropdown menus too", () => {
    expect(reduceBlock()).toMatch(/\.rq-menu\[role="menu"\] \{ transition: none; \}/);
  });

  it("keeps skeletons static in both modes", () => {
    expect(css).not.toContain("rq-pulse");
    const at = css.indexOf(".rq-skel {");
    expect(css.slice(at, css.indexOf("}", at))).not.toContain("animation");
  });
});
