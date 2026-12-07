import { describe, expect, it } from "vitest";
import { envDotColor } from "./topbar";

describe("envDotColor", () => {
  it("uses the selected environment's colour", () => {
    expect(envDotColor({ color: "#F5A524" })).toBe("#F5A524");
    expect(envDotColor({ color: "#22C55E" })).toBe("#22C55E");
  });

  it("is muted with no environment selected", () => {
    expect(envDotColor(undefined)).toBe("var(--rq-mute)");
    expect(envDotColor(null)).toBe("var(--rq-mute)");
  });

  it("is muted when the environment has no colour", () => {
    expect(envDotColor({ color: "" })).toBe("var(--rq-mute)");
    expect(envDotColor({})).toBe("var(--rq-mute)");
  });
});
