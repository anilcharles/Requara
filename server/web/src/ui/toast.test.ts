import { describe, expect, it } from "vitest";
import css from "./ui.css?raw";

// jsdom has no layout, so this guards the rules; the toasts themselves are checked in a browser (#1014).
function rule(selector: string) {
  const at = css.indexOf(`${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
}

describe("toast icon", () => {
  it("sits on the first line, not centred on a wrapped text", () => {
    expect(rule(".rq-toast")).toContain("align-items: flex-start");
  });

  it("keeps its size when the text wraps, centred on the first line", () => {
    const body = rule(".rq-toast > svg");
    expect(body).toContain("flex-shrink: 0");
    expect(body).toContain("margin-top: calc((1lh - 15px) / 2)");
  });
});
