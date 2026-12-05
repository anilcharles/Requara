import { vi } from "vitest";
import type { RequestDoc } from "../api";

/** A saved request with every field set; pass what the test changes. */
export function requestDoc(over: Partial<RequestDoc> = {}): RequestDoc {
  return {
    id: "r1", apiId: null, collectionId: null, kind: "http", formData: [], bodyFile: null, messages: [], folder: "Scratch",
    name: "List users", method: "GET", url: "https://api.example.com/v1/users", params: [], headers: [], bodyMode: "none", body: "",
    auth: { type: "none" }, preScript: "", postScript: "", settings: {}, operationKey: "", updatedAt: "2026-01-01T00:00:00Z",
    ...over,
  };
}

export const json = (data: unknown, status = 200, statusText = "") =>
  new Response(JSON.stringify(data), { status, statusText, headers: { "Content-Type": "application/json" } });

type Answer = (url: string, init: RequestInit) => Response | Promise<Response>;

/** Replaces fetch. Each call is answered by the first route whose "METHOD /path" key matches. */
export function stubFetch(routes: Record<string, Answer | Response>) {
  const mock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const key = `${(init.method ?? "GET").toUpperCase()} ${url.split("?")[0]}`;
    const route = routes[key];
    if (!route) throw new Error(`unexpected fetch: ${key}`);
    return route instanceof Response ? route.clone() : route(url, init);
  });
  vi.stubGlobal("fetch", mock);
  return mock;
}

/** The calls made to a path, as { url, init, headers, body (parsed JSON) }. */
export function callsTo(mock: ReturnType<typeof stubFetch>, path: string) {
  return mock.mock.calls
    .filter(([input]) => String(input).split("?")[0] === path)
    .map(([input, init = {}]) => ({
      url: String(input),
      init,
      headers: new Headers(init.headers),
      body: typeof init.body === "string" ? JSON.parse(init.body) : init.body,
    }));
}

/** Signed in to a team workspace: /api/me answers 200, so api() goes to the server. */
export const signedInMe = () => json({ id: "u1", email: "alex@example.com", name: "Alex", workspaceId: "ws1", prefs: {} });
/** Signed out: /api/me answers 401, so api() is answered by the personal workspace. */
export const signedOutMe = () => json({ error: "not signed in" }, 401);
