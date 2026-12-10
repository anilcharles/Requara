import { describe, expect, it } from "vitest";
import { CODE_FONTS, codeFontChoice } from "./codeFonts";

describe("code fonts (#512)", () => {
  it("lists JetBrains Mono once, under its own name, and no Geist", () => {
    expect(CODE_FONTS.map((f) => f.label)).toEqual(["JetBrains Mono", "Menlo", "SF Mono", "Fira Code", "Consolas"]);
    expect(CODE_FONTS[0].value).toBe("JetBrains Mono Variable");
  });
  it("keeps every saved preference selectable", () => {
    expect(codeFontChoice(undefined)).toBe("JetBrains Mono Variable");
    expect(codeFontChoice("JetBrains Mono Variable")).toBe("JetBrains Mono Variable");
    expect(codeFontChoice("JetBrains Mono")).toBe("JetBrains Mono Variable");
    expect(codeFontChoice("Menlo")).toBe("Menlo");
    for (const saved of [undefined, "JetBrains Mono", "JetBrains Mono Variable", "Menlo", "SF Mono", "Fira Code", "Consolas"]) {
      expect(CODE_FONTS.some((f) => f.value === codeFontChoice(saved))).toBe(true);
    }
  });
});
