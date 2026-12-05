import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Auth } from "../api";
import { callsTo, json, signedInMe, stubFetch } from "../test/helpers";

const auth: Auth = { type: "oauth2", grantType: "authorization_code", authUrl: "https://idp.test/authorize", tokenUrl: "https://idp.test/token", clientId: "requara" };
const tokens = { accessToken: "at-1", refreshToken: "rt-1", tokenType: "Bearer", expiresAt: 1790000000 };

type Popup = { closed: boolean; close: () => void; location: { href: string } };
function stubPopup(): Popup {
  const popup: Popup = { closed: false, close: vi.fn(() => void (popup.closed = true)), location: { href: "about:blank" } };
  vi.stubGlobal("open", vi.fn(() => popup));
  return popup;
}

/** What /oauth2/callback.html posts back to the opener. */
function callback(params: Record<string, string>, origin = location.origin) {
  window.dispatchEvent(new MessageEvent("message", { origin, data: { source: "requara-oauth2", params } }));
}

// api.ts remembers whether someone is signed in, so each test loads it fresh.
async function load() {
  vi.resetModules();
  return import("./oauth2");
}

describe("redirectUri", () => {
  it("is the callback page on this origin", async () => {
    const { redirectUri } = await load();
    expect(redirectUri()).toBe(`${location.origin}/oauth2/callback.html`);
    expect(redirectUri()).toMatch(/^https?:\/\/[^/]+\/oauth2\/callback\.html$/);
  });
});

describe("getAuthorizationCodeToken", () => {
  let popup: Popup;
  beforeEach(() => {
    popup = stubPopup();
  });

  const server = (over: Parameters<typeof stubFetch>[0] = {}) =>
    stubFetch({
      "GET /api/me": signedInMe(),
      "POST /api/oauth2/authorize": json({ url: "https://idp.test/authorize?client_id=requara" }),
      "POST /api/oauth2/token": json(tokens),
      ...over,
    });
  /** Resolves when the popup has been sent to the provider; returns what was sent to /authorize. */
  async function atProvider(fetchMock: ReturnType<typeof stubFetch>) {
    await vi.waitFor(() => expect(popup.location.href).toBe("https://idp.test/authorize?client_id=requara"));
    return callsTo(fetchMock, "/api/oauth2/authorize")[0].body as { state: string; codeVerifier: string; redirectUri: string; collectionId: string; auth: Auth };
  }

  it("opens the popup, sends it to the provider and exchanges the code for tokens", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, "col-1", new AbortController().signal);

    expect(window.open).toHaveBeenCalledWith("about:blank", "requara-oauth2", expect.stringContaining("popup"));
    const sent = await atProvider(fetchMock);
    expect(sent).toMatchObject({ auth, collectionId: "col-1", redirectUri: `${location.origin}/oauth2/callback.html` });
    // RFC 7636: 43 to 128 unreserved characters.
    expect(sent.state).toMatch(/^[A-Za-z0-9._~-]{32}$/);
    expect(sent.codeVerifier).toMatch(/^[A-Za-z0-9._~-]{64}$/);

    callback({ state: sent.state, code: "code-123" });
    await expect(pending).resolves.toEqual(tokens);

    const exchange = callsTo(fetchMock, "/api/oauth2/token")[0].body;
    expect(exchange).toMatchObject({ auth, collectionId: "col-1", code: "code-123", codeVerifier: sent.codeVerifier, redirectUri: sent.redirectUri });
    // The state stays in this browser; only the authorize step needs it.
    expect(exchange).not.toHaveProperty("state");
  });

  it("sends an empty collection id when there is none", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, null, new AbortController().signal);
    const sent = await atProvider(fetchMock);
    expect(sent.collectionId).toBe("");
    callback({ state: sent.state, code: "c" });
    await pending;
  });

  it("ignores callbacks with another state, from another origin, or from another sender", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, null, new AbortController().signal);
    const sent = await atProvider(fetchMock);

    callback({ state: "someone-elses-state", code: "stolen" });
    callback({ state: sent.state, code: "cross-origin" }, "https://evil.test");
    window.dispatchEvent(new MessageEvent("message", { origin: location.origin, data: { source: "other", params: { state: sent.state, code: "other" } } }));
    await new Promise((r) => setTimeout(r, 0));
    expect(callsTo(fetchMock, "/api/oauth2/token")).toHaveLength(0);

    callback({ state: sent.state, code: "good" });
    await pending;
    expect(callsTo(fetchMock, "/api/oauth2/token").map((c) => c.body.code)).toEqual(["good"]);
  });

  it("reports the provider's error and closes the popup", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, null, new AbortController().signal);
    const sent = await atProvider(fetchMock);
    callback({ state: sent.state, error: "access_denied", error_description: "The user said no" });
    await expect(pending).rejects.toThrow("Sign-in failed: The user said no");
    expect(popup.close).toHaveBeenCalled();
    expect(callsTo(fetchMock, "/api/oauth2/token")).toHaveLength(0);
  });

  it("falls back to the error code when the provider gives no description", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, null, new AbortController().signal);
    const sent = await atProvider(fetchMock);
    callback({ state: sent.state, error: "access_denied" });
    await expect(pending).rejects.toThrow("Sign-in failed: access_denied");
  });

  it("stops when the signal aborts, and closes the popup", async () => {
    const fetchMock = server();
    const { getAuthorizationCodeToken } = await load();
    const ctl = new AbortController();
    const pending = getAuthorizationCodeToken(auth, null, ctl.signal);
    const sent = await atProvider(fetchMock);
    ctl.abort();
    await expect(pending).rejects.toThrow("Sign-in cancelled");
    expect(popup.close).toHaveBeenCalled();
    // A late callback does nothing.
    callback({ state: sent.state, code: "late" });
    await new Promise((r) => setTimeout(r, 0));
    expect(callsTo(fetchMock, "/api/oauth2/token")).toHaveLength(0);
  });

  it("closes the popup when the server refuses to build the sign-in URL", async () => {
    server({ "POST /api/oauth2/authorize": json({ error: "The authorization URL is missing" }, 400) });
    const { getAuthorizationCodeToken } = await load();
    await expect(getAuthorizationCodeToken(auth, null, new AbortController().signal)).rejects.toThrow("The authorization URL is missing");
    expect(popup.close).toHaveBeenCalled();
    expect(popup.location.href).toBe("about:blank");
  });

  it("closes the popup when the code can't be exchanged", async () => {
    const fetchMock = server({ "POST /api/oauth2/token": json({ error: "invalid_grant" }, 400) });
    const { getAuthorizationCodeToken } = await load();
    const pending = getAuthorizationCodeToken(auth, null, new AbortController().signal);
    const sent = await atProvider(fetchMock);
    callback({ state: sent.state, code: "expired" });
    await expect(pending).rejects.toThrow("invalid_grant");
    expect(popup.close).toHaveBeenCalled();
  });

  it("says so when the browser blocks the popup, before asking the server anything", async () => {
    const fetchMock = server();
    vi.stubGlobal("open", vi.fn(() => null));
    const { getAuthorizationCodeToken } = await load();
    await expect(getAuthorizationCodeToken(auth, null, new AbortController().signal)).rejects.toThrow(/blocked the sign-in window/);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
