import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Auth } from "../api";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";

const { getToken } = vi.hoisted(() => ({ getToken: vi.fn() }));
vi.mock("./oauth2", () => ({ getAuthorizationCodeToken: getToken, redirectUri: () => "https://requara.test/oauth2/callback.html" }));
import AuthEditor from "./AuthEditor";

const seen = vi.fn<(a: Auth) => void>();
function Form({ start, ...rest }: { start: Auth; inheritLabel?: string; readOnly?: boolean }) {
  const [a, setA] = useState(start);
  return <App><TooltipProvider><AuthEditor auth={a} onChange={(n) => (seen(n), setA(n))} {...rest} /></TooltipProvider></App>;
}
const box = (name: string) => screen.getByLabelText<HTMLInputElement>(name);

beforeEach(() => {
  seen.mockClear();
  getToken.mockReset();
});

describe("AuthEditor", () => {
  it("names every field of every type", () => {
    const types: [Auth, string[]][] = [
      [{ type: "bearer" }, ["Token"]],
      [{ type: "basic" }, ["Username", "Password"]],
      [{ type: "digest" }, ["Username", "Password"]],
      [{ type: "apikey" }, ["Key", "Value"]],
      [{ type: "oauth2", grantType: "password" }, ["Access token URL", "Client ID", "Client secret", "Username", "Password", "Scope"]],
      [{ type: "oauth2", grantType: "authorization_code" }, ["Authorization URL", "Access token URL", "Client ID", "Scope", "Audience (optional)"]],
      [{ type: "jwt" }, ["Secret", "Payload (JSON)", "Header prefix"]],
      [{ type: "awsv4" }, ["Access key", "Secret key", "Session token (optional)", "Region", "Service"]],
    ];
    for (const [auth, names] of types) {
      const { unmount } = render(<Form start={auth} />);
      for (const n of names) expect(box(n), `${auth.type}: ${n}`).toBeTruthy();
      expect(screen.getByRole("button", { name: /^Type / })).toBeTruthy();
      unmount();
    }
  });

  it("keeps the other fields when one is edited, and hides secrets until asked", () => {
    render(<Form start={{ type: "basic", username: "ada", password: "pw" }} />);
    expect(box("Password").type).toBe("password");
    fireEvent.change(box("Username"), { target: { value: "grace" } });
    expect(seen).toHaveBeenLastCalledWith({ type: "basic", username: "grace", password: "pw" });
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(box("Password").type).toBe("text");
  });

  it("puts an API key in the query", () => {
    render(<Form start={{ type: "apikey", key: "k", value: "v" }} />);
    fireEvent.click(screen.getByRole("tab", { name: "Query" }));
    expect(seen).toHaveBeenLastCalledWith({ type: "apikey", key: "k", value: "v", in: "query" });
  });

  it("says where inherited auth comes from, and locks the fields for a viewer", () => {
    const { unmount } = render(<Form start={{ type: "inherit" }} inheritLabel="Inherit from Payments" />);
    expect(screen.getByText("Inherit from Payments")).toBeTruthy();
    unmount();
    render(<Form start={{ type: "bearer", token: "t" }} readOnly />);
    expect(box("Token").disabled).toBe(true);
    expect(screen.getByRole("button", { name: /^Type / }).hasAttribute("disabled")).toBe(true);
  });

  it("keeps fields edited while the sign-in window is open", async () => {
    let done!: (t: unknown) => void;
    getToken.mockReturnValue(new Promise((r) => (done = r)));
    render(<Form start={{ type: "oauth2", grantType: "authorization_code", scope: "openid" }} />);
    fireEvent.click(screen.getByRole("button", { name: "Get new access token" }));
    fireEvent.change(box("Scope"), { target: { value: "openid email" } });
    await act(async () => done({ accessToken: "at", refreshToken: "rt", expiresAt: 4102444800 }));
    expect(seen.mock.lastCall![0]).toMatchObject({ scope: "openid email", token: "at", refreshToken: "rt" });
    expect(screen.getByText(/Requara refreshes it when it expires/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear token" }));
    expect(screen.getByText("No token yet. Sign in to get one.")).toBeTruthy();
  });

  it("shows why a sign-in failed", async () => {
    getToken.mockRejectedValue(new Error("Sign-in failed: access_denied"));
    render(<Form start={{ type: "oauth2", grantType: "authorization_code" }} />);
    fireEvent.click(screen.getByRole("button", { name: "Get new access token" }));
    expect(await screen.findByText("Sign-in failed: access_denied")).toBeTruthy();
  });
});
