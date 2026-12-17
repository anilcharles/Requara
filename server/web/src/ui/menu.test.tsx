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

  // #144: a long option must not widen the list past the field.
  it("is no wider than that either, so a long option can't push it past the field", () => {
    expect(rule(MATCH_SELECTOR)).toContain("max-width: max(190px, var(--radix-dropdown-menu-trigger-width))");
  });

  it("shortens a long option with an ellipsis, on one line", () => {
    const body = rule(".rq-menu--match .rq-menu-text");
    expect(body).toContain("min-width: 0");
    expect(body).toContain("overflow: hidden");
    expect(body).toContain("text-overflow: ellipsis");
    expect(body).toContain("white-space: nowrap");
  });

  it("puts a Select's option labels in the element that carries the ellipsis", () => {
    const long = "A collection name that is far too long to fit in the field it is picked from, ".repeat(2).trim();
    render(<Select placeholder="Pick" value={2} options={[{ value: 1, label: long }, { value: 2, label: "Short" }]} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Short" }), { key: "Enter" });
    const text = screen.getByRole("menuitem", { name: long }).querySelector(".rq-menu-text");
    expect(text).not.toBeNull();
    expect(text!.textContent).toBe(long);
    expect(text!.closest(MATCH_SELECTOR)).not.toBeNull();
    // The tick of the chosen option stays outside the shortened text.
    const chosen = screen.getByRole("menuitem", { name: "Short" });
    expect(chosen.querySelector(".rq-menu-end")).not.toBeNull();
    expect(chosen.querySelector(".rq-menu-text .rq-menu-end")).toBeNull();
  });

  it("does not wrap the labels of other menus", () => {
    render(<Menu trigger={<button type="button">Open</button>} items={[{ key: "a", label: "A" }]} onSelect={() => {}} />);
    fireEvent.keyDown(screen.getByRole("button", { name: "Open" }), { key: "Enter" });
    expect(screen.getByRole("menu").querySelector(".rq-menu-text")).toBeNull();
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

describe("the keyboard-highlighted menu item", () => {
  // Planner ruling on #974: the --rq-select fill alone is about 1.2:1 on the popover, so a keyboard
  // highlight also gets a 2 px --rq-focus bar on its left edge. Pointer hover stays fill only.
  it("has the select fill, and a focus bar only while the keyboard is in use", () => {
    expect(rule(".rq-menu-item[data-highlighted]")).toContain("background: var(--rq-select)");
    expect(rule(':root[data-input="keyboard"] .rq-menu-item[data-highlighted]')).toContain("box-shadow: inset 2px 0 0 var(--rq-focus)");
  });

  it("knows the keyboard from the pointer", () => {
    const root = document.documentElement;
    fireEvent.pointerMove(document.body);
    expect(root.dataset.input).toBeUndefined();
    fireEvent.keyDown(document.body, { key: "ArrowDown" });
    expect(root.dataset.input).toBe("keyboard");
    fireEvent.pointerMove(document.body);
    expect(root.dataset.input).toBeUndefined();
  });
});
