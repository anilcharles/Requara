import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { selectedWorkspace, selectWorkspace } from "../api";
import { callsTo, json, stubFetch } from "../test/helpers";
import Header, { CreateWorkspaceModal, initials, SidebarUser, WorkspaceSwitcher } from "./Header";
import { PrefsProvider } from "./session";
import { ownerMe, renderShell, twoWorkspaces } from "./testing";

const envs = { items: [{ id: "e1", name: "Staging", color: "#3D8BFF", isGlobal: false }, { id: "e2", name: "Production", color: "#46a758", isGlobal: false }], activeId: "e1" };
const routes = (over: Parameters<typeof stubFetch>[0] = {}) =>
  stubFetch({
    "GET /api/me": () => ownerMe(),
    "GET /api/workspaces": twoWorkspaces(),
    "GET /api/instance": json({ org: "Acme", allowWorkspaceCreation: true, historyEnabled: true }),
    "GET /api/environments": json(envs),
    "GET /api/search": json([]),
    ...over,
  });
// The chosen workspace is kept in memory for the tab, so start every test from the same one.
beforeEach(() => selectWorkspace("ws1"));

const choose = async (trigger: HTMLElement, item: RegExp) => {
  fireEvent.keyDown(trigger, { key: "Enter" });
  fireEvent.click(await screen.findByRole("menuitem", { name: item }));
};

describe("top bar and sidebar buttons say what is selected", () => {
  it("the workspace switcher's name has the workspace in it", async () => {
    routes();
    await renderShell(<WorkspaceSwitcher />);
    expect(await screen.findByRole("button", { name: "Workspace: Payments team" })).toBeTruthy();
  });

  it("the environment picker's name has the environment in it", async () => {
    routes();
    await renderShell(<Header setSlot={() => {}} />);
    expect(await screen.findByRole("button", { name: "Environment: Staging" })).toBeTruthy();
  });

  it("the account button's name has the person in it", async () => {
    routes();
    await renderShell(<SidebarUser />);
    expect(await screen.findByRole("button", { name: /^Account: Alex Morgan\s*owner$/ })).toBeTruthy();
  });
});

describe("switching workspace", () => {
  it("saves the choice on the server, then switches", async () => {
    const f = routes({ "PATCH /api/me/preferences": json({}) });
    await renderShell(<WorkspaceSwitcher />);
    await choose(await screen.findByRole("button", { name: /Payments team/ }), /Platform/);
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/apis"));
    expect(callsTo(f, "/api/me/preferences")[0].body).toEqual({ workspaceId: "ws2" });
    expect(selectedWorkspace()).toBe("ws2");
  });

  it("stays put and says so when the server refuses", async () => {
    routes({ "PATCH /api/me/preferences": json({ error: "you are not a member" }, 403) });
    await renderShell(<WorkspaceSwitcher />);
    await choose(await screen.findByRole("button", { name: /Payments team/ }), /Platform/);
    expect(await screen.findByText(/Couldn't switch workspace.*you are not a member/)).toBeTruthy();
    expect(selectedWorkspace()).not.toBe("ws2");
    expect(screen.getByTestId("where").textContent).toBe("/requests");
  });
});

describe("new workspace", () => {
  it("is created once, however often Enter is pressed", async () => {
    let answer: (r: Response) => void = () => {};
    const f = routes({ "POST /api/workspaces": () => new Promise<Response>((r) => (answer = r)), "PATCH /api/me/preferences": json({}) });
    await renderShell(<CreateWorkspaceModal open onClose={() => {}} />);
    const name = screen.getByPlaceholderText("Platform team");
    fireEvent.change(name, { target: { value: "Billing" } });
    fireEvent.keyDown(name, { key: "Enter" });
    const posts = () => callsTo(f, "/api/workspaces").filter((c) => c.init.method === "POST");
    await waitFor(() => expect(posts()).toHaveLength(1));
    fireEvent.keyDown(name, { key: "Enter" });
    await new Promise((r) => setTimeout(r, 20));
    expect(posts()).toHaveLength(1);
    answer(json({ id: "ws3" }));
    await waitFor(() => expect(selectedWorkspace()).toBe("ws3"));
  });
});

describe("a new workspace that can't be opened", () => {
  it("is not selected, and the dialog closes so it isn't created again", async () => {
    routes({ "POST /api/workspaces": json({ id: "ws3" }), "PATCH /api/me/preferences": json({ error: "server is busy" }, 503) });
    const onClose = vi.fn();
    await renderShell(<CreateWorkspaceModal open onClose={onClose} />);
    fireEvent.change(screen.getByPlaceholderText("Platform team"), { target: { value: "Billing" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Billing was created but couldn't be opened: server is busy")).toBeTruthy();
    expect(onClose).toHaveBeenCalled();
    expect(selectedWorkspace()).not.toBe("ws3");
  });
});

describe("choosing an environment", () => {
  it("is kept when an earlier, slower save of the theme fails", async () => {
    let refuse: (r: Response) => void = () => {};
    routes({
      "PATCH /api/me/preferences": (_url, init) =>
        String(init.body).includes("theme") ? new Promise<Response>((r) => (refuse = r)) : json({ theme: "light", activeEnvironmentId: "e2" }),
    });
    await renderShell(
      <PrefsProvider>
        <Header setSlot={() => {}} />
      </PrefsProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Switch to light theme" }));
    await choose(await screen.findByRole("button", { name: /Staging/ }), /Production/);
    await screen.findByRole("button", { name: "Environment: Production" });
    refuse(json({ error: "server is busy" }, 503));
    expect((await screen.findAllByText(/Couldn't save\. Server is busy\./)).length).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "Environment: Production" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Switch to light theme" })).toBeTruthy(); // the theme did go back
  });

  it("goes back to the old one and says so when it can't be saved", async () => {
    routes({ "PATCH /api/me/preferences": json({ error: "server is busy" }, 503) });
    await renderShell(
      <PrefsProvider>
        <Header setSlot={() => {}} />
      </PrefsProvider>,
    );
    await choose(await screen.findByRole("button", { name: /Staging/ }), /Production/);
    expect(await screen.findAllByText(/Couldn't save\. Server is busy\./)).toBeTruthy();
    expect(screen.getByRole("button", { name: /Staging/ })).toBeTruthy();
  });
});

describe("shortcuts and sign-out", () => {
  it("⌘K opens search and ⌘, opens preferences", async () => {
    routes();
    await renderShell(<Header setSlot={() => {}} />);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(await screen.findByPlaceholderText("Jump to a page, request or API…")).toBeTruthy();
    fireEvent.keyDown(window, { key: ",", metaKey: true });
    expect(screen.getByTestId("where").textContent).toBe("/settings/preferences");
  });

  it("says so when signing out fails", async () => {
    routes({ "POST /auth/logout": json({ error: "server is busy" }, 503) });
    await renderShell(<SidebarUser />);
    await choose(await screen.findByRole("button", { name: /Account/ }), /Sign out/);
    expect(await screen.findByText(/Couldn't sign out.*server is busy/)).toBeTruthy();
  });
});

it("initials take the first two words, and an email's first letter", () => {
  expect(initials("Alex Morgan Lee")).toBe("AM");
  expect(initials("new@example.com")).toBe("N");
  expect(initials("")).toBe("");
});
