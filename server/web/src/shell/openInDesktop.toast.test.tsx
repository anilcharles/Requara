import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../ui/kit";
import { openingToast, OPENING_TOAST_SECONDS, DESKTOP_DOWNLOAD_URL } from "./openInDesktop";

// #623 review: the fallback toast stays up about 10 s, pauses on hover and focus, and its link is the kit link.
describe("open-in-desktop toast", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("stays for 10 seconds, with the kit link to the download page", () => {
    render(<App><div /></App>);
    act(() => openingToast());
    const link = screen.getByRole("link", { name: "get the desktop app" });
    expect(link.getAttribute("href")).toBe(DESKTOP_DOWNLOAD_URL);
    expect(link.classList.contains("rq-link")).toBe(true);
    act(() => vi.advanceTimersByTime(3500));
    expect(screen.queryByRole("link")).not.toBeNull();
    act(() => vi.advanceTimersByTime(OPENING_TOAST_SECONDS * 1000));
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("does not close while hovered, and closes after the mouse leaves", () => {
    render(<App><div /></App>);
    act(() => openingToast());
    const toast = screen.getByRole("link").closest(".rq-toast") as HTMLElement;
    fireEvent.mouseEnter(toast);
    act(() => vi.advanceTimersByTime(30000));
    expect(screen.queryByRole("link")).not.toBeNull();
    fireEvent.mouseLeave(toast);
    act(() => vi.advanceTimersByTime(OPENING_TOAST_SECONDS * 1000 + 100));
    expect(screen.queryByRole("link")).toBeNull();
  });
});
