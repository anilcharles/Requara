import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { callsTo, json, requestDoc, signedInMe, stubFetch } from "../test/helpers";
import { summary, type Version } from "./api";

vi.mock("../personal/core", () => ({ core: vi.fn(), CoreError: class extends Error {}, warmCore: () => {}, engineStarted: () => true, onEngineStarted: () => () => {}, MOCK_BASE: "https://mock.requara.local" }));

const version = (over: Partial<Version>): Version => ({ id: "v", author: "Sara", createdAt: "2026-01-02T10:15:00Z", action: "saved", secretsChanged: false, changes: [], ...over });
const changed = version({ id: "v2", changes: [{ field: "URL", before: "https://a.test/1", after: "https://a.test/2" }] });
const first = version({ id: "v1", author: "", action: "original" });

async function show(ui: ReactNode, routes: Parameters<typeof stubFetch>[0]) {
  const fetchMock = stubFetch({ "GET /api/me": signedInMe(), ...routes });
  await (await import("../api")).get("/api/me").catch(() => {});
  const { App } = await import("../ui/kit");
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <App>{ui}</App>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return fetchMock;
}

describe("version history", () => {
  afterEach(() => cleanup());

  it("says what each save did", () => {
    expect(summary(changed)).toBe("Changed the URL");
    expect(summary(version({ secretsChanged: true }))).toBe("Changed a secret value");
    expect(summary(first)).toBe("Before the first saved change");
    expect(summary(version({ author: "", action: "script", changes: changed.changes }))).toBe("Changed by a script: URL");
  });

  it("shows both sides of a change and restores an older version after asking", async () => {
    const { default: VersionsDrawer } = await import("./VersionsDrawer");
    const restored = requestDoc({ url: "https://a.test/1" });
    const onRestored = vi.fn();
    const f = await show(<VersionsDrawer kind="request" id="r1" open dirty readOnly={false} onClose={() => {}} onRestored={onRestored} />, {
      "GET /api/requests/r1/versions": json({ versions: [changed, first], retentionDays: 90 }),
      "POST /api/requests/r1/versions/v1/restore": json({ request: restored, missing: [] }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Show changes" }));
    expect(screen.getByLabelText("URL before").textContent).toBe("https://a.test/1");
    expect(screen.getByLabelText("URL after").textContent).toBe("https://a.test/2");
    // The newest is what the request is now: only the older one can be restored.
    expect(screen.getAllByRole("button", { name: "Restore" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Restore" }));
    expect(await screen.findByText(/Your unsaved changes are dropped/)).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Restore" }).at(-1)!);
    await waitFor(() => expect(onRestored).toHaveBeenCalledWith({ request: restored, missing: [] }));
    expect(callsTo(f, "/api/requests/r1/versions/v1/restore")).toHaveLength(1);
  });

  it("restores an environment's version and says secrets added since stay", async () => {
    const { default: VersionsDrawer } = await import("./VersionsDrawer");
    const onRestored = vi.fn();
    const f = await show(<VersionsDrawer kind="environment" id="e1" open dirty={false} readOnly={false} onClose={() => {}} onRestored={onRestored} />, {
      "GET /api/environments/e1/versions": json({ versions: [changed, first], retentionDays: 90 }),
      "POST /api/environments/e1/versions/v1/restore": json({ missing: ["pin"] }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Restore" }));
    expect(await screen.findByText(/secrets added since stay/)).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Restore" }).at(-1)!);
    expect(await screen.findByText(/Enter them again in: pin/)).toBeTruthy();
    expect(callsTo(f, "/api/environments/e1/versions/v1/restore")).toHaveLength(1);
    expect(onRestored).toHaveBeenCalledWith({ missing: ["pin"] });
    // The dialog is closed, or it would hide what the next test renders.
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    await waitFor(() => expect(screen.queryByText(/Enter them again in: pin/)).toBeNull());
  });

  it("brings a deleted collection back and says what to enter again", async () => {
    const { default: DeletedModal } = await import("./DeletedModal");
    const f = await show(<DeletedModal open onClose={() => {}} />, {
      "GET /api/me": json({ id: "u1", email: "a@b.c", name: "Alex", workspaceId: "ws1", canEdit: true, prefs: {} }),
      "GET /api/deleted": json({ items: [{ id: "d1", kind: "collection", name: "Orders", place: "", requests: 2, deletedBy: "Sara", deletedAt: "2026-01-02T10:15:00Z" }], retentionDays: 90 }),
      "POST /api/deleted/d1/restore": json({ kind: "collection", id: "c1", name: "Orders", missing: ["collection authorization"] }),
    });
    expect(await screen.findByText(/Collection with 2 requests/)).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: "Restore Orders" }));
    expect(await screen.findByText(/Enter them again in: collection authorization/)).toBeTruthy();
    expect(callsTo(f, "/api/deleted/d1/restore")).toHaveLength(1);
  });
});
