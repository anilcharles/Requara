import { describe, expect, it } from "vitest";
import { statusColor, statusTone } from "./lib";

// #513: one status colour rule. 2xx ok, 3xx dim, every 4xx amber (404 included), 5xx and 0 red.
describe("statusTone", () => {
  it.each([
    [0, "error"],
    [200, "success"],
    [301, "default"],
    [400, "warning"],
    [403, "warning"],
    [404, "warning"],
    [499, "warning"],
    [500, "error"],
    [503, "error"],
  ])("%i is %s", (status, tone) => {
    expect(statusTone(status)).toBe(tone);
  });
});

describe("statusColor", () => {
  it("is amber for a 404 and dim for a 301, the same in every place that shows a status", () => {
    expect(statusColor(404)).toBe("var(--rq-warn)");
    expect(statusColor(301)).toBe("var(--rq-dim)");
    expect(statusColor(200)).toBe("var(--rq-ok)");
    expect(statusColor(500)).toBe("var(--rq-err)");
    expect(statusColor(0)).toBe("var(--rq-err)");
  });
});
