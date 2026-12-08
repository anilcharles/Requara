import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Tabs, type TabItem } from "./index";

// jsdom has no layout: these tests give the strip a size by hand (scrollWidth, clientWidth and
// the tabs' boxes) and check the overflow logic. How it looks is checked in a browser.

type K = string;
const tabs = (n: number): TabItem<K>[] => Array.from({ length: n }, (_, i) => ({ key: `t${i}`, label: `Tab ${i}` }));

function sized(el: HTMLElement, size: { scrollWidth: number; clientWidth: number }) {
  Object.defineProperty(el, "scrollWidth", { configurable: true, get: () => size.scrollWidth });
  Object.defineProperty(el, "clientWidth", { configurable: true, get: () => size.clientWidth });
}

function setup(n = 6, value = "t0") {
  const view = render(<Tabs items={tabs(n)} value={value} onChange={() => {}} label="Request" />);
  const strip = view.container.querySelector<HTMLElement>(".rq-tabs")!;
  const size = { scrollWidth: 600, clientWidth: 200 };
  sized(strip, size);
  return { ...view, strip, size };
}

const wheel = (el: HTMLElement, init: WheelEventInit) => !fireEvent.wheel(el, init); // true when prevented

describe("tab strip wheel", () => {
  it("scrolls an overflowing strip sideways and keeps the page still", () => {
    const { strip } = setup();
    expect(wheel(strip, { deltaY: 100 })).toBe(true);
    expect(strip.scrollLeft).toBe(100);
  });

  it("leaves the wheel to the page when the strip fits", () => {
    const { strip, size } = setup();
    size.scrollWidth = 200;
    expect(wheel(strip, { deltaY: 100 })).toBe(false);
    expect(strip.scrollLeft).toBe(0);
  });

  it("leaves the wheel to the page at the end of the strip", () => {
    const { strip } = setup();
    strip.scrollLeft = 400;
    expect(wheel(strip, { deltaY: 100 })).toBe(false);
    strip.scrollLeft = 0;
    expect(wheel(strip, { deltaY: -100 })).toBe(false);
  });

  it("stops at the end instead of overshooting", () => {
    const { strip } = setup();
    strip.scrollLeft = 350;
    expect(wheel(strip, { deltaY: 300 })).toBe(true);
    expect(strip.scrollLeft).toBe(400);
  });

  it("turns line steps into pixels", () => {
    const { strip } = setup();
    expect(wheel(strip, { deltaY: 3, deltaMode: 1 })).toBe(true);
    expect(strip.scrollLeft).toBe(48);
  });

  it("leaves a sideways gesture to the browser", () => {
    const { strip } = setup();
    expect(wheel(strip, { deltaX: 50, deltaY: 10 })).toBe(false);
  });
});

describe("selected tab stays in view", () => {
  function boxes(strip: HTMLElement, tabWidth: number) {
    strip.getBoundingClientRect = () => ({ left: 0, width: 200 }) as DOMRect;
    strip.querySelectorAll<HTMLElement>('[role="tab"]').forEach((t, i) => {
      t.getBoundingClientRect = () => ({ left: i * tabWidth - strip.scrollLeft, width: tabWidth }) as DOMRect;
    });
  }

  it("scrolls a tab past the right edge into view, clear of the fade", () => {
    const { strip, rerender } = setup();
    boxes(strip, 100);
    rerender(<Tabs items={tabs(6)} value="t3" onChange={() => {}} label="Request" />);
    // Tab 3 spans 300–400; it ends 24 px inside the right edge.
    expect(strip.scrollLeft).toBe(224);
  });

  it("clamps to the start and to the end of the strip", () => {
    const { strip, rerender } = setup();
    boxes(strip, 100);
    rerender(<Tabs items={tabs(6)} value="t5" onChange={() => {}} label="Request" />);
    expect(strip.scrollLeft).toBe(400); // 500 + 24 - 200 would pass the end
    rerender(<Tabs items={tabs(6)} value="t0" onChange={() => {}} label="Request" />);
    expect(strip.scrollLeft).toBe(0); // 0 - 24 would pass the start
  });
});

describe("edge fade", () => {
  it("updates when the tabs change, with no resize", () => {
    const { strip, size, rerender } = setup(3);
    size.scrollWidth = 200;
    rerender(<Tabs items={tabs(3)} value="t0" onChange={() => {}} label="Request" />);
    expect(strip.hasAttribute("data-fade-right")).toBe(false);

    // Scrolled to the end, then a tab is added: there is more to the right again.
    size.scrollWidth = 400;
    strip.scrollLeft = 200;
    fireEvent.scroll(strip);
    expect(strip.hasAttribute("data-fade-right")).toBe(false);
    expect(strip.hasAttribute("data-fade-left")).toBe(true);
    size.scrollWidth = 480;
    rerender(<Tabs items={tabs(4)} value="t0" onChange={() => {}} label="Request" />);
    expect(strip.hasAttribute("data-fade-right")).toBe(true);
  });
});
