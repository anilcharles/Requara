// The personal workspace's storage: IndexedDB in this browser. Every table
// is loaded into memory once; writes go to memory and then to IndexedDB.
// Other tabs of this browser are told about each write, so no tab works from
// (and saves over) an old copy.
const DB_NAME = "requara-personal";
const TABLES = ["apis", "versions", "requests", "environments", "variables", "history", "mocks", "mockCalls", "meta", "collections", "examples", "cookies"] as const;
export type Table = (typeof TABLES)[number];

type Row = { id: string } & Record<string, unknown>;
/** One write: a row to store, or (row undefined) to delete. */
type Change = { t: Table; id: string; row?: Row };

const mem = new Map<Table, Map<string, Row>>();
let idb: IDBDatabase | null = null;

function open(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, 2);
    req.onupgradeneeded = () => {
      for (const t of TABLES) if (!req.result.objectStoreNames.contains(t)) req.result.createObjectStore(t, { keyPath: "id" });
    };
    req.onsuccess = () => {
      // A newer Requara in another tab needs to upgrade the database: let it, instead of blocking it.
      req.result.onversionchange = () => req.result.close();
      resolve(req.result);
    };
    req.onerror = () => reject(req.error);
  });
}

function loadTable(db: IDBDatabase, t: Table): Promise<void> {
  return new Promise((resolve, reject) => {
    const req = db.transaction(t).objectStore(t).getAll();
    req.onsuccess = () => {
      mem.set(t, new Map((req.result as Row[]).map((r) => [r.id, r])));
      resolve();
    };
    req.onerror = () => reject(req.error);
  });
}

// ----- other tabs -----

const set = (t: Table, id: string, row?: Row) => void (row ? mem.get(t)?.set(id, row) : mem.get(t)?.delete(id));

/** Rows with writes of this tab on their way, and what the database has for them until those land. */
type Unsettled = { writes: number; stored?: Row; recheck?: boolean };
const unsettled = new Map<string, Unsettled>();
const keyOf = (c: { t: Table; id: string }) => `${c.t}/${c.id}`;

/** Takes over another tab's write. */
function apply(c: Change) {
  const own = unsettled.get(keyOf(c));
  if (!own) return set(c.t, c.id, c.row);
  // This tab is writing the same row: which of the two came last, only the database knows.
  own.stored = c.row;
  own.recheck = true;
}
let tabs: BroadcastChannel | undefined;
/** Other tabs' writes that arrive while the tables are loading; null once loaded. */
let early: Change[] | null = [];
function listenToTabs() {
  try {
    tabs = new BroadcastChannel(DB_NAME);
  } catch {
    return; // not available here: each tab keeps to itself
  }
  tabs.onmessage = (e: MessageEvent<Change[]>) => {
    if (early) early.push(...e.data);
    else e.data.forEach(apply);
  };
}

/** False when the browser refused its storage: everything is lost when the page closes. */
export const isKept = () => idb !== null;

let readyPromise: Promise<void> | null = null;
export function ready(): Promise<void> {
  readyPromise ??= (async () => {
    try {
      idb = await open();
      listenToTabs();
      for (const t of TABLES) await loadTable(idb, t);
      early?.forEach(apply);
    } catch (e) {
      // Private browsing without IndexedDB: keep working in memory only.
      console.warn("Personal workspace isn't saved in this browser:", e);
      idb = null;
      for (const t of TABLES) if (!mem.has(t)) mem.set(t, new Map());
    }
    early = null;
  })();
  return readyPromise;
}

/**
 * Stores the first rows unless the database already has `marker` in meta. The check and the
 * writes are one transaction, so two tabs opened together don't both do it.
 */
export async function seed(marker: string, rows: [Table, { id: string }][]): Promise<void> {
  const all: [Table, Row][] = [...rows, ["meta" as Table, { id: marker, value: true }]].map(([t, r]) => [t as Table, r as Row]);
  if (!idb) return all.forEach(([t, r]) => void mem.get(t)!.set(r.id, r));
  const tx = idb.transaction(TABLES, "readwrite");
  const done = finished(tx);
  let mine = false;
  const found = tx.objectStore("meta").get(marker);
  found.onsuccess = () => {
    if (found.result) return;
    mine = true;
    for (const [t, r] of all) tx.objectStore(t).put(r);
  };
  try {
    await done;
  } catch (e) {
    // Nowhere to store them (the storage is full): the app still opens with them.
    console.error("couldn't save to the personal workspace", e);
    mine = true;
  }
  if (mine) all.forEach(([t, r]) => void mem.get(t)!.set(r.id, r));
  else for (const t of TABLES) await loadTable(idb, t);
}

// ----- writes -----

/** A write to this browser's storage failed; what it changed is put back in memory too. */
export class SaveError extends Error {
  constructor(public full: boolean, why: string) {
    super(
      full
        ? "This wasn't saved: the browser's storage for Requara is full. Clear your history or free up disk space, then try again."
        : `This wasn't saved: the browser couldn't write to its storage (${why}). Reload the page and try again.`,
    );
  }
}

const finished = (tx: IDBTransaction) =>
  new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error("the write was stopped"));
  });

let queue: Change[] = [];

// Writes made together (one import, one save) are one transaction: all of them are stored or none.
function write(c: Change, before?: Row) {
  if (!idb) return;
  const own = unsettled.get(keyOf(c)) ?? { writes: 0, stored: before };
  own.writes++;
  unsettled.set(keyOf(c), own);
  if (!queue.length) queueMicrotask(() => void flush());
  queue.push(c);
}

/** Stores the writes made so far; rejects with a SaveError when that fails. */
function flush(): Promise<void> {
  if (!idb || !queue.length) return Promise.resolve();
  const batch = queue;
  queue = [];
  const job = store(idb, batch).then(
    () => {
      for (const c of batch) settle(c, true);
      tabs?.postMessage(batch);
    },
    (e: unknown) => {
      console.error("couldn't save to the personal workspace", e);
      for (const c of [...batch].reverse()) settle(c, false);
      throw new SaveError((e as Error)?.name === "QuotaExceededError", (e as Error)?.message || String(e));
    },
  );
  job.catch(() => {}); // whoever made the writes hears of it through commit()
  return job;
}

function settle(c: Change, ok: boolean) {
  const own = unsettled.get(keyOf(c))!;
  if (ok) own.stored = c.row;
  // Memory goes back to what is stored, unless something newer has been written since.
  else if (mem.get(c.t)!.get(c.id) === c.row) set(c.t, c.id, own.stored);
  if (--own.writes) return;
  unsettled.delete(keyOf(c));
  if (own.recheck) void reread(c.t, c.id);
}

async function reread(t: Table, id: string) {
  try {
    const req = idb!.transaction(t).objectStore(t).get(id);
    await new Promise<void>((resolve, reject) => {
      req.onsuccess = () => {
        if (!unsettled.has(keyOf({ t, id }))) set(t, id, req.result as Row | undefined);
        resolve();
      };
      req.onerror = () => reject(req.error);
    });
  } catch (e) {
    console.error("couldn't read from the personal workspace", e);
  }
}

/**
 * Runs fn; the writes it makes before its first await are one transaction of their own. Resolves
 * with fn's answer once they are stored, and rejects with a SaveError when they couldn't be.
 */
export async function commit<T>(fn: () => T): Promise<Awaited<T>> {
  void flush(); // anything written before is someone else's
  const answer = fn();
  const stored = flush();
  const value = await answer;
  await stored;
  return value;
}

async function store(to: IDBDatabase, batch: Change[]): Promise<void> {
  const tx = to.transaction([...new Set(batch.map((c) => c.t))], "readwrite");
  const done = finished(tx);
  try {
    for (const c of batch) {
      if (c.row) tx.objectStore(c.t).put(c.row);
      else tx.objectStore(c.t).delete(c.id);
    }
  } catch (e) {
    // Never half a batch. The transaction may be over already, for a reason of its own.
    if (!tx.error) tx.abort();
    await done.catch(() => {});
    throw tx.error ?? e;
  }
  await done;
}

export const db = {
  all<T = Row>(t: Table): T[] {
    return [...(mem.get(t)?.values() ?? [])] as T[];
  },
  get<T = Row>(t: Table, id: string): T | undefined {
    return mem.get(t)?.get(id) as T | undefined;
  },
  put<T extends { id: string }>(t: Table, row: T): T {
    const copy = structuredClone(row) as unknown as Row;
    const before = mem.get(t)!.get(row.id);
    mem.get(t)!.set(row.id, copy);
    write({ t, id: row.id, row: copy }, before);
    return row;
  },
  del(t: Table, id: string) {
    const before = mem.get(t)?.get(id);
    mem.get(t)?.delete(id);
    write({ t, id }, before);
  },
  clear(t: Table, keep?: (r: Row) => boolean) {
    for (const r of db.all(t)) if (!keep?.(r)) db.del(t, r.id);
  },
};

/** A random id. crypto.randomUUID needs https or localhost; a server on plain http has only getRandomValues. */
export const newId = (): string => {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const hex = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join("-");
};
