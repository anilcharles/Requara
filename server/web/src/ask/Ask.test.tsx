import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Link } from "react-router-dom";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { AskEvent } from "../api";
import { drafts } from "../pages/requests/drafts";
import Header from "../shell/Header";
import { ownerMe, renderShell, twoWorkspaces } from "../shell/testing";
import { callsTo, json, requestDoc, signedOutMe, stubFetch } from "../test/helpers";
import AskPanel, { effortFor } from "./AskPanel";
import { lastResponse, resetAsk, whyQuestion } from "./store";

const MODELS = [
  { id: "anthropic/opus", name: "Claude Opus 5.6", efforts: ["low", "medium", "high"] },
  { id: "other/llama", name: "Llama 3.3 70B", efforts: [] },
];
const info = (over = {}) => json({ enabled: true, defaultModel: "anthropic/opus", models: MODELS, ...over });
const CHANGE = { tool: "update_request", args: { id: "r1" }, stamp: "s1", title: "Set a Bearer token on List users", method: "GET", target: "List users, in Users API", rows: [{ label: "Auth", old: "Inherit from collection", new: "Bearer token {{api_token}}" }], note: "Nothing has changed yet.", danger: false };

/** An answer as the server streams it, split in the middle of an event as a network does. */
const stream = (...events: AskEvent[]) => {
  const bytes = new TextEncoder().encode(": ping\n\n" + events.map((e) => `data: ${JSON.stringify(e)}\n\n`).join(""));
  return new Response(new ReadableStream({ start: (c) => (c.enqueue(bytes.slice(0, 25)), c.enqueue(bytes.slice(25)), c.close()) }), { headers: { "Content-Type": "text/event-stream" } });
};
const DONE: AskEvent = { type: "done", limit: false };

let wide = true;
const base = () => ({
  "GET /api/me": ownerMe(),
  "GET /api/workspaces": twoWorkspaces(),
  "GET /api/environments": json({ items: [], activeId: "env1" }),
  "GET /api/collections": json([]),
  "GET /api/requests/r1": json(requestDoc()),
  "GET /api/ask": info(),
});

async function show(routes: Parameters<typeof stubFetch>[0] = {}, at = "/requests/r1") {
  const fetched = stubFetch({ ...base(), ...routes });
  await renderShell(
    <>
      <Header setSlot={() => {}} />
      <Link to="/requests/r1">Elsewhere</Link>
      <AskPanel />
    </>,
    at,
  );
  return fetched;
}
const openPanel = async () => fireEvent.click(await screen.findByRole("button", { name: "Ask", expanded: false }));
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Ask about this workspace" });
const type = async (text: string) => {
  fireEvent.change(box(), { target: { value: text } });
  await act(async () => void fireEvent.keyDown(box(), { key: "Enter" }));
};

beforeEach(() => {
  wide = true;
  window.matchMedia = ((q: string) => ({ matches: wide, media: q, addEventListener: () => {}, removeEventListener: () => {} })) as unknown as typeof window.matchMedia;
});
afterEach(() => {
  cleanup();
  resetAsk();
  drafts.clear();
  localStorage.clear();
  vi.unstubAllGlobals();
});

test("there is no chat when it is off, on an older server, or signed out", async () => {
  const cases: Record<string, Response>[] = [{ "GET /api/ask": json({ enabled: false }) }, { "GET /api/ask": json({ error: "Not found" }, 404) }, { "GET /api/me": signedOutMe() }];
  for (const routes of cases) {
    const fetched = await show(routes);
    if (!("GET /api/me" in routes)) await waitFor(() => expect(callsTo(fetched, "/api/ask")).toHaveLength(1));
    await act(async () => {});
    expect(screen.queryByRole("button", { name: "Ask" })).toBeNull();
    fireEvent.keyDown(window, { key: "j", metaKey: true });
    expect(screen.queryByRole("complementary")).toBeNull();
    cleanup();
  }
});

test("a question goes with the open request, the model and the effort, and the answer shows what was read", async () => {
  lastResponse.set("r1", "h1");
  const fetched = await show({ "POST /api/ask": () => stream({ type: "status", text: "Reading" }, { type: "read", label: "List users", detail: "request", method: "GET" }, { type: "text", text: "It got **no token**. See " }, { type: "text", text: "`Auth`." }, DONE) });
  await openPanel();
  await screen.findByText("List users and its last response");
  await type("Why 401?");
  const text = await screen.findByText(/It got/);
  expect(text.textContent).toBe("It got no token. See Auth.");
  expect(text.querySelector("code")?.textContent).toBe("Auth");
  const [call] = callsTo(fetched, "/api/ask").filter((c) => c.body);
  expect(call.body).toEqual({ model: "anthropic/opus", effort: "medium", context: { requestId: "r1", historyId: "h1", environmentId: "env1" }, messages: [{ role: "user", text: "Why 401?" }] });
  expect(call.headers.get("X-Workspace")).toBe("ws1");
  expect(call.headers.get("X-Requested-With")).toBe("requara");
  expect(screen.queryByText("request")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Read 1 item" }));
  screen.getByText("request");
  expect(box().value).toBe("");
});

test("nothing is written before Apply, and one click writes one change", async () => {
  const fetched = await show({
    "POST /api/ask": () => stream({ type: "change", change: CHANGE }, { type: "change", change: { ...CHANGE, stamp: "s2", title: "Rename List users" } }, DONE),
    "POST /api/ask/apply": json({ summary: "List users was saved.", requestId: "r1" }),
  });
  await openPanel();
  await type("Fix it");
  const card = within(await screen.findByRole("group", { name: "Change: Set a Bearer token on List users" }));
  expect(callsTo(fetched, "/api/ask/apply")).toHaveLength(0);
  // Enter can't apply by accident: the focus stays in the text box.
  expect(document.activeElement).toBe(box());
  fireEvent.click(card.getByRole("button", { name: "Apply" }));
  await card.findByText("Applied.");
  expect(callsTo(fetched, "/api/ask/apply").map((c) => c.body)).toEqual([{ tool: "update_request", args: { id: "r1" }, stamp: "s1" }]);
  expect(card.queryByRole("button", { name: "Apply" })).toBeNull();
  const other = within(screen.getByRole("group", { name: "Change: Rename List users" }));
  fireEvent.click(other.getByRole("button", { name: "Cancel" }));
  other.getByText("Cancelled. Nothing changed.");
  expect(callsTo(fetched, "/api/ask/apply")).toHaveLength(1);
  // The provider isn't asked again by a click, and hears of it with the next question.
  expect(callsTo(fetched, "/api/ask").filter((c) => c.body)).toHaveLength(1);
  await type("Thanks");
  const asked = callsTo(fetched, "/api/ask").filter((c) => c.body);
  expect(asked[1].body.messages[1].changes).toEqual([{ title: CHANGE.title, status: "applied" }, { title: "Rename List users", status: "cancelled" }]);
});

test("a change that wasn't applied says why", async () => {
  let answer = json({ error: "stale" }, 409);
  await show({ "POST /api/ask": () => stream({ type: "change", change: CHANGE }, DONE), "POST /api/ask/apply": () => answer.clone() });
  await openPanel();
  await type("Fix it");
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  await screen.findByText(/It was changed after this preview/);
  answer = json({ error: "You can view this workspace but not change it" }, 403);
  await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Make a new preview" })));
  fireEvent.click(await screen.findByRole("button", { name: "Apply" }));
  await screen.findByText(/You can view this workspace/);
  expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
});

test("Stop ends the answer and keeps what had arrived", async () => {
  let ended = false;
  await show({
    "POST /api/ask": (_, init) =>
      new Response(
        new ReadableStream({
          start(c) {
            c.enqueue(new TextEncoder().encode(`data: ${JSON.stringify({ type: "text", text: "Half an" })}\n\n`));
            init.signal!.addEventListener("abort", () => ((ended = true), c.error(new DOMException("aborted", "AbortError"))));
          },
        }),
      ),
  });
  await openPanel();
  await type("Why?");
  await screen.findByText("Half an");
  await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Stop" })));
  await screen.findByText("You stopped this answer.");
  expect(ended).toBe(true);
  screen.getByText("Half an");
});

test("a failure can be tried again without typing the question twice, a refused key can't", async () => {
  let n = 0;
  const answers = [stream({ type: "error", code: "unreachable", message: "The provider did not answer." }), stream({ type: "error", code: "key_refused", message: "An admin can replace the key." })];
  const fetched = await show({ "POST /api/ask": () => answers[n++] });
  await openPanel();
  await type("Why?");
  await act(async () => void fireEvent.click(await screen.findByRole("button", { name: "Try again" })));
  await screen.findByText("An admin can replace the key.");
  expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  expect(callsTo(fetched, "/api/ask").filter((c) => c.body).map((c) => c.body.messages)).toEqual([[{ role: "user", text: "Why?" }], [{ role: "user", text: "Why?" }]]);
});

test("a chat that is turned off while open stays readable and locks", async () => {
  let on = true;
  await show({ "GET /api/ask": () => (on ? info() : json({ enabled: false })), "POST /api/ask": () => (on ? stream({ type: "text", text: "First answer" }, DONE) : json({ error: "Ask Requara is off" }, 403)) });
  await openPanel();
  await type("One");
  await screen.findByText("First answer");
  on = false;
  await type("Two");
  await screen.findByText(/An admin turned Ask Requara off/);
  screen.getByText("First answer");
  expect(box().disabled).toBe(true);
  expect(screen.queryByRole("button", { name: "Ask" , expanded: true })).toBeNull();
});

test("the panel lists models without their provider, and hides the effort of a model that has none", async () => {
  await show();
  await openPanel();
  await waitFor(() => screen.getByRole("button", { name: "Model: Claude Opus 5.6. Change" }));
  screen.getByRole("button", { name: "Effort: Medium effort. Change" });
  fireEvent.keyDown(screen.getByRole("button", { name: /^Model/ }), { key: "Enter" });
  fireEvent.click(await screen.findByRole("menuitemradio", { name: "Llama 3.3 70B" }));
  await screen.findByRole("button", { name: "Model: Llama 3.3 70B. Change" });
  expect(screen.queryByRole("button", { name: /^Effort/ })).toBeNull();
  expect(JSON.parse(localStorage.getItem("requara.ask.ws1")!)).toEqual({ model: "other/llama" });
});

test("⌘J opens and closes it, and in a narrow window it is a dialog", async () => {
  wide = false;
  await show();
  await screen.findByRole("button", { name: "Ask" });
  fireEvent.keyDown(window, { key: "j", ctrlKey: true });
  await screen.findByRole("dialog", { name: "Ask Requara" });
  await waitFor(() => expect(document.activeElement).toBe(box()));
  fireEvent.keyDown(window, { key: "j", ctrlKey: true });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("⌘J does nothing behind another dialog", async () => {
  await show();
  await screen.findByRole("button", { name: "Ask" });
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  await screen.findByRole("dialog");
  fireEvent.keyDown(window, { key: "j", ctrlKey: true });
  await act(async () => {});
  expect(screen.queryByRole("complementary", { name: "Ask Requara" })).toBeNull();
  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.keyDown(window, { key: "j", ctrlKey: true });
  await screen.findByRole("complementary", { name: "Ask Requara" });
});

test("Ask why asks about what went wrong, and only then", () => {
  const r = { status: 200, statusText: "", durationMs: 1, sizeBytes: 0, requestHeaders: [], headers: [], body: "", truncated: false, timeline: [], tests: null, logs: null, url: "", method: "GET" };
  expect(whyQuestion("List users", r)).toBeUndefined();
  expect(whyQuestion("List users", { ...r, status: 401 })).toBe("Why does List users return 401?");
  expect(whyQuestion("List users", { ...r, status: 0, error: "no such host" })).toBe("Why did List users fail?");
  expect(whyQuestion("List users", { ...r, tests: [{ name: "a", pass: false, ms: 1 }] })).toBe("Why do the tests of List users fail?");
});

test("the effort is the one chosen, else Medium, else the lowest there is", () => {
  const m = MODELS[0];
  expect([effortFor(m, "high"), effortFor(m, "max"), effortFor({ ...m, efforts: ["low"] }), effortFor(MODELS[1], "high")]).toEqual(["high", "medium", "low", ""]);
});
