import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Tag } from "./kit";

// #620: green tag text uses --rq-ok-text (#166534 in light, AA on the tint); the tint stays on --rq-ok.
// The token values are checked in the browser (Firefox), not here.
describe("green tag text", () => {
  it("uses the --rq-ok-text token for green, success and lime", () => {
    for (const color of ["green", "success", "lime"]) {
      const { unmount } = render(<Tag color={color}>{color}</Tag>);
      const el = screen.getByText(color) as HTMLElement;
      expect(el.style.color).toBe("var(--rq-ok-text)");
      expect(el.style.background).toContain("var(--rq-ok)");
      unmount();
    }
  });

  it("keeps other tones on their own colour", () => {
    render(<Tag color="red">red</Tag>);
    expect((screen.getByText("red") as HTMLElement).style.color).toBe("var(--rq-err)");
  });
});
