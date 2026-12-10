import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Status } from "./index";
import { StatusTag } from "../components/bits";

// #513: Status (response meta) and StatusTag (console, History, Mocks, Examples) share one colour rule.
describe("status colour", () => {
  it("Status draws a 404 amber and a 301 dim", () => {
    const { unmount } = render(<Status status={404} text="Not Found" />);
    expect((screen.getByText(/404 Not Found/).closest(".rq-status") as HTMLElement).style.color).toBe("var(--rq-warn)");
    unmount();
    render(<Status status={301} text="Moved" />);
    expect((screen.getByText(/301 Moved/).closest(".rq-status") as HTMLElement).style.color).toBe("var(--rq-dim)");
  });

  it("StatusTag draws a 404 amber and a 301 dim", () => {
    const { unmount } = render(<StatusTag status={404} text="Not Found" />);
    expect((screen.getByText("404 Not Found").closest("span") as HTMLElement).style.color).toBe("var(--rq-warn)");
    unmount();
    render(<StatusTag status={301} text="Moved" />);
    expect((screen.getByText("301 Moved").closest("span") as HTMLElement).style.color).toBe("var(--rq-dim)");
  });
});
