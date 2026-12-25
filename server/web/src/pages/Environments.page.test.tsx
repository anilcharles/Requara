import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { callsTo, json, signedOutMe, stubFetch } from "../test/helpers";

vi.mock("../personal/core", () => ({ core: vi.fn(), CoreError: class extends Error {}, warmCore: () => {}, engineStarted: () => true, onEngineStarted: () => () => {}, MOCK_BASE: "https://mock.requara.local" }));

const VARS = "/api/environments/e1/variables";
const envs = { activeId: "e1", items: [
  { id: "e1", name: "Staging", color: "#3D8BFF", isGlobal: false, count: 2 },
  { id: "e2", name: "Production", color: "#43A047", isGlobal: false, count: 0 },
] };
const vars = [
  { id: "1", key: "host", value: "a.test", kind: "default", enabled: true, hasValue: true },
  { id: "2", key: "token", value: "", kind: "secret", enabled: true, hasValue: true },
];
const me = (canEdit = true) => json({ id: "u1", email: "alex@example.com", name: "Alex", workspaceId: "ws1", prefs: {}, canEdit });

async function open(routes: Parameters<typeof stubFetch>[0], path = "/environments") {
  const fetchMock = stubFetch({ "GET /api/me": me(), "GET /api/environments": json(envs), [`GET ${VARS}`]: json(vars), "GET /api/environments/e2/variables": json([]), ...routes });
  const { default: Environments } = await import("./Environments");
  const { App } = await import("../ui/kit");
  const { TooltipProvider } = await import("../ui");
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[path]}>
        <App><TooltipProvider><Routes><Route path="/environments/:envId?" element={<Environments />} /></Routes></TooltipProvider></App>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return fetchMock;
}
const save = () => screen.getByRole<HTMLButtonElement>("button", { name: "Save" });
const patches = (m: ReturnType<typeof stubFetch>) => callsTo(m, VARS).filter((c) => c.init.method === "PATCH");

beforeEach(() => {
  vi.resetModules();
});

describe("Environments page", () => {
  it("masks a stored secret and leaves it out of a save of something else", async () => {
    const m = await open({ [`PATCH ${VARS}`]: json(vars) });
    const secret = await screen.findByLabelText<HTMLInputElement>("Secret value of token");
    expect(secret.type).toBe("password");
    expect(secret.value).toBe("");
    expect(secret.placeholder).toContain("stored on the server");
    await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Value of host").disabled).toBe(false));
    fireEvent.change(screen.getByLabelText("Value of host"), { target: { value: "b.test" } });
    fireEvent.click(save());
    await waitFor(() => expect(patches(m)).toHaveLength(1));
    expect(patches(m)[0].body).toEqual({ set: { host: "b.test" }, order: ["host"] });
  });

  it("sends a typed secret once, then shows only that one is stored", async () => {
    const m = await open({ [`PATCH ${VARS}`]: json(vars) });
    await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Secret value of token").disabled).toBe(false));
    fireEvent.change(screen.getByLabelText("Secret value of token"), { target: { value: "s3cret" } });
    fireEvent.click(save());
    await screen.findByText("Variables saved");
    expect(patches(m)[0].body).toEqual({ secrets: { token: "s3cret" }, order: ["token"] });
    expect(screen.getByLabelText<HTMLInputElement>("Secret value of token").value).toBe("");
    expect(save().disabled).toBe(true);
  });

  describe("a stored secret switched to set by script", () => {
    const toScript = async () => {
      await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Value of host").disabled).toBe(false));
      fireEvent.keyDown(document.getElementById("e1-type-1")!, { key: "Enter" });
      fireEvent.click(await screen.findByText("set by script", { selector: "[role^=menuitem], [role^=menuitem] *" }));
      fireEvent.click(save());
      return screen.findByRole("alertdialog").catch(() => screen.findByRole("dialog"));
    };

    it("asks once, naming it, and Remove saves it as a script variable", async () => {
      const m = await open({ [`PATCH ${VARS}`]: json(vars) });
      await toScript();
      expect(screen.getByText("Remove the stored secret of token?")).toBeTruthy();
      expect(screen.getByText("Scripts set its value when they run.")).toBeTruthy();
      expect(patches(m)).toHaveLength(0);
      fireEvent.click(screen.getByRole("button", { name: "Remove" }));
      await waitFor(() => expect(patches(m)).toHaveLength(1));
      expect(patches(m)[0].body).toEqual({ script: { token: "" }, order: ["token"] });
    });

    it("Cancel keeps the secret and leaves the edit unsaved", async () => {
      const m = await open({ [`PATCH ${VARS}`]: json(vars) });
      await toScript();
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByText("Remove the stored secret of token?")).toBeNull());
      expect(patches(m)).toHaveLength(0);
      expect(save().disabled).toBe(false);
    });
  });

  it("holds edits while a save is on its way, so its answer can't drop them", async () => {
    let answer!: (r: Response) => void;
    await open({ [`PATCH ${VARS}`]: () => new Promise<Response>((r) => (answer = r)) });
    await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Value of host").disabled).toBe(false));
    fireEvent.change(screen.getByLabelText("Value of host"), { target: { value: "b.test" } });
    fireEvent.click(save());
    await waitFor(() => expect(screen.getByLabelText("Value of host").closest("[inert]")).not.toBeNull());
    answer(json(vars));
    await waitFor(() => expect(screen.getByLabelText("Value of host").closest("[inert]")).toBeNull());
  });

  it("keeps your edits on screen when the save fails", async () => {
    await open({ [`PATCH ${VARS}`]: json({ error: "A variable named token already exists" }, 409) });
    await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Name of host").disabled).toBe(false));
    fireEvent.change(screen.getByLabelText("Name of host"), { target: { value: "base" } });
    fireEvent.click(save());
    await screen.findByText(/choose another name and save again/);
    expect(screen.getByLabelText<HTMLInputElement>("Name of base").value).toBe("base");
    expect(save().disabled).toBe(false);
  });

  it("gives every control in the table a name", async () => {
    await open({});
    await screen.findByLabelText("Value of host");
    expect(screen.getByRole("checkbox", { name: "Enable host" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Type of token secret" })).toBeTruthy();
    expect(screen.getByLabelText("New variable name")).toBeTruthy();
  });

  it("lists environments as links the keyboard can reach", async () => {
    await open({});
    const prod = await screen.findByRole("link", { name: /Production/ });
    expect(screen.getByRole("link", { name: /Staging/ }).getAttribute("aria-current")).toBe("page");
    expect(prod.tabIndex).toBe(0);
    fireEvent.click(prod);
    await waitFor(() => expect(prod.getAttribute("aria-current")).toBe("page"));
  });

  it("is read-only for a viewer", async () => {
    await open({ "GET /api/me": me(false) });
    expect((await screen.findByLabelText<HTMLInputElement>("Value of host")).disabled).toBe(true);
    expect(screen.getByLabelText<HTMLInputElement>("Secret value of token").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Delete variable" })).toBeNull();
  });

  it("says the variables didn't load, and tries again", async () => {
    let up = false;
    await open({ [`GET ${VARS}`]: () => (up ? json(vars) : json({ error: "Something went wrong" }, 500)) });
    await screen.findByText("Couldn't load this environment's variables");
    up = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await screen.findByLabelText("Value of host");
  });

  it("says the list didn't load instead of looking empty", async () => {
    await open({ "GET /api/environments": json({ error: "Something went wrong" }, 500) });
    await screen.findByText("Couldn't load your environments");
    expect(screen.queryByText("No environments yet")).toBeNull();
  });

  it("doesn't claim server encryption in My workspace", async () => {
    stubFetch({ "GET /api/me": signedOutMe() });
    const api = await import("../api");
    await api.get("/api/me");
    const { items } = await api.get<{ items: { id: string; isGlobal: boolean }[] }>("/api/environments");
    const id = items.find((e) => !e.isGlobal)!.id;
    await api.patch(`/api/environments/${id}/variables`, { secrets: { token: "s3cret" } });
    await open({ "GET /api/me": signedOutMe() }, `/environments/${id}`);
    const secret = await screen.findByLabelText<HTMLInputElement>("Secret value of token");
    expect(secret.placeholder).toContain("stored in this browser");
    expect(screen.getByText(/kept in this browser, secret values included/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("on the server");
    expect(document.body.innerHTML).not.toContain("s3cret");
  });
});
