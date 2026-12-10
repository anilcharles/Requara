import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CreateKey } from "./Settings";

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
