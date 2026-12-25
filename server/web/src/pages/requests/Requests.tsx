import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Breadcrumb, Button, Input, Layout, Space, Spin, Switch, theme, Typography } from "../../ui/kit";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Navigate, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { drafts, keepOpenTabs, openTabs, shownMethod, storeDraft, useDraftVersion } from "./drafts";
import VersionsDrawer from "../../versions/VersionsDrawer";
import type { RestoredVersion } from "../../versions/api";
import { api, ApiError, get, personalActive, post, put, type Field, type OperationDetail, type RequestDoc, type SendResult } from "../../api";
import { mono } from "../../components/bits";
import CodeEditor from "../../components/CodeEditor";
import { COPY_FAILED, copyText } from "../../components/copy";
import KeyValueTable from "../../components/KeyValueTable";
import AuthEditor from "../../components/AuthEditor";
import CodeSnippetModal, { snippet } from "../../components/CodeSnippet";
import { BinaryEditor, FormDataEditor } from "../../components/FormDataEditor";
import { useExamples } from "./Examples";
import WebSocketPanel from "./WebSocket";
import { methodColor } from "../../lib";
import { engineStarted, onEngineStarted } from "../../personal/core";
import { useDeleteRequest, useNewRequest } from "../../shell/CollectionActions";
import { useCollections } from "../../shell/Layouts";
import { useEnvironments, useMe, usePrefs } from "../../shell/session";
import { Button as UIButton, IconButton, Menu, Tabs, TextInput } from "../../ui";
import { shortcut } from "../../ui/shortcut";
import { Check, ChevronDown, Code2, History, Loader2, MoreHorizontal, Plus, Send, X } from "lucide-react";
import { createPortal } from "react-dom";
import { useTopbarSlot } from "../../shell/topbar";
import { logSend } from "../../shell/consoleStore";
import { askWhy, lastResponse } from "../../ask/store";
import { useAsk } from "../../ask/useAsk";
import ResponsePane, { useShownAfter } from "./ResponsePane";

const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
/** A request timeout in ms that the server can't use: out of 100 to 300000 (#547). Empty (null) is the default, not invalid. */
const timeoutInvalid = (v: number | null) => v !== null && (!Number.isInteger(v) || v < 100 || v > 300000);

function useOpenTabs(current?: string) {
  const [tabs, setTabs] = useState(openTabs);
  useEffect(() => {
    if (current) setTabs((t) => (t.includes(current) ? t : [...t, current].slice(-8)));
  }, [current]);
  useEffect(() => keepOpenTabs(tabs), [tabs]);
  return [tabs, setTabs] as const;
}

// Builds a JSON Schema from the operation's body fields so Monaco can validate.
function schemaFromFields(fields: Field[]): object {
  const root: { type: string; properties: Record<string, object>; required: string[]; additionalProperties: boolean } = { type: "object", properties: {}, required: [], additionalProperties: false };
  const stack: (typeof root)[] = [root];
  for (const f of fields) {
    stack.length = f.depth + 1;
    const parent = stack[f.depth];
    if (!parent) continue;
    const s: Record<string, unknown> = { description: f.description };
    // Values may be {{variables}}, so allow strings everywhere.
    s.type = f.type === "object" ? "object" : f.type === "array" ? "array" : [f.type, "string"];
    if (f.enum?.length) s.anyOf = [{ enum: f.enum }, { pattern: "\\{\\{.+\\}\\}" }];
    if (f.type === "object") Object.assign(s, { properties: {}, required: [], additionalProperties: false });
    parent.properties[f.name] = s;
    if (f.required) parent.required.push(f.name);
    if (f.type === "object") stack.push(s as typeof root);
  }
  return root;
}

/** The title's width in px, measured with the title's font, so the chip sits close after it. */
let measureCtx: CanvasRenderingContext2D | null = null;
function titleWidth(text: string): number {
  measureCtx ??= document.createElement("canvas").getContext("2d");
  if (!measureCtx) return text.length * 14;
  // The title-page token: 600 20 px, tracking -0.4 px (tokens.css).
  measureCtx.font = `600 20px ${getComputedStyle(document.body).fontFamily}`;
  return Math.ceil(measureCtx.measureText(text).width - 0.4 * text.length + 4);
}

/** The breadcrumb: the API or collection, then the folder; "Scratch" when neither exists. */
function crumbs(where: { api?: string | null; folder?: string | null } | undefined): string[] {
  const parts = [where?.api, where?.folder].filter((x): x is string => !!x);
  return [...new Set(parts.length ? parts : ["Scratch"])];
}

// The URL's colouring, as in the reference: {{variables}} in the variable colour; in the query,
// each "?key=" and "&key=" is faint and only the values are normal.
function urlSegments(parts: string[]): { t: string; v?: boolean; faint?: boolean }[] {
  const out: { t: string; v?: boolean; faint?: boolean }[] = [];
  let inQuery = false;
  let inKey = false;
  const push = (t: string, faint: boolean) => {
    const last = out[out.length - 1];
    if (last && !last.v && !!last.faint === faint) last.t += t;
    else out.push({ t, faint });
  };
  for (const p of parts) {
    if (p.startsWith("{{")) {
      out.push({ t: p, v: true });
      continue;
    }
    for (const ch of p) {
      if (ch === "?" && !inQuery) {
        inQuery = inKey = true;
        push(ch, true);
      } else if (inQuery && ch === "&") {
        inKey = true;
        push(ch, true);
      } else if (inQuery && inKey && ch === "=") {
        inKey = false;
        push(ch, true);
      } else push(ch, inKey);
    }
  }
  return out;
}

/** The address field: {{variables}} are drawn in the variable colour behind a transparent input. */
function UrlInput({ value, onChange, onEnter }: { value: string; onChange: (v: string) => void; onEnter: () => void }) {
  const mirror = useRef<HTMLDivElement>(null);
  const parts = value.split(/(\{\{[^}]*\}\})/);
  return (
    <div style={{ position: "relative", flex: 1, minWidth: 0, height: "100%", display: "flex" }}>
      <div ref={mirror} aria-hidden className="rq-mono rq-url-mirror">
        {urlSegments(parts).map((g, i) => (
          <span key={i} style={g.v ? { color: "var(--rq-syn-var)" } : g.faint ? { color: "var(--rq-text-muted)" } : undefined}>
            {g.t}
          </span>
        ))}
      </div>
      <TextInput
        mono
        className="rq-url-input"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onScroll={(e) => {
          if (mirror.current) mirror.current.scrollLeft = e.currentTarget.scrollLeft;
        }}
        // ⌘↵ is the page's own shortcut: sent from here too, the request would go out twice.
        onKeyDown={(e) => e.key === "Enter" && !e.metaKey && !e.ctrlKey && onEnter()}
        placeholder="https://api.example.com/path"
        aria-label="Request URL"
      />
    </div>
  );
}

export default function Requests() {
  const { id } = useParams();
  const [params] = useSearchParams();
  const cols = useCollections();
  if (!id) {
    // ?api=<id> is an API without requests, opened from the APIs list.
    const api = cols.data?.find((c) => c.kind === "api" && c.id === params.get("api"));
    const first = (api ? [api] : (cols.data ?? [])).flatMap((c) => c.folders).flatMap((f) => f.requests)[0];
    if (cols.isLoading) return <Spin style={{ margin: 40 }} />;
    // A list that didn't load isn't an empty workspace.
    if (cols.error && !cols.data) {
      return (
        <div style={{ padding: "21px 28px", width: "100%", boxSizing: "border-box" }}>
          <Alert type="error" showIcon message="Couldn't load your collections" description={cols.error.message} action={<Button size="small" loading={cols.isFetching} onClick={() => cols.refetch()}>Try again</Button>} />
        </div>
      );
    }
    return first ? <Navigate to={`/requests/${first.id}`} replace /> : api ? <EmptyApi id={api.id} name={api.name} /> : <EmptyRequests />;
  }
  return <Workspace id={id} />;
}

function Workspace({ id }: { id: string }) {
  const { modal } = App.useApp();
  const nav = useNavigate();
  useDraftVersion(); // re-render when a tab gains or loses unsaved changes, or its method changes
  const cols = useCollections();
  const [tabs, setTabs] = useOpenTabs(id);
  const byId = useMemo(() => {
    const m = new Map<string, { name: string; method: string; api: string; folder: string }>();
    cols.data?.forEach((c) => c.folders.forEach((f) => f.requests.forEach((r) => m.set(r.id, { name: r.name, method: r.method, api: c.name, folder: f.name }))));
    return m;
  }, [cols.data]);
  const visible = tabs.filter((t) => byId.has(t) || t === id);

  const doClose = (t: string) => {
    storeDraft(t, null);
    const rest = visible.filter((x) => x !== t);
    setTabs((all) => all.filter((x) => x !== t)); // the tabs of other workspaces stay in the list
    if (t === id) nav(rest.length ? `/requests/${rest[rest.length - 1]}` : "/requests");
    // The close button is gone, and focus with it: move to the open request's tab.
    setTimeout(() => {
      if (!document.activeElement || document.activeElement === document.body) document.querySelector<HTMLElement>('.rq-tabwrap [role="tab"][aria-selected="true"]')?.focus();
    }, 50);
  };
  const close = (t: string) => {
    if (!drafts.has(t)) return doClose(t);
    modal.confirm({
      title: "Discard unsaved changes?",
      content: `"${byId.get(t)?.name ?? "This request"}" has changes you haven't saved.`,
      okText: "Discard",
      okButtonProps: { danger: true },
      // After the dialog is gone: while it is open it holds the focus.
      onOk: () => void setTimeout(() => doClose(t)),
    });
  };

  const slot = useTopbarSlot();
  return (
    <Layout.Content style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
      {slot && createPortal(
      <div data-testid="open-requests" style={{ display: "flex", alignItems: "center", gap: 4, height: "100%", padding: 0, minWidth: 0, overflowX: "auto" }}>
        {/* A tab list may hold only tabs, so it owns them by id; the close and New request buttons stay outside it. */}
        <div role="tablist" aria-label="Open requests" aria-owns={visible.map((t) => `open-tab-${t}`).join(" ")} style={{ position: "absolute" }} />
        {visible.map((t) => {
          const r = byId.get(t);
          const active = t === id;
          const name = r?.name ?? "Request";
          const method = shownMethod(t, r?.method ?? "GET");
          const dirtyTab = drafts.has(t);
          const go = (j: number) => {
            nav(`/requests/${visible[j]}`);
            requestAnimationFrame(() => (document.querySelector(`[data-tab-id="${visible[j]}"]`) as HTMLElement | null)?.focus());
          };
          return (
            <div key={t} className={`rq-tabwrap${active ? " rq-tabwrap--on" : ""}${dirtyTab ? " rq-tabwrap--dirty" : ""}`}>
              <button
                type="button"
                role="tab"
                id={`open-tab-${t}`}
                data-tab-id={t}
                aria-selected={active}
                aria-label={dirtyTab ? `${name}, unsaved changes` : undefined}
                tabIndex={active ? 0 : -1}
                className="rq-tab"
                onClick={() => nav(`/requests/${t}`)}
                onKeyDown={(e) => {
                  const i = visible.indexOf(t);
                  if (e.key === "ArrowRight") { e.preventDefault(); go((i + 1) % visible.length); }
                  else if (e.key === "ArrowLeft") { e.preventDefault(); go((i - 1 + visible.length) % visible.length); }
                  else if (e.key === "Home") { e.preventDefault(); go(0); }
                  else if (e.key === "End") { e.preventDefault(); go(visible.length - 1); }
                }}
                style={{ maxWidth: 240, overflow: "hidden" }}
              >
                <span className="rq-mlabel" style={{ color: methodColor[method] }}>{method === "DELETE" ? "DEL" : method}</span>
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{name}</span>
              </button>
              {/* The close target sits beside the pill, not inside it. */}
              <button
                type="button"
                className="rq-clear rq-tabclose"
                aria-label={`Close ${name}`}
                title={dirtyTab ? "Unsaved changes" : undefined}
                onClick={(e) => { e.stopPropagation(); close(t); }}
                style={{ width: 24, height: 24, margin: 0 }}
              >
                {dirtyTab && <span className="rq-dot rq-tabclose-dot" aria-hidden style={{ width: 8, height: 8, background: "var(--rq-unsaved)" }} />}
                <X size={12} className="rq-tabclose-x" aria-hidden />
              </button>
            </div>
          );
        })}
        <NewRequestButton />
      </div>,
      slot)}
      <Editor key={id} id={id} where={byId.get(id)} />
    </Layout.Content>
  );
}

function EmptyApi({ id, name }: { id: string; name: string }) {
  const me = useMe();
  const add = useNewRequest();
  const canEdit = me.data?.canEdit !== false;
  return (
    <div style={{ margin: "80px auto", padding: "0 16px", textAlign: "center" }}>
      <Typography.Title level={4}>{name} has no requests yet</Typography.Title>
      <Typography.Paragraph type="secondary">{canEdit ? "Add its first one here." : "Someone who can edit this workspace can add them."}</Typography.Paragraph>
      {canEdit && (
        <Button type="primary" loading={add.isPending} onClick={() => add.mutate({ apiId: id })}>
          Add request
        </Button>
      )}
    </div>
  );
}

function EmptyRequests() {
  const canEdit = useMe().data?.canEdit !== false;
  const nav = useNavigate();
  const qc = useQueryClient();
  const create = useMutation({
    mutationFn: () => post<RequestDoc>("/api/requests", { name: "Untitled request", method: "GET", url: "", folder: "Scratch" }),
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      nav(`/requests/${r.id}`);
    },
  });
  return (
    <div style={{ margin: "80px auto", padding: "0 16px", textAlign: "center" }}>
      <Typography.Title level={4}>No requests yet</Typography.Title>
      <Typography.Paragraph type="secondary">{canEdit ? "Send a request to any URL, or create or import an API to get one for every endpoint." : "Someone who can edit this workspace can add them."}</Typography.Paragraph>
      <Space>
        {canEdit && (
          <Button type="primary" loading={create.isPending} onClick={() => create.mutate()}>
            New request
          </Button>
        )}
        <Button onClick={() => nav("/apis")}>Go to APIs</Button>
      </Space>
    </div>
  );
}

function NewRequestButton() {
  const canEdit = useMe().data?.canEdit !== false;
  const nav = useNavigate();
  const qc = useQueryClient();
  const create = useMutation({
    mutationFn: () => post<RequestDoc>("/api/requests", { name: "Untitled request", method: "GET", url: "{{base_url}}/", folder: "Scratch" }),
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      nav(`/requests/${r.id}`);
    },
  });
  if (!canEdit) return null;
  return <IconButton label="New request" icon={<Plus />} loading={create.isPending} onClick={() => create.mutate()} />;
}

/** Whether two copies of a request hold the same; when they were saved doesn't count. */
const sameRequest = (a: RequestDoc, b: RequestDoc) => JSON.stringify({ ...a, updatedAt: "" }) === JSON.stringify({ ...b, updatedAt: "" });

/** True when `el` has focus the browser shows a ring for (keyboard, not a mouse click). */
function focusVisible(el: Element): boolean {
  try {
    return el.matches(":focus-visible");
  } catch {
    return false;
  }
}

function Editor({ id, where }: { id: string; where?: { api: string; folder: string } }) {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const nav = useNavigate();
  const qc = useQueryClient();
  const me = useMe();
  const { prefs } = usePrefs();
  const envs = useEnvironments();
  const ask = useAsk();
  const saved = useQuery({ queryKey: ["request", id], queryFn: () => get<RequestDoc>(`/api/requests/${id}`) });
  const [draft, setDraft] = useState<RequestDoc | null>(() => drafts.get(id) ?? null);
  const [tab, setTab] = useState("params");
  const [scriptTab, setScriptTab] = useState<"pre" | "post">("post");
  const [result, setResult] = useState<SendResult | null>(null);
  // Editor and response side by side; split is the editor's share of the width.
  const [split, setSplit] = useState(() => Number(localStorage.getItem("requara.hsplit") ?? 0.5));
  const examples = useExamples(id);
  const deleteRequest = useDeleteRequest();
  const [showCode, setShowCode] = useState(false);
  const [showVersions, setShowVersions] = useState(false);
  const splitRef = useRef(split);
  const abort = useRef<AbortController | null>(null);

  // The saved request as this editor last took it in.
  const taken = useRef<RequestDoc | undefined>(undefined);
  useEffect(() => {
    if (!saved.data) return;
    const before = taken.current;
    taken.current = saved.data;
    // A change made elsewhere, such as one applied in Ask Requara, shows here unless there are unsaved edits.
    if (!draft || (before && before !== saved.data && sameRequest(draft, before))) setDraft(saved.data);
  }, [saved.data, draft]);

  const op = useQuery({
    queryKey: ["operation", draft?.apiId, draft?.operationKey],
    queryFn: () => get<OperationDetail>(`/api/apis/${draft!.apiId}/operation?key=${encodeURIComponent(draft!.operationKey)}`),
    enabled: !!draft?.apiId && !!draft?.operationKey,
    retry: false,
  });
  const schema = useMemo(() => (op.data?.fields?.length ? schemaFromFields(op.data.fields) : null), [op.data]);

  // Default sub-tab per request: Body when it has a body, Params otherwise.
  const tabFor = useRef<string | null>(null);
  useEffect(() => {
    if (draft && tabFor.current !== id) {
      tabFor.current = id;
      setTab(draft.bodyMode !== "none" ? "body" : "params");
    }
  }, [id, draft]);
  const dirty = !!draft && !!saved.data && !sameRequest(draft, saved.data);
  const set = (p: Partial<RequestDoc>) => setDraft((d) => (d ? { ...d, ...p } : d));
  useEffect(() => storeDraft(id, dirty ? draft : null), [id, dirty, draft]);

  const save = useMutation({
    mutationFn: (doc: RequestDoc) => put<RequestDoc>(`/api/requests/${id}`, doc),
    onSuccess: (r, sent) => {
      taken.current = r;
      qc.setQueryData(["request", id], r);
      // What was typed while the save ran stays, as unsaved changes.
      setDraft((d) => (d && d !== sent ? { ...d, updatedAt: r.updatedAt } : r));
      if (drafts.get(id) === sent) storeDraft(id, null); // saved after its tab was left
      qc.invalidateQueries({ queryKey: ["collections"] });
      qc.invalidateQueries({ queryKey: ["versions", id] });
      message.success("Saved");
    },
    onError: (e: Error) => message.error(e.message),
  });

  const [sending, setSending] = useState(false);
  // The personal workspace's engine loads on first use; a send that waits for it says so (#491).
  const engineUp = useSyncExternalStore(onEngineStarted, engineStarted);
  // How long the last send ran before Cancel stopped it; null once another send starts (#473).
  const [cancelledMs, setCancelledMs] = useState<number | null>(null);
  // The request timeout (#547): 100 to 300000 ms, or empty for the default. The draft keeps only valid
  // values; a typed value that is out of range waits in timeoutRaw and is checked on blur and on Send.
  const [timeoutRaw, setTimeoutRaw] = useState<number | null | undefined>(undefined);
  // What the field shows. A number input drops letters the browser rejects, so the field is text (#712): anything that is not a number is NaN and invalid.
  const [timeoutText, setTimeoutText] = useState<string | undefined>(undefined);
  // The draft's timeout changing from outside the field (a reload, another edit) drops the typed text and raw value.
  const draftTimeout = draft?.settings?.timeoutMs;
  useEffect(() => {
    setTimeoutText(undefined);
    setTimeoutRaw(undefined);
  }, [draftTimeout]);
  const [timeoutErr, setTimeoutErr] = useState(false);
  const timeoutCurrent = timeoutRaw === undefined ? (draft?.settings?.timeoutMs || null) : timeoutRaw;
  // An out-of-range timeout blocks Send and Save: the Settings tab opens with the error (#547).
  const timeoutBlocks = useCallback(() => {
    if (!timeoutInvalid(timeoutCurrent)) return false;
    setTab("settings");
    setTimeoutErr(true);
    return true;
  }, [timeoutCurrent]);
  const saveNow = useCallback(() => {
    if (draft && !timeoutBlocks()) save.mutate(draft);
  }, [timeoutBlocks, save, draft]);
  const send = useCallback(async () => {
    if (!draft || draft.kind === "websocket" || sending) return;
    if (timeoutBlocks()) return;
    setSending(true);
    setCancelledMs(null);
    const started = Date.now();
    const ctl = new AbortController();
    abort.current = ctl;
    // The time stops at the moment of Cancel, not when the send has finished unwinding.
    ctl.signal.addEventListener("abort", () => setCancelledMs(Date.now() - started), { once: true });
    const envId = envs.data?.activeId;
    const entry = { name: draft.name, method: draft.method, url: draft.url, env: envs.data?.items.find((e) => e.id === envId)?.name ?? "" };
    try {
      let data: { result: SendResult; environment: string; historyId?: string };
      try {
        data = await api(`/api/requests/${id}/send`, { method: "POST", json: { draft, environmentId: envId }, signal: ctl.signal });
      } catch (err) {
        if ((err as Error).name !== "AbortError") logSend({ ...entry, error: (err as Error).message });
        throw err;
      }
      // A response that arrives after Cancel is not shown.
      if (ctl.signal.aborted) return;
      setResult(data.result);
      lastResponse.set(id, data.historyId ?? "");
      logSend({ ...entry, env: data.environment || entry.env, result: data.result });
      qc.invalidateQueries({ queryKey: ["history"] });
      qc.invalidateQueries({ queryKey: ["variables"] });
    } catch (e) {
      if ((e as Error).name !== "AbortError") message.error((e as Error).message);
    } finally {
      setSending(false);
    }
  }, [draft, sending, id, envs.data?.activeId, qc, message, timeoutBlocks]);
  // The Send slot (design/interaction.md section 6): Cancel replaces Send at once, with no
  // spinner; the spinner joins it only after 150 ms, so a quick response doesn't flash one.
  const sendProgress = useShownAfter(sending);
  const sendBtn = useRef<HTMLButtonElement>(null);
  const cancelBtn = useRef<HTMLButtonElement>(null);
  // Focus follows the swap, so a keyboard user who pressed Send lands on Cancel and back. A mouse
  // click on Send leaves focus where it is: moving it would light the URL bar's focus ring.
  useEffect(() => {
    const [from, to] = sending ? [sendBtn, cancelBtn] : [cancelBtn, sendBtn];
    const el = from.current;
    if (!el || document.activeElement !== el) return;
    if (sending && !focusVisible(el)) return;
    to.current?.focus();
  }, [sending]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      if (e.key === "s") {
        e.preventDefault();
        if (dirty) saveNow();
      }
      if (e.key === "Enter" && prefs.sendWithCmdEnter !== false) {
        e.preventDefault();
        send();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dirty, saveNow, send, prefs.sendWithCmdEnter]);

  // Only a 404 means it is gone; after any other failure an open draft stays on screen.
  const gone = saved.error instanceof ApiError && saved.error.status === 404;
  if (saved.isError && (gone || !draft)) return <Alert type="error" showIcon message={gone ? "This request doesn't exist anymore." : `The request couldn't be loaded: ${saved.error.message}`} style={{ margin: 24 }} action={<Button onClick={() => nav("/requests")}>Open another</Button>} />;
  if (!draft) return <Spin style={{ margin: 40 }} />;

  const readOnly = me.data && !me.data.canEdit;
  // ⌘↵ and ⌘S inside an editor. With "Send with ⌘↵" off, ⌘↵ adds a line (Preferences).
  const submitKey = prefs.sendWithCmdEnter !== false ? send : undefined;
  const saveKey = () => {
    if (dirty && !readOnly) saveNow();
  };
  const counts = { params: draft.params.filter((p) => p.enabled).length, headers: draft.headers.filter((h) => h.enabled).length };


  let panel;
  if (tab === "params") panel = <KeyValueTable rows={draft.params} onChange={(params) => set({ params })} readOnly={readOnly} />;
  else if (tab === "headers") panel = <KeyValueTable rows={draft.headers} onChange={(headers) => set({ headers })} readOnly={readOnly} />;
  else if (tab === "auth") {
    panel = <AuthEditor auth={draft.auth} onChange={(auth) => set({ auth })} inheritLabel={draft.apiId || draft.collectionId ? "Inherit from collection" : "Inherit (Bearer {{secret_key}} when the environment has it)"} readOnly={!!readOnly} collectionId={draft.collectionId ?? draft.apiId} />;
  } else if (tab === "body") {
    panel = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12, height: "100%" }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
          {/* The tab list keeps its width; the schema label and Beautify wrap to the next line when the pane is narrow (#352). */}
          {/* In a pane narrower than the tab list itself the list scrolls, instead of running under the response. A viewer can't change the type. */}
          <div style={{ minWidth: 0, maxWidth: "100%", ...(readOnly ? { opacity: 0.5, pointerEvents: "none" } : {}) }}>
          <Tabs
            size="sm"
            label="Body type"
            value={draft.bodyMode}
            onChange={(v) => !readOnly && set({ bodyMode: v as RequestDoc["bodyMode"] })}
            items={[
              { key: "none", label: "None" },
              { key: "json", label: "JSON" },
              { key: "form-urlencoded", label: "URL-encoded" },
              { key: "form-data", label: "Form data" },
              { key: "raw", label: "Raw" },
              { key: "graphql", label: "GraphQL" },
              { key: "binary", label: "Binary" },
            ]}
          />
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 12, marginLeft: "auto", color: "var(--rq-mute)", fontSize: 12 }}>
            {schema && draft.bodyMode === "json" && <span>Checked against {op.data?.operationId || "the"} schema</span>}
            {draft.bodyMode === "json" && (
              <UIButton
                variant="ghost"
                size="sm"
                disabled={!!readOnly}
                onClick={() => {
                  try {
                    set({ body: JSON.stringify(JSON.parse(draft.body), null, 2) });
                  } catch {
                    message.warning("The body isn't valid JSON yet");
                  }
                }}
              >
                Beautify
              </UIButton>
            )}
          </div>
        </div>
        {draft.bodyMode === "none" ? (
          <span style={{ color: "var(--rq-mute)" }}>This request has no body.</span>
        ) : draft.bodyMode === "form-data" ? (
          <div style={{ overflow: "auto" }}>
            <FormDataEditor rows={draft.formData ?? []} onChange={(formData) => set({ formData })} readOnly={!!readOnly} />
          </div>
        ) : draft.bodyMode === "binary" ? (
          <BinaryEditor file={draft.bodyFile} onChange={(bodyFile) => set({ bodyFile })} readOnly={!!readOnly} />
        ) : (
          <div className="rq-editor-box" style={{ flex: 1, minHeight: 160, borderRadius: 8, overflow: "hidden" }}>
            <CodeEditor
              path={`requara://request/${id}.json`}
              language={draft.bodyMode === "json" || draft.bodyMode === "graphql" ? "json" : "plaintext"}
              value={draft.body}
              schema={draft.bodyMode === "json" ? schema : null}
              onChange={(body) => set({ body })}
              onSubmit={submitKey}
              onSave={saveKey}
              readOnly={readOnly}
            />
          </div>
        )}
      </div>
    );
  } else if (tab === "scripts") {
    const key = scriptTab === "pre" ? "preScript" : "postScript";
    panel = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12, height: "100%" }}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <Tabs size="sm" label="Script" value={scriptTab} onChange={setScriptTab} items={[{ key: "pre", label: "Before request" }, { key: "post", label: "After response" }]} />
          <span style={{ fontSize: 12, color: "var(--rq-mute)" }}>{scriptTab === "pre" ? "pm.request, pm.variables, pm.sendRequest" : "pm.response, pm.test, pm.expect"} · sandboxed, 2 s</span>
        </div>
        <div className="rq-editor-box" style={{ flex: 1, minHeight: 160, borderRadius: 8, overflow: "hidden" }}>
          <CodeEditor path={`requara://script/${id}-${scriptTab}.js`} language="javascript" value={draft[key]} onChange={(v) => set({ [key]: v })} onSubmit={submitKey} onSave={saveKey} readOnly={readOnly} />
        </div>
      </div>
    );
  } else {
    const s = draft.settings;
    // `field` rows (timeout, proxy) stack under their label when the pane is narrower than 480 px (#420);
    // switch rows never stack. The breakpoint lives in ui.css as a container query on the wrapper below.
    const row = (label: string, desc: string, control: React.ReactNode, field?: "timeout" | "proxy") => (
      <div className={field ? "rq-set-row rq-set-row--field" : "rq-set-row"} style={{ display: "flex", alignItems: "center", gap: 16, padding: "14px 0", borderBottom: `1px solid ${token.colorSplit}` }}>
        <div style={{ flex: 1 }}>
          <div style={{ fontWeight: 500 }}>{label}</div>
          <Typography.Text type="secondary" style={{ fontSize: 13 }}>
            {desc}
          </Typography.Text>
        </div>
        {field ? <div className={`rq-set-field rq-set-field--${field}`}>{control}</div> : control}
      </div>
    );
    panel = (
      // Full width of the pane, up to 640 px, so the switches stay in view when the pane is narrow (#382).
      // The 4 px on the right is the switch's focus ring (2 px outline + 2 px offset), which the
      // scrolling pane would otherwise cut off; the rows themselves still end at 640.
      <div className="rq-set-pane">
      <div style={{ width: "100%", maxWidth: 640 + 4, paddingRight: 4, boxSizing: "border-box" }}>
        {row("Follow redirects", "Follow 3xx responses automatically", <Switch aria-label="Follow redirects" checked={s.followRedirects !== false} disabled={!!readOnly} onChange={(v) => set({ settings: { ...s, followRedirects: v } })} />)}
        {row("Verify SSL certificates", "Reject self-signed and expired certificates", <Switch aria-label="Verify SSL certificates" checked={s.verifySSL !== false} disabled={!!readOnly} onChange={(v) => set({ settings: { ...s, verifySSL: v } })} />)}
        {row("Encode URL automatically", "Percent-encode the query before sending", <Switch aria-label="Encode URL automatically" checked={s.encodeURL !== false} disabled={!!readOnly} onChange={(v) => set({ settings: { ...s, encodeURL: v } })} />)}
        {(() => {
          // Checked on blur and on Send (#547); the caption sits under the field, linked by aria-describedby.
          const tVal = timeoutRaw === undefined ? s.timeoutMs || null : timeoutRaw;
          const tErr = timeoutErr && timeoutInvalid(tVal);
          return row(
            "Request timeout",
            "Empty uses your default from Preferences",
            <>
              <Input
                id="request-timeout"
                aria-label="Request timeout"
                inputMode="numeric"
                value={timeoutText ?? (tVal === null ? "" : String(tVal))}
                suffix="ms"
                status={tErr ? "error" : undefined}
                aria-describedby={tErr ? "request-timeout-error" : undefined}
                placeholder={String(prefs.defaultTimeoutMs ?? 30000)}
                readOnly={readOnly}
                onChange={(e) => {
                  const t = e.target.value;
                  // Digits only: "12.5", "1e3" and "0x10" are not a timeout (#712).
                  const v = t.trim() === "" ? null : /^\d+$/.test(t.trim()) ? Number(t.trim()) : NaN;
                  setTimeoutText(t);
                  setTimeoutRaw(v);
                  if (!timeoutInvalid(v)) {
                    setTimeoutErr(false);
                    set({ settings: { ...s, timeoutMs: v ?? 0 } });
                  }
                }}
                onBlur={() => setTimeoutErr(timeoutInvalid(tVal))}
                style={{ width: "100%" }}
              />
              {tErr && (
                <div id="request-timeout-error" className="rq-set-error">
                  Enter 100 to 300000 ms, or leave it empty.
                </div>
              )}
            </>,
            "timeout",
          );
        })()}
        <Typography.Title level={5} style={{ marginTop: 24 }}>
          Network
        </Typography.Title>
        {personalActive() && (
          <Alert type="info" showIcon style={{ marginBottom: 8 }} message="My workspace sends from this browser, which uses its own proxy and certificates. These settings apply when a team workspace sends from your organization's server." />
        )}
        {row("Proxy", "Empty uses the server's (HTTPS_PROXY). http://, https:// or socks5:// URL", <Input aria-label="Proxy" value={s.proxy ?? ""} readOnly={readOnly} onChange={(e) => set({ settings: { ...s, proxy: e.target.value } })} placeholder="http://proxy.example.com:3128" style={{ ...mono, width: "100%" }} />, "proxy")}
        <div style={{ padding: "14px 0", borderBottom: `1px solid ${token.colorSplit}` }}>
          <div style={{ fontWeight: 500 }}>Client certificate</div>
          <Typography.Text type="secondary" style={{ fontSize: 13 }}>
            For mutual TLS: the PEM certificate (chain). Use a {"{{variable}}"} to keep it in an environment.
          </Typography.Text>
          <Input.TextArea rows={2} aria-label="Client certificate" value={s.clientCert ?? ""} readOnly={readOnly} onChange={(e) => set({ settings: { ...s, clientCert: e.target.value } })} placeholder="{{client_cert}}" style={{ ...mono, marginTop: 8 }} />
        </div>
        <div style={{ padding: "14px 0", borderBottom: `1px solid ${token.colorSplit}` }}>
          <div style={{ fontWeight: 500 }}>Client certificate key</div>
          <Typography.Text type="secondary" style={{ fontSize: 13 }}>
            Its unencrypted PEM private key. Keep it in a secret variable.
          </Typography.Text>
          <Input.TextArea rows={2} aria-label="Client certificate key" value={s.clientKey ?? ""} readOnly={readOnly} onChange={(e) => set({ settings: { ...s, clientKey: e.target.value } })} placeholder="{{client_key}}" style={{ ...mono, marginTop: 8 }} />
        </div>
        <div style={{ padding: "14px 0", borderBottom: `1px solid ${token.colorSplit}` }}>
          <div style={{ fontWeight: 500 }}>CA certificates</div>
          <Typography.Text type="secondary" style={{ fontSize: 13 }}>
            PEM certificates to trust as well as the usual ones, for internal or self-signed servers.
          </Typography.Text>
          <Input.TextArea rows={2} aria-label="CA certificates" value={s.caCert ?? ""} readOnly={readOnly} onChange={(e) => set({ settings: { ...s, caCert: e.target.value } })} placeholder="-----BEGIN CERTIFICATE-----" style={{ ...mono, marginTop: 8 }} />
        </div>
      </div>
      </div>
    );
  }

  const startDrag = (e: React.MouseEvent) => {
    const box = (e.currentTarget.parentElement as HTMLElement).getBoundingClientRect();
    const move = (ev: MouseEvent) => {
      splitRef.current = Math.min(0.75, Math.max(0.3, (ev.clientX - box.left) / box.width));
      setSplit(splitRef.current);
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      localStorage.setItem("requara.hsplit", String(splitRef.current));
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const saveExample = async (r: SendResult) => {
    const name = window.prompt("Name this example", `${r.status} ${r.statusText || ""}`.trim());
    if (!name) return;
    try {
      await post(`/api/requests/${id}/examples`, { name, status: r.status, headers: r.headers, body: r.body });
      qc.invalidateQueries({ queryKey: ["examples", id] });
      message.success("Saved as an example");
    } catch (e) {
      message.error((e as Error).message);
    }
  };

  // My workspace lives in this browser and keeps no versions.
  const versions = !personalActive() && (
    <VersionsDrawer<RestoredVersion>
      kind="request"
      id={id}
      open={showVersions}
      dirty={dirty}
      readOnly={!!readOnly}
      onClose={() => setShowVersions(false)}
      onRestored={({ request: r }) => {
        taken.current = r;
        qc.setQueryData(["request", id], r);
        setDraft(r);
      }}
    />
  );
  const topBar = (
    <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
      <Breadcrumb style={{ flex: "1 1 240px", minWidth: 0 }} items={[...crumbs(where).map((c) => ({ title: c })), { title: <Input variant="borderless" aria-label="Request name" value={draft.name} disabled={!!readOnly} onChange={(e) => set({ name: e.target.value })} style={{ fontWeight: 600, padding: 0, width: Math.max(120, draft.name.length * 8 + 20) }} /> }]} />
      {!personalActive() && (
        <Button onClick={() => setShowVersions(true)}>Versions</Button>
      )}
      <Button disabled={!dirty || readOnly} loading={save.isPending} onClick={() => saveNow()}>
        Save <Typography.Text type="secondary" style={{ fontSize: 12, marginLeft: 4 }}>{shortcut("⌘S")}</Typography.Text>
      </Button>
    </div>
  );
  if (draft.kind === "websocket") {
    return (
      <div style={{ flex: 1, display: "flex", flexDirection: "column", minHeight: 0, background: token.colorBgContainer }}>
        {versions}
        <div style={{ padding: "16px 24px 0" }}>{topBar}</div>
        <WebSocketPanel draft={draft} set={set} readOnly={!!readOnly} onSave={saveKey} />
      </div>
    );
  }

  // The same text as the Code dialog's cURL tab: one builder, in CodeSnippet.
  const curl = async () => ((await copyText(snippet(draft, "curl"))) ? message.success("Copied. Variables are left as {{name}}.") : message.error(COPY_FAILED));

  return (
    <div style={{ flex: 1, display: "flex", flexDirection: "column", minHeight: 0, background: "var(--rq-canvas)" }}>
      <CodeSnippetModal request={draft} open={showCode} onClose={() => setShowCode(false)} />
      {versions}
      {/* The request reads like a document: where it lives, then its name as a title. */}
      <div className="rq-req-head">
        <div style={{ flex: 1, minWidth: 0 }}>
          <div className="rq-req-title">
            {/* The breadcrumb sits inline, before the title, on the same baseline. */}
            {crumbs(where).map((c, i) => (
              <span key={i} style={{ display: "contents" }}>
                <span className="rq-req-crumb">{c}</span>
                <span aria-hidden style={{ color: "var(--rq-text-muted)", opacity: 0.5 }}>/</span>
              </span>
            ))}
            {/* Sized to its text, so the chip sits right after the title. */}
            <span className="rq-req-name">
            <span style={{ display: "inline-flex", minWidth: 0 }}>
              <TextInput
                bare
                className="rq-t-title-page"
                value={draft.name}
                disabled={!!readOnly}
                onChange={(e) => set({ name: e.target.value })}
                aria-label="Request name"
                style={{ height: 32, minWidth: 0, width: titleWidth(draft.name) }}
              />
            </span>
            {/* Saved or Unsaved, beside the title (C15). Unsaved is neutral, never warning. */}
            <span className="rq-chip" role="status" data-testid="save-state">
              {dirty ? (
                <>
                  <span className="rq-dot" style={{ width: 8, height: 8, background: "var(--rq-unsaved)" }} aria-hidden />
                  Unsaved
                </>
              ) : (
                <>
                  <Check aria-hidden />
                  Saved
                </>
              )}
            </span>
            </span>
          </div>
        </div>
        {examples.viewer}
        {/* One More, styled exactly as the top bar's (the design shows no other buttons here). */}
        <Menu
          align="end"
          trigger={<UIButton variant="ghost" icon={<MoreHorizontal />} aria-label="More request actions" />}
          items={[
            { key: "save", label: "Save", disabled: !dirty || !!readOnly },
            { key: "save-send", label: "Save and send", disabled: !dirty || !!readOnly },
            { key: "example", label: "Save response as example", disabled: !result || !!readOnly },
            { type: "separator", key: "s" },
            ...(personalActive() ? [] : [{ key: "versions", label: "Versions", icon: <History /> }]),
            { key: "code", label: "Code snippet", icon: <Code2 /> },
            { key: "curl", label: "Copy as cURL" },
            ...(examples.list.length
              ? ([{ type: "separator", key: "s2" }, { type: "label", key: "ex", label: "Examples" }, ...examples.list.map((e) => ({ key: `ex:${e.id}`, label: e.name, end: String(e.status) }))] as const)
              : []),
            ...(readOnly ? [] : ([{ type: "separator", key: "s3" }, { key: "delete", label: "Delete", danger: true }] as const)),
          ]}
          onSelect={(k) => {
            if (k === "delete") deleteRequest({ id, name: draft.name });
            else if (k === "save") saveNow();
            else if (k === "save-send") { if (!timeoutBlocks()) save.mutateAsync(draft).then(send, () => {}); }
            else if (k === "example") saveExample(result!);
            else if (k === "versions") setShowVersions(true);
            else if (k === "code") setShowCode(true);
            else if (k === "curl") curl();
            else if (k.startsWith("ex:")) examples.show(k.slice(3));
          }}
        />
      </div>
      {/* Method, address and Send: one field, with Send inside it. */}
      <div className="rq-req-url">
        <div className="rq-field rq-urlbar">
          <Menu
            trigger={
              <button type="button" className="rq-method" style={{ color: methodColor[draft.method] }} aria-label={`Method ${draft.method}`} disabled={!!readOnly}>
                <span className="rq-mlabel" style={{ fontSize: 12 }}>{draft.method}</span>
                <ChevronDown />
              </button>
            }
            items={METHODS.map((m) => ({ key: m, label: <span className="rq-mlabel" style={{ fontSize: 12, color: methodColor[m] }}>{m}</span> }))}
            onSelect={(method) => set({ method })}
          />
          <span className="rq-urlbar-divider" aria-hidden />
          <UrlInput value={draft.url} onChange={(url) => set({ url })} onEnter={send} />
          <span className="rq-send-slot">
            <UIButton
              ref={sendBtn}
              variant="primary"
              className="rq-send"
              onClick={send}
              icon={<Send />}
              aria-hidden={sending || undefined}
              tabIndex={sending ? -1 : undefined}
              style={sending ? { visibility: "hidden" } : undefined}
            >
              Send
            </UIButton>
            <UIButton
              ref={cancelBtn}
              variant="secondary"
              className="rq-send rq-send--cancel"
              onClick={() => abort.current?.abort()}
              icon={sendProgress ? <Loader2 className="rq-spin" aria-hidden /> : <span className="rq-send-icon" aria-hidden />}
              aria-hidden={!sending || undefined}
              tabIndex={sending ? undefined : -1}
              style={sending ? undefined : { visibility: "hidden" }}
            >
              Cancel
            </UIButton>
          </span>
        </div>
      </div>
      {/* Editor and response side by side, or one above the other on a phone; the divider stops at the card's 22 px bottom padding. */}
      <div className="rq-req-split">
        <div className="rq-req-edit" style={{ "--rq-split": `${split * 100}%` } as React.CSSProperties}>
          <div style={{ marginBottom: 6 }}>
            <Tabs
              label="Request"
              value={tab}
              onChange={setTab}
              items={[
                { key: "params", label: "Params", count: counts.params },
                { key: "headers", label: "Headers", count: counts.headers },
                { key: "body", label: "Body" },
                { key: "auth", label: "Auth" },
                { key: "scripts", label: "Scripts" },
                { key: "settings", label: "Settings" },
              ]}
            />
          </div>
          <div style={{ flex: 1, minHeight: 0, overflow: tab === "body" || tab === "scripts" ? "hidden" : "auto" }}>{panel}</div>
        </div>
        <div onMouseDown={startDrag} role="separator" aria-orientation="vertical" className="rq-req-divider">
          <div />
        </div>
        <div className="rq-req-resp">
          <ResponsePane showTests={!!draft.postScript?.trim()} result={result} sending={sending} startingEngine={sending && personalActive() && !engineUp} cancelledMs={cancelledMs} onSaveExample={readOnly ? undefined : (r) => saveExample(r)} onAskWhy={ask.on && result ? () => askWhy(draft.name, result) : undefined} />
        </div>
      </div>
    </div>
  );
}
