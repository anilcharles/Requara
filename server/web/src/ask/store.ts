// Ask Requara (#791): one chat for each workspace, kept while the app is open. A reload clears them;
// only the chosen model and effort are remembered in this browser.
import { useSyncExternalStore } from "react";
import { ApiError, askStream, post, type AskApplied, type AskChange, type AskEvent, type SendResult } from "../api";

export type Read = { label: string; detail: string; method?: string };
export type ChangeState =
  | { is: "waiting" | "applying" | "cancelled" }
  | { is: "applied"; done: AskApplied }
  | { is: "outdated" }
  /** unsure: the server's answer never came, so the change may have been made. */
  | { is: "failed"; message: string; again: boolean; unsure?: boolean };
export type Proposed = { change: AskChange; state: ChangeState };
export type Answer = {
  role: "assistant";
  reads: Read[];
  text: string;
  changes: Proposed[];
  /** What it is doing now; undefined once it has ended. */
  status?: string;
  stopped?: boolean;
  cut?: boolean;
  error?: { code: string; message: string };
};
export type Item = { role: "user"; text: string } | Answer;
export type Chat = {
  items: Item[];
  /** Typed and not sent. */
  text: string;
  /** The open request that the person took out of the question. */
  without: string;
  /** An admin turned the chat off while it was open. */
  off?: boolean;
};

const EMPTY: Chat = { items: [], text: "", without: "" };
const chats = new Map<string, Chat>();
const running = new Map<string, AbortController>();
/** The History entry of the last response shown for a request. */
export const lastResponse = new Map<string, string>();

let open = false;
let opener: HTMLElement | null = null;
const listeners = new Set<() => void>();
const changed = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => (listeners.add(l), () => void listeners.delete(l));

export const useAskOpen = () => useSyncExternalStore(subscribe, () => open);
export const useChat = (ws: string) => useSyncExternalStore(subscribe, () => chats.get(ws) ?? EMPTY);

export function setChat(ws: string, p: Partial<Chat>) {
  chats.set(ws, { ...(chats.get(ws) ?? EMPTY), ...p });
  changed();
}

// Asks the panel to put the cursor in its text box.
export const FOCUS_ASK = "requara:ask-focus";

export function openAsk() {
  if (!open) opener = document.activeElement as HTMLElement | null;
  open = true;
  changed();
  window.dispatchEvent(new Event(FOCUS_ASK));
}

export function closeAsk() {
  open = false;
  changed();
  // Back to what opened it, or to the Ask button when that is gone.
  const to = opener?.isConnected && opener !== document.body ? opener : document.querySelector<HTMLElement>(".rq-ask-open");
  to?.focus();
}

export const toggleAsk = () => (open ? closeAsk() : openAsk());

/** The question for a response that went wrong; undefined when it didn't. */
export function whyQuestion(name: string, r: SendResult): string | undefined {
  const request = name || "this request";
  if (r.error || !r.status) return `Why did ${request} fail?`;
  if (r.status >= 400) return `Why does ${request} return ${r.status}?`;
  if (r.tests?.some((t) => !t.pass)) return `Why do the tests of ${request} fail?`;
}

let current = "";
/** The workspace on screen. An answer in another one is stopped. */
export function showWorkspace(ws: string) {
  if (ws === current) return;
  if (current) stop(current);
  current = ws;
}

/** Opens the panel with the question filled in; the person sends it. */
export function askWhy(name: string, r: SendResult) {
  const text = whyQuestion(name, r);
  if (text && current) setChat(current, { text, without: "" });
  openAsk();
}

export function newChat(ws: string) {
  stop(ws);
  chats.delete(ws);
  changed();
}

export const stop = (ws: string) => running.get(ws)?.abort();

function setAnswer(ws: string, at: Answer, p: Partial<Answer>): Answer {
  const next = { ...at, ...p };
  const items = chats.get(ws)?.items ?? [];
  setChat(ws, { items: items.map((i) => (i === at ? next : i)) });
  return next;
}

const STATUS = { waiting: "waiting", applying: "waiting", applied: "applied", cancelled: "cancelled", outdated: "failed", failed: "failed" };

/** What the server gets of the chat: the questions, the answers and what became of the changes. */
const sent = (items: Item[]) =>
  items
    .map((i) => (i.role === "user" ? i : { role: i.role, text: i.text, changes: i.changes.map((c) => ({ title: c.change.title, status: STATUS[c.state.is] })) }))
    .filter((i) => i.text || ("changes" in i && i.changes.length));

export type Asked = { model: string; effort: string; context: { requestId?: string; historyId?: string; environmentId?: string } };

export async function ask(ws: string, text: string, how: Asked) {
  if (running.has(ws)) return;
  const ctl = new AbortController();
  running.set(ws, ctl);
  const items: Item[] = [...(chats.get(ws)?.items ?? []), { role: "user", text }];
  let answer: Answer = { role: "assistant", reads: [], text: "", changes: [], status: "Thinking" };
  setChat(ws, { items: [...items, answer] });
  const update = (p: Partial<Answer>) => (answer = setAnswer(ws, answer, p));
  let ended = false;
  const onEvent = (e: AskEvent) => {
    if (ctl.signal.aborted) return;
    if (e.type === "text") update({ text: answer.text + e.text });
    else if (e.type === "status") update({ status: e.text });
    else if (e.type === "read") update({ reads: [...answer.reads, e] });
    else if (e.type === "change") update({ changes: [...answer.changes, { change: e.change, state: { is: "waiting" } }] });
    else if (e.type === "done") ended = !!update({ status: undefined, cut: e.limit });
    else if (e.type === "error") ended = !!update({ status: undefined, error: { code: e.code, message: e.message } });
  };
  try {
    await askStream({ ...how, messages: sent(items) }, onEvent, ctl.signal);
    if (!ended) update({ status: undefined, error: { code: "cut_off", message: "The answer was cut off. Check your connection." } });
  } catch (e) {
    if (ctl.signal.aborted) update({ status: undefined, stopped: true });
    else if (e instanceof ApiError) update({ status: undefined, error: { code: e.code || String(e.status), message: e.message } });
    else update({ status: undefined, error: { code: "network", message: "The server can't be reached. Check your connection." } });
  } finally {
    running.delete(ws);
    changed();
  }
}

/** Asks the last question again, in place of the answer that failed. */
export function askAgain(ws: string, how: Asked) {
  const items = [...(chats.get(ws)?.items ?? [])];
  while (items.length && items[items.length - 1].role !== "user") items.pop();
  const q = items.pop();
  if (!q) return;
  setChat(ws, { items });
  void ask(ws, q.text, how);
}

function setChange(ws: string, stamp: AskChange, state: ChangeState) {
  const items = (chats.get(ws)?.items ?? []).map((i) => (i.role === "assistant" && i.changes.some((c) => c.change === stamp) ? { ...i, changes: i.changes.map((c) => (c.change === stamp ? { ...c, state } : c)) } : i));
  setChat(ws, { items });
}

export const cancelChange = (ws: string, change: AskChange) => setChange(ws, change, { is: "cancelled" });

/** Applies one change; true when it was made. */
export async function applyChange(ws: string, change: AskChange): Promise<boolean> {
  setChange(ws, change, { is: "applying" });
  try {
    const done = await post<AskApplied>("/api/ask/apply", { tool: change.tool, args: change.args, stamp: change.stamp });
    setChange(ws, change, { is: "applied", done });
    return true;
  } catch (e) {
    if (!(e instanceof ApiError)) setChange(ws, change, { is: "failed", again: false, unsure: true, message: "The connection was lost, so it may have been applied. Check before you ask for it again." });
    else if (e.status === 409) setChange(ws, change, { is: "outdated" });
    else setChange(ws, change, { is: "failed", again: e.status !== 403, message: e.message });
    return false;
  }
}

// ----- model and effort -----

const key = (ws: string) => `requara.ask.${ws}`;
export type Choice = { model?: string; effort?: string };

export function loadChoice(ws: string): Choice {
  try {
    return JSON.parse(localStorage.getItem(key(ws)) ?? "{}") as Choice;
  } catch {
    return {};
  }
}

export function saveChoice(ws: string, c: Choice) {
  try {
    localStorage.setItem(key(ws), JSON.stringify(c));
  } catch {
    /* storage unavailable */
  }
}

/** Clears everything (tests). */
export function resetAsk() {
  chats.clear();
  running.clear();
  lastResponse.clear();
  open = false;
  current = "";
  changed();
}
