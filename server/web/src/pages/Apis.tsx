import { InboxOutlined, PlusOutlined, SearchOutlined } from "../ui/icons";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Divider, Form, Input, Layout, Modal, Radio, Segmented, Table, theme, Typography, Upload, type ColumnsType } from "../ui/kit";
import { hiddenToFit, useContainerWidth } from "../ui/narrowTable";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { api, ApiError, get, post, type ApiSummary, type Collection } from "../api";
import { importFileError } from "./apiImport";
import { Dot } from "../components/bits";
import { compactNumber, timeAgo } from "../lib";

const statusDot: Record<string, string> = { published: "var(--rq-ok)", draft: "var(--rq-text-muted)", deprecated: "var(--rq-warn)" };

// Narrow panes: these columns hide first, in this order (least useful first), while the pinned ones stay.
// PINNED_WIDTH is the Name floor plus Version, Status and Updated; DROP_WIDTHS are the widths of the rest.
const PINNED_WIDTH = 200 + 96 + 120 + 112;
const DROP_ORDER = ["requests", "p95", "owner", "errors", "endpoints"];
const DROP_WIDTHS: Record<string, number> = { requests: 128, p95: 96, owner: 136, errors: 96, endpoints: 96 };

/** Values of the hidden columns, for the name tooltip. */
function hiddenText(a: ApiSummary, hidden: Set<string>): string[] {
  const out: string[] = [];
  if (hidden.has("endpoints")) out.push(`${a.endpoints} endpoints`);
  if (hidden.has("requests") && a.calls24h) out.push(`${compactNumber(a.calls24h)} requests in 24h`);
  if (hidden.has("p95") && a.p95Ms != null) out.push(`p95 ${Math.round(a.p95Ms)} ms`);
  if (hidden.has("errors") && a.errorRate != null && a.calls24h) out.push(`${(a.errorRate * 100).toFixed(2)}% errors`);
  if (hidden.has("owner")) out.push(`owner ${a.owner}`);
  return out;
}

/** Opens an API: its first request in the Requests view. */
function useOpenApi() {
  const nav = useNavigate();
  const qc = useQueryClient();
  return async (id: string) => {
    const cols = await qc.fetchQuery({ queryKey: ["collections"], queryFn: () => get<Collection[]>("/api/collections"), staleTime: 0 });
    const first = cols.find((c) => c.id === id)?.folders.flatMap((f) => f.requests)[0];
    nav(first ? `/requests/${first.id}` : "/requests");
  };
}

export default function Apis() {
  const { token } = theme.useToken();
  const boxRef = useRef<HTMLDivElement>(null);
  const boxWidth = useContainerWidth(boxRef);
  const openApi = useOpenApi();
  const [params, setParams] = useSearchParams();
  // The command palette opens an API with ?open=<id>.
  useEffect(() => {
    const id = params.get("open");
    if (id) openApi(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [params]);
  const [filter, setFilter] = useState<string>("all");
  const [q, setQ] = useState("");
  const [sort, setSort] = useState<"updated" | "name" | "calls">("updated");
  const list = useQuery({
    queryKey: ["apis", filter],
    queryFn: () => get<{ items: ApiSummary[]; counts: Record<string, number> }>(`/api/apis?status=${filter === "all" ? "" : filter}`),
  });
  const items = useMemo(() => {
    const ql = q.toLowerCase();
    const rows = (list.data?.items ?? []).filter((a) => !ql || (a.name + a.description + a.owner).toLowerCase().includes(ql));
    if (sort === "name") rows.sort((a, b) => a.name.localeCompare(b.name));
    if (sort === "calls") rows.sort((a, b) => b.calls24h - a.calls24h);
    return rows;
  }, [list.data, q, sort]);
  const counts = list.data?.counts ?? {};
  const total = (list.data?.items ?? []).reduce((n, a) => n + a.endpoints, 0);
  const num = { textAlign: "right" as const, fontVariantNumeric: "tabular-nums" };

  // Columns the width of the pane can hold; the rest hide, and their values go into the name tooltip.
  // Below the pinned width (#653, 800 px) the columns can't fit: Version, Status and Updated move under the name.
  const stacked = boxWidth !== undefined && boxWidth < PINNED_WIDTH;
  const hidden = boxWidth === undefined ? new Set<string>() : stacked ? new Set([...DROP_ORDER, "version", "status", "updated"]) : hiddenToFit(DROP_WIDTHS, DROP_ORDER, PINNED_WIDTH, boxWidth);
  const all: ColumnsType<ApiSummary> = [
    {
      title: "API",
      ellipsis: true,
      minWidth: 200,
      tooltip: (a) => [a.name, a.description, ...hiddenText(a, hidden)].filter(Boolean).join(" — "),
      render: (_, a) => (
        <div>
          <div style={{ fontWeight: 500, color: token.colorText }}>
            {a.name}
            {a.hasDraftChanges && a.status !== "draft" && (
              <Typography.Text type="warning" style={{ fontSize: 12, marginLeft: 8, fontWeight: 400 }}>
                unpublished changes
              </Typography.Text>
            )}
          </div>
          <div style={{ fontSize: 13, color: token.colorTextTertiary }}>{a.description}</div>
          {stacked && (
            <div style={{ fontSize: 12, color: token.colorTextSecondary, marginTop: 2, display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span>{a.version}</span>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <Dot color={statusDot[a.status]} />
                {a.status[0].toUpperCase() + a.status.slice(1)}
              </span>
              <span>{timeAgo(a.updatedAt)}</span>
            </div>
          )}
        </div>
      ),
    },
    { key: "version", title: "Version", width: 96, render: (_, a) => <span style={{ fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace", fontSize: 13, color: token.colorTextSecondary }}>{a.version}</span> },
    {
      key: "status",
      title: "Status",
      width: 120,
      render: (_, a) => (
        <span style={{ display: "inline-flex", alignItems: "center", gap: 8, color: a.status === "published" ? token.colorText : token.colorTextSecondary }}>
          <Dot color={statusDot[a.status]} />
          {a.status[0].toUpperCase() + a.status.slice(1)}
        </span>
      ),
    },
    { key: "endpoints", title: "Endpoints", width: 96, align: "right", render: (_, a) => <span style={num}>{a.endpoints}</span> },
    { key: "requests", title: "Requests · 24h", width: 128, align: "right", render: (_, a) => <span style={num}>{a.calls24h ? compactNumber(a.calls24h) : <Typography.Text type="secondary">—</Typography.Text>}</span> },
    { key: "p95", title: "p95 latency", width: 96, align: "right", render: (_, a) => <span style={num}>{a.p95Ms != null ? `${Math.round(a.p95Ms)} ms` : <Typography.Text type="secondary">—</Typography.Text>}</span> },
    {
      key: "errors",
      title: "Error rate",
      width: 96,
      align: "right",
      render: (_, a) =>
        a.errorRate != null && a.calls24h ? (
          <span style={{ ...num, color: a.errorRate > 0.01 ? token.colorError : undefined }}>{(a.errorRate * 100).toFixed(2)}%</span>
        ) : (
          <Typography.Text type="secondary">—</Typography.Text>
        ),
    },
    { key: "owner", title: "Owner", width: 136, render: (_, a) => <Typography.Text type="secondary">{a.owner}</Typography.Text> },
    { key: "updated", title: "Updated", width: 112, render: (_, a) => <Typography.Text type="secondary">{timeAgo(a.updatedAt)}</Typography.Text> },
  ];
  const columns = all.filter((c) => !hidden.has(c.key ?? ""));

  return (
    <Layout.Content style={{ overflow: "auto", padding: "28px 40px 40px" }}>
      {/* Wraps at narrow panes (#653): the title keeps its width, the actions move to the next line. */}
      <div style={{ display: "flex", flexWrap: "wrap", alignItems: "flex-end", gap: 12, marginBottom: 20 }}>
        <div style={{ flex: "1 1 200px", minWidth: 0 }}>
          <Typography.Title level={3} style={{ margin: 0, fontWeight: 600 }}>
            APIs
          </Typography.Title>
          <Typography.Text type="secondary">{list.data ? `${counts.all ?? 0} APIs and ${total} endpoints${filter !== "all" ? " shown" : ""}` : " "}</Typography.Text>
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8, minWidth: 0 }}>
          <Input prefix={<SearchOutlined style={{ color: token.colorTextTertiary }} />} placeholder="Search APIs" allowClear style={{ width: 260, maxWidth: "100%" }} value={q} onChange={(e) => setQ(e.target.value)} />
          <Button onClick={() => setParams({ import: "1" })}>Import OpenAPI</Button>
          <Button type="primary" icon={<PlusOutlined />} onClick={() => setParams({ new: "1" })}>
            New API
          </Button>
        </div>
      </div>
      <div style={{ display: "flex", flexWrap: "wrap", justifyContent: "space-between", alignItems: "center", gap: 12, marginBottom: 16 }}>
        <Segmented
          value={filter}
          onChange={(v) => setFilter(v as string)}
          options={[
            ["all", "All"],
            ["published", "Published"],
            ["draft", "Draft"],
            ["deprecated", "Deprecated"],
          ].map(([value, label]) => ({
            value,
            label: (
              <span>
                {label} <span style={{ color: token.colorTextTertiary, fontSize: 12 }}>{counts[value] ?? ""}</span>
              </span>
            ),
          }))}
        />
        <span>
          <Typography.Text type="secondary">Sort by </Typography.Text>
          <Segmented
            size="small"
            value={sort}
            onChange={(v) => setSort(v as typeof sort)}
            options={[
              { value: "updated", label: "Last updated" },
              { value: "name", label: "Name" },
              { value: "calls", label: "Traffic" },
            ]}
          />
        </span>
      </div>
      <div ref={boxRef}>
      <Table<ApiSummary>
        rowKey="id"
        loading={list.isLoading}
        dataSource={items}
        pagination={false}
        onRow={(a) => ({ onClick: () => openApi(a.id), style: { cursor: "pointer" } })}
        locale={{ emptyText: q ? `No APIs match “${q}”` : "No APIs here yet" }}
        columns={columns}
      />
      </div>
      <NewApiModal open={params.get("new") === "1"} onClose={() => setParams({})} />
      <ImportModal open={params.get("import") === "1"} onClose={() => setParams({})} />
    </Layout.Content>
  );
}

function NewApiModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [form] = Form.useForm();
  const openApi = useOpenApi();
  const qc = useQueryClient();
  const { message } = App.useApp();
  const [start, setStart] = useState("blank");
  const create = useMutation({
    mutationFn: (v: { name: string; baseUrl: string; version: string }) => post<{ id: string }>("/api/apis", { ...v, startFrom: start }),
    onSuccess: ({ id }) => {
      qc.invalidateQueries({ queryKey: ["apis"] });
      qc.invalidateQueries({ queryKey: ["collections"] });
      message.success("API created");
      onClose();
      openApi(id);
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal open={open} title="Create an API" okText="Create API" onCancel={onClose} onOk={() => form.submit()} confirmLoading={create.isPending} width={520} destroyOnHidden>
      <Form form={form} layout="vertical" requiredMark={false} initialValues={{ version: "v1.0.0" }} onFinish={(v) => create.mutate(v)} style={{ marginTop: 16 }}>
        <Form.Item name="name" label="Name" rules={[{ required: true, message: "Give it a name" }]}>
          <Input placeholder="Ledger API" autoFocus />
        </Form.Item>
        <Form.Item name="baseUrl" label="Base URL" rules={[{ type: "url", message: "Enter a full URL" }]}>
          <Input placeholder="https://api.acme.dev/ledger" style={{ fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace" }} />
        </Form.Item>
        <Form.Item name="version" label="Version">
          <Input style={{ fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace" }} />
        </Form.Item>
        <Form.Item label="Start from" style={{ marginBottom: 0 }}>
          <Radio.Group value={start} onChange={(e) => setStart(e.target.value)} optionType="button" buttonStyle="solid" style={{ display: "flex" }}>
            <Radio.Button value="blank" style={{ flex: 1, textAlign: "center" }}>
              Blank
            </Radio.Button>
            <Radio.Button value="template" style={{ flex: 1, textAlign: "center" }}>
              REST resource template
            </Radio.Button>
          </Radio.Group>
        </Form.Item>
      </Form>
    </Modal>
  );
}

function ImportModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const openApi = useOpenApi();
  const qc = useQueryClient();
  const { message } = App.useApp();
  const [url, setUrl] = useState("");
  const [file, setFile] = useState<File | null>(null);
  const [err, setErr] = useState("");
  const run = useMutation({
    mutationFn: async () => {
      if (file) {
        // Checked here: the server stops reading a much larger upload early, and the browser may then report a network error instead of its answer.
        const tooLarge = importFileError(file);
        if (tooLarge) throw new ApiError(413, tooLarge);
        const fd = new FormData();
        fd.append("file", file);
        return api<{ id: string; name: string; operations: number }>("/api/apis/import", { method: "POST", body: fd });
      }
      return post<{ id: string; name: string; operations: number }>("/api/apis/import", { url });
    },
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["apis"] });
      qc.invalidateQueries({ queryKey: ["collections"] });
      message.success(`Imported ${r.name} with ${r.operations} endpoints`);
      setFile(null);
      setUrl("");
      onClose();
      openApi(r.id);
    },
    onError: (e: Error) => setErr(e.message),
  });
  return (
    <Modal open={open} title="Import OpenAPI" okText="Import" okButtonProps={{ disabled: !file && !url }} onOk={() => (setErr(""), run.mutate())} confirmLoading={run.isPending} onCancel={onClose} width={520} destroyOnHidden>
      {err && <Alert type="error" showIcon message={err} style={{ margin: "12px 0" }} />}
      <Upload.Dragger
        accept=".yaml,.yml,.json"
        maxCount={1}
        beforeUpload={(f) => {
          setFile(f);
          setUrl("");
          return false;
        }}
        onRemove={() => setFile(null)}
        fileList={file ? [{ uid: "1", name: file.name, status: "done" }] : []}
        style={{ marginTop: 12 }}
      >
        <p className="rq-dz-icon">
          <InboxOutlined />
        </p>
        <p className="rq-dz-text">Drop an OpenAPI 3.x or Swagger 2.0 file</p>
        <p className="rq-dz-hint">YAML or JSON, up to 10 MB. Requara creates the collection and docs.</p>
      </Upload.Dragger>
      <Divider plain style={{ fontSize: 12 }}>
        or import from a URL
      </Divider>
      <Input
        placeholder="https://example.com/openapi.yaml"
        value={url}
        disabled={!!file}
        onChange={(e) => setUrl(e.target.value)}
        style={{ fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace", fontSize: 13 }}
      />
    </Modal>
  );
}
