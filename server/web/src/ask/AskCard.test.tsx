import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { AskSettings } from "../api";
import Admin from "../pages/admin/Admin";
import { ownerMe, renderShell, twoWorkspaces } from "../shell/testing";
import { callsTo, json, stubFetch } from "../test/helpers";

const OPUS = { id: "opus", name: "Claude Opus 5.6", efforts: ["low", "medium"], tools: true };
const HAIKU = { id: "haiku", name: "Claude Haiku 5.5", efforts: [], tools: true };
const OLD = { id: "old", name: "Old model", efforts: [], tools: false };
const anthropic = { id: "anthropic", address: "", hasKey: true, keyAddedAt: "2026-12-17T10:00:00Z", keyAddedBy: "grace@example.com", models: [OPUS] };
const NONE: AskSettings = { enabled: false, defaultModel: "", providers: [] };
const ONE: AskSettings = { enabled: false, defaultModel: "anthropic/opus", providers: [anthropic] };

vi.mock("react-router-dom", async (real) => ({ ...(await real<object>()), useParams: () => ({ section: "settings" }) }));

async function show(first: AskSettings, routes: Parameters<typeof stubFetch>[0] = {}) {
  const fetched = stubFetch({
    "GET /api/me": ownerMe({ isAdmin: true }),
    "GET /api/workspaces": twoWorkspaces(),
    "GET /api/instance": json({ org: "Acme" }),
    "GET /api/admin/settings": json({ banner: { enabled: false, level: "info", message: "" }, historyEnabled: true, allowWorkspaceCreation: true }),
    "GET /api/admin/ask": json(first),
    ...routes,
  });
  await renderShell(<Admin />, "/admin/settings");
  return fetched;
}
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

test("the switch is locked until a provider with a model is set up", async () => {
  await show(NONE);
  const sw = await screen.findByRole<HTMLButtonElement>("switch", { name: "Let people ask about their workspace" });
  expect(sw.disabled).toBe(true);
  screen.getByText("None yet. Add one to turn this on.");
});

test("a provider without a ticked model says what is missing (#1117)", async () => {
  await show({ ...NONE, providers: [{ ...anthropic, models: [] }] });
  await screen.findByText("To turn this on, first tick a model: click Edit next to Anthropic.");
  expect(screen.getByRole<HTMLButtonElement>("switch", { name: "Let people ask about their workspace" }).disabled).toBe(true);
});

test("a server from before the chat has no card", async () => {
  const fetched = await show(NONE, { "GET /api/admin/ask": json({ error: "Not found" }, 404) });
  await screen.findByText("Request history");
  await waitFor(() => expect(callsTo(fetched, "/api/admin/ask")).toHaveLength(1));
  expect(screen.queryByText("Ask Requara")).toBeNull();
  expect(screen.queryByText(/Couldn't load the Ask/)).toBeNull();
});

test("the page's Save turns it on, and leaves the other settings alone", async () => {
  const fetched = await show(ONE, { "PUT /api/admin/ask": (_, i) => json({ ...ONE, ...JSON.parse(String(i.body)) }) });
  fireEvent.click(await screen.findByRole("switch", { name: "Let people ask about their workspace" }));
  screen.getByText("1 model. Key added Dec 17, 2026 by grace@example.com");
  await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Save" })));
  await waitFor(() => expect(screen.getByRole<HTMLButtonElement>("button", { name: "Save" }).disabled).toBe(true));
  expect(callsTo(fetched, "/api/admin/ask").at(-1)!.body).toEqual({ enabled: true, defaultModel: "anthropic/opus" });
  expect(callsTo(fetched, "/api/admin/settings")).toHaveLength(1);
});

test("checking a key stores it, lists the models and forgets what was typed", async () => {
  const empty = { ...anthropic, models: [] };
  const fetched = await show(NONE, {
    "POST /api/admin/ask/providers/anthropic/check": json({ settings: { ...NONE, providers: [empty] }, models: [OPUS, HAIKU, OLD] }),
    "PUT /api/admin/ask/providers/anthropic": (_, i) => json({ ...ONE, providers: [{ ...anthropic, ...JSON.parse(String(i.body)) }] }),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Add provider" }));
  const win = within(await screen.findByRole("dialog", { name: "Ask Requara providers" }));
  const key = win.getByLabelText<HTMLInputElement>("API key");
  expect(key.type).toBe("password");
  fireEvent.change(key, { target: { value: "sk-ant-1" } });
  fireEvent.click(win.getByRole("button", { name: "Check key" }));
  const opus = await win.findByRole<HTMLInputElement>("checkbox", { name: /Claude Opus 5.6/ });
  win.getByText("Stored");
  expect(document.body.innerHTML).not.toContain("sk-ant-1");
  expect(win.getByRole<HTMLInputElement>("checkbox", { name: /Old model/ }).disabled).toBe(true);
  win.getByText("Can't use tools");
  await act(async () => void fireEvent.click(opus));
  await act(async () => void fireEvent.click(win.getByRole("checkbox", { name: /Haiku/ })));
  await waitFor(() => expect(callsTo(fetched, "/api/admin/ask/providers/anthropic").map((c) => c.body.models.map((m: { id: string }) => m.id))).toEqual([["opus"], ["opus", "haiku"]]));
});

test("a refused key says so and stores nothing", async () => {
  await show(NONE, { "POST /api/admin/ask/providers/anthropic/check": json({ error: "Anthropic refused this key.", code: "key_refused" }, 422) });
  fireEvent.click(await screen.findByRole("button", { name: "Add provider" }));
  fireEvent.change(await screen.findByLabelText("API key"), { target: { value: "bad" } });
  fireEvent.click(screen.getByRole("button", { name: "Check key" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Key not saved. Anthropic refused this key.");
});

test("removing the only provider asks once and says that it turns off", async () => {
  const fetched = await show({ ...ONE, enabled: true }, {
    "POST /api/admin/ask/providers/anthropic/check": json({ settings: { ...ONE, enabled: true }, models: [OPUS] }),
    "DELETE /api/admin/ask/providers/anthropic": json(NONE),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Edit Anthropic" }));
  fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
  screen.getByText(/turns off for everyone right away/);
  expect(callsTo(fetched, "/api/admin/ask/providers/anthropic")).toHaveLength(0);
  await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Remove key" })));
  await screen.findByLabelText("API key");
  await screen.findByText("None yet. Add one to turn this on.");
});
