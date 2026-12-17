import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { json, stubFetch } from "../test/helpers";
import styles from "../styles.css?raw";
import CommandPalette from "./CommandPalette";
import { ownerMe, renderShell } from "./testing";

const hits = [
  { kind: "request", id: "r1", title: "List charges", meta: "Payments", method: "GET" },
  { kind: "api", id: "a1", title: "Charges API", meta: "published", method: "" },
];
async function setup(search: Parameters<typeof stubFetch>[0][string] = (url: string) => json(url.endsWith("q=") || url.includes("charge") ? hits : [])) {
  stubFetch({ "GET /api/me": ownerMe(), "GET /api/search": search });
  const onClose = vi.fn();
  await renderShell(<CommandPalette open onClose={onClose} />);
  return onClose;
}
const input = () => screen.getByPlaceholderText("Jump to a page, request or API…");
const key = (k: string) => fireEvent.keyDown(input(), { key: k });
const type = (v: string) => fireEvent.change(input(), { target: { value: v } });
const where = () => screen.getByTestId("where").textContent;
const activeText = () => document.getElementById(input().getAttribute("aria-activedescendant") ?? "")?.textContent ?? "";

const scrollIntoView = Element.prototype.scrollIntoView;
afterEach(() => {
  Element.prototype.scrollIntoView = scrollIntoView;
});

describe("command palette", () => {
  it("opens a request from its result with the keyboard", async () => {
    const onClose = await setup();
    type("charge");
    await screen.findByText("List charges");
    key("Enter");
    expect(onClose).toHaveBeenCalled();
    expect(where()).toBe("/requests/r1");
  });

  it("opens an API on the APIs page when clicked", async () => {
    await setup();
    fireEvent.click(await screen.findByText("Charges API"));
    expect(where()).toBe("/apis?open=a1");
  });

  it("tells a screen reader which result is selected", async () => {
    await setup();
    await screen.findByText("List charges");
    expect(screen.getByRole("dialog", { name: "Search" })).toBeTruthy();
    expect(input().getAttribute("role")).toBe("combobox");
    expect(activeText()).toContain("APIs");
    key("ArrowDown");
    expect(activeText()).toContain("Requests");
    expect(screen.getAllByRole("option", { selected: true })).toHaveLength(1);
  });

  it("scrolls the selected result into view as the arrows move", async () => {
    const scrolled: string[] = [];
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this.textContent ?? "");
    };
    await setup();
    await screen.findByText("List charges");
    scrolled.length = 0;
    key("ArrowDown");
    expect(scrolled.join()).toContain("Requests");
  });

  it("finds every page in the app's navigation by the name shown there", async () => {
    await setup(() => json([]));
    for (const [word, path] of [["monitors", "/monitors"], ["collections", "/requests"], ["mock servers", "/mocks"], ["environments", "/environments"], ["history", "/history"]]) {
      type(word);
      key("Enter");
      expect(where()).toBe(path);
    }
  });

  it("says nothing matches only once the search has answered", async () => {
    let answer: (r: Response) => void = () => {};
    await setup((url) => (url.includes("zzz") ? new Promise<Response>((r) => (answer = r)) : json(hits)));
    type("zzz");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText(/Nothing matches/)).toBeNull();
    answer(json([]));
    expect(await screen.findByText("Nothing matches “zzz”.")).toBeTruthy();
  });

  it("selects the first result that arrives, even after an arrow key while searching", async () => {
    let answer: (r: Response) => void = () => {};
    await setup((url) => (url.includes("charge") ? new Promise<Response>((r) => (answer = r)) : json([])));
    await waitFor(() => expect(screen.getByText("APIs")).toBeTruthy());
    type("charge");
    key("ArrowDown");
    await new Promise((r) => setTimeout(r, 20));
    answer(json(hits));
    await screen.findByText("List charges");
    key("Enter");
    expect(where()).toBe("/requests/r1");
  });

  it("says the search failed instead of that nothing matches", async () => {
    await setup(() => json({ error: "search is down" }, 500));
    type("zzz");
    expect(await screen.findByText("Couldn't search requests and APIs. Search is down")).toBeTruthy();
    expect(screen.queryByText(/Nothing matches/)).toBeNull();
  });
});

describe("the selected result", () => {
  // Planner ruling on #974: the fill alone is about 1.2:1, so with the keyboard in use the selected
  // result also gets the menu's 2 px --rq-focus bar.
  it("has the keyboard highlight bar", async () => {
    await setup();
    type("charge");
    await screen.findByText("List charges");
    const selected = document.getElementById(input().getAttribute("aria-activedescendant") ?? "")!;
    expect(selected.classList.contains("rq-palette-option")).toBe(true);
    expect(styles).toContain(':root[data-input="keyboard"] .rq-palette-option[aria-selected="true"] { box-shadow: inset 2px 0 0 var(--rq-focus); }');
  });
});
