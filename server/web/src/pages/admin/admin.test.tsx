import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { AdminOverview, AdminToken, AdminUser, AdminWorkspace, AuditEvent, InstanceSettings } from "../../api";
import { callsTo, json, signedInMe, stubFetch } from "../../test/helpers";
import { TooltipProvider } from "../../ui";
import { App } from "../../ui/kit";
import Admin from "./Admin";

const at = "2026-01-01T00:00:00Z";
const overview: AdminOverview = {
  counts: { users: 3, activeUsers30d: 2, deactivated: 0, admins: 1, workspaces: 2, apis: 0, requests: 0, sends24h: 0, pendingInvites: 1, activeSessions: 1, signIns24h: 1, failedSignIns24h: 0 },
  server: {
    version: "0.0.0", org: "Acme", url: "http://x", providers: [], saml: null, oauthCallback: "http://x/auth/callback", allowedDomains: ["acme.dev"], admins: ["alex@acme.dev"],
    adminSources: null, adminGroups: [], publisherGroups: [], smtp: false, auditRetentionDays: 90, scimUrl: "http://x/scim/v2",
  },
};
const ws = (over: Partial<AdminWorkspace> = {}): AdminWorkspace => ({ id: "w1", name: "Platform", slug: "platform", autoJoin: false, members: 1, owners: 1, apis: 0, requests: 0, invites: 0, createdAt: at, ...over });
const user = (over: Partial<AdminUser> = {}): AdminUser => ({ id: "u2", name: "Ana", email: "ana@acme.dev", username: "ana", provider: "corp", emailVerified: true, isAdmin: false, disabledAt: null, createdAt: at, lastLoginAt: at, workspaces: 1, sessions: 1, directoryActive: null, ...over });
const token: AdminToken = { id: "t1", name: "Okta", prefix: "sa_live", last4: "abcd", createdBy: "", expiresAt: null, lastUsedAt: null, revokedAt: null, createdAt: at };
const settings: InstanceSettings = { banner: { enabled: false, level: "info", message: "" }, historyEnabled: true, allowWorkspaceCreation: true, versionRetentionDays: 90 };
const event = (over: Partial<AuditEvent>): AuditEvent => ({ id: 1, at, actorKind: "user", actorId: "u1", actorLabel: "alex@acme.dev", action: "auth.signin", outcome: "success", targetType: "", targetId: "", targetLabel: "", workspaceId: null, ip: "", userAgent: "", details: {}, ...over });
const audit = (items: AuditEvent[]) => json({ items, more: false, retentionDays: 90 });
// Toasts outlive a test, so a test that looks for one uses its own message.
const failsWith = (error: string) => () => json({ error }, 500);
const fails = failsWith("The database is down");
const noContent = () => new Response(null, { status: 204 });

const base: Parameters<typeof stubFetch>[0] = {
  "GET /api/me": () => json({ id: "u1", email: "alex@acme.dev", name: "Alex", workspaceId: "ws1", isAdmin: true, prefs: {} }),
  "GET /api/admin/overview": () => json(overview),
  "GET /api/admin/users": () => json([user()]),
  "GET /api/admin/invites": () => json([{ id: "i1", email: "new@acme.dev", role: "viewer", workspaceId: "w1", workspace: "Platform", invitedBy: "", createdAt: at }]),
  "GET /api/admin/workspaces": () => json([ws()]),
  "GET /api/admin/workspaces/w1/members": () => json([{ userId: "u2", name: "", email: "ana@acme.dev", role: "owner", disabled: false, since: at }]),
  "GET /api/admin/audit": () => audit([event({})]),
  "GET /api/admin/directory": () => json([]),
  "GET /api/admin/tokens": () => json([token]),
  "GET /api/admin/settings": () => json(settings),
};

const Where = () => <output data-testid="path">{useLocation().pathname}</output>;
function open(section: string, routes: typeof base = {}) {
  const fetchMock = stubFetch({ ...base, ...routes });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[`/admin/${section}`]}>
        <TooltipProvider>
          <App>
            <Where />
            <Routes>
              <Route path="/admin/:section?" element={<Admin />} />
              <Route path="*" element={null} />
            </Routes>
          </App>
        </TooltipProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return fetchMock;
}
const path = () => screen.getByTestId("path").textContent;
const click = (name: string | RegExp, role = "button") => fireEvent.click(screen.getByRole(role, { name }));
async function openWorkspace() {
  fireEvent.click(await screen.findByText("Platform"));
  return within(await screen.findByRole("dialog"));
}

beforeAll(() => {
  globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  Element.prototype.scrollIntoView ??= () => {};
  Element.prototype.hasPointerCapture ??= () => false;
});
beforeEach(() => vi.spyOn(console, "error").mockImplementation(() => {}));

describe("admin navigation", () => {
  it("is links a keyboard can reach, with the open section marked", async () => {
    open("users");
    const nav = await screen.findByRole("navigation", { name: "Admin console" });
    const links = within(nav).getAllByRole("link");
    expect(links.map((l) => l.textContent)).toEqual(["Overview", "Users", "Workspaces", "Audit log", "Provisioning (SCIM)", "Admin tokens", "Settings"]);
    expect(within(nav).getByRole("link", { current: "page" }).textContent).toBe("Users");
    for (const l of links) expect(l.getAttribute("href")).toBeTruthy();
    fireEvent.click(links[2]);
    expect(path()).toBe("/admin/workspaces");
    click("Back to workspace", "link");
    expect(path()).toBe("/apis");
  });

  it("makes the overview counts that open a page links", async () => {
    open("overview");
    fireEvent.click(await screen.findByRole("link", { name: /^Failed sign-ins/ }));
    expect(path()).toBe("/admin/audit");
  });

  it("links from provisioning to the admin tokens", async () => {
    open("provisioning");
    fireEvent.click(await screen.findByRole("link", { name: "admin token" }));
    expect(path()).toBe("/admin/tokens");
  });

  it("shows people who aren't admins a notice and asks the admin API nothing", async () => {
    const f = open("users", { "GET /api/me": signedInMe });
    expect(await screen.findByText("The admin console is for instance admins")).toBeTruthy();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(f.mock.calls.filter(([u]) => String(u).startsWith("/api/admin/settings"))).toEqual([]);
  });
});

describe("when a page can't load", () => {
  it.each([
    ["overview", "/api/admin/overview"],
    ["users", "/api/admin/users"],
    ["workspaces", "/api/admin/workspaces"],
    ["audit", "/api/admin/audit"],
    ["provisioning", "/api/admin/directory"],
    ["tokens", "/api/admin/tokens"],
    ["settings", "/api/admin/settings"],
  ])("%s says why and tries again", async (section, url) => {
    let down = true;
    const ok = base[`GET ${url}`] as () => Response;
    open(section, { [`GET ${url}`]: () => (down ? fails() : ok()) });
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The database is down");
    expect(screen.queryByText(/Nobody provisioned yet|Kept forever|Nothing here yet/)).toBeNull();
    down = false;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("says so in a person's drawer", async () => {
    open("users", { "GET /api/admin/users/u2": fails });
    fireEvent.click(await screen.findByText("Ana"));
    expect((await screen.findByRole("alert")).textContent).toContain("The database is down");
  });

  it("says so on the invites tab", async () => {
    open("users", { "GET /api/admin/invites": fails });
    click(/Pending invites/, "tab");
    expect((await screen.findByRole("alert")).textContent).toContain("The database is down");
  });
});

describe("workspace drawer", () => {
  it("deletes the workspace only after its name is typed", async () => {
    const f = open("workspaces", { "DELETE /api/admin/workspaces/w1": noContent });
    const d = await openWorkspace();
    fireEvent.click(d.getByRole("button", { name: "Delete workspace" }));
    const confirm = within(await screen.findByRole("dialog", { name: "Delete Platform?" }));
    const box = confirm.getByRole("textbox", { name: /Type Platform to confirm/ }) as HTMLInputElement;
    expect(document.activeElement).toBe(box);
    fireEvent.change(box, { target: { value: "Plat" } });
    expect(box.value).toBe("Plat"); // the field keeps what is typed
    fireEvent.click(confirm.getByRole("button", { name: "Delete workspace" }));
    expect(await screen.findByText("The name doesn't match")).toBeTruthy();
    expect(callsTo(f, "/api/admin/workspaces/w1")).toEqual([]);
    fireEvent.change(box, { target: { value: "Platform" } });
    fireEvent.click(confirm.getByRole("button", { name: "Delete workspace" }));
    await waitFor(() => expect(callsTo(f, "/api/admin/workspaces/w1")[0]?.init.method).toBe("DELETE"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("follows a rename", async () => {
    let name = "Platform";
    const f = open("workspaces", {
      "GET /api/admin/workspaces": () => json([ws({ name })]),
      "PATCH /api/admin/workspaces/w1": (_, init) => ((name = JSON.parse(String(init.body)).name), noContent()),
    });
    const d = await openWorkspace();
    const box = d.getByRole("textbox", { name: "Workspace name" });
    fireEvent.change(box, { target: { value: "Core" } });
    fireEvent.click(d.getByRole("button", { name: "Rename" }));
    expect(await screen.findByRole("dialog", { name: "Core" })).toBeTruthy();
    expect((d.getByRole("button", { name: "Rename" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(box, { target: { value: "Platform" } });
    fireEvent.click(d.getByRole("button", { name: "Rename" })); // back to the first name
    expect(await screen.findByRole("dialog", { name: "Platform" })).toBeTruthy();
    expect(callsTo(f, "/api/admin/workspaces/w1").map((c) => c.body)).toEqual([{ name: "Core" }, { name: "Platform" }]);
  });

  it("says people join as viewers, and puts the switch back when saving fails", async () => {
    open("workspaces", { "PATCH /api/admin/workspaces/w1": failsWith("Can't update") });
    const d = await openWorkspace();
    const sw = d.getByRole("switch", { name: "Everyone who signs up joins this workspace (as a viewer)" });
    fireEvent.click(sw);
    expect(await screen.findByText("Can't update")).toBeTruthy();
    await waitFor(() => expect(sw.getAttribute("aria-checked")).toBe("false"));
  });

  it("names a person without a name by their email when removing them", async () => {
    open("workspaces");
    const d = await openWorkspace();
    fireEvent.click(await d.findByRole("button", { name: "Remove" }));
    expect(await screen.findByText("Remove ana@acme.dev from Platform?")).toBeTruthy();
  });
});

describe("inviting people", () => {
  it("picks a workspace the first time the dialog opens", async () => {
    const f = open("users", {
      "GET /api/admin/workspaces": () => json([ws(), ws({ id: "w2", name: "Everyone", autoJoin: true })]),
      "POST /api/admin/invites": () => json({ invited: ["b@acme.dev"], link: "http://x/signin", emailed: false }, 201),
    });
    await screen.findByText("Ana");
    click("Invite people");
    const d = within(await screen.findByRole("dialog", { name: "Invite people" }));
    fireEvent.change(d.getByRole("textbox", { name: /Email addresses/ }), { target: { value: "b@acme.dev" } });
    expect(await d.findByRole("button", { name: /Workspace.*Everyone/ })).toBeTruthy();
    fireEvent.click(d.getByRole("button", { name: "Invite" }));
    expect(await d.findByText("Invited b@acme.dev")).toBeTruthy();
    expect(callsTo(f, "/api/admin/invites").find((c) => c.init.method === "POST")!.body).toEqual({ emails: ["b@acme.dev"], workspaceId: "w2", role: "editor" });
  });

  const invites = async () => {
    click(/Pending invites/, "tab");
    await screen.findByText("new@acme.dev");
  };

  it("doesn't say a link was copied when it wasn't", async () => {
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: undefined })); // plain http
    open("users");
    await invites();
    click("Copy link");
    expect(await screen.findByText(/Couldn't copy.*\/signin/)).toBeTruthy();
    expect(screen.queryByText(/Sign-in link copied/)).toBeNull();
  });

  it("says when an invite can't be cancelled", async () => {
    open("users", { "DELETE /api/admin/invites/i1": failsWith("Can't cancel") });
    await invites();
    click("Revoke");
    fireEvent.click(await screen.findByRole("button", { name: "Cancel invite" }));
    expect(await screen.findByText("Can't cancel")).toBeTruthy();
  });
});

describe("a person's drawer", () => {
  const detail = (u: AdminUser) => ({ "GET /api/admin/users/u2": () => json({ user: u, memberships: [], sessions: [] }) });

  it("deactivates after a confirmation", async () => {
    const f = open("users", { ...detail(user()), "POST /api/admin/users/u2/deactivate": noContent });
    fireEvent.click(await screen.findByText("Ana"));
    fireEvent.click(await screen.findByRole("button", { name: "Deactivate" }));
    expect(callsTo(f, "/api/admin/users/u2/deactivate")).toEqual([]);
    await screen.findByText("Deactivate Ana?");
    fireEvent.click(screen.getAllByRole("button", { name: "Deactivate" }).at(-1)!);
    expect(await screen.findByText("Deactivated and signed out")).toBeTruthy();
  });

  it("doesn't let an instance admin be deactivated or deleted", async () => {
    open("users", detail(user({ isAdmin: true })));
    fireEvent.click(await screen.findByText("Ana"));
    expect(((await screen.findByRole("button", { name: "Deactivate" })) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Delete account" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("admin tokens", () => {
  it("creates a token and shows it once", async () => {
    const f = open("tokens", { "POST /api/admin/tokens": () => json({ id: "t2", token: "sa_secret" }, 201) });
    click("New token");
    fireEvent.change(await screen.findByRole("textbox", { name: /Name/ }), { target: { value: "CI" } });
    click("Create token");
    expect(await screen.findByText("sa_secret")).toBeTruthy();
    expect(callsTo(f, "/api/admin/tokens").find((c) => c.init.method === "POST")!.body).toEqual({ name: "CI", expiresInDays: 90 });
    click("Done");
    await waitFor(() => expect(screen.queryByText("sa_secret")).toBeNull());
  });

  it("says when a token can't be revoked", async () => {
    open("tokens", { "DELETE /api/admin/tokens/t1": failsWith("Can't revoke") });
    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    await screen.findByText("Revoke Okta?");
    fireEvent.click(screen.getAllByRole("button", { name: "Revoke" }).at(-1)!);
    expect(await screen.findByText("Can't revoke")).toBeTruthy();
  });
});

describe("instance settings", () => {
  it("names its controls and saves what changed", async () => {
    const f = open("settings", { "PUT /api/admin/settings": (_, init) => json(JSON.parse(String(init.body))) });
    fireEvent.click(await screen.findByRole("switch", { name: "Show a banner to everyone, in the web app and the desktop app" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Banner message" }), { target: { value: "Down at 10" } });
    fireEvent.click(screen.getByRole("switch", { name: "Let anyone create workspaces (admins always can)" }));
    expect(screen.getByRole("switch", { name: "Keep request history (requests and responses people send)" })).toBeTruthy();
    click("Save");
    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(callsTo(f, "/api/admin/settings").find((c) => c.init.method === "PUT")!.body).toEqual({ banner: { enabled: true, level: "info", message: "Down at 10" }, historyEnabled: true, allowWorkspaceCreation: false, versionRetentionDays: 90 });
    expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("says when the history can't be deleted", async () => {
    open("settings", { "POST /api/admin/history/purge": failsWith("Can't purge") });
    fireEvent.click(await screen.findByRole("button", { name: "Delete all request history" }));
    fireEvent.click(await screen.findByRole("button", { name: "Delete history" }));
    expect(await screen.findByText("Can't purge")).toBeTruthy();
  });
});

describe("audit log", () => {
  it("sends the chosen filters", async () => {
    const f = open("audit");
    await screen.findByText("alex@acme.dev");
    const box = screen.getByRole("textbox", { name: "Search the audit log" });
    fireEvent.change(box, { target: { value: "ana" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(callsTo(f, "/api/admin/audit").some((c) => c.url.includes("q=ana"))).toBe(true));
    expect(screen.getByRole("link", { name: "Export CSV" }).getAttribute("href")).toContain("q=ana");
  });

  it("names its filters", async () => {
    open("audit");
    expect(await screen.findByRole("button", { name: "Events All events" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Outcome Any outcome" })).toBeTruthy();
  });

  it("writes content changes as sentences, and doesn't name a person as the workspace they left", async () => {
    open("audit", {
      "GET /api/admin/audit": () => audit([
        event({ id: 3, action: "collection.deleted", targetLabel: "Payments" }),
        event({ id: 2, action: "environment.variables_changed", targetLabel: "Staging" }),
        event({ id: 1, action: "member.left", actorLabel: "Ana", targetLabel: "ana@acme.dev" }),
      ]),
    });
    expect((await screen.findByText("Payments")).closest("td")!.textContent).toBe("alex@acme.dev deleted collection Payments");
    expect(screen.getByText("Staging").closest("td")!.textContent).toBe("alex@acme.dev changed environment variables Staging");
    expect(screen.getByText("Ana").closest("td")!.textContent?.trim()).toBe("Ana left the workspace");
  });

  it("writes the server's other actions, and one added later, as sentences", async () => {
    open("audit", {
      "GET /api/admin/audit": () => audit([
        event({ id: 3, action: "example.created", targetLabel: "200 OK" }),
        event({ id: 2, action: "oauth2.token_requested", actorLabel: "Bo" }),
        event({ id: 1, action: "monitor.schedule_paused", actorLabel: "Cy", targetLabel: "Nightly" }),
      ]),
    });
    expect((await screen.findByText("200 OK")).closest("td")!.textContent).toBe("alex@acme.dev saved example 200 OK");
    expect(screen.getByText("Bo").closest("td")!.textContent?.trim()).toBe("Bo requested an OAuth 2.0 token");
    expect(screen.getByText("Nightly").closest("td")!.textContent).toBe("Cy schedule paused monitor Nightly");
    expect(screen.queryByText(/example\.created|oauth2\.token_requested|monitor\.schedule_paused/)).toBeNull(); // no raw action name in the list
  });

  it("gives the sentence the room: no Action or outcome column, a failure is tagged in the sentence", async () => {
    open("audit", { "GET /api/admin/audit": () => audit([event({ outcome: "failure", details: { reason: "bad code" } })]) });
    const cell = (await screen.findByText(/signed in/)).closest("td")!;
    expect(cell.textContent!.replace(/\s+/g, " ")).toBe("Failedalex@acme.dev signed in · bad code");
    const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers).not.toContain("Action");
    expect(headers.filter((h) => h === "")).toHaveLength(1); // the expander's, and no outcome column
  });
});
