import { describe, expect, it } from "vitest";
import { bytes, compactNumber, indentJson, pluralize, prettyBody } from "./lib";

describe("prettyBody", () => {
  it("keeps numbers as the server wrote them", () => {
    expect(prettyBody('{"id":9007199254740993,"price":1.0,"big":[12345678901234567890,-1e400]}').text).toBe(
      ["{", '  "id": 9007199254740993,', '  "price": 1.0,', '  "big": [', "    12345678901234567890,", "    -1e400", "  ]", "}"].join("\n"),
    );
  });

  it("is otherwise what JSON.stringify makes, whatever the spacing and strings", () => {
    const value = { a: [], b: {}, c: [{}, [1, -2.5, null, true, false]], 'k"{[,:]}': 'x, y: {z} [" \n', "": "", n: { deep: ["a", "back\\slash\\"] } };
    for (const text of [JSON.stringify(value), JSON.stringify(value, null, "\t"), String.raw`{"e":"\u00e9\/", "a" : [ ] }`, "[]", " [ 1 ] "]) {
      expect(prettyBody(text)).toEqual({ text: JSON.stringify(JSON.parse(text), null, 2), language: "json" });
    }
  });

  it("shows a repeated key twice", () => {
    expect(indentJson('{"a":1,"a":2}')).toBe('{\n  "a": 1,\n  "a": 2\n}');
  });

  it("leaves what isn't JSON alone", () => {
    expect(prettyBody("{not json}")).toEqual({ text: "{not json}", language: "plaintext" });
    expect(prettyBody("<p>hi</p>")).toEqual({ text: "<p>hi</p>", language: "html" });
    expect(prettyBody("")).toEqual({ text: "", language: "plaintext" });
  });
});

describe("numbers in the UI", () => {
  it("bytes, compactNumber and pluralize", () => {
    expect([bytes(0), bytes(1023), bytes(1024), bytes(1536 * 1024)]).toEqual(["0 B", "1023 B", "1.00 KB", "1.50 MB"]);
    expect([999, 1500, 12_345, 2_500_000].map(compactNumber)).toEqual(["999", "1.5K", "12K", "2.5M"]);
    expect([pluralize(1, "request"), pluralize(0, "request"), pluralize(2, "entry", "entries")]).toEqual(["1 request", "0 requests", "2 entries"]);
  });
});
