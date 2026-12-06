import { describe, expect, it } from "vitest";
import { withScheme } from "./urlScheme";

describe("withScheme", () => {
  it.each([
    ["localhost:8080/a", "http://localhost:8080/a"],
    ["127.0.0.1/x?y=1", "http://127.0.0.1/x?y=1"],
    ["[::1]:3000/", "http://[::1]:3000/"],
    ["printer.local", "http://printer.local"],
    ["api.example.com/v1", "https://api.example.com/v1"],
    ["user@LOCALHOST", "http://user@LOCALHOST"],
    ["http://api.example.com", "http://api.example.com"],
    ["{{baseUrl}}/users", "{{baseUrl}}/users"],
    ["", ""],
  ])("%s", (inp, out) => expect(withScheme(inp)).toBe(out));
});
