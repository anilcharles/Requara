// The endpoint being edited in Design: its rows, what is sent, and the saving of edits as they are made.
import { useEffect, useRef, useState } from "react";
import { put, type Field, type OperationDetail } from "../../api";

/** A row of the field table. The id keeps its inputs in place while rows come and go. */
export type Row = Field & { id: number; /** What the options box holds, as typed; null when the field isn't an enum. */ options: string | null; /** Added here and never named: not part of the endpoint yet. */ blank?: boolean };
export type Draft = { method: string; path: string; summary: string; description: string; rows: Row[] };
type Edit = Omit<Draft, "rows"> & { fields: Field[] };

let rowId = 0;
export const newRow = (): Row => ({ id: ++rowId, name: "", type: "string", required: false, description: "", depth: 0, options: null, blank: true });

export const draftOf = (op: OperationDetail): Draft => ({
  method: op.method,
  path: op.path,
  summary: op.summary,
  description: op.description,
  rows: op.fields.map((f) => ({ ...f, id: ++rowId, options: f.enum?.length ? f.enum.join(", ") : null })),
});

const isBlank = (r: Row) => !!r.blank && !r.name.trim();

/** What is saved of a draft. */
export function editOf(d: Draft): Edit {
  return {
    method: d.method,
    path: d.path.trim(),
    summary: d.summary,
    description: d.description,
    fields: d.rows
      .filter((r) => !isBlank(r))
      .map(({ id: _id, options, blank: _blank, new: _new, enum: _enum, ...f }) => {
        const values = options?.split(/[,\n]/).map((o) => o.trim()).filter(Boolean) ?? [];
        return values.length ? { ...f, enum: values } : f;
      }),
  };
}

/** Why a draft can't be saved yet, in the words the page shows; "" when it can. */
export function problem(d: Draft): string {
  if (!d.path.trim().startsWith("/")) return "Paths start with /";
  if (d.rows.some((r) => !isBlank(r) && !r.name.trim())) return "Every field needs a name";
  return "";
}

/** How deep a row under `above` can be: inside it when it is an object, else beside it or further out. */
export const maxDepth = (above?: Row) => (!above ? 0 : above.type === "object" ? above.depth + 1 : above.depth);

/** Rows after a change to their order, depth or type: one left without the object it was in moves out to the nearest place that exists. */
export function fitDepths(rows: Row[]): Row[] {
  const out: Row[] = [];
  for (const r of rows) out.push({ ...r, depth: Math.min(r.depth, maxDepth(out[out.length - 1])) });
  return out;
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

// Saves run one after the other: the server rewrites the whole document for each, and a changed
// path gives the endpoint a new key that the next save has to use.
let queue: Promise<unknown> = Promise.resolve();
/** Resolves when the edits made so far are saved or refused. What is read after it includes them. */
export const editsSaved = () => queue;

export type SaveState = { at: "idle" | "saving" | "saved" } | { at: "failed"; why: string };

/** Saves a draft 700 ms after its last edit, like the desktop app, and at once when the page is left. */
export function useAutosave({ api, op, draft, onSaved, onLost }: { api: string; op: OperationDetail; draft: Draft; onSaved: (key: string) => void; /** The page was left and its last edit was refused. */ onLost: (why: string) => void }) {
  const [state, setState] = useState<SaveState>({ at: "idle" });
  const saved = useRef<{ key: string; edit: Edit }>(null!);
  saved.current ??= { key: op.key, edit: editOf(draft) };
  const dropped = useRef(false);
  const now = useRef({ draft, onSaved, onLost });
  now.current = { draft, onSaved, onLost };

  /** Saves what is there now. Resolves to why it couldn't, or "". */
  const save = useRef(() => {
    const run = queue.then(async () => {
      if (dropped.current) return "";
      const { draft } = now.current;
      const edit = editOf(draft);
      if (same(edit, saved.current.edit)) {
        // Typed back to what is saved: nothing is wrong any more.
        setState((s) => (s.at === "failed" ? { at: "idle" } : s));
        return "";
      }
      const why = problem(draft);
      if (why) {
        setState({ at: "failed", why });
        return why;
      }
      setState({ at: "saving" });
      // The fields go along only when they changed: writing them replaces the body's schema, and
      // the table doesn't show all that a schema can say (what an array holds, for one).
      const { fields, ...rest } = edit;
      try {
        const { key } = await put<{ key: string }>(`/api/apis/${api}/operation`, { key: saved.current.key, ...rest, ...(same(fields, saved.current.edit.fields) ? {} : { fields }) });
        saved.current = { key, edit };
        setState({ at: "saved" });
        now.current.onSaved(key);
        return "";
      } catch (e) {
        setState({ at: "failed", why: (e as Error).message });
        return (e as Error).message;
      }
    });
    queue = run;
    return run;
  }).current;

  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    const t = setTimeout(save, 700);
    return () => clearTimeout(t);
  }, [draft, save]);
  // Leaving within those 700 ms, or after a refused save: one last try.
  useEffect(
    () => () => {
      if (!same(editOf(now.current.draft), saved.current.edit)) void save().then((why) => why && now.current.onLost(why));
    },
    [save],
  );
  /** Saves nothing from here on: the draft was discarded. */
  const drop = () => void (dropped.current = true);
  return { state, save, drop };
}
