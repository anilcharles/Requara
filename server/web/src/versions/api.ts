// Version history of saved requests, environments and collection settings, and the deleted items
// that can come back (team workspaces).
import type { RequestDoc } from "../api";

export type Change = { field: string; before: string; after: string };

export type Version = {
  id: string;
  author: string;
  createdAt: string;
  action: "original" | "saved" | "restored" | "script";
  secretsChanged: boolean;
  changes: Change[];
};

export type Versions = { versions: Version[]; retentionDays: number };

export type RestoredVersion = { request: RequestDoc; missing: string[] };

export type DeletedItem = { id: string; kind: "request" | "collection" | "environment"; name: string; place: string; requests: number; deletedBy: string; deletedAt: string };

export type Deleted = { items: DeletedItem[]; retentionDays: number };

export const kept = (days: number) => (days > 0 ? `Kept for ${days} day${days === 1 ? "" : "s"}.` : "Kept for good.");

const list = (words: string[]) => (words.length > 1 ? `${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}` : (words[0] ?? ""));

/** What a version did, as a sentence after the name of who did it. */
export function summary(v: Version): string {
  if (v.action === "original") return "Before the first saved change";
  const fields = list(v.changes.map((c) => c.field));
  if (v.action === "script") return fields ? `Changed by a script: ${fields}` : "Changed by a script";
  if (v.action === "restored") return fields ? `Restored an earlier version: ${fields}` : "Restored an earlier version";
  if (fields) return `Changed the ${fields}`;
  return v.secretsChanged ? "Changed a secret value" : "Saved";
}

/** What to say after a restore that could not give every secret value back. */
export const missingNote = (missing: string[]) => `Secret values are not kept in history. Enter them again in: ${list(missing)}.`;
