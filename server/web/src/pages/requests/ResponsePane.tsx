import { App } from "../../ui/kit";
import { Check, Clock, Copy, Download, Loader2, MessageCircleQuestionMark, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { SendResult } from "../../api";
import { whyQuestion } from "../../ask/store";
import CodeEditor from "../../components/CodeEditor";
import { COPY_FAILED, copyText } from "../../components/copy";
import { bytes, prettyBody } from "../../lib";
import { Button, IconButton, Status, Tabs } from "../../ui";
import { shortcut } from "../../ui/shortcut";

const phaseColors: Record<string, string> = {
  "Socket wait": "var(--rq-text-muted)",
  "DNS lookup": "var(--rq-accent-text)",
  "TCP connect": "var(--rq-m-post)",
  "TLS handshake": "var(--rq-m-patch)",
  "Request sent": "var(--rq-accent-text)",
  "Waiting (TTFB)": "var(--rq-ok)",
  "Content download": "var(--rq-accent)",
};

const mono: CSSProperties = { fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace", fontSize: 12.5 };
const row: CSSProperties = { borderBottom: "1px solid var(--rq-line)" };
const note: CSSProperties = { padding: "10px 0", fontSize: 12, color: "var(--rq-mute)" };

/** A quiet message in the middle of the pane. */
const Quiet = ({ children }: { children: ReactNode }) => <div style={{ padding: "48px 0", textAlign: "center", color: "var(--rq-mute)" }}>{children}</div>;

/** The in-flight meta text: "Sending…", plus the elapsed time from 1 s on ("Sending… 3.2 s"). */
export function sendingText(elapsedMs: number, startingEngine = false): string {
  if (startingEngine) return "Starting the engine…";
  return elapsedMs < 1000 ? "Sending…" : `Sending… ${(Math.floor(elapsedMs / 100) / 10).toFixed(1)} s`;
}

/** The meta text after Cancel (design/interaction.md section 6): "Cancelled after 3.2 s." */
export function cancelledText(elapsedMs: number): string {
  return `Cancelled after ${(Math.floor(elapsedMs / 100) / 10).toFixed(1)} s.`;
}

/** Milliseconds since `active` turned true, ticking every 100 ms; 0 and no timer while inactive. */
function useElapsed(active: boolean): number {
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => {
    setElapsed(0);
    if (!active) return;
    const start = Date.now();
    const id = setInterval(() => setElapsed(Date.now() - start), 100);
    return () => clearInterval(id);
  }, [active]);
  return elapsed;
}

/** How long a request runs before any progress shows (design/interaction.md section 6), so a
 *  quick response never flashes a spinner, skeleton or dim. */
export const PROGRESS_DELAY_MS = 150;

/** True once `active` has stayed true for `ms`; false again (and no timer) as soon as it turns off. */
export function useShownAfter(active: boolean, ms = PROGRESS_DELAY_MS): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    setShown(false);
    if (!active) return;
    const id = setTimeout(() => setShown(true), ms);
    return () => clearTimeout(id);
  }, [active, ms]);
  // The effect resets `shown` only after the render in which `active` turns off, so gate it here
  // too: that render must not paint the response under "Sending…" or dimmed.
  return active && shown;
}

/** Saves the response body as a file. */
function downloadText(text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = "response.txt";
  a.click();
  URL.revokeObjectURL(url);
}

export default function ResponsePane({ result: raw, sending, startingEngine = false, cancelledMs = null, showTests, onAskWhy }: { /** Asks Ask Requara why it failed; without it there is no button. */ onAskWhy?: () => void; result: SendResult | null; sending: boolean; startingEngine?: boolean; cancelledMs?: number | null; onSaveExample?: (r: SendResult) => void; showTests?: boolean }) {
  // A request that didn't complete (bad URL, unreachable host, CORS) has no
  // response headers or timeline; older servers and history send null for them.
  const result = useMemo(
    () => (raw ? { ...raw, headers: raw.headers ?? [], requestHeaders: raw.requestHeaders ?? [], timeline: raw.timeline ?? [], body: raw.body ?? "" } : null),
    [raw],
  );
  const { message } = App.useApp();
  const [picked, setTab] = useState("body");
  const events = result?.events ?? [];
  // A stream opens on its events.
  useEffect(() => {
    if (result?.events?.length) setTab("events");
    else setTab((t) => (t === "events" ? "body" : t));
  }, [result]);
  const body = useMemo(() => (result ? prettyBody(result.body) : null), [result]);
  const tests = result?.tests ?? [];
  // Tests appear only when the request has test results (C12): its own script's, or its collection's.
  const hasTests = showTests || tests.length > 0;
  const tab = picked === "tests" && !hasTests ? "body" : picked;
  const passed = tests.filter((t) => t.pass).length;
  const elapsed = useElapsed(sending);
  // Nothing in the pane changes for the first 150 ms of a send; Cancel (in the Send slot) is the
  // only sign of it. A response that comes back sooner replaces the pane in one step.
  const progress = useShownAfter(sending);
  // A previous response stays in view, dimmed, while the next one is on its way: its body and the
  // tab counts (its data), not the tab labels or the meta. The dim fades in over --rq-dur-1; the
  // response then replaces it in one step, no fade.
  const dimmed = progress && !!result;
  const dim: CSSProperties = { opacity: dimmed ? 0.4 : 1, transition: dimmed ? "opacity var(--rq-dur-1)" : "none" };
  // Tabs hide an empty count (undefined or 0), so only a real one is wrapped.
  // When the tab row is wider than its space, the head is marked so the row fades at its clipped edge (typography.md, tabs).
  const headRef = useRef<HTMLDivElement>(null);
  // Re-measured when the tabs change (selected tab, counts, which tabs exist); the observer covers resizes.
  useEffect(() => {
    const head = headRef.current;
    const tabsEl = head?.querySelector<HTMLElement>(".rq-tabs");
    if (!head || !tabsEl || typeof ResizeObserver === "undefined") return;
    const check = () => {
      if (tabsEl.scrollWidth > tabsEl.clientWidth + 1) head.dataset.clip = "1";
      else delete head.dataset.clip;
    };
    check();
    const ro = new ResizeObserver(check);
    ro.observe(tabsEl);
    return () => ro.disconnect();
  }, [tab, result, hasTests, events.length, tests.length]);
  const count = (c: ReactNode) => (c === undefined || c === null || c === 0 ? c : <span data-testid="response-count" style={dim}>{c}</span>);

  const meta = progress ? (
    <span style={{ display: "inline-flex", alignItems: "center", gap: 6, color: "var(--rq-dim)", fontVariantNumeric: "tabular-nums" }}>
      <Loader2 className="rq-spin" size={14} aria-hidden /> {sendingText(elapsed, startingEngine)}
    </span>
  ) : cancelledMs !== null && !sending ? (
    <span style={{ color: "var(--rq-dim)", fontVariantNumeric: "tabular-nums" }}>{cancelledText(cancelledMs)}</span>
  ) : result ? (
    <>
      <Status status={result.status} text={result.statusText} />
      <span style={{ display: "inline-flex", alignItems: "center", gap: 4, color: "var(--rq-dim)", fontVariantNumeric: "tabular-nums" }}><Clock size={13} aria-hidden />{result.durationMs} ms</span>
      <span style={{ color: "var(--rq-dim)" }}>{bytes(result.sizeBytes)}</span>
      <IconButton label="Copy response" style={{ width: 24, height: 24 }} icon={<Copy size={15} />} onClick={async () => ((await copyText(result.body)) ? message.success("Response copied") : message.error(COPY_FAILED))} />
      <IconButton label="Download response" style={{ width: 24, height: 24 }} icon={<Download size={15} />} onClick={() => downloadText(result.body)} />
    </>
  ) : null;

  // What a screen reader hears: once when a send starts, once when it ends. Never the ticking time.
  const said = sending
    ? progress ? "Sending" : ""
    : cancelledMs !== null
      ? "Cancelled"
      : !result
        ? ""
        : result.error
          ? `The request didn't complete. ${result.error}`
          : `${[result.status, result.statusText].filter(Boolean).join(" ")}, ${result.durationMs} ms`;

  let content: ReactNode;
  if (progress && !result) {
    content = (
      <div data-testid="response-skeleton" aria-hidden style={{ display: "flex", flexDirection: "column", gap: 10, paddingTop: 6 }}>
        {[38, 62, 54, 46, 58, 30].map((w, i) => (
          <div key={i} style={{ height: 10, width: `${w}%`, borderRadius: 4, background: "var(--rq-raise)" }} />
        ))}
      </div>
    );
  } else if (!result) {
    content = (
      <Quiet>
        Send the request to see the response. <span className="rq-kbd">{shortcut("⌘↵")}</span>
      </Quiet>
    );
  } else if (tab === "body") {
    content = result.error ? (
      <div style={{ borderLeft: "2px solid var(--rq-err)", padding: "4px 0 4px 12px" }}>
        <div style={{ fontWeight: 500, marginBottom: 4 }}>The request didn't complete</div>
        <div style={{ color: "var(--rq-dim)", lineHeight: 1.55 }}>{result.error}</div>
      </div>
    ) : (
      <div style={{ height: "100%", overflow: "hidden" }}>
        <CodeEditor viewer value={body!.text} language={body!.language} readOnly />
      </div>
    );
  } else if (tab === "events") {
    const ended = { closed: "The server closed the stream.", timeout: "Stopped at the request timeout (Settings → Request timeout).", limit: "Stopped at the size or event limit." }[result.streamEnded ?? "closed"];
    content = (
      <div>
        <div style={note}>
          {events.length} event{events.length === 1 ? "" : "s"}. {ended}
        </div>
        {events.map((e, i) => (
          <div key={i} style={{ ...row, display: "flex", gap: 12, padding: "7px 0", alignItems: "baseline" }}>
            <span style={{ width: 64, flexShrink: 0, color: "var(--rq-mute)", fontVariantNumeric: "tabular-nums" }}>{Math.round(e.atMs)} ms</span>
            <span style={{ width: 110, flexShrink: 0, color: "var(--rq-var)", overflow: "hidden", textOverflow: "ellipsis" }}>
              {e.event || "message"}
              {e.id ? ` #${e.id}` : ""}
            </span>
            <pre style={{ ...mono, margin: 0, whiteSpace: "pre-wrap", wordBreak: "break-all", flex: 1 }}>{prettyData(e.data)}</pre>
          </div>
        ))}
      </div>
    );
  } else if (tab === "headers") {
    content = (
      <div>
        {result.headers.map((h, i) => (
          <div key={i} style={{ ...row, display: "grid", gridTemplateColumns: "minmax(140px, 38%) 1fr", gap: 16, padding: "8px 0" }}>
            <span style={{ ...mono, color: "var(--rq-dim)" }}>{h.key}</span>
            <span style={{ ...mono, wordBreak: "break-all" }}>{h.value}</span>
          </div>
        ))}
        <div style={note}>Sent {result.requestHeaders.length} request headers. Secret values show as ••••••••.</div>
      </div>
    );
  } else if (tab === "tests") {
    content = tests.length ? (
      <div>
        <div style={note}>
          {passed} passed · {tests.length - passed} failed
        </div>
        {tests.map((t, i) => (
          <div key={i} style={{ ...row, display: "flex", alignItems: "flex-start", gap: 10, padding: "9px 0" }}>
            {t.pass ? <Check size={15} color="var(--rq-ok)" style={{ marginTop: 1 }} /> : <X size={15} color="var(--rq-err)" style={{ marginTop: 1 }} />}
            <span style={{ flex: 1 }}>
              {t.name}
              {t.error && <div style={{ fontSize: 12, color: "var(--rq-err)", marginTop: 2 }}>{t.error}</div>}
            </span>
            <span style={{ fontSize: 12, color: "var(--rq-mute)" }}>{t.ms} ms</span>
          </div>
        ))}
        {result.logs && result.logs.length > 0 && <pre style={{ ...mono, fontSize: 12, marginTop: 12, padding: 12, background: "var(--rq-raise)", borderRadius: 8 }}>{result.logs.join("\n")}</pre>}
      </div>
    ) : (
      <Quiet>No tests yet. Add them under Scripts → After response.</Quiet>
    );
  } else if (tab === "cookies") {
    content = (result.cookies ?? []).length === 0 ? (
      <Quiet>No cookies were set by this response.</Quiet>
    ) : (
      <div>
        {(result.cookies ?? []).map((c, i) => (
          <div key={i} style={{ ...row, display: "grid", gridTemplateColumns: "160px 1fr 160px", gap: 16, padding: "8px 0" }}>
            <span style={{ ...mono, color: "var(--rq-dim)" }}>{c.name}</span>
            <span style={{ ...mono, wordBreak: "break-all" }}>{c.value}</span>
            <span style={{ color: "var(--rq-mute)" }}>
              {c.domain}
              {c.path}
            </span>
          </div>
        ))}
        <div style={note}>Kept and sent with later requests to this site. Manage them under Cookies in the sidebar.</div>
      </div>
    );
  } else {
    const total = Math.max(result.durationMs, 1);
    content = (
      <div style={{ paddingTop: 4 }}>
        {result.timeline.map((p) => (
          <div key={p.name} style={{ display: "flex", alignItems: "center", gap: 14, height: 32 }}>
            <span style={{ width: 130, color: "var(--rq-dim)" }}>{p.name}</span>
            <div style={{ flex: 1, height: 6, borderRadius: 3, background: "var(--rq-raise)", position: "relative", overflow: "hidden" }}>
              <div style={{ position: "absolute", left: `${(p.startMs / total) * 100}%`, width: `max(2px, ${(p.ms / total) * 100}%)`, top: 0, bottom: 0, borderRadius: 3, background: phaseColors[p.name] ?? "var(--rq-accent)" }} />
            </div>
            <span style={{ width: 70, textAlign: "right", color: "var(--rq-dim)", fontVariantNumeric: "tabular-nums" }}>{p.ms < 1 ? p.ms.toFixed(2) : Math.round(p.ms)} ms</span>
          </div>
        ))}
        <div style={{ display: "flex", justifyContent: "space-between", borderTop: "1px solid var(--rq-line)", marginTop: 6, paddingTop: 10, fontWeight: 500 }}>
          <span>Total</span>
          <span style={{ fontVariantNumeric: "tabular-nums" }}>{result.durationMs} ms</span>
        </div>
      </div>
    );
  }

  return (
    <div className="rq-resp-pane" data-testid="response-pane" style={{ display: "flex", flexDirection: "column", height: "100%", padding: "0 24px 22px 24px" }}>
      <div role="status" data-testid="send-status" className="rq-sr-only">{said}</div>
      {/* Tabs and the status share one row; the status wraps to its own row when the pane is too narrow. */}
      <div className="rq-resp-head" ref={headRef}>
        <Tabs
          label="Response"
          value={tab}
          onChange={setTab}
          items={[
            { key: "body", label: "Body" },
            ...(events.length ? [{ key: "events", label: "Events", count: count(events.length) }] : []),
            { key: "headers", label: "Headers", count: count(result?.headers.length) },
            { key: "cookies", label: "Cookies", count: count(result?.cookies?.length) },
            ...(hasTests ? [{ key: "tests", label: "Tests", count: tests.length ? count(`${passed}/${tests.length}`) : undefined, tone: passed === tests.length ? ("ok" as const) : ("err" as const) }] : []),
            { key: "timeline", label: "Timeline" },
          ]}
        />
        <div className="rq-resp-meta">{meta}</div>
      </div>
      {result?.scriptError && !progress && (
        <div style={{ borderLeft: "2px solid var(--rq-warn)", padding: "2px 0 2px 10px", marginBottom: 12, color: "var(--rq-dim)", fontSize: 12.5 }}>{result.scriptError}</div>
      )}
      {onAskWhy && result && !sending && whyQuestion("", result) && (
        <div style={{ marginBottom: 14 }}>
          <Button size="sm" icon={<MessageCircleQuestionMark />} onClick={onAskWhy}>
            Ask why
          </Button>
        </div>
      )}
      <div data-testid="response-content" style={{ flex: 1, minHeight: 0, overflow: tab === "body" ? "hidden" : "auto", ...dim }}>
        {content}
      </div>
    </div>
  );
}

/** An event's data, indented when it's JSON. */
function prettyData(d: string): string {
  const t = d.trim();
  if (!t.startsWith("{") && !t.startsWith("[")) return d;
  try {
    return JSON.stringify(JSON.parse(t), null, 2);
  } catch {
    return d;
  }
}
