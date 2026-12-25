import { useSyncExternalStore } from "react";
import type { RequestDoc } from "../../api";

const TABS_KEY = "requara.openTabs";

/** The ids of the open request tabs, as this browser keeps them. Those of other workspaces are among them. */
export function openTabs(): string[] {
  try {
    return [...new Set<string>(JSON.parse(localStorage.getItem(TABS_KEY) ?? "[]"))];
  } catch {
    return [];
  }
}

export function keepOpenTabs(tabs: string[]) {
  try {
    localStorage.setItem(TABS_KEY, JSON.stringify(tabs));
  } catch {
    /* storage unavailable */
  }
}

// Unsaved edits per request, kept while you switch tabs (the editor remounts per request).
export const drafts = new Map<string, RequestDoc>();
const draftListeners = new Set<() => void>();
let draftVersion = 0;

/** Keeps (or drops) a request's unsaved draft. Listeners hear when a tab gains or loses
 * unsaved changes, and when a draft's method changes (the tab and sidebar show it, #336). */
export function storeDraft(id: string, doc: RequestDoc | null) {
  const before = drafts.get(id);
  if (doc) drafts.set(id, doc);
  else drafts.delete(id);
  if (!!before !== !!doc || before?.method !== doc?.method) {
    draftVersion++;
    draftListeners.forEach((l) => l());
  }
}

export function useDraftVersion() {
  return useSyncExternalStore(
    (l) => (draftListeners.add(l), () => void draftListeners.delete(l)),
    () => draftVersion,
  );
}

/** The method to show for a request: its unsaved draft's, else the saved one. A WebSocket request is "WS" in the list, whatever its draft's method says. */
export const shownMethod = (id: string, saved: string) => (saved === "WS" ? saved : (drafts.get(id)?.method ?? saved));
