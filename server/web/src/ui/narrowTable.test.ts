import { describe, expect, it } from "vitest";
import { hiddenToFit } from "./narrowTable";

const widths = { requests: 128, p95: 96, owner: 136, errors: 96, endpoints: 96 };
const order = ["requests", "p95", "owner", "errors", "endpoints"];
const pinned = 200 + 96 + 120 + 112;

describe("hiddenToFit", () => {
  it("hides nothing when every column fits", () => {
    // 528 pinned + 552 droppable = 1080 <= 1108
    expect([...hiddenToFit(widths, order, pinned, 1108)]).toEqual([]);
  });

  it("drops the least useful columns first, until the rest fit", () => {
    // 1080 total; 1000 available: drop requests (-128 -> 952) and stop.
    expect([...hiddenToFit(widths, order, pinned, 1000)]).toEqual(["requests"]);
    // 700 available: drop requests, p95, owner, errors (-> 624), then stop.
    expect([...hiddenToFit(widths, order, pinned, 700)]).toEqual(["requests", "p95", "owner", "errors"]);
  });

  it("never hides a column it was not asked to drop", () => {
    // Even if nothing fits, only the drop list is removed; the pinned width stays.
    const hidden = hiddenToFit(widths, ["p95"], pinned, 100);
    expect([...hidden]).toEqual(["p95"]);
  });

  it("a drop key with no width hides for free", () => {
    expect([...hiddenToFit(widths, ["unknown", "p95"], pinned, 600)]).toEqual(["unknown", "p95"]);
  });
});
