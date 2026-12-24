export type DesignScreen = "design" | "docs";

/** The address of an API (and one of its endpoints) in Design or Docs. draft: Docs shows the unpublished changes. */
export function designPath(screen: DesignScreen, api: string, key = "", draft = false): string {
  const q = new URLSearchParams();
  if (key) q.set("op", key);
  if (draft) q.set("source", "draft");
  const s = q.toString();
  return `/${screen}/${api}${s ? `?${s}` : ""}`;
}
