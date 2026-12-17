// A browser that blocks site data throws on every use of localStorage, which left the page blank.
// Then a store in memory stands in: the app works, and forgets its settings when the page closes.
// main.tsx imports this first, before anything reads localStorage.
export function usableStorage(w: Window): void {
  try {
    void w.localStorage.length;
    return;
  } catch {
    /* blocked */
  }
  const items = new Map<string, string>();
  const memory: Storage = {
    get length() {
      return items.size;
    },
    key: (i) => [...items.keys()][i] ?? null,
    getItem: (k) => items.get(String(k)) ?? null,
    setItem: (k, v) => void items.set(String(k), String(v)),
    removeItem: (k) => void items.delete(String(k)),
    clear: () => items.clear(),
  };
  Object.defineProperty(w, "localStorage", { value: memory, configurable: true });
}

usableStorage(window);
