// Shared by the shell's tests: renders inside the providers the app gives every shell component.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { get } from "../api";
import { json } from "../test/helpers";
import { TooltipProvider } from "../ui";
import { App } from "../ui/kit";

// jsdom has neither of these.
Element.prototype.scrollIntoView ??= () => {};
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} })) as unknown as typeof window.matchMedia;

function Where() {
  const l = useLocation();
  return <output data-testid="where">{l.pathname + l.search}</output>;
}

/** Renders once /api/me has answered, as the app does: until then the API client doesn't know who is signed in. */
export async function renderShell(ui: ReactNode, at = "/requests") {
  await get("/api/me");
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[at]}>
        <TooltipProvider>
          <App>
            {ui}
            <Where />
          </App>
        </TooltipProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return client;
}

/** /api/me of a workspace owner, signed in to the team workspace ws1. */
export const ownerMe = (over: Record<string, unknown> = {}) =>
  json({ id: "u1", email: "alex@example.com", name: "Alex Morgan", workspaceId: "ws1", memberRole: "owner", canEdit: true, canPublish: true, prefs: {}, ...over });
export const twoWorkspaces = () => json([{ id: "ws1", name: "Payments team", role: "owner" }, { id: "ws2", name: "Platform", role: "editor" }]);
