import { describe, expect, it } from "vitest";
import { methodColor } from "../lib";
import { theme } from "./kit";
import tokens from "./tokens.css?raw";
import css from "./ui.css?raw";

// Text tokens against the surfaces they are drawn on, WCAG 1.4.3 (4.5:1). The same pairs were measured in Firefox.
function block(selector: string) {
  const at = tokens.indexOf(selector);
  const body = tokens.slice(at, tokens.indexOf("\n}", at));
  return Object.fromEntries([...body.matchAll(/(--rq-[\w-]+):\s*(#[0-9a-f]{6})/g)].map((m) => [m[1], m[2]]));
}
const THEMES = { dark: block(':root[data-theme="dark"]'), light: block(':root[data-theme="light"]') };

const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const luminance = (c: number[]) => {
  const [r, g, b] = c.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const ratio = (a: number[], b: number[]) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
const varName = (v: string) => v.match(/var\((--[\w-]+)\)/)![1];
const rule = (selector: string) => {
  const at = css.indexOf(selector + " {");
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
};

describe.each(Object.entries(THEMES))("%s text contrast", (_name, t) => {
  const surfaces = ["--rq-canvas", "--rq-frame", "--rq-raise", "--rq-hover"];

  it.each(Object.entries(methodColor))("%s label on every surface", (_method, color) => {
    for (const s of surfaces) expect(ratio(rgb(t[varName(color)]), rgb(t[s])), s).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["--rq-text-muted", "--rq-dim", "--rq-ok-text", "--rq-warn", "--rq-err"])("%s on every surface", (name) => {
    for (const s of surfaces) expect(ratio(rgb(t[name]), rgb(t[s])), s).toBeGreaterThanOrEqual(4.5);
  });

  it("colorPrimary, which pages use for text and icons, on every surface", () => {
    const name = varName(theme.useToken().token.colorPrimary);
    for (const s of surfaces) expect(ratio(rgb(t[name]), rgb(t[s])), s).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["--rq-ok-text", "--rq-warn", "--rq-err", "--rq-accent-text", "--rq-m-patch"])("a %s tag on its 13%% tint", (name) => {
    const tint = rgb(t[name]).map((v, i) => v * 0.13 + rgb(t["--rq-canvas"])[i] * 0.87);
    expect(ratio(rgb(t[name]), tint)).toBeGreaterThanOrEqual(4.5);
  });

  it("the count on a selected sub-tab", () => {
    const name = varName(rule(':is(.rq-canvas, .rq-surface) .rq-tab[aria-selected="true"] .rq-count'));
    // --rq-sel-surf, 8% white or black over the canvas
    const over = _name === "dark" ? 255 : 0;
    const pill = rgb(t["--rq-canvas"]).map((v) => over * 0.08 + v * 0.92);
    expect(ratio(rgb(t[name]), pill)).toBeGreaterThanOrEqual(4.5);
  });
});

it("a textarea's placeholder takes the muted token, as the inputs do", () => {
  expect(rule(".rq-textarea::placeholder")).toContain("color: var(--rq-text-muted)");
});
