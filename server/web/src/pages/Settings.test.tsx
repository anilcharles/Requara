import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Prefs } from "../api";
import { PrefsContext } from "../shell/session";
import { callsTo, json, signedOutMe, stubFetch } from "../test/helpers";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";
import Settings, { CreateKey } from "./Settings";

const ALL = ["collections:read", "collections:write", "environments:read", "environments:write", "history:read", "runs:write", "metrics:read", "full access"];

function setup() {
  const fetchMock = vi.fn(async (u: string, init?: RequestInit) =>
    String(u).endsWith("/api/me/keys") && init?.method === "POST"
      ? new Response(JSON.stringify({ key: "rk_live_x", apiKey: { id: "k1", name: "CI", prefix: "rk_", last4: "abcd", scopes: JSON.parse(String(init.body)).scopes, expiresAt: null, lastUsedAt: null, revokedAt: null, createdAt: "" } }), { status: 201, headers: { "Content-Type": "application/json" } })
      : new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } }),
  );
  vi.stubGlobal("fetch", fetchMock);
  const onCreated = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <CreateKey open onClose={() => {}} onCreated={onCreated} />
    </QueryClientProvider>,
  );
  return { fetchMock, onCreated };
}
const box = (scope: string) => screen.getByText(scope, { selector: "span" }).closest("label")!.querySelector("input, button[role=checkbox]") as HTMLElement;
const checked = (scope: string) => {
  const el = box(scope);
  return el instanceof HTMLInputElement ? el.checked : el.getAttribute("aria-checked") === "true";
};

afterEach(() => vi.unstubAllGlobals());

describe("Create API key dialog", () => {
  it("lists every scope the server accepts, with the environment and History ones", () => {
    setup();
    for (const s of ALL) expect(screen.getByText(s, { selector: "span" })).toBeTruthy();
    expect(screen.getByText("Read environments")).toBeTruthy();
    expect(screen.getByText("Create and edit environments")).toBeTruthy();
    expect(screen.getByText("Read History")).toBeTruthy();
  });

  it("ticks collections:read and runs:write by default", () => {
    setup();
    for (const s of ALL) expect([s, checked(s)]).toEqual([s, ["collections:read", "runs:write"].includes(s)]);
  });

  it("sends the chosen scopes in the POST /api/me/keys body", async () => {
    const { fetchMock, onCreated } = setup();
    fireEvent.change(screen.getByPlaceholderText("Staging deploy bot"), { target: { value: "CI" } });
    fireEvent.click(box("runs:write"));
    fireEvent.click(box("environments:read"));
    fireEvent.click(box("environments:write"));
    fireEvent.click(box("history:read"));
    fireEvent.click(screen.getByRole("button", { name: "Create key" }));
    await waitFor(() => expect(onCreated).toHaveBeenCalled());
    const calls = fetchMock.mock.calls as unknown as [string, RequestInit?][];
    const [, init] = calls.find(([u, i]) => String(u).endsWith("/api/me/keys") && i?.method === "POST")!;
    expect(JSON.parse(String(init!.body))).toEqual({ name: "CI", scopes: ["collections:read", "environments:read", "environments:write", "history:read"], expiresInDays: 90 });
  });
});

// ----- the pages -----

const me = () => json({ id: "u1", email: "ana@acme.dev", name: "Ana Lopez", username: "ana", workspaceId: "ws1", memberRole: "editor", roles: [], groups: [], identityProvider: "Acme SSO", lastLoginAt: "2026-01-02T03:04:00Z", canPublish: true, prefs: {} });
const now = new Date().toISOString();
const sessions = [
  { id: "s1", device: "Firefox on macOS", ip: "10.0.0.1", createdAt: now, lastSeenAt: now, current: true },
  { id: "s2", device: "Chrome on Windows", ip: "10.0.0.2", createdAt: now, lastSeenAt: now, current: false },
];
const key = { id: "k1", name: "CI", prefix: "rk_live_ab", last4: "wxyz", scopes: ["runs:write"], expiresAt: null, lastUsedAt: null, revokedAt: null, createdAt: now };
const broken = () => json({ error: "database is down" }, 500);
const done = () => new Response(null, { status: 204 });

function page(section: string, routes: Parameters<typeof stubFetch>[0], prefs: Prefs = {}) {
  const fetched = stubFetch({ "GET /api/me": me(), ...routes });
  const setPrefs = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PrefsContext.Provider value={{ prefs, isDark: true, setPrefs }}>
        <TooltipProvider>
          <App>
            <MemoryRouter initialEntries={[`/settings/${section}`]}>
              <Routes>
                <Route path="/settings/:section?" element={<Settings />} />
                <Route path="/apis" element={<div>APIs page</div>} />
              </Routes>
            </MemoryRouter>
          </App>
        </TooltipProvider>
      </PrefsContext.Provider>
    </QueryClientProvider>,
  );
  return { fetched, setPrefs };
}

describe("Settings navigation", () => {
  it("is made of links, so the keyboard reaches it, and marks the open page", async () => {
    page("keys", { "GET /api/me/keys": json([]) });
    const nav = within(screen.getByRole("navigation", { name: "Settings" }));
    expect(nav.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href"), a.getAttribute("aria-current")])).toEqual([
      ["Profile", "/settings/profile", null],
      ["Preferences", "/settings/preferences", null],
      ["API keys", "/settings/keys", "page"],
    ]);
    fireEvent.click(nav.getByRole("link", { name: "Preferences" }));
    expect(await screen.findByRole("heading", { name: "Preferences" })).toBeTruthy();
    fireEvent.click(screen.getByRole("link", { name: "Back to workspace" }));
    expect(screen.getByText("APIs page")).toBeTruthy();
  });
});

describe("Profile", () => {
  it("signed out, says so instead of showing an empty identity", async () => {
    page("profile", { "GET /api/me": signedOutMe(), "GET /auth/providers": json({ org: "Acme", providers: [] }) });
    expect(await screen.findByText("You're not signed in")).toBeTruthy();
    expect(screen.queryByText("Invalid Date")).toBeNull();
    expect(screen.queryByText("Verified")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("dialog", { name: /^Sign in to/ })).toBeTruthy();
  });

  it("signs out one other session and loads the list again", async () => {
    let list = sessions;
    const { fetched } = page("profile", {
      "GET /api/me/sessions": () => json(list),
      "DELETE /api/me/sessions/s2": () => ((list = [sessions[0]]), done()),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Sign out Chrome on Windows" }));
    await waitFor(() => expect(screen.queryByText("Chrome on Windows")).toBeNull());
    expect(callsTo(fetched, "/api/me/sessions/s2")).toHaveLength(1);
    expect((screen.getByRole("button", { name: "Sign out of all other sessions" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("says when a session couldn't be signed out", async () => {
    page("profile", { "GET /api/me/sessions": json(sessions), "DELETE /api/me/sessions/s2": broken() });
    fireEvent.click(await screen.findByRole("button", { name: "Sign out Chrome on Windows" }));
    expect(await screen.findByText("Couldn't sign out: database is down")).toBeTruthy();
  });

  it("counts one signed-out session as one", async () => {
    page("profile", { "GET /api/me/sessions": json(sessions), "DELETE /api/me/sessions": json({ signedOut: 1 }) });
    await screen.findByText("Chrome on Windows");
    fireEvent.click(screen.getByRole("button", { name: "Sign out of all other sessions" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Sign out" }));
    expect(await screen.findByText("Signed out 1 other session")).toBeTruthy();
  });

  it("says when the sessions couldn't be loaded, and tries again", async () => {
    let ok = false;
    page("profile", { "GET /api/me/sessions": () => (ok ? json(sessions) : broken()) });
    expect(await screen.findByText("Couldn't load your sessions")).toBeTruthy();
    ok = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Chrome on Windows")).toBeTruthy();
    expect(screen.queryByText("Couldn't load your sessions")).toBeNull();
  });
});

describe("Preferences", () => {
  it("names every control after its setting", async () => {
    page("preferences", {});
    await screen.findByRole("heading", { name: "Preferences" });
    for (const name of ["Send with Ctrl ↵", "Save responses to history", "Send through the agent", "An API in my workspace is published", "A mock server stops", "Weekly usage digest", "MCP access"])
      expect(screen.getByRole("switch", { name })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Theme" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Density" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Code font JetBrains Mono" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Code font size 13 px" })).toBeTruthy();
    expect(screen.getByRole("spinbutton", { name: "Default timeout" })).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "Agent address" })).toBeTruthy();
    expect(screen.getByLabelText("Pairing token")).toBeTruthy();
  });

  it("never saves a timeout out of range while it is typed, and lets the field be emptied", async () => {
    const { setPrefs } = page("preferences", {}, { defaultTimeoutMs: 30000 });
    const field = (await screen.findByRole("spinbutton", { name: "Default timeout" })) as HTMLInputElement;
    fireEvent.change(field, { target: { value: "" } });
    expect(field.value).toBe("");
    for (const v of ["6", "60", "600"]) fireEvent.change(field, { target: { value: v } });
    expect(setPrefs).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: "6000" } });
    expect(setPrefs).toHaveBeenCalledExactlyOnceWith({ defaultTimeoutMs: 6000 });
  });

  it("goes to the nearest allowed timeout when the field is left, or back when it is empty", async () => {
    const { setPrefs } = page("preferences", {}, { defaultTimeoutMs: 30000 });
    const field = (await screen.findByRole("spinbutton", { name: "Default timeout" })) as HTMLInputElement;
    fireEvent.change(field, { target: { value: "" } });
    fireEvent.blur(field);
    expect(field.value).toBe("30000");
    expect(setPrefs).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: "5" } });
    fireEvent.blur(field);
    expect(setPrefs).toHaveBeenLastCalledWith({ defaultTimeoutMs: 1000 });
    fireEvent.change(field, { target: { value: "999999" } });
    fireEvent.blur(field);
    expect(setPrefs).toHaveBeenLastCalledWith({ defaultTimeoutMs: 300000 });
  });

  it("signed out, says the settings stay in this browser", async () => {
    page("preferences", { "GET /api/me": signedOutMe() });
    expect(await screen.findByText("Kept in this browser.")).toBeTruthy();
    expect(screen.getByText("Sign in to a Requara server to turn this on.")).toBeTruthy();
    // Nothing goes to object storage in My workspace.
    expect(screen.getByText("History stays in this browser.")).toBeTruthy();
    expect(screen.queryByText(/object storage/)).toBeNull();
  });

  it("drops Connected once the agent's token changes", async () => {
    localStorage.setItem("requara.agent", JSON.stringify({ enabled: false, url: "http://127.0.0.1:47321", token: "ska_1" }));
    page("preferences", { "POST http://127.0.0.1:47321/send": json({}) });
    fireEvent.click(await screen.findByRole("button", { name: "Test" }));
    expect(await screen.findByRole("button", { name: "Connected" })).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Pairing token"), { target: { value: "ska_2" } });
    expect(screen.getByRole("button", { name: "Test" })).toBeTruthy();
  });
});

describe("API keys", () => {
  it("signed out, offers to sign in instead of a form that can't work", async () => {
    page("keys", { "GET /api/me": signedOutMe() });
    expect(await screen.findByText("API keys belong to an organization account")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Create key" })).toBeNull();
  });

  it("says when the keys couldn't be loaded, not that there are none", async () => {
    let ok = false;
    page("keys", { "GET /api/me/keys": () => (ok ? json([key]) : broken()) });
    expect(await screen.findByText("Couldn't load your keys")).toBeTruthy();
    expect(screen.queryByText("No keys yet")).toBeNull();
    ok = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Revoke CI" })).toBeTruthy();
  });

  it("keeps the new key on screen until Done, as it can't be shown again", async () => {
    page("keys", { "GET /api/me/keys": json([]), "POST /api/me/keys": json({ key: "rk_live_new", apiKey: key }, 201) });
    fireEvent.click(await screen.findByRole("button", { name: "Create key" }));
    const form = within(await screen.findByRole("dialog", { name: "Create API key" }));
    fireEvent.change(form.getByRole("textbox", { name: "Name" }), { target: { value: "CI" } });
    fireEvent.click(form.getByRole("button", { name: "Create key" }));
    const dialog = await screen.findByRole("dialog", { name: "Copy your new key" });
    expect((screen.getByRole("textbox", { name: "New API key" }) as HTMLInputElement).value).toBe("rk_live_new");
    expect(within(dialog).queryByRole("button", { name: "Close" })).toBeNull();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "Copy your new key" })).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByDisplayValue("rk_live_new")).toBeNull();
  });

  it("asks before revoking, then revokes", async () => {
    const { fetched } = page("keys", { "GET /api/me/keys": json([key]), "DELETE /api/me/keys/k1": done });
    fireEvent.click(await screen.findByRole("button", { name: "Revoke CI" }));
    const dialog = await screen.findByRole("dialog", { name: "Revoke CI?" });
    expect(callsTo(fetched, "/api/me/keys/k1")).toHaveLength(0);
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke key" }));
    expect(await screen.findByText("Key revoked")).toBeTruthy();
    expect(callsTo(fetched, "/api/me/keys/k1")).toHaveLength(1);
  });

  it("says when a dead key couldn't be deleted", async () => {
    page("keys", { "GET /api/me/keys": json([{ ...key, revokedAt: now }]), "DELETE /api/me/keys/k1": broken() });
    fireEvent.click(await screen.findByRole("button", { name: "Delete CI" }));
    expect(await screen.findByText("database is down")).toBeTruthy();
  });
});
