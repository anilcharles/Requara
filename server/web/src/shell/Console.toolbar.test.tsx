import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { TooltipProvider } from "../ui";
import ConsoleDock from "./Console";

// Narrow console toolbars: the count switches to a short form (ui.css, a container query) rather than being
// cut mid-word, and the search field shrinks to 160 px at most. jsdom has no layout, so this checks the rules the
// layout uses; the sizes and the switch point are checked in a browser.
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("requara.consoleOpen", "true");
});

const dock = () => render(<TooltipProvider><ConsoleDock /></TooltipProvider>);

describe("console toolbar at narrow widths", () => {
  it("lets the search field shrink to 160 px and no further", () => {
    dock();
    const search = screen.getByPlaceholderText("Search URLs, status codes and logs").closest<HTMLElement>(".rq-affix, .rq-addon-wrap")!;
    expect(search.style.minWidth).toBe("160px");
    expect(search.style.flex).toBe("0 1 280px");
  });

  it("keeps the count on one line and never cuts it with an ellipsis", () => {
    dock();
    const count = document.querySelector<HTMLElement>(".rq-console-count-short")!.parentElement!;
    expect(count.style.whiteSpace).toBe("nowrap");
    expect(count.style.textOverflow).toBe("");
  });

  it("has a full and a short count, the short one shown where the toolbar is narrow", () => {
    dock();
    expect(document.querySelector(".rq-console-count-full")?.textContent).toBe("0 requests this session");
    expect(document.querySelector(".rq-console-count-short")?.textContent).toBe("0 requests");
  });
});
