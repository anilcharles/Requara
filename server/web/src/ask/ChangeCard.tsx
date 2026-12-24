import { useQueryClient } from "@tanstack/react-query";
import { Check, CircleAlert, X } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { type AskApplied } from "../api";
import { methodColor, shortMethod } from "../lib";
import { drafts } from "../pages/requests/drafts";
import { Button } from "../ui";
import { applyChange, cancelChange, type Proposed } from "./store";

const Method = ({ m }: { m?: string }) => (m ? <b className="rq-ask-m" style={{ color: methodColor[m] }}>{shortMethod(m)}</b> : null);

/** What an applied change can be looked at in. */
function where(d: AskApplied): [label: string, path: string] | undefined {
  if (d.historyId) return ["Open History", "/history"];
  if (d.requestId) return ["Open request", `/requests/${d.requestId}`];
  if (d.collectionId) return ["Open collection", `/collections/${d.collectionId}`];
  if (d.environmentId) return ["Open environment", `/environments/${d.environmentId}`];
}

/** One proposed change: what it does, old and new, and its own Apply. Nothing is written before that click. */
export default function ChangeCard({ ws, proposed: { change: c, state }, onPreview }: { ws: string; proposed: Proposed; onPreview?: (title: string) => void }) {
  const qc = useQueryClient();
  const nav = useNavigate();
  const result = useRef<HTMLDivElement>(null);
  // The buttons that had the focus are gone after Apply or Cancel; the result takes it.
  const acted = useRef(false);
  useEffect(() => {
    if (acted.current && state.is !== "applying") {
      acted.current = false;
      result.current?.focus({ preventScroll: true });
    }
  }, [state]);
  const apply = async () => {
    acted.current = true;
    if (await applyChange(ws, c)) await qc.invalidateQueries();
  };
  const cancel = () => {
    acted.current = true;
    cancelChange(ws, c);
  };
  const box = (tone: string, icon: ReactNode, children: ReactNode) => (
    <div ref={result} tabIndex={-1} role={tone === "err" ? "alert" : "status"} className={`rq-ask-result rq-ask-result--${tone}`}>
      {icon}
      <div>{children}</div>
    </div>
  );
  const buttons = (again = false) => (
    <div className="rq-ask-act">
      <em>{state.is === "applying" ? "Applying" : again ? "" : c.note}</em>
      <Button disabled={state.is === "applying"} onClick={cancel}>
        Cancel
      </Button>
      <Button variant="primary" className={c.danger ? "rq-ask-danger" : ""} loading={state.is === "applying"} onClick={apply}>
        {again ? "Try again" : "Apply"}
      </Button>
    </div>
  );
  let foot: ReactNode;
  if (state.is === "applied") {
    const at = where(state.done);
    foot = box(
      "ok",
      <Check aria-hidden />,
      <>
        <b>Applied.</b> {state.done.summary}{" "}
        {at && (
          <button type="button" className="rq-ask-link" onClick={() => nav(at[1])}>
            {at[0]}
          </button>
        )}
        {state.done.requestId && !state.done.historyId && drafts.has(state.done.requestId) && <div>This request also has unsaved edits. Saving them replaces this change.</div>}
      </>,
    );
  } else if (state.is === "cancelled") foot = box("off", <X aria-hidden />, "Cancelled. Nothing changed.");
  else if (state.is === "outdated")
    foot = box(
      "warn",
      <CircleAlert aria-hidden />,
      <>
        <b>Not applied.</b> It was changed after this preview.{" "}
        {onPreview && (
          <button type="button" className="rq-ask-link" onClick={() => onPreview(c.title)}>
            Make a new preview
          </button>
        )}
      </>,
    );
  else if (state.is === "failed")
    foot = (
      <>
        {box(
          "err",
          <CircleAlert aria-hidden />,
          <>
            {!state.unsure && <b>Not applied. </b>}
            {state.message}
          </>,
        )}
        {state.again && buttons(true)}
      </>
    );
  else foot = buttons();
  return (
    <div className={`rq-ask-change${state.is === "cancelled" ? " is-off" : ""}`} role="group" aria-label={`Change: ${c.title}`}>
      <div className="rq-ask-change-head">
        <b>{c.title}</b>
        {(c.method || c.target) && (
          <span>
            <Method m={c.method} />
            {c.target}
          </span>
        )}
      </div>
      {c.rows.length > 0 && (
        <dl>
          {c.rows.map((r, i) => (
            <div key={i}>
              <dt>{r.label}</dt>
              <dd>
                {r.old && (
                  <del>
                    <span className="rq-sr-only">Before: </span>
                    {r.old}
                  </del>
                )}
                {(r.new || r.method) && (
                  <ins>
                    {r.old && <span className="rq-sr-only">After: </span>}
                    {r.method && (
                      <>
                        <Method m={r.method} />{" "}
                      </>
                    )}
                    {r.new}
                  </ins>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      {foot}
    </div>
  );
}
