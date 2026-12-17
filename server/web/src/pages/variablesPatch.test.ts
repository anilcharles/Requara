import { describe, expect, it } from "vitest";
import type { Variable } from "../api";
import { isEmptyPatch, type Row, secretsDropped, variablesPatch, withKind } from "./variablesPatch";

const base: Variable[] = [
  { id: "1", key: "host", value: "a.test", kind: "default", enabled: true, hasValue: true },
  { id: "2", key: "token", value: "", kind: "secret", enabled: true, hasValue: true },
  { id: "3", key: "last_id", value: "7", kind: "script", enabled: false, hasValue: true },
];
// The rows as the page makes them from base.
const rows = (): Row[] => base.map((v) => ({ ...v, keep: v.kind === "secret" && v.hasValue }));
const edit = (i: number, p: Partial<Row>) => rows().map((r, j) => (j === i ? { ...r, ...p } : r));

describe("variablesPatch", () => {
  it("is empty when nothing changed, and a kept secret isn't sent", () => {
    expect(variablesPatch(base, rows())).toEqual({});
    expect(isEmptyPatch(variablesPatch(base, rows()))).toBe(true);
  });

  it("sends only an edited value, under its kind's group", () => {
    expect(variablesPatch(base, edit(0, { value: "b.test" }))).toEqual({ set: { host: "b.test" }, order: ["host"] });
    expect(variablesPatch(base, edit(2, { value: "8" }))).toEqual({ script: { last_id: "8" }, order: ["last_id"] });
  });

  it("sends a typed secret, and a variable that becomes a secret", () => {
    expect(variablesPatch(base, edit(1, { newValue: "s3cret" }))).toEqual({ secrets: { token: "s3cret" }, order: ["token"] });
    expect(variablesPatch(base, edit(0, { kind: "secret", value: "", newValue: "a.test", keep: false }))).toEqual({ secrets: { host: "a.test" }, order: ["host"] });
  });

  it("sends a kind change with the value", () => {
    expect(variablesPatch(base, edit(0, { kind: "script" }))).toEqual({ script: { host: "a.test" }, order: ["host"] });
    expect(variablesPatch(base, edit(1, { kind: "default", value: "plain", keep: false, newValue: undefined }))).toEqual({ set: { token: "plain" }, order: ["token"] });
  });

  it("sends enable and disable on their own", () => {
    expect(variablesPatch(base, edit(0, { enabled: false }))).toEqual({ enabled: { host: false } });
    expect(variablesPatch(base, edit(2, { enabled: true }))).toEqual({ enabled: { last_id: true } });
  });

  it("renames by id, keeping the value, and sets under the new name when the value changed too", () => {
    expect(variablesPatch(base, edit(0, { key: "base_url" }))).toEqual({ rename: { host: "base_url" } });
    expect(variablesPatch(base, edit(0, { key: " base_url ", value: "c.test" }))).toEqual({ rename: { host: "base_url" }, set: { base_url: "c.test" }, order: ["base_url"] });
    expect(variablesPatch(base, edit(1, { key: "api_token" }))).toEqual({ rename: { token: "api_token" } });
  });

  it("swaps two names", () => {
    const r = rows();
    r[0] = { ...r[0], key: "token" };
    r[1] = { ...r[1], key: "host" };
    expect(variablesPatch(base, r)).toEqual({ rename: { host: "token", token: "host" } });
  });

  it("removes deleted rows and rows whose key was cleared", () => {
    expect(variablesPatch(base, rows().slice(1))).toEqual({ remove: ["host"] });
    expect(variablesPatch(base, edit(2, { key: "  " }))).toEqual({ remove: ["last_id"] });
  });

  it("adds new rows, skips new rows without a key, and sends a new row's off switch", () => {
    const r: Row[] = [...rows(), { key: "page", value: "1", kind: "default", enabled: true }, { key: "", value: "x", kind: "default", enabled: true }];
    expect(variablesPatch(base, r)).toEqual({ set: { page: "1" }, order: ["page"] });
    expect(variablesPatch(base, [...rows(), { key: "off", value: "", kind: "default", enabled: false }])).toEqual({ set: { off: "" }, enabled: { off: false }, order: ["off"] });
    expect(variablesPatch(base, [...rows(), { key: "pw", value: "", kind: "secret", enabled: true, newValue: "x" }])).toEqual({ secrets: { pw: "x" }, order: ["pw"] });
  });

  it("refuses two rows with one key", () => {
    expect(() => variablesPatch(base, [...rows(), { key: "host", value: "x", kind: "default", enabled: true }])).toThrow("Variable host appears twice");
  });

  it("puts everything in one patch", () => {
    const r = rows().slice(0, 2);
    r[0] = { ...r[0], value: "b.test", enabled: false };
    r.push({ key: "new", value: "n", kind: "default", enabled: true });
    expect(variablesPatch(base, r)).toEqual({ set: { host: "b.test", new: "n" }, remove: ["last_id"], enabled: { host: false }, order: ["host", "new"] });
  });


  it("lists every key it sets, across set, secrets and script, in table order", () => {
    const r: Row[] = [
      { key: "zeta", value: "1", kind: "default", enabled: true },
      ...edit(0, { value: "b.test" }),
      { key: "alpha", value: "", kind: "secret", enabled: true, newValue: "s" },
      { key: "mid", value: "2", kind: "script", enabled: true },
    ];
    expect(variablesPatch(base, r).order).toEqual(["zeta", "host", "alpha", "mid"]);
  });

  it("leaves order out when nothing is set: renames, removes and switches alone", () => {
    expect(variablesPatch(base, edit(0, { key: "base_url", enabled: false }))).toEqual({ rename: { host: "base_url" }, enabled: { base_url: false } });
    expect(variablesPatch(base, rows().slice(1)).order).toBeUndefined();
  });
});

describe("changing a variable's type", () => {
  it("switching to secret and back keeps the plain value", () => {
    const secret = withKind(rows()[0], "secret", base);
    expect(secret).toMatchObject({ kind: "secret", newValue: "a.test" });
    expect(variablesPatch(base, [secret, ...rows().slice(1)])).toEqual({ secrets: { host: "a.test" }, order: ["host"] });
    const back = withKind(secret, "default", base);
    expect(back.value).toBe("a.test");
    expect(variablesPatch(base, [back, ...rows().slice(1)])).toEqual({});
  });

  it("switching a stored secret away and back leaves it stored", () => {
    const plain = withKind(rows()[1], "default", base);
    expect(plain).toMatchObject({ kind: "default", keep: false });
    const back = withKind(plain, "secret", base);
    expect(back.keep).toBe(true);
    expect(variablesPatch(base, [rows()[0], back, rows()[2]])).toEqual({});
  });

  it("never moves a typed secret into the plain value", () => {
    const typed = { ...rows()[1], newValue: "s3cret" };
    expect(JSON.stringify(withKind(typed, "default", base))).not.toContain("s3cret");
  });

  it("refuses to replace a stored secret with an empty plain value", () => {
    const plain = withKind(rows()[1], "default", base);
    expect(() => variablesPatch(base, [rows()[0], plain, rows()[2]])).toThrow(/token has a stored secret/);
    expect(variablesPatch(base, [rows()[0], { ...plain, value: "v" }, rows()[2]])).toEqual({ set: { token: "v" }, order: ["token"] });
  });

  it("lets a stored secret become an empty script variable, and names it for the page to ask", () => {
    const script = withKind(rows()[1], "script", base);
    expect(secretsDropped(base, rows())).toEqual([]);
    expect(secretsDropped(base, [rows()[0], script, rows()[2]])).toEqual(["token"]);
    expect(variablesPatch(base, [rows()[0], script, rows()[2]])).toEqual({ script: { token: "" }, order: ["token"] });
  });
});
