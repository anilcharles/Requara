import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Typography } from "./kit";
import css from "./ui.css?raw";

// #633: a kit link shows the 2 px --rq-focus ring on keyboard focus, not the browser's red default.
// jsdom cannot compute :focus-visible, so these tests read the rule; the ring is checked in Firefox.
describe("kit links", () => {
  it("are marked with the rq-link class", () => {
    render(<Typography.Link href="/x">Go</Typography.Link>);
    expect(screen.getByRole("link", { name: "Go" }).classList.contains("rq-link")).toBe(true);
  });

  it("keep a caller's class next to rq-link", () => {
    render(<Typography.Link href="/x" className="extra">Go</Typography.Link>);
    const el = screen.getByRole("link", { name: "Go" });
    expect(el.classList.contains("rq-link")).toBe(true);
    expect(el.classList.contains("extra")).toBe(true);
  });

  it("show the 2 px focus ring at 2 px offset on :focus-visible", () => {
    // .rq-link is in the shared :focus-visible selector list, which carries the outline
    const at = css.indexOf(".rq-link:focus-visible");
    expect(at).toBeGreaterThan(-1);
    const shared = css.slice(css.lastIndexOf(".rq-btn:focus-visible", at), css.indexOf("}", at));
    expect(shared).toContain("outline: 2px solid var(--rq-focus)");
    expect(shared).toContain("outline-offset: 2px");
  });
});
