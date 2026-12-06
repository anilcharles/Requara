import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Mock } from "../api";
import { DeleteMockDialog } from "./Mocks";

const mock: Mock = { id: "m1", name: "Payments sandbox", apiId: "a1", apiName: "Payments", apiVersion: "1.0", slug: "pay", url: "http://x/mock/pay", enabled: true, latencyMs: 0, errorRate: 0, callsToday: 0 };

function setup() {
  const fetchMock = vi.fn(async () => new Response(null, { status: 204 }));
  vi.stubGlobal("fetch", fetchMock);
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <DeleteMockDialog mock={mock} onClose={onClose} />
    </QueryClientProvider>,
  );
  return { fetchMock, onClose };
}

afterEach(() => vi.unstubAllGlobals());

describe("deleting a mock server", () => {
  it("says the call history is deleted too", () => {
    setup();
    expect(screen.getByText(/call history is deleted too/)).toBeTruthy();
  });

  it("sends DELETE on confirm and closes", async () => {
    const { fetchMock, onClose } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const calls = fetchMock.mock.calls as unknown as [string, RequestInit?][];
    expect(calls.some(([u, init]) => String(u).includes("/api/mocks/m1") && init?.method === "DELETE")).toBe(true);
  });

  it("sends nothing on cancel", () => {
    const { fetchMock, onClose } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
