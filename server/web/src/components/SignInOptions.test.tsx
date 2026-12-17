import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// loadProviders() caches its promise at module level and SignInModal calls it internally,
// so the module is re-imported per test and /auth/providers is mocked at fetch.
let resolve: (r: Response) => void;
beforeEach(() => {
  vi.resetModules();
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((r) => (resolve = r))));
});
afterEach(() => vi.unstubAllGlobals());

async function open() {
  const { SignInModal } = await import("./SignInOptions");
  render(<SignInModal open onClose={() => {}} />);
  const dialog = await screen.findByRole("dialog");
  return dialog;
}
const closeButton = () => screen.getByRole("dialog").querySelector("[aria-label=Close]") /* header X; comes before the error alert's close */;

describe("SignInModal focus", () => {
  it("focuses the dialog while loading, then the first option", async () => {
    const dialog = await open();
    await waitFor(() => expect(document.activeElement).toBe(dialog));
    expect(document.activeElement).not.toBe(closeButton());
    resolve(new Response(JSON.stringify({ org: "Acme", providers: [{ id: "a", name: "Acme SSO", type: "oidc" }, { id: "b", name: "GitHub", type: "oauth2", product: "github" }] })));
    const first = await screen.findByRole("button", { name: /Continue with Acme SSO/ });
    await waitFor(() => expect(document.activeElement).toBe(first));
  });

  it("keeps focus off the close button when loading fails", async () => {
    const dialog = await open();
    resolve(new Response("", { status: 500 }));
    await screen.findByText(/Couldn't load the sign-in options/);
    expect(document.activeElement).not.toBe(closeButton());
    expect(dialog.contains(document.activeElement)).toBe(true);
  });
});

describe("SignInOptions", () => {
  const acme = () => new Response(JSON.stringify({ org: "Acme", providers: [{ id: "a", name: "Acme SSO", type: "oidc" }, { id: "b", name: "GitHub", type: "oauth2", product: "github" }] }));
  const show = async (props: { redirect: string; error?: string }) => {
    const { default: SignInOptions } = await import("./SignInOptions");
    render(<SignInOptions {...props} />);
  };
  const button = (name: RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;

  it("goes to the chosen provider with the page to come back to, and turns the buttons off meanwhile", async () => {
    const assign = vi.fn();
    vi.stubGlobal("location", { ...window.location, assign });
    await show({ redirect: "/requests/1?tab=a&b=c" });
    resolve(acme());
    fireEvent.click(await screen.findByRole("button", { name: /GitHub/ }));
    expect(assign).toHaveBeenCalledWith("/auth/login?provider=b&redirect=%2Frequests%2F1%3Ftab%3Da%26b%3Dc");
    expect(button(/Acme SSO/).disabled).toBe(true);
    expect(button(/GitHub/).disabled).toBe(true);
  });

  it("turns the buttons on again when Back restores the page from the browser's cache", async () => {
    vi.stubGlobal("location", { ...window.location, assign: vi.fn() });
    await show({ redirect: "/apis" });
    resolve(acme());
    fireEvent.click(await screen.findByRole("button", { name: /GitHub/ }));
    const back = new Event("pageshow");
    Object.defineProperty(back, "persisted", { value: true });
    act(() => void window.dispatchEvent(back));
    expect(button(/Acme SSO/).disabled).toBe(false);
    expect(button(/GitHub/).disabled).toBe(false);
  });

  it("offers to load the options again when that failed", async () => {
    await show({ redirect: "/apis" });
    resolve(new Response("", { status: 502, statusText: "Bad Gateway" }));
    const alert = await screen.findByRole("alert");
    // The ruled load-error pattern: a title without a full stop, the reason under it.
    expect(alert.textContent).toContain("Couldn't load the sign-in options");
    expect(alert.textContent).not.toContain("options.");
    expect(alert.textContent).toContain("The server answered 502 Bad Gateway.");
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));
    resolve(acme());
    await screen.findByRole("button", { name: /Continue with Acme SSO/ });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows the error the server sent back, until it is closed", async () => {
    await show({ redirect: "/apis", error: "You're not allowed to join" });
    resolve(acme());
    await screen.findByRole("button", { name: /Acme SSO/ });
    expect(screen.getByRole("alert").textContent).toContain("You're not allowed to join");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("says when the server has no sign-in options", async () => {
    await show({ redirect: "/apis" });
    resolve(new Response(JSON.stringify({ org: "Acme", providers: [] })));
    expect(await screen.findByText(/No sign-in options are set up/)).toBeTruthy();
  });
});

describe("SignInOptions when the server can't be reached", () => {
  it("says so, not the browser's own network error", async () => {
    vi.stubGlobal("fetch", vi.fn(() => Promise.reject(new TypeError("NetworkError when attempting to fetch resource."))));
    const { default: SignInOptions } = await import("./SignInOptions");
    render(<SignInOptions redirect="/apis" />);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The server can't be reached. Check your connection.");
    expect(alert.textContent).not.toContain("NetworkError");
  });
});
