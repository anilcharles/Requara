import { render, screen, waitFor } from "@testing-library/react";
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
