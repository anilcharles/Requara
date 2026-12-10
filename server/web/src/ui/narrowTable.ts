import { useEffect, useState, type RefObject } from "react";

/**
 * Narrow-pane tables (design/reviews, #594 pattern): the table picks its columns from its own width.
 * Columns listed in `drop` hide first, in that order, until the rest fit `available` px. A hidden
 * column's value moves into the row's tooltip, so nothing is lost.
 */
export function hiddenToFit(widths: Record<string, number>, drop: readonly string[], base: number, available: number): Set<string> {
  const hidden = new Set<string>();
  let total = base + Object.values(widths).reduce((n, w) => n + w, 0);
  for (const key of drop) {
    if (total <= available) break;
    hidden.add(key);
    total -= widths[key] ?? 0;
  }
  return hidden;
}

/** The element's width, kept current as the window or the pane resizes. Undefined until measured. */
export function useContainerWidth<T extends HTMLElement>(ref: RefObject<T | null>): number | undefined {
  const [width, setWidth] = useState<number | undefined>(undefined);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setWidth(el.clientWidth);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}
