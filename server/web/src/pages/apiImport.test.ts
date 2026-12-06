import { describe, expect, it } from "vitest";
import { IMPORT_TOO_LARGE, importFileError, MAX_IMPORT_FILE } from "./apiImport";

describe("importFileError: the import dialog's upload limit", () => {
  it("lets a file of exactly 10 MB through, as the server does", () => {
    expect(MAX_IMPORT_FILE).toBe(10 * 1024 * 1024);
    expect(importFileError({ size: 0 })).toBe("");
    expect(importFileError({ size: MAX_IMPORT_FILE })).toBe("");
  });

  it("answers with the server's message for anything larger", () => {
    expect(IMPORT_TOO_LARGE).toBe("Upload a file up to 10 MB");
    expect(importFileError({ size: MAX_IMPORT_FILE + 1 })).toBe(IMPORT_TOO_LARGE);
    expect(importFileError({ size: 50 << 20 })).toBe(IMPORT_TOO_LARGE);
  });
});
