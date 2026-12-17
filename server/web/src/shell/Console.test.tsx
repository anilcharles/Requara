import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { TooltipProvider } from "../ui";
import ConsoleDock from "./Console";
import { clearConsole, logSend } from "./consoleStore";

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

  it("clears a search field that has text first, and closes on the next Esc", () => {
    renderDock();
    fireEvent.change(search(), { target: { value: "users" } });
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(search().value).toBe("");
    expect(bar().getAttribute("aria-expanded")).toBe("true");
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(bar().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(bar());
  });

  it("does nothing when the console is already closed", () => {
    localStorage.setItem("requara.consoleOpen", "false");
    renderDock();
    fireEvent.keyDown(bar(), { key: "Escape" });
    expect(bar().getAttribute("aria-expanded")).toBe("false");
  });
});

describe("a request's line", () => {
  it("opens and closes its details from the keyboard", () => {
    logSend({ name: "Ping", env: "", method: "GET", url: "https://api.example.com/ping", error: "connection refused" });
    renderDock();
    const line = screen.getByRole("button", { name: /api\.example\.com\/ping/ });
    expect([line.tabIndex, line.getAttribute("aria-expanded")]).toEqual([0, "false"]);
    fireEvent.keyDown(line, { key: "Enter" });
    expect(line.getAttribute("aria-expanded")).toBe("true");
    fireEvent.keyDown(line, { key: " " });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    act(() => clearConsole());
  });
});

describe("the console opens and closes from the ⋯ menu and ⌥⌘C, in step with the bar", () => {
  it("the More menu event (requara:console) toggles the console and aria-expanded", () => {
    renderDock();
    act(() => window.dispatchEvent(new Event("requara:console")));
    expect(bar().getAttribute("aria-expanded")).toBe("false");
    act(() => window.dispatchEvent(new Event("requara:console")));
    expect(bar().getAttribute("aria-expanded")).toBe("true");
  });

  it("⌥⌘C toggles the console and aria-expanded", () => {
    renderDock();
    fireEvent.keyDown(window, { code: "KeyC", metaKey: true, altKey: true });
    expect(bar().getAttribute("aria-expanded")).toBe("false");
    fireEvent.keyDown(window, { code: "KeyC", metaKey: true, altKey: true });
    expect(bar().getAttribute("aria-expanded")).toBe("true");
  });
});
