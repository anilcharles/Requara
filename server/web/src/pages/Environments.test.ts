import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Variable } from "../api";

const api = vi.hoisted(() => ({ get: vi.fn(), patch: vi.fn() }));
vi.mock("../api", async (orig) => ({ ...(await orig<typeof import("../api")>()), get: api.get, patch: api.patch }));
const { saveVariables } = await import("./Environments");

const base: Variable[] = [{ id: "v1", key: "host", value: "a", kind: "default", enabled: true, hasValue: false }];
const rows = base.map((v) => ({ ...v, keep: false }));
const fresh: Variable[] = [...base, { id: "v2", key: "added", value: "b", kind: "default", enabled: true, hasValue: false }];

beforeEach(() => {
  api.get.mockReset().mockResolvedValue(fresh);
  api.patch.mockReset().mockResolvedValue(fresh);
});

describe("saving environment variables", () => {
  it("with no changes, re-reads the list instead of returning the old one", async () => {
    expect(await saveVariables("e1", base, rows)).toBe(fresh);
    expect(api.get).toHaveBeenCalledWith("/api/environments/e1/variables");
    expect(api.patch).not.toHaveBeenCalled();
  });

  it("with a change, sends one PATCH and no extra read", async () => {
    await saveVariables("e1", base, [{ ...rows[0], value: "changed" }]);
    expect(api.patch).toHaveBeenCalledTimes(1);
    expect(api.patch.mock.calls[0][0]).toBe("/api/environments/e1/variables");
    expect(api.get).not.toHaveBeenCalled();
  });
});
