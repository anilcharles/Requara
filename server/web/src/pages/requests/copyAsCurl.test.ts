import { describe, expect, it, vi } from "vitest";
import type { KV } from "../../api";
import { requestDoc } from "../../test/helpers";

// Monaco needs a real browser; snippet() itself is plain text.
vi.mock("../../components/CodeEditor", () => ({ default: () => null }));

import { snippet } from "../../components/CodeSnippet";

// "Copy as cURL" in the request menu copies snippet(draft, "curl"), the text of
// the Code dialog's cURL tab (#192). These are the requests its own builder got
// wrong: it used the URL box, the headers and the body only.
const kv = (key: string, value: string, enabled = true): KV => ({ key, value, enabled });
const copied = (over: Parameters<typeof requestDoc>[0]) => snippet(requestDoc(over), "curl");

describe("the text Copy as cURL copies", () => {
  it("has the Params rows and the bearer token, variables left as they are", () => {
    expect(
      copied({
        url: "https://httpbin.org/get",
        params: [kv("filter", "a b"), kv("off", "1", false)],
        auth: { type: "bearer", token: "{{token}}" },
      }),
    ).toBe(["curl -X GET 'https://httpbin.org/get?filter=a+b'", "  -H 'Authorization: Bearer {{token}}'"].join(" \\\n"));
  });

  it("has a query API key in the URL", () => {
    expect(copied({ params: [kv("page", "2")], auth: { type: "apikey", in: "query", key: "api_key", value: "{{api_key}}" } })).toBe(
      "curl -X GET 'https://api.example.com/v1/users?page=2&api_key={{api_key}}'",
    );
  });

  it("has a header API key as a header", () => {
    expect(copied({ auth: { type: "apikey", in: "header", key: "X-API-Key", value: "{{api_key}}" } })).toBe(
      ["curl -X GET 'https://api.example.com/v1/users'", "  -H 'X-API-Key: {{api_key}}'"].join(" \\\n"),
    );
  });

  it("has the body as typed, with a quote in it escaped for the shell", () => {
    expect(copied({ method: "POST", bodyMode: "json", body: '{\n  "name": "O\'Brien"\n}' })).toBe(
      ["curl -X POST 'https://api.example.com/v1/users'", "  -H 'Content-Type: application/json'", `  --data-raw '{\n  "name": "O'\\''Brien"\n}'`].join(" \\\n"),
    );
  });
});
