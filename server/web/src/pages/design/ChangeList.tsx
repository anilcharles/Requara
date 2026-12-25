// A list of differences between two documents, as Design shows them.
import type { Change } from "../../api";

const sign = (kind: string) => (kind === "added" ? "+" : kind === "removed" ? "−" : "~");
const signColor = (kind: string, breaking: boolean) => (breaking || kind === "removed" ? "var(--rq-err)" : kind === "added" ? "var(--rq-ok-text)" : "var(--rq-warn)");

export function ChangeList({ changes }: { changes: Change[] }) {
  return (
    <ul className="rq-changes">
      {changes.map((c, i) => (
        <li key={i}>
          <span aria-hidden className="rq-mono" style={{ fontWeight: 700, color: signColor(c.kind, c.breaking) }}>{sign(c.kind)}</span>
          <div style={{ minWidth: 0, overflowWrap: "anywhere" }}>
            {c.text}
            {c.operation && <div className="rq-mono" style={{ fontSize: 12, color: "var(--rq-text-muted)" }}>{c.operation}</div>}
          </div>
        </li>
      ))}
    </ul>
  );
}
