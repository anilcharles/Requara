import { SearchOutlined } from "../ui/icons";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Drawer, Input, Select, Space, Spin, Table, theme, Typography, type ColumnsType } from "../ui/kit";
import dayjs from "dayjs";
import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { ApiError, del, get, type HistoryItem, type SendResult } from "../api";
import { Method, mono, PageHeader, StatusTag } from "../components/bits";
import { useEnvironments } from "../shell/session";
import ResponsePane from "./requests/ResponsePane";
import { methodColor, shortMethod } from "../lib";
import { PHONE, useMedia } from "../ui/useMedia";

function dayLabel(d: string) {
  const x = dayjs(d);
  if (x.isSame(dayjs(), "day")) return "Today";
  if (x.isSame(dayjs().subtract(1, "day"), "day")) return "Yesterday";
  return x.format("dddd, MMM D");
}

/** A server reason as a sentence: it usually comes without the full stop. */
const sentence = (s: string) => (/[.!?]$/.test(s.trim()) ? s.trim() : `${s.trim()}.`);

export default function History() {
  const { token } = theme.useToken();
  const { message, modal } = App.useApp();
  const nav = useNavigate();
  const qc = useQueryClient();
  const envs = useEnvironments();
  const phone = useMedia(PHONE); // Method, Duration and Environment move under the URL
  const [q, setQ] = useState("");
  const [method, setMethod] = useState("");
  const [status, setStatus] = useState("");
  const [env, setEnv] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const list = useQuery({
    queryKey: ["history", q, method, status, env],
    queryFn: () => get<HistoryItem[]>(`/api/history?q=${encodeURIComponent(q)}&method=${method}&status=${status}&env=${encodeURIComponent(env)}`),
  });
  const detail = useQuery({ queryKey: ["history-item", open], queryFn: () => get<{ requestId: string | null; result: SendResult }>(`/api/history/${open}`), enabled: !!open });
  const clear = useMutation({ mutationFn: () => del("/api/history"), onSuccess: () => qc.invalidateQueries({ queryKey: ["history"] }), onError: (e: Error) => message.error(`Couldn't clear your history. ${sentence(e.message)}`) });
  const filtered = !!(q.trim() || method || status || env);
  const clearFilters = () => (setQ(""), setMethod(""), setStatus(""), setEnv(""));

  // Group rows by day, with a header row per day.
  const rows: (HistoryItem & { header?: string })[] = [];
  let last = "";
  for (const h of list.data ?? []) {
    const label = dayLabel(h.createdAt);
    if (label !== last) rows.push({ ...h, id: "h-" + label, header: label });
    last = label;
    rows.push(h);
  }

  return (
    <div style={{ padding: "28px var(--rq-page-x) 32px" }}>
      <PageHeader
        title="History"
        subtitle="Requests you sent from this workspace. Variables marked Secret and auth credentials are redacted before they're stored. Secrets typed straight into headers, the query or the body are not, and neither are short values."
        extra={
          <Button
            // A filter that matches nothing doesn't mean the history is empty.
            disabled={!list.data || (!list.data.length && !filtered)}
            onClick={() => modal.confirm({ title: "Clear your history?", content: "This deletes every request you sent, with stored responses.", okText: "Clear", okButtonProps: { danger: true }, onOk: () => clear.mutateAsync().catch(() => {}) })}
          >
            Clear history
          </Button>
        }
      />
      {/* One row down to 1024 px: the search gives up width (320 down to 200) before anything wraps. */}
      <Space style={{ display: "flex", marginBottom: 16 }} wrap>
        <Input prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />} placeholder="Filter by URL or status" allowClear style={{ flex: "1 1 200px", minWidth: 200, maxWidth: 320 }} value={q} onChange={(e) => setQ(e.target.value)} />
        <Select value={method} onChange={setMethod} style={{ width: 140 }} options={[{ value: "", label: "All methods" }, ...["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"].map((m) => ({ value: m, label: m }))]} />
        <Select value={status} onChange={setStatus} style={{ width: 140 }} options={[{ value: "", label: "All statuses" }, { value: "2xx", label: "2xx" }, { value: "3xx", label: "3xx" }, { value: "4xx", label: "4xx" }, { value: "5xx", label: "5xx" }, { value: "error", label: "Failed to send" }]} />
        <Select value={env} onChange={setEnv} style={{ width: 160 }} options={[{ value: "", label: "All environments" }, ...(envs.data?.items.filter((e) => !e.isGlobal).map((e) => ({ value: e.name, label: e.name })) ?? [])]} />
      </Space>
      {list.isError && !list.data ? (
        <Alert type="error" showIcon message="Couldn't load your history" description={list.error?.message} action={<Button size="small" loading={list.isFetching} onClick={() => list.refetch()}>Try again</Button>} />
      ) : <Table
        rowKey="id"
        loading={list.isLoading}
        dataSource={rows}
        pagination={false}
        size="md"
        locale={{
          emptyText: filtered ? (
            <Space size={8}>
              {q.trim() && !method && !status && !env ? `No requests match “${q.trim()}”.` : "No requests match these filters."}
              <Button type="text" size="small" onClick={clearFilters}>Clear filters</Button>
            </Space>
          ) : "Nothing sent yet. Requests you send show up here.",
        }}
        onRow={(r) => (r.header ? {} : { onClick: () => setOpen(r.id), style: { cursor: "pointer" } })}
        columns={[
          {
            title: "Time",
            render: (_, r) =>
              r.header ? { children: <Typography.Text strong style={{ fontSize: 13 }}>{r.header}</Typography.Text>, props: { colSpan: phone ? 3 : 6 } } : <Typography.Text type="secondary" style={{ fontVariantNumeric: "tabular-nums" }}>{dayjs(r.createdAt).format("HH:mm")}</Typography.Text>,
            width: phone ? 60 : 72,
            onCell: (r) => (r.header ? { colSpan: phone ? 3 : 6, style: { background: token.colorFillQuaternary } } : {}),
          },
          ...(phone ? [] : [{ title: "Method", width: 72, render: (_, r) => <Method method={r.method} width="auto" />, onCell: (r) => (r.header ? { colSpan: 0 } : {}) }] satisfies ColumnsType<HistoryItem & { header?: string }>),
          // code-sm (12 / 16), one line: a long URL ends in an ellipsis and shows whole on hover.
          { title: "URL", ellipsis: true, minWidth: 120, tooltip: (r) => r.url, render: (_, r) => (
            <>
              <span title={r.url} style={{ ...mono, fontSize: 12, lineHeight: "16px" }}>{r.url}</span>
              {phone && <Typography.Text type="secondary" style={{ display: "block", fontSize: 12, overflow: "hidden", textOverflow: "ellipsis" }}><Method method={r.method} width="auto" /> {[`${r.durationMs} ms`, r.envName].filter(Boolean).join(" · ")}</Typography.Text>}
            </>
          ), onCell: (r) => (r.header ? { colSpan: 0 } : {}) },
          { title: "Status", width: phone ? 84 : 110, ellipsis: true, tooltip: (r) => (r.status ? String(r.status) : r.error), // A failed send reads "Failed" in the error colour, lined up with the codes; the full error is in the drawer (#509).
          render: (_, r) => (r.status ? <StatusTag status={r.status} /> : <StatusTag status={0} text="Failed" />), onCell: (r) => (r.header ? { colSpan: 0 } : {}) },
          ...(phone ? [] : [{ title: "Duration", width: 90, align: "right", render: (_, r) => <span style={{ fontVariantNumeric: "tabular-nums" }}>{r.durationMs} ms</span>, onCell: (r) => (r.header ? { colSpan: 0 } : {}) },
          { title: "Environment", width: 120, align: "right", ellipsis: true, tooltip: (r) => r.envName, render: (_, r) => <Typography.Text type="secondary">{r.envName}</Typography.Text>, onCell: (r) => (r.header ? { colSpan: 0 } : {}) }] satisfies ColumnsType<HistoryItem & { header?: string }>),
        ]}
      />}
      <Drawer
        open={!!open}
        onClose={() => setOpen(null)}
        width={720}
        title={detail.data ? <span><span className="rq-mlabel" style={{ color: methodColor[detail.data.result.method] ?? "var(--rq-dim)" }}>{shortMethod(detail.data.result.method)}</span> <span style={{ ...mono, fontSize: 13.5, fontWeight: 400 }}>{detail.data.result.url}</span></span> : "Request"}
        extra={detail.data?.requestId && <Button onClick={() => nav(`/requests/${detail.data!.requestId}`)}>Open request</Button>}
        classNames={{ root: "rq-surface" }}
        styles={{ body: { display: "flex", flexDirection: "column" } }}
      >
        {detail.isError && !detail.data && (detail.error instanceof ApiError && detail.error.status === 404
          ? <Alert type="error" showIcon message="This request isn't in the history anymore." />
          : <Alert type="error" showIcon message="Couldn't load this request" description={detail.error?.message} action={<Button size="small" loading={detail.isFetching} onClick={() => detail.refetch()}>Try again</Button>} />)}
        {detail.isLoading ? <Spin style={{ margin: 40 }} /> : detail.data && <div style={{ flex: 1, minHeight: 0 }}><ResponsePane result={detail.data.result} sending={false} /></div>}
      </Drawer>
    </div>
  );
}
