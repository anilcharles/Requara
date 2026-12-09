import { describe, expect, it } from "vitest";
import { defaultEnvColor } from "./swatches";

describe("defaultEnvColor", () => {
  it("picks the first unused colour, ignoring Globals", () => {
    expect(defaultEnvColor([])).toBe("#3D8BFF");
    expect(defaultEnvColor([{ color: "#3d8bff" }, { color: "#0F9D8A", isGlobal: true }])).toBe("#0F9D8A");
  });
  it("falls back to Blue when all are used", () => {
    const all = ["#3D8BFF", "#0F9D8A", "#43A047", "#B07C00", "#D9622B", "#E5484D", "#AD7F58", "#707078"].map((color) => ({ color }));
    expect(defaultEnvColor(all)).toBe("#3D8BFF");
  });
});
