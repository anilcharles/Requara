// The Ask Requara panel (#791): docked beside the page in a wide window, a drawer over it in a
// narrower one, and the whole screen on a phone.
import * as Dialog from "@radix-ui/react-dialog";
import * as DM from "@radix-ui/react-dropdown-menu";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowUp, Check, ChevronDown, ChevronRight, CircleAlert, Lock, Square, SquarePen, X } from "lucide-react";
import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useMatch } from "react-router-dom";
import { get, type AskModel, type RequestDoc } from "../api";
import { methodColor, shortMethod } from "../lib";
import { useEnvironments } from "../shell/session";
import { Button, IconButton } from "../ui";
import { Spin } from "../ui/kit";
import "./ask.css";
import ChangeCard from "./ChangeCard";
import { ask, askAgain, closeAsk, FOCUS_ASK, lastResponse, loadChoice, newChat, saveChoice, setChat, showWorkspace, stop, useAskOpen, useChat, type Answer, type Asked } from "./store";
import { useAsk } from "./useAsk";

const EFFORT: Record<string, string> = { low: "Low", medium: "Medium", high: "High", xhigh: "Extra high", max: "Max" };

/** The effort to use: the one chosen, else Medium, else the first that the model has. */
export const effortFor = (m: AskModel | undefined, chosen?: string) => {
  const has = m?.efforts ?? [];
  return [chosen, "medium", has[0]].find((e) => e && has.includes(e)) ?? "";
};

function useWidth(query: string) {
  const [is, setIs] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const on = () => setIs(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return is;
}

export default function AskPanel() {
  const { on, ws, known } = useAsk();
  const open = useAskOpen();
  const chat = useChat(ws);
  const docked = useWidth("(min-width: 1400px)");
  useEffect(() => showWorkspace(ws), [ws]);
  // Turned off while it is open: what was said stays readable until the panel is closed.
  const off = known && !on;
  if (!open || !ws || !known || (off && !chat.items.length)) return null;
  if (docked) {
    return (
      <aside className="rq-ask" aria-label="Ask Requara">
        <Panel ws={ws} off={off} title={<h2>Ask Requara</h2>} />
      </aside>
    );
  }
  return (
    <Dialog.Root open onOpenChange={(o) => !o && closeAsk()}>
      <Dialog.Portal>
        <Dialog.Overlay className="rq-overlay" />
        <Dialog.Content className="rq-drawer rq-ask rq-ask--over" aria-describedby={undefined} onOpenAutoFocus={(e) => e.preventDefault()} onCloseAutoFocus={(e) => e.preventDefault()}>
          <Panel ws={ws} off={off} title={<Dialog.Title>Ask Requara</Dialog.Title>} />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Panel({ ws, off, title }: { ws: string; off: boolean; title: ReactNode }) {
  const qc = useQueryClient();
  const chat = useChat(ws);
  const { models, defaultModel } = useAsk();
  const envs = useEnvironments();
  const box = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const [choice, setChoice] = useState(() => loadChoice(ws));
  useEffect(() => setChoice(loadChoice(ws)), [ws]);
  const choose = (c: Partial<typeof choice>) => {
    const next = { ...choice, ...c };
    setChoice(next);
    saveChoice(ws, next);
    box.current?.focus();
  };
  const model = models.find((m) => m.id === choice.model) ?? models.find((m) => m.id === defaultModel) ?? models[0];
  const effort = effortFor(model, choice.effort);

  const requestId = useMatch("/requests/:id")?.params.id ?? "";
  const request = useQuery({ queryKey: ["request", requestId], queryFn: () => get<RequestDoc>(`/api/requests/${requestId}`), enabled: !!requestId }).data;
  const about = request && chat.without !== requestId ? request : undefined;
  const how = (): Asked => ({
    model: model?.id ?? "",
    effort,
    context: { requestId: about?.id, historyId: about && lastResponse.get(about.id), environmentId: envs.data?.activeId || undefined },
  });

  const last = chat.items[chat.items.length - 1];
  const working = last?.role === "assistant" && last.status !== undefined;
  const send = (text: string) => {
    if (!text.trim() || working || off || !model) return;
    setChat(ws, { text: "" });
    pinned.current = true;
    void ask(ws, text.trim(), how());
  };
  // The chat was refused because it is off now: the panel learns it from the server.
  const refused = last?.role === "assistant" && last.error?.code === "403";
  useEffect(() => {
    if (refused) qc.invalidateQueries({ queryKey: ["ask", ws] });
  }, [refused, qc, ws]);

  // The cursor goes to the text box when the panel opens and when a question is filled in.
  useEffect(() => {
    const focus = () => {
      const el = box.current;
      el?.focus();
      el?.setSelectionRange(el.value.length, el.value.length);
    };
    const later = () => setTimeout(focus);
    later();
    window.addEventListener(FOCUS_ASK, later);
    return () => window.removeEventListener(FOCUS_ASK, later);
  }, []);
  // 2 to 6 lines, by what is typed.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "0";
    el.style.height = `${Math.min(Math.max(el.scrollHeight, 48), 128)}px`;
  }, [chat.text]);
  // The newest text stays in view, unless the person scrolled up to read.
  const pinned = useRef(true);
  useLayoutEffect(() => {
    const el = log.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [chat.items]);

  return (
    <>
      <header>
        {title}
        <IconButton label="New chat" icon={<SquarePen />} disabled={!chat.items.length} onClick={() => (newChat(ws), box.current?.focus())} />
        <IconButton label="Close (⌘J)" aria-label="Close" icon={<X />} onClick={closeAsk} />
      </header>
      <div className="rq-ask-log" ref={log} tabIndex={-1} onScroll={(e) => (pinned.current = e.currentTarget.scrollHeight - e.currentTarget.clientHeight - e.currentTarget.scrollTop < 24)}>
        {chat.items.length === 0 && <Empty request={about?.name} onPick={(text) => (setChat(ws, { text }), box.current?.focus())} />}
        {chat.items.map((i, n) =>
          i.role === "user" ? (
            <div key={n} className="rq-ask-you">
              <span className="rq-sr-only">You: </span>
              {i.text}
            </div>
          ) : (
            <AnswerView key={n} answer={i} ws={ws} last={n === chat.items.length - 1} onAgain={off ? undefined : () => askAgain(ws, how())} onPreview={off ? undefined : (t) => send(`Make a new preview of this change: ${t}`)} />
          ),
        )}
        {off && (
          <div className="rq-ask-msg rq-ask-msg--warn" role="status">
            <CircleAlert aria-hidden />
            <div>An admin turned Ask Requara off. You can read this chat until you close it.</div>
          </div>
        )}
      </div>
      <div className="rq-ask-foot">
        <div className="rq-ask-box">
          {about && !off && (
            <span className="rq-ask-ctx">
              <b style={{ color: methodColor[about.method] }}>{about.kind === "websocket" ? "WS" : shortMethod(about.method)}</b>
              <span>
                {about.name}
                {lastResponse.get(about.id) ? " and its last response" : ""}
              </span>
              <button type="button" aria-label={`Don't include ${about.name}`} onClick={() => (setChat(ws, { without: about.id }), box.current?.focus())}>
                <X />
              </button>
            </span>
          )}
          <div className="rq-ask-line">
            <textarea
              ref={box}
              aria-label="Ask about this workspace"
              placeholder={off ? "Ask Requara is off" : "Ask or describe a change"}
              disabled={off}
              value={chat.text}
              onChange={(e) => setChat(ws, { text: e.target.value })}
              onKeyDown={(e) => {
                if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
                e.preventDefault();
                // Not the page's own ⌘Enter, which sends the open request.
                e.stopPropagation();
                e.nativeEvent.stopImmediatePropagation();
                send(chat.text);
              }}
            />
            {working ? (
              <Button aria-label="Stop" icon={<Square />} onClick={() => (stop(ws), box.current?.focus())} />
            ) : (
              <Button variant="primary" aria-label="Ask" icon={<ArrowUp />} disabled={off || !chat.text.trim()} onClick={() => (send(chat.text), box.current?.focus())} />
            )}
          </div>
        </div>
        {!off && model && (
          <div className="rq-ask-how">
            {models.length > 1 ? (
              <Pick name="Model" value={model.id} text={model.name} width="box" onPick={(id) => choose({ model: id })} label={<><Lock aria-hidden />Provided by your organization</>} items={models.map((m) => ({ id: m.id, text: m.name, end: m.id === defaultModel ? "Default" : "" }))} />
            ) : (
              <span className="rq-ask-only">{model.name}</span>
            )}
            {effort && <Pick name="Effort" value={effort} text={`${EFFORT[effort] ?? effort} effort`} onPick={(e) => choose({ effort: e })} label="Higher is slower, costs more" items={model.efforts.map((e) => ({ id: e, text: EFFORT[e] ?? e, end: "" }))} />}
          </div>
        )}
        {/* Said when the workspace, and with it the model, changes. */}
        <span role="status" className="rq-sr-only">
          {model && !off ? `This workspace uses ${model.name}` : ""}
        </span>
      </div>
    </>
  );
}

/** A button under the text box with a menu above it. */
function Pick({ name, value, text, label, items, onPick, width }: { name: string; value: string; text: string; label: ReactNode; items: { id: string; text: string; end: string }[]; onPick: (id: string) => void; width?: "box" }) {
  return (
    <DM.Root modal={false}>
      <DM.Trigger asChild>
        <button type="button" className="rq-ask-pick" aria-label={`${name}: ${text}. Change`}>
          <span>{text}</span>
          <ChevronDown aria-hidden />
        </button>
      </DM.Trigger>
      <DM.Portal>
        {/* The text box takes the focus after a choice, not the button. */}
        <DM.Content className={width === "box" ? "rq-menu rq-ask-models" : "rq-menu rq-ask-efforts"} side="top" align="start" sideOffset={6} collisionPadding={12} aria-label={name}>
          <DM.Label className="rq-menu-label rq-ask-label">{label}</DM.Label>
          <DM.RadioGroup value={value} onValueChange={onPick}>
            {items.map((i) => (
              <DM.RadioItem key={i.id} value={i.id} className="rq-menu-item">
                <Check style={{ visibility: i.id === value ? "visible" : "hidden" }} />
                <span className="rq-menu-text">{i.text}</span>
                {i.end && <span className="rq-menu-end">{i.end}</span>}
              </DM.RadioItem>
            ))}
          </DM.RadioGroup>
        </DM.Content>
      </DM.Portal>
    </DM.Root>
  );
}

function Empty({ request, onPick }: { request?: string; onPick: (text: string) => void }) {
  const ideas = [request ? `What does ${request} do?` : "What is in this workspace?", "Which requests have no tests?", "Add a request that lists users"];
  return (
    <div className="rq-ask-empty">
      <b>Ask about this workspace</b>
      <p>It reads your requests, environments and History. You approve every change before it happens. Secret values are never sent.</p>
      {ideas.map((t) => (
        <button key={t} type="button" onClick={() => onPick(t)}>
          {t}
        </button>
      ))}
    </div>
  );
}

// These don't get better by asking again: someone has to change something first.
const FINAL = ["key_refused", "no_credit", "no_model", "no_tools", "bad_address", "too_long", "refused", "too_many_steps", "masking", "400", "403"];

function AnswerView({ answer: a, ws, last, onAgain, onPreview }: { answer: Answer; ws: string; last: boolean; onAgain?: () => void; onPreview?: (title: string) => void }) {
  const [reading, setReading] = useState(false);
  return (
    <div className="rq-ask-answer">
      <span className="rq-sr-only">Ask Requara: </span>
      {a.reads.length > 0 && (
        <div className="rq-ask-reads">
          <button type="button" aria-expanded={reading} onClick={() => setReading(!reading)}>
            <ChevronRight aria-hidden />
            Read {a.reads.length} {a.reads.length === 1 ? "item" : "items"}
          </button>
          {reading && (
            <ul>
              {a.reads.map((r, i) => (
                <li key={i}>
                  {r.method && <b style={{ color: methodColor[r.method] }}>{shortMethod(r.method)}</b>}
                  <span>{r.label}</span>
                  <span>{r.detail}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      {a.text && <Text text={a.text} />}
      {a.changes.map((c, i) => (
        <ChangeCard key={i} ws={ws} proposed={c} onPreview={onPreview} />
      ))}
      {a.status !== undefined && (
        <div className="rq-ask-working" role="status">
          <Spin size="small" />
          {a.status}
        </div>
      )}
      {a.cut && <p className="rq-ask-quiet">The answer reached its longest length.</p>}
      {a.stopped && <p className="rq-ask-quiet">You stopped this answer.</p>}
      {a.error && (
        <div className="rq-ask-msg rq-ask-msg--err" role="alert">
          <CircleAlert aria-hidden />
          <div>
            {a.error.message}
            {last && onAgain && !FINAL.includes(a.error.code) && (
              <button type="button" className="rq-ask-link" onClick={onAgain}>
                Try again
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

// ----- the answer's text: paragraphs, lists, `code`, **bold** and code blocks -----

function inline(t: string): ReactNode[] {
  return t.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/).map((p, i) => {
    if (i % 2 === 0) return p;
    return p[0] === "`" ? <code key={i}>{p.slice(1, -1)}</code> : <strong key={i}>{inline(p.slice(2, -2))}</strong>;
  });
}

const lines = (l: string[]) =>
  l.map((t, i) => (
    <Fragment key={i}>
      {i > 0 && <br />}
      {inline(t)}
    </Fragment>
  ));

const BULLET = /^\s*[-*•]\s+/;
const NUMBER = /^\s*\d+[.)]\s+/;

export function Text({ text }: { text: string }) {
  const out: ReactNode[] = [];
  // Every second part is a code block; one that is still being written has no end yet.
  text.split(/^```.*$/m).forEach((part, n) => {
    if (n % 2) return void out.push(<pre key={`c${n}`}>{part.replace(/^\n|\n$/g, "")}</pre>);
    let kind = "";
    let rows: string[] = [];
    const flush = () => {
      const k = `${n}.${out.length}`;
      if (rows.length) out.push(kind === "ul" ? <ul key={k}>{rows.map((r, i) => <li key={i}>{inline(r)}</li>)}</ul> : kind === "ol" ? <ol key={k}>{rows.map((r, i) => <li key={i}>{inline(r)}</li>)}</ol> : <p key={k}>{lines(rows)}</p>);
      rows = [];
    };
    for (const line of part.split("\n")) {
      const next = BULLET.test(line) ? "ul" : NUMBER.test(line) ? "ol" : line.trim() ? "p" : "";
      if (next !== kind) flush();
      kind = next;
      if (next) rows.push(next === "p" ? line.replace(/^#+\s+/, "") : line.replace(next === "ul" ? BULLET : NUMBER, ""));
    }
    flush();
  });
  return <div className="rq-ask-text">{out}</div>;
}
