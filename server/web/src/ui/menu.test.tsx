import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Menu } from "./index";
import { Dropdown, Popconfirm, Select } from "./kit";
import css from "./ui.css?raw";

// jsdom has no layout, so these tests guard the hook the scroll rule depends on:
// the rule is written for dropdown menus (role="menu") and names Radix's own
// available-height variable. The scrolling itself is checked in a browser.
const SCROLL_SELECTOR = '.rq-menu[role="menu"]';

function rule(selector: string) {
  const at = css.indexOf(`${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
}

describe("long menus scroll inside the window", () => {
  it("limits dropdown menus to the height Radix reports and lets them scroll", () => {
    const body = rule(SCROLL_SELECTOR);
    expect(body).toContain("max-height: var(--radix-dropdown-menu-content-available-height)");
    expect(body).toContain("overflow-y: auto");
  });

  it("applies to the kit's Menu", () => {
    render(<Menu trigger={<button type="button">Open</button>} items={Array.from({ length: 40 }, (_, i) => ({ key: String(i), label: `Item ${i}` }))} onSelect={() => {}} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Open" }), { key: "Enter" });
    expect(screen.getByRole("menu").matches(SCROLL_SELECTOR)).toBe(true);
    expect(screen.getAllByRole("menuitem")).toHaveLength(40);
  });

  it("applies to Select, which is built on Menu", () => {
    render(<Select placeholder="Pick" options={Array.from({ length: 40 }, (_, i) => ({ value: i, label: `Option ${i}` }))} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Pick" }), { key: "Enter" });
    expect(screen.getByRole("menu").matches(SCROLL_SELECTOR)).toBe(true);
  });

  it("leaves Popconfirm alone, though it shares the rq-menu class", () => {
    render(
      <Popconfirm title="Delete it?">
        <button type="button">Delete</button>
      </Popconfirm>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const pop = screen.getByText("Delete it?").closest(".rq-menu");
    expect(pop).not.toBeNull();
    expect(pop!.matches(SCROLL_SELECTOR)).toBe(false);
  });
});

describe("a Select's menu is as wide as its field", () => {
  const MATCH_SELECTOR = ".rq-menu--match";

  it("is at least the trigger's width, and keeps the 190px floor under a narrow one", () => {
    expect(rule(MATCH_SELECTOR)).toContain("min-width: max(190px, var(--radix-dropdown-menu-trigger-width))");
  });

  it("applies to Select", () => {
    render(<Select placeholder="Pick" options={[{ value: 1, label: "One" }]} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Pick" }), { key: "Enter" });
    expect(screen.getByRole("menu").matches(MATCH_SELECTOR)).toBe(true);
  });

  it("leaves other menus at their own width", () => {
    render(<Menu trigger={<button type="button">Open</button>} items={[{ key: "a", label: "A" }]} onSelect={() => {}} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Open" }), { key: "Enter" });
    expect(screen.getByRole("menu").matches(MATCH_SELECTOR)).toBe(false);
  });

  it("leaves Dropdown at its own width", () => {
    render(
      <Dropdown menu={{ items: [{ key: "a", label: "A" }] }}>
        <button type="button">More</button>
      </Dropdown>,
    );
    fireEvent.keyDown(screen.getByRole("button", { name: "More" }), { key: "Enter" });
    expect(screen.getByRole("menu").matches(MATCH_SELECTOR)).toBe(false);
  });
});
