import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Prefs } from "../../api";
import { CLI_RELEASES, cliDownloadUrl, McpCard } from "./McpCard";

const api = vi.hoisted(() => ({ patch: vi.fn(), post: vi.fn() }));
vi.mock("../../api", async (orig) => ({ ...(await orig<typeof import("../../api")>()), patch: api.patch, post: api.post }));

function setup(prefs: Prefs, signedOut = false) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>
      <MemoryRouter>
        <McpCard prefs={prefs} signedOut={signedOut} />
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

  it("can't be turned on signed out, and says why, even with the setting saved in this browser", () => {
    setup({ mcpAccess: true }, true);
    const sw = screen.getByRole("switch", { name: "MCP access" }) as HTMLButtonElement;
    expect(sw.disabled).toBe(true);
    expect(sw.getAttribute("aria-checked")).toBe("false");
    expect(screen.getByText("Sign in to a Requara server to turn this on.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Create key" })).toBeNull();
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
      apiKey: { id: "k1", name: "AI assistant on laptop", prefix: "rq_", last4: "c123", scopes: ["collections:read", "environments:read", "history:read"], expiresAt, lastUsedAt: null, revokedAt: null, createdAt: "" },
    });
    setup({ mcpAccess: true });
    expect(document.querySelector(".rq-mcp-cmd code")!.textContent).toContain("<key>");
    fireEvent.click(screen.getByRole("button", { name: "Create key" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/api/me/keys", { name: "AI assistant on laptop", scopes: ["collections:read", "environments:read", "history:read"], expiresInDays: 90 }));
    await screen.findByText("Key created: AI assistant on laptop");
    expect(document.querySelector(".rq-mcp-cmd code")!.textContent).toContain("--key test-key-for-unit-test");
    expect(screen.getByText(/won't be shown again/)).toBeTruthy();
  });

  it("writes the command for the assistant that is picked, and copies that one", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    setup({ mcpAccess: true });
    expect(document.querySelector(".rq-mcp-cmd code")!.textContent).toMatch(/^claude mcp add requara -- /);
    fireEvent.click(screen.getByText("Codex"));
    expect(document.querySelector(".rq-mcp-cmd code")!.textContent).toMatch(/^codex mcp add requara -- /);
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(`codex mcp add requara -- requara-cli mcp --server ${location.origin} --key <key>`));
  });

  it("says Copy failed when the clipboard refuses", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn().mockRejectedValue(new Error("denied")) } });
    setup({ mcpAccess: true });
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copy failed" })).toBeTruthy());
  });
});

describe("cliDownloadUrl (#407)", () => {
  const ff = (os: string) => `Mozilla/5.0 (${os}; rv:133.0) Gecko/20100101 Firefox/133.0`;
  it("links the server's own download for the OS and CPU", () => {
    expect(cliDownloadUrl(ff("Windows NT 10.0; Win64; x64"))).toBe("/api/downloads/requara-cli-windows-amd64.zip");
    expect(cliDownloadUrl(ff("X11; Linux x86_64"))).toBe("/api/downloads/requara-cli-linux-amd64.tar.gz");
    expect(cliDownloadUrl(ff("X11; Linux aarch64"))).toBe("/api/downloads/requara-cli-linux-arm64.tar.gz");
    // Chromium tells the CPU of a Mac through userAgentData.
    const chromeMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
    expect(cliDownloadUrl(chromeMac, "arm")).toBe("/api/downloads/requara-cli-darwin-arm64.tar.gz");
    expect(cliDownloadUrl(chromeMac, "x86")).toBe("/api/downloads/requara-cli-darwin-amd64.tar.gz");
  });
  it("falls back to the server releases when the OS or CPU is unknown", () => {
    // Firefox and Safari say "Intel Mac OS X" on every Mac, Apple silicon too.
    expect(cliDownloadUrl(ff("Macintosh; Intel Mac OS X 10.15"))).toBe(CLI_RELEASES);
    expect(cliDownloadUrl(ff("X11; Linux"))).toBe(CLI_RELEASES);
    expect(cliDownloadUrl("Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36")).toBe(CLI_RELEASES);
    expect(cliDownloadUrl("")).toBe(CLI_RELEASES);
    expect(CLI_RELEASES).toBe("https://github.com/anilcharles/Requara/releases?q=server-v&expanded=true");
  });
});
