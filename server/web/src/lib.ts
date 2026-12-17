import dayjs from "dayjs";
import relativeTime from "dayjs/plugin/relativeTime";

dayjs.extend(relativeTime);

// Method colours: the tokens in ui/tokens.css. PUT, HEAD and OPTIONS are neutral (decision C7).
export const methodColor: Record<string, string> = {
  GET: "var(--rq-m-get)",
  POST: "var(--rq-m-post)",
  PUT: "var(--rq-dim)",
  PATCH: "var(--rq-m-patch)",
  DELETE: "var(--rq-m-delete)",
  HEAD: "var(--rq-dim)",
  OPTIONS: "var(--rq-dim)",
};

export const shortMethod = (m: string) => (m === "DELETE" ? "DEL" : m === "OPTIONS" ? "OPT" : m);

export function timeAgo(iso: string | null | undefined): string {
  if (!iso) return "—";
  const d = dayjs(iso);
  if (dayjs().diff(d, "day") >= 7) return d.format("MMM D");
  if (dayjs().diff(d, "day") >= 1) return d.isSame(dayjs().subtract(1, "day"), "day") ? "Yesterday" : d.fromNow();
  return d.fromNow();
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(2)} KB`;
  return `${(n / 1024 / 1024).toFixed(2)} MB`;
}

export function compactNumber(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 10_000 ? 0 : 1)}K`;
  return String(n);
}

/**
 * Valid JSON indented like JSON.stringify(value, null, 2), but with every number and key as it was
 * written: going through JSON.parse turns the id 9007199254740993 into 9007199254740992, 1.0 into 1,
 * and drops a repeated key.
 */
export function indentJson(json: string): string {
  const tokens = json.match(/"(?:[^"\\]|\\.)*"|[{}[\],:]|[^\s{}[\],:"]+/g) ?? [];
  const out: string[] = [];
  let depth = 0;
  const line = () => "\n" + "  ".repeat(depth);
  tokens.forEach((t, i) => {
    if (t === "{" || t === "[") {
      depth++;
      out.push(t);
      if (tokens[i + 1] !== "}" && tokens[i + 1] !== "]") out.push(line());
    } else if (t === "}" || t === "]") {
      depth--;
      if (tokens[i - 1] !== "{" && tokens[i - 1] !== "[") out.push(line());
      out.push(t);
    } else if (t === ",") out.push(",", line());
    else if (t === ":") out.push(": ");
    else out.push(t[0] === '"' ? JSON.stringify(JSON.parse(t)) : t);
  });
  return out.join("");
}

export function prettyBody(body: string): { text: string; language: string } {
  const t = body.trim();
  if (t.startsWith("{") || t.startsWith("[")) {
    try {
      JSON.parse(t); // throws when it isn't JSON
      return { text: indentJson(t), language: "json" };
    } catch {
      /* fall through */
    }
  }
  if (t.startsWith("<")) return { text: body, language: "html" };
  return { text: body, language: "plaintext" };
}

// The one status colour rule (decision.md 8.6, color.md 7, #513): 2xx ok, 3xx dim, every 4xx amber
// (404 included), 5xx and a failed send (0) red. Every place that shows a status uses this.
export type StatusTone = "success" | "default" | "warning" | "error";
export function statusTone(status: number): StatusTone {
  if (status === 0) return "error";
  if (status < 300) return "success";
  if (status < 400) return "default";
  if (status < 500) return "warning";
  return "error";
}
const STATUS_TONE_COLOR: Record<StatusTone, string> = {
  success: "var(--rq-ok)",
  default: "var(--rq-dim)",
  warning: "var(--rq-warn)",
  error: "var(--rq-err)",
};
export const statusColor = (status: number) => STATUS_TONE_COLOR[statusTone(status)];
// Text in the status colour. A 2xx text uses --rq-ok-text (AA on a hovered row in light, #672); the dot keeps statusColor.
export const statusTextColor = (status: number) => (statusTone(status) === "success" ? "var(--rq-ok-text)" : statusColor(status));

export const pluralize = (n: number, one: string, many = one + "s") => `${n} ${n === 1 ? one : many}`;
