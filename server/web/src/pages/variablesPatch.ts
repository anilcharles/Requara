// What the Environments page sends when you save: only the variables you
// changed, as a PATCH /api/environments/{id}/variables body. Variables you
// didn't touch aren't sent, so someone else's edits to them, saved meanwhile,
// stay.
import type { Variable } from "../api";

/** A row of the variables table: a variable as loaded, with your edits. A
 * secret's typed value is in newValue; keep means a stored secret is kept. */
export type Row = Variable & { keep?: boolean; newValue?: string };

export type VariablesPatch = {
  set?: Record<string, string>;
  secrets?: Record<string, string>;
  script?: Record<string, string>;
  remove?: string[];
  rename?: Record<string, string>;
  enabled?: Record<string, boolean>;
  /** Every key in set, secrets and script, in table order, so the server
   * appends new variables in the order they were typed. */
  order?: string[];
};

const group = { default: "set", secret: "secrets", script: "script" } as const;

/**
 * The patch that turns base (the list the rows were loaded from) into rows.
 * Rows are matched to base by id; a row without one is new. A row whose key
 * is cleared is removed, and a new row without a key is left out, as before.
 * Throws when two rows end up with the same key.
 */
export function variablesPatch(base: Variable[], rows: Row[]): VariablesPatch {
  const p: Required<VariablesPatch> = { set: {}, secrets: {}, script: {}, remove: [], rename: {}, enabled: {}, order: [] };
  const byId = new Map(base.filter((v) => v.id).map((v) => [v.id!, v]));
  const kept = new Set<string>();
  const keys = new Set<string>();
  for (const r of rows) {
    const key = r.key.trim();
    const old = r.id ? byId.get(r.id) : undefined;
    if (old) kept.add(old.id!);
    if (!key) {
      if (old) p.remove.push(old.key);
      continue;
    }
    if (keys.has(key)) throw new Error(`Variable ${key} appears twice`);
    keys.add(key);
    if (old && key !== old.key) p.rename[old.key] = key;
    if (r.kind === "secret") {
      // A stored secret left as it is isn't sent; a new value, or a variable
      // that just became a secret, is.
      if (r.newValue || !old || old.kind !== "secret") p.secrets[key] = r.newValue ?? "";
    } else if (!old || old.kind !== r.kind || old.value !== r.value) {
      p[group[r.kind]][key] = r.value;
    }
    // A new variable starts enabled.
    if (old ? old.enabled !== r.enabled : !r.enabled) p.enabled[key] = r.enabled;
  }
  for (const v of base) if (v.id && !kept.has(v.id)) p.remove.push(v.key);
  // Rows are walked in table order; list the keys being set, as they appear.
  for (const r of rows) {
    const key = r.key.trim();
    if (key in p.set || key in p.secrets || key in p.script) p.order.push(key);
  }
  const out: VariablesPatch = {};
  for (const k of Object.keys(p) as (keyof VariablesPatch)[]) {
    const v = p[k];
    if (Array.isArray(v) ? v.length : Object.keys(v).length) (out as Record<string, unknown>)[k] = v;
  }
  return out;
}

export const isEmptyPatch = (p: VariablesPatch) => Object.keys(p).length === 0;
