import { ArrowDownOutlined, ArrowUpOutlined, DeleteOutlined, InfoCircleOutlined } from "../../ui/icons";
import { useQuery } from "@tanstack/react-query";
import { App, Button, Empty, Input, Space, Tag, theme, Typography } from "../../ui/kit";
import dayjs from "dayjs";
import { useEffect, useRef, useState } from "react";
import { get, type RequestDoc, type Variable, type WsMessage } from "../../api";
import { mono } from "../../components/bits";
import CodeEditor from "../../components/CodeEditor";
import { newId } from "../../personal/db";
import { useEnvironments } from "../../shell/session";
import { PHONE, useMedia } from "../../ui/useMedia";

type LogLine = { dir: "out" | "in" | "info" | "error"; data: string; at: number };

/** A WebSocket request: connect from the browser, send and receive messages. */
export default function WebSocketPanel({ draft, set, readOnly, onSave }: { draft: RequestDoc; set: (p: Partial<RequestDoc>) => void; readOnly?: boolean; onSave?: () => void }) {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const envs = useEnvironments();
  const phone = useMedia(PHONE);
  const activeId = envs.data?.activeId;
  // The active environment's variables fill in {{name}}: not the secret ones, nor those switched off.
  const vars = useQuery({ queryKey: ["variables", activeId], queryFn: () => get<Variable[]>(`/api/environments/${activeId}/variables`), enabled: !!activeId });
  const sub = (s: string) => s.replace(/\{\{\s*([^}\s]+)\s*\}\}/g, (m, k) => vars.data?.find((v) => v.key === k && v.enabled && v.kind !== "secret")?.value ?? m);
  const [ws, setWs] = useState<WebSocket | null>(null);
  const [state, setState] = useState<"closed" | "connecting" | "open">("closed");
  const [log, setLog] = useState<LogLine[]>([]);
  const [compose, setCompose] = useState("");
  const [filter, setFilter] = useState("");
  const [hot, setHot] = useState(""); // the saved message under the pointer or focus: it shows its Delete
  const add = (l: Omit<LogLine, "at">) => setLog((x) => [...x.slice(-999), { ...l, at: Date.now() }]);
  const logEnd = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    logEnd.current?.scrollIntoView({ block: "nearest" }); // returns a Promise in newer browsers; don't hand it to React
  }, [log.length]);
  useEffect(() => () => ws?.close(), [ws]);

  const protocolText = draft.headers.filter((h) => h.enabled && h.key.toLowerCase() === "sec-websocket-protocol").map((h) => h.value).join(", ");
  const protocols = protocolText.split(",").map((p) => p.trim()).filter(Boolean);
  const connect = () => {
    const url = sub(draft.url);
    if (!/^wss?:\/\//.test(url)) return message.info("A WebSocket URL starts with ws:// or wss://");
    try {
      const s = new WebSocket(url, protocols.length ? protocols : undefined);
      setState("connecting");
      add({ dir: "info", data: `Connecting to ${url}` });
      s.onopen = () => (setState("open"), add({ dir: "info", data: `Connected${s.protocol ? ` (protocol ${s.protocol})` : ""}` }));
      s.onmessage = (e) => add({ dir: "in", data: typeof e.data === "string" ? e.data : `(binary, ${(e.data as Blob).size ?? 0} bytes)` });
      s.onerror = () => add({ dir: "error", data: "Connection error" });
      s.onclose = (e) => (setState("closed"), add({ dir: "info", data: `Disconnected (${e.code}${e.reason ? ` ${e.reason}` : ""})` }));
      setWs(s);
    } catch (e) {
      add({ dir: "error", data: (e as Error).message });
    }
  };
  const send = () => {
    if (!ws || state !== "open" || !compose) return;
    const data = sub(compose);
    ws.send(data);
    add({ dir: "out", data });
  };
  const saveMessage = () => {
    const name = compose.trim().slice(0, 40) || "Message";
    set({ messages: [...(draft.messages ?? []), { id: newId(), name, body: compose }] });
  };
  const messages: WsMessage[] = draft.messages ?? [];
  const shown = filter ? log.filter((l) => l.data.toLowerCase().includes(filter.toLowerCase())) : log;

  return (
    <div style={{ flex: 1, display: "flex", flexDirection: "column", minHeight: 0, padding: phone ? "12px 16px" : "16px 24px", gap: 12, overflowY: phone ? "auto" : undefined }}>
      <div style={{ display: "flex", flexWrap: phone ? "wrap" : undefined, gap: 8 }}>
        <Input size="large" value={draft.url} disabled={readOnly || state !== "closed"} onChange={(e) => set({ url: e.target.value })} onPressEnter={connect} placeholder="wss://echo.websocket.org" aria-label="WebSocket URL" style={{ ...mono, flex: phone ? "1 1 100%" : 1 }} prefix={<Tag color="purple">WS</Tag>} />
        {state === "closed" ? (
          <Button size="large" type="primary" onClick={connect} style={{ width: 120 }}>
            Connect
          </Button>
        ) : (
          // Stays live while connecting: a server that never answers can be given up on.
          <Button size="large" danger onClick={() => ws?.close()} style={{ width: 120 }}>
            Disconnect
          </Button>
        )}
      </div>
      <Input
        addonBefore="Subprotocols"
        disabled={readOnly || state !== "closed"}
        placeholder="graphql-ws, v1.chat (optional)"
        aria-label="Subprotocols"
        value={protocolText}
        onChange={(e) =>
          set({
            headers: [...draft.headers.filter((h) => h.key.toLowerCase() !== "sec-websocket-protocol"), ...(e.target.value ? [{ key: "Sec-WebSocket-Protocol", value: e.target.value, enabled: true }] : [])],
          })
        }
      />
      <div style={{ display: "flex", flexDirection: phone ? "column" : "row", gap: 12, minHeight: 180, flex: phone ? "none" : undefined }}>
        <div style={{ flex: phone ? "none" : 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ flex: phone ? "none" : 1, height: phone ? 140 : undefined, minHeight: 120, border: `1px solid ${token.colorBorder}`, borderRadius: 8, overflow: "hidden" }}>
            <CodeEditor path={`requara://ws/${draft.id}.json`} language={compose.trim().startsWith("{") ? "json" : "plaintext"} value={compose} onChange={setCompose} onSubmit={send} onSave={onSave} />
          </div>
          <Space>
            <Button type="primary" disabled={state !== "open" || !compose} onClick={send}>
              Send
            </Button>
            <Button disabled={!compose || readOnly} onClick={saveMessage}>
              Save message
            </Button>
          </Space>
        </div>
        <div style={{ width: phone ? "auto" : 240, boxSizing: "border-box", border: `1px solid ${token.colorSplit}`, borderRadius: 8, padding: 8, overflow: "auto" }}>
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            Saved messages
          </Typography.Text>
          {messages.length === 0 && <div style={{ fontSize: 12, color: token.colorTextTertiary, marginTop: 6 }}>Save messages you send often.</div>}
          {messages.map((m) => (
            <div key={m.id} className="requara-row" style={{ display: "flex", alignItems: "center", gap: 6, padding: "4px 6px", borderRadius: 6, cursor: "pointer" }} onClick={() => setCompose(m.body)} onMouseEnter={() => setHot(m.id)} onMouseLeave={() => setHot("")} onFocus={() => setHot(m.id)} onBlur={() => setHot("")}>
              <button type="button" className="rq-link" style={{ flex: 1, minWidth: 0, padding: 0, border: 0, borderRadius: 4, background: "none", color: "inherit", font: "inherit", fontSize: 13, textAlign: "left", textDecoration: "none", cursor: "pointer", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{m.name}</button>
              {!readOnly && (
                <button
                  type="button"
                  className="rq-clear"
                  aria-label={`Delete ${m.name}`}
                  style={{ width: 16, height: 16, margin: 0, color: "inherit", opacity: hot === m.id ? 1 : 0 }}
                  onClick={(e) => {
                    e.stopPropagation();
                    set({ messages: messages.filter((x) => x.id !== m.id) });
                  }}
                >
                  <DeleteOutlined />
                </button>
              )}
            </div>
          ))}
        </div>
      </div>
      <div style={{ display: "flex", flexWrap: phone ? "wrap" : undefined, alignItems: "center", gap: 8 }}>
        <Typography.Text strong>Messages</Typography.Text>
        <Tag color={state === "open" ? "success" : state === "connecting" ? "processing" : "default"}>{state === "open" ? "Connected" : state === "connecting" ? "Connecting" : "Not connected"}</Tag>
        <div style={{ flex: 1 }} />
        <Input size="small" allowClear placeholder="Search messages" aria-label="Search messages" value={filter} onChange={(e) => setFilter(e.target.value)} style={phone ? { flex: "1 1 160px", width: "auto" } : { width: 200 }} />
        <Button size="small" onClick={() => setLog([])}>
          Clear
        </Button>
      </div>
      <div style={{ flex: 1, minHeight: 160, overflow: "auto", border: `1px solid ${token.colorSplit}`, borderRadius: 8 }}>
        {shown.length === 0 && <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={log.length ? "No messages match" : "Connect, then send a message"} style={{ marginTop: 24 }} />}
        {shown.map((l, i) => (
          <div key={i} style={{ display: "flex", gap: 10, padding: "6px 12px", borderTop: i ? `1px solid ${token.colorSplit}` : undefined, alignItems: "flex-start" }}>
            <span style={{ width: 16, color: l.dir === "out" ? token.colorPrimary : l.dir === "in" ? "var(--rq-ok)" : l.dir === "error" ? token.colorError : token.colorTextTertiary }}>
              {l.dir === "out" ? <ArrowUpOutlined /> : l.dir === "in" ? <ArrowDownOutlined /> : <InfoCircleOutlined />}
            </span>
            <span style={{ ...mono, fontSize: 12, flex: 1, whiteSpace: "pre-wrap", wordBreak: "break-all", color: l.dir === "info" ? token.colorTextSecondary : l.dir === "error" ? token.colorError : undefined }}>{l.data}</span>
            <span style={{ fontSize: 11, color: token.colorTextTertiary }}>{dayjs(l.at).format("HH:mm:ss.SSS")}</span>
          </div>
        ))}
        <div ref={logEnd} />
      </div>
    </div>
  );
}
