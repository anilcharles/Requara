import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Prefs } from "../../api";
import { McpCard } from "./McpCard";

const api = vi.hoisted(() => ({ patch: vi.fn(), post: vi.fn() }));
vi.mock("../../api", async (orig) => ({ ...(await orig<typeof import("../../api")>()), patch: api.patch, post: api.post }));

function setup(prefs: Prefs) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>
      <MemoryRouter>
        <McpCard prefs={prefs} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("MCP access card", () => {
  it("puts the switch back off and says so when saving fails", async () => {
    api.patch.mockRejectedValue(new Error("offline"));
    setup({ mcpAccess: false });
    const sw = screen.getByRole("switch", { name: "MCP access" });
    fireEvent.click(sw);
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/api/me/preferences", { mcpAccess: true }));
    expect((await screen.findByRole("alert")).textContent).toContain("Couldn't save");
    expect(screen.getByRole("switch", { name: "MCP access" }).getAttribute("aria-checked")).toBe("false");
    expect(screen.queryByText("Create an API key for it")).toBeNull();
  });

  it("checks the read scopes and leaves the write scopes off by default", () => {
    setup({ mcpAccess: true });
    const checked = (s: string) => (screen.getByRole("checkbox", { name: s }) as HTMLInputElement).checked;
    expect(checked("collections:read")).toBe(true);
    expect(checked("environments:read")).toBe(true);
    expect(checked("history:read")).toBe(true);
    expect(checked("collections:write")).toBe(false);
    expect(checked("environments:write")).toBe(false);
    expect(checked("runs:write")).toBe(false);
  });

  it("puts a new key in the command and warns it won't be shown again", async () => {
    const expiresAt = new Date(Date.now() + 90 * 86400e3).toISOString();
    api.post.mockResolvedValue({
      key: "test-key-for-unit-test",
      apiKey: { id: "k1", name: "Claude Code on laptop", prefix: "rq_", last4: "c123", scopes: ["collections:read", "environments:read", "history:read"], expiresAt, lastUsedAt: null, revokedAt: null, createdAt: "" },
    });
    setup({ mcpAccess: true });
    expect(screen.getByText(/--key/).textContent).toContain("<key>");
    fireEvent.click(screen.getByRole("button", { name: "Create key" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/api/me/keys", { name: "Claude Code on laptop", scopes: ["collections:read", "environments:read", "history:read"], expiresInDays: 90 }));
    await screen.findByText("Key created: Claude Code on laptop");
    expect(screen.getByText(/--key/).textContent).toContain("--key test-key-for-unit-test");
    expect(screen.getByText(/won't be shown again/)).toBeTruthy();
  });

  it("says Copy failed when the clipboard refuses", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn().mockRejectedValue(new Error("denied")) } });
    setup({ mcpAccess: true });
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copy failed" })).toBeTruthy());
  });
});
