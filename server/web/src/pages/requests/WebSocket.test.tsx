import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RequestDoc } from "../../api";
import { json, requestDoc, signedInMe, stubFetch } from "../../test/helpers";
import { App } from "../../ui/kit";
import WebSocketPanel from "./WebSocket";

vi.mock("../../components/CodeEditor", () => ({
  default: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => <textarea aria-label="Message" value={value} onChange={(e) => onChange(e.target.value)} />,
}));

/** Stands in for the browser's WebSocket: the test opens it, answers and closes it. */
class FakeSocket {
  static last: FakeSocket;
  onopen = () => {};
  onmessage = (_: { data: unknown }) => {};
  onerror = () => {};
  onclose = (_: { code: number; reason: string }) => {};
  sent: string[] = [];
  protocol = "";
  constructor(public url: string, public protocols?: string[]) {
    FakeSocket.last = this;
  }
  send(d: string) {
    this.sent.push(d);
  }
  close() {
    this.onclose({ code: 1000, reason: "" });
  }
}

let doc: RequestDoc;
function Panel({ start, readOnly }: { start: RequestDoc; readOnly?: boolean }) {
  const [d, setD] = useState(start);
  doc = d;
  return <WebSocketPanel draft={d} set={(p) => setD((x) => ({ ...x, ...p }))} readOnly={readOnly} />;
}
function open(over: Partial<RequestDoc> = {}, readOnly = false) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <App><Panel start={requestDoc({ kind: "websocket", url: "wss://x.test/live", ...over })} readOnly={readOnly} /></App>
    </QueryClientProvider>,
  );
}
const button = (name: string) => screen.getByRole("button", { name });
const connect = () => (fireEvent.click(button("Connect")), FakeSocket.last);

beforeEach(() => {
  vi.stubGlobal("WebSocket", FakeSocket);
  Element.prototype.scrollIntoView = () => {};
  stubFetch({
    "GET /api/me": signedInMe(),
    "GET /api/environments": json({ items: [{ id: "env1", name: "Dev" }], activeId: "env1" }),
    "GET /api/environments/env1/variables": json([{ key: "who", value: "ada", kind: "default", enabled: true }, { key: "pw", value: "x", kind: "secret", enabled: true }, { key: "off", value: "y", kind: "default", enabled: false }]),
  });
});

describe("WebSocket request", () => {
  it("connects, sends and shows messages both ways, then disconnects", async () => {
    open();
    const s = connect();
    expect(s.url).toBe("wss://x.test/live");
    expect(screen.getByText("Connecting")).toBeTruthy();
    act(() => s.onopen());
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "hello" } });
    fireEvent.click(button("Send"));
    expect(s.sent).toEqual(["hello"]);
    act(() => s.onmessage({ data: "hi back" }));
    expect(screen.getByText("hi back")).toBeTruthy();
    fireEvent.click(button("Disconnect"));
    expect(screen.getByText("Not connected")).toBeTruthy();
    expect(screen.getByText("Disconnected (1000)")).toBeTruthy();
  });

  it("can give up on a server that never answers", () => {
    open();
    connect();
    expect(button("Disconnect").hasAttribute("disabled")).toBe(false);
    fireEvent.click(button("Disconnect"));
    expect(screen.getByText("Not connected")).toBeTruthy();
  });

  it("refuses a URL that isn't ws:// or wss://", async () => {
    open({ url: "https://x.test" });
    fireEvent.click(button("Connect"));
    expect(await screen.findByText("A WebSocket URL starts with ws:// or wss://")).toBeTruthy();
  });

  it("fills in variables, but never a secret one or one that is switched off", async () => {
    open({ url: "wss://x.test/{{who}}?p={{pw}}&o={{off}}" });
    await vi.waitFor(() => expect(connectUrl()).toBe("wss://x.test/ada?p={{pw}}&o={{off}}"));
  });
  function connectUrl() {
    const s = connect();
    act(() => s.close());
    return s.url;
  }

  it("takes more than one subprotocol, typed with commas", () => {
    open();
    const box = screen.getByLabelText<HTMLInputElement>("Subprotocols");
    for (const v of ["graphql-ws", "graphql-ws,", "graphql-ws, ", "graphql-ws, v1.chat"]) {
      fireEvent.change(box, { target: { value: v } });
      expect(box.value).toBe(v);
    }
    expect(doc.headers).toEqual([{ key: "Sec-WebSocket-Protocol", value: "graphql-ws, v1.chat", enabled: true }]);
    expect(connect().protocols).toEqual(["graphql-ws", "v1.chat"]);
  });

  it("saves a message over plain http, where the browser has no crypto.randomUUID", () => {
    vi.stubGlobal("crypto", { getRandomValues: crypto.getRandomValues.bind(crypto) });
    open();
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "ping" } });
    fireEvent.click(button("Save message"));
    expect(doc.messages).toMatchObject([{ id: expect.any(String), name: "ping", body: "ping" }]);
  });

  it("keeps messages: save, use again and delete, all as buttons", () => {
    open();
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "ping" } });
    fireEvent.click(button("Save message"));
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "" } });
    fireEvent.click(button("ping"));
    expect(screen.getByLabelText<HTMLTextAreaElement>("Message").value).toBe("ping");
    fireEvent.click(button("Delete ping"));
    expect(doc.messages).toEqual([]);
  });

  it("a search with no hits says so, instead of asking to connect", () => {
    open();
    expect(screen.getByText("Connect, then send a message")).toBeTruthy();
    connect();
    fireEvent.change(screen.getByLabelText("Search messages"), { target: { value: "zzz" } });
    expect(screen.getByText("No messages match")).toBeTruthy();
  });

  it("a viewer can't change the request", () => {
    open({ messages: [{ id: "m1", name: "ping", body: "ping" }] }, true);
    expect(screen.getByLabelText<HTMLInputElement>("WebSocket URL").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Delete ping" })).toBeNull();
  });
});
