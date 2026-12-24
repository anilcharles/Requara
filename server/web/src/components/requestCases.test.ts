import { describe, expect, it, vi } from "vitest";
import type { RequestDoc } from "../api";
import { requestDoc } from "../test/helpers";

// Monaco needs a real browser; snippet() itself is plain text.
vi.mock("./CodeEditor", () => ({ default: () => null }));

import { snippet } from "./CodeSnippet";
import shared from "../../../../testdata/request-cases.json";

// The shared request-building cases (testdata/request-cases.json at the repo
// root, issue #180), also run by the server and desktop tests. Here the cURL
// snippet's URL and headers are checked against each case's `curl`.

type Out = { url: string; headers?: [string, string][]; absent?: string[] };
type Case = { name: string; note: string; request: Partial<RequestDoc>; curl?: Out; xfail?: string[] };

const cases = shared.cases as unknown as Case[];

const unquote = (s: string) => s.slice(1, -1).replace(/'\\''/g, "'");

/** The URL and headers of a cURL command, read back from its lines. */
function curlParts(code: string) {
  const lines = code.split(" \\\n");
  const url = unquote(/^curl -X \S+ ('.*')$/s.exec(lines[0])![1]);
  const headers = lines
    .map((l) => /^ {2}-H ('.*')$/s.exec(l))
    .filter((m) => m !== null)
    .map((m) => {
      const h = unquote(m[1]);
      const i = h.indexOf(": ");
      return [h.slice(0, i), h.slice(i + 2)] as [string, string];
    });
  return { url, headers };
}

/** How the snippet differs from the case; empty when it matches. */
function diffs(want: Out, got: ReturnType<typeof curlParts>): string[] {
  const out: string[] = [];
  if (got.url !== want.url) out.push(`url ${got.url}, want ${want.url}`);
  let from = 0;
  for (const [k, v] of want.headers ?? []) {
    const i = got.headers.findIndex(([gk, gv], j) => j >= from && gk.toLowerCase() === k.toLowerCase() && gv === v);
    if (i < 0) out.push(`header ${k}: ${v} missing or out of order`);
    else from = i + 1;
  }
  for (const name of want.absent ?? []) {
    if (got.headers.some(([k]) => k.toLowerCase() === name.toLowerCase())) out.push(`header ${name} shown, want none`);
  }
  return out;
}

describe("shared request cases: the cURL snippet", () => {
  it("has cases", () => expect(cases.length).toBeGreaterThan(0));
  for (const c of cases.filter((c) => c.curl)) {
    it(`${c.name} (${c.note})`, () => {
      const r = requestDoc({ params: [], headers: [], auth: { type: "none" }, ...c.request } as Partial<RequestDoc>);
      const found = diffs(c.curl!, curlParts(snippet(r, "curl")));
      if (c.xfail?.includes("web")) {
        expect(found, `marked xfail for web but passes now; remove "web" from its xfail`).not.toEqual([]);
      } else {
        expect(found).toEqual([]);
      }
    });
  }
});
