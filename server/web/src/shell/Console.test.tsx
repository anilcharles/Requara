import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { TooltipProvider } from "../ui";
import ConsoleDock from "./Console";

const renderDock = () => render(<TooltipProvider><ConsoleDock /></TooltipProvider>);

// The console's bottom bar is always shown; these tests cover its open state and Esc.

const bar = () => screen.getByRole("button", { name: /^Console/ });
const search = () => screen.getByPlaceholderText("Search URLs, status codes and logs") as HTMLInputElement;

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("requara.consoleOpen", "true");
});

describe("console bottom bar", () => {
  it("shows the bar and reports aria-expanded when open", () => {
    renderDock();
    expect(bar().getAttribute("aria-expanded")).toBe("true");
  });

  it("toggles open and closed when the bar is clicked, and the bar stays visible", () => {
    renderDock();
    fireEvent.click(bar());
    expect(bar().getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByPlaceholderText("Search URLs, status codes and logs")).toBeNull();
    fireEvent.click(bar());
    expect(bar().getAttribute("aria-expanded")).toBe("true");
  });
});

describe("Esc closes the console", () => {
  it("closes when focus is in the empty search field and returns focus to the bar", () => {
    renderDock();
    search().focus();
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(bar().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(bar());
  });

  it("does not close while the search field has a value (Esc is for the field)", () => {
    renderDock();
    fireEvent.change(search(), { target: { value: "users" } });
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(bar().getAttribute("aria-expanded")).toBe("true");
  });

  it("does nothing when the console is already closed", () => {
    localStorage.setItem("requara.consoleOpen", "false");
    renderDock();
    fireEvent.keyDown(bar(), { key: "Escape" });
    expect(bar().getAttribute("aria-expanded")).toBe("false");
  });
});
