import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { TooltipProvider } from "../ui";
import ConsoleDock from "./Console";

// At narrow widths the console toolbar gives up room in a fixed order: the request count truncates
// first, then the search field shrinks to 160 px. jsdom has no layout, so this checks the rules the
// layout uses; the sizes are checked in a browser.
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("requara.consoleOpen", "true");
});

describe("console toolbar at narrow widths", () => {
  it("lets the search field shrink to 160 px and no further", () => {
    render(<TooltipProvider><ConsoleDock /></TooltipProvider>);
    const search = screen.getByPlaceholderText("Search URLs, status codes and logs").closest<HTMLElement>(".rq-affix, .rq-addon-wrap")!;
    expect(search.style.minWidth).toBe("160px");
    expect(search.style.flex).toBe("0 1 280px");
  });

  it("truncates the count with an ellipsis on one line, and takes the shrink before the search does", () => {
    render(<TooltipProvider><ConsoleDock /></TooltipProvider>);
    const count = screen.getByText(/this session/);
    expect(count.style.overflow).toBe("hidden");
    expect(count.style.textOverflow).toBe("ellipsis");
    expect(count.style.whiteSpace).toBe("nowrap");
    expect(count.style.minWidth).toBe("0px");
    expect(count.style.flex).toBe("0 100 auto");
  });
});
