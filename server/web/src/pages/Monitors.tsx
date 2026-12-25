import { useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Drawer, Dropdown, Empty, Form, Input, Layout, Modal, Select, Space, Switch, Table, Tag, theme, Tooltip, Typography, type ColumnsType } from "../ui/kit";
import { CheckCircle2, MoreHorizontal, Trash2, XCircle } from "lucide-react";
import dayjs from "dayjs";
import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { del, get, isSignedIn, patch, personalActive, post, type Monitor, type MonitorRun } from "../api";
import { PageHeader } from "../components/bits";
import { SignInModal } from "../components/SignInOptions";
import { useCollections } from "../shell/Layouts";
import { NewCollectionModal } from "../shell/CollectionActions";
import { useEnvironments } from "../shell/session";

const INTERVALS = [
  { value: 5, label: "Every 5 minutes" },
  { value: 15, label: "Every 15 minutes" },
  { value: 60, label: "Every hour" },
  { value: 360, label: "Every 6 hours" },
  { value: 1440, label: "Every day" },
  { value: 10080, label: "Every week" },
];

/** Monitors table layouts (#469, design/proposals/2026-12-08-monitors-narrow.md): full from 944 px, middle from 776 px (pane widths; 960 and 792 before the 32 px padding of #1003), compact below, and phone under 600 px (#1110). */
type MonLayout = "full" | "middle" | "compact" | "phone";
function monLayout(width: number | undefined): MonLayout {
  // Pane widths, padding included: 32 px sides (#1003) keep the content widths the 40 px layout had at 960 and 792.
  if (width === undefined || width >= 944) return "full";
  return width >= 776 ? "middle" : width >= 600 ? "compact" : "phone";
}

/** The element's width, kept current as the pane resizes. Undefined until measured. */
function useBoxWidth<T extends HTMLElement>(ref: RefObject<T | null>): number | undefined {
  const [width, setWidth] = useState<number | undefined>(undefined);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setWidth(el.clientWidth);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}

const SCHEDULE: Record<number, string> = { 5: "Every 5 min", 15: "Every 15 min", 60: "Hourly", 360: "Every 6 h", 1440: "Daily", 10080: "Weekly" };

/** The table's short relative time: "Just now", "12 min ago", "3 h ago", "Yesterday", "Dec 1". */
function shortAgo(iso: string): string {
  const d = dayjs(iso);
  const mins = dayjs().diff(d, "minute");
  if (mins < 1) return "Just now";
  if (mins < 60) return `${mins} min ago`;
  const hours = dayjs().diff(d, "hour");
  if (hours < 24) return `${hours} h ago`;
  if (d.isSame(dayjs().subtract(1, "day"), "day")) return "Yesterday";
  return d.format("MMM D");
}

/** A one-line cell that shows its full text in a tooltip only when the text is cut off (#469). */
function CutText({ text }: { text: string }) {
  const [el, setEl] = useState<HTMLSpanElement | null>(null);
  const [cut, setCut] = useState(false);
  useEffect(() => {
    if (!el) return;
    const check = () => setCut(el.scrollWidth > el.clientWidth);
    check();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  }, [el, text]);
  const span = <span ref={setEl} style={{ display: "block", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", fontWeight: 500 }}>{text}</span>;
  return cut ? <Tooltip title={text}>{span}</Tooltip> : span;
}

const schedule = (m: Monitor) => SCHEDULE[m.intervalMin] ?? `Every ${m.intervalMin} min`;
const nextRun = (m: Monitor) => (m.enabled ? dayjs(m.nextRunAt).format("MMM D, HH:mm") : "Paused");

function LastRun({ m }: { m: Monitor }) {
  const { token } = theme.useToken();
  if (!m.lastRunAt) return <span style={{ color: token.colorTextSecondary }}>Not yet</span>;
  const failed = !!(m.lastFailed || m.lastErrors);
  return (
    <Tooltip title={`${failed ? "Failed" : "Passed"} ${dayjs(m.lastRunAt).format("MMM D, YYYY HH:mm")}`}>
      <span style={{ display: "inline-flex", alignItems: "center", gap: 6, whiteSpace: "nowrap" }}>
        {failed ? <XCircle size={14} color={token.colorError} aria-hidden /> : <CheckCircle2 size={14} color={token.colorSuccess} aria-hidden />}
        <span style={{ width: 1, height: 1, overflow: "hidden", clip: "rect(0 0 0 0)" }}>{failed ? "Failed, " : "Passed, "}</span>
        <span style={{ color: token.colorTextSecondary }}>{shortAgo(m.lastRunAt)}</span>
      </span>
    </Tooltip>
  );
}

/** Columns per layout. Collection hides in middle and compact; compact keeps the switch and moves Run now and Delete into a ⋯ menu; phone has the schedule and the next run under the name. */
function monitorColumns(
  layout: MonLayout,
  a: { open: (m: Monitor) => void; runNow: (m: Monitor) => void; running: (m: Monitor) => boolean; toggle: (m: Monitor) => void; askDelete: (m: Monitor) => void },
): ColumnsType<Monitor> {
  // The name is a button that opens the run drawer, so keyboard users reach it (planner ruling on #469, a).
  const cols: ColumnsType<Monitor> = [
    {
      title: "Monitor",
      ellipsis: true,
      render: (_, m) => (
        <button type="button" className="rq-name-btn" onClick={(e) => { e.stopPropagation(); a.open(m); }}>
          <CutText text={m.name} />
          {layout === "phone" && <Typography.Text type="secondary" style={{ display: "block", fontSize: 12, whiteSpace: "normal" }}>{schedule(m)} · {m.enabled ? `next ${nextRun(m)}` : "Paused"}</Typography.Text>}
        </button>
      ),
    },
  ];
  if (layout === "full") cols.push({ title: "Collection", width: 164, ellipsis: true, dataIndex: "targetName", render: (v: string) => <CutText text={v ?? ""} /> });
  if (layout !== "phone") cols.push({ title: "Schedule", width: 104, render: (_, m) => <span style={{ whiteSpace: "nowrap" }}>{schedule(m)}</span> });
  cols.push({ title: "Last run", width: layout === "phone" ? 112 : 120, render: (_, m) => <LastRun m={m} /> });
  if (layout !== "phone") cols.push({ title: "Next run", width: 116, render: (_, m) => <span style={{ whiteSpace: "nowrap" }}>{nextRun(m)}</span> });
  if (layout === "compact" || layout === "phone") {
    cols.push({
      title: <span className="rq-sr-only">Actions</span>,
      width: 88,
      align: "right",
      render: (_, m) => (
        <Space size={8} onClick={(e) => e.stopPropagation()}>
          <Switch size="small" aria-label={`Enabled: ${m.name}`} checked={m.enabled} onChange={() => a.toggle(m)} />
          <Dropdown
            placement="bottomRight"
            menu={{
              items: [
                { key: "run", label: "Run now", disabled: a.running(m) },
                { type: "divider" },
                { key: "delete", label: "Delete…", danger: true },
              ],
              onClick: ({ key, domEvent }) => {
                domEvent.stopPropagation();
                if (key === "run") a.runNow(m);
                if (key === "delete") a.askDelete(m);
              },
            }}
          >
            <Button size="small" type="text" aria-label={`More actions for ${m.name}`} aria-haspopup="menu" icon={<MoreHorizontal size={14} />} />
          </Dropdown>
        </Space>
      ),
    });
  } else {
    cols.push({
      title: <span className="rq-sr-only">Actions</span>,
      width: 172,
      align: "right",
      render: (_, m) => (
        <Space size={8} onClick={(e) => e.stopPropagation()}>
          {/* No running label or spinner (planner ruling on #469, d): disabled only while its own request is in flight. */}
          <Button size="small" disabled={a.running(m)} onClick={() => a.runNow(m)}>
            Run now
          </Button>
          <Switch size="small" aria-label={`Enabled: ${m.name}`} checked={m.enabled} onChange={() => a.toggle(m)} />
          <Button size="small" type="text" danger aria-label={`Delete ${m.name}`} icon={<Trash2 size={14} />} onClick={() => a.askDelete(m)} />
        </Space>
      ),
    });
  }
  return cols;
}

/** A list that didn't load says so, instead of looking empty. */
const LoadError = ({ what, error, retry }: { what: string; error: Error; retry: () => void }) => (
  <Alert type="error" showIcon message={`Couldn't load ${what}`} description={error.message} action={<Button size="small" onClick={retry}>Try again</Button>} />
);

/** Collections run on a schedule on the server, with email alerts. */
export default function Monitors() {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const qc = useQueryClient();
  const monitors = useQuery({ queryKey: ["monitors"], queryFn: () => get<Monitor[]>("/api/monitors") });
  const cols = useCollections();
  const envs = useEnvironments();
  const [creating, setCreating] = useState(false);
  const [newCollection, setNewCollection] = useState(false);
  const [open, setOpen] = useState<Monitor | null>(null);
  const [signingIn, setSigningIn] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<Monitor | null>(null);
  // Layout from the page pane's width (#469): full, middle or compact (see design/proposals/2026-12-08-monitors-narrow.md).
  // The pane is the padded div itself, whose clientWidth is the pane's full width, so its padding can't feed back into the layout.
  const paneRef = useRef<HTMLDivElement>(null);
  const layout = monLayout(useBoxWidth(paneRef));
  // Compact panes use 24 px side padding, the other layouts the list pages' 32 px (#1003, design/layout.md L11b).
  const sidePad = layout === "compact" ? "24px" : "var(--rq-page-x)";
  const [form] = Form.useForm();
  const refresh = () => qc.invalidateQueries({ queryKey: ["monitors"] });
  const fail = (e: Error) => message.error(e.message);
  const create = useMutation({
    mutationFn: (v: Record<string, unknown>) => post("/api/monitors", v),
    onSuccess: () => (refresh(), setCreating(false), form.resetFields()),
    onError: fail,
  });
  const toggle = useMutation({ mutationFn: (m: Monitor) => patch(`/api/monitors/${m.id}`, { enabled: !m.enabled }), onSuccess: refresh, onError: fail });
  const remove = useMutation({ mutationFn: (m: Monitor) => del(`/api/monitors/${m.id}`), onSuccess: refresh, onError: fail });
  const runNow = useMutation({
    mutationKey: ["run-monitor"],
    mutationFn: (m: Monitor) => post<MonitorRun>(`/api/monitors/${m.id}/run`),
    onSuccess: (r) => {
      refresh();
      qc.invalidateQueries({ queryKey: ["monitor-runs"] });
      message[r.failed || r.errors ? "warning" : "success"](`${r.passed} passed, ${r.failed} failed, ${r.errors} errors`);
    },
    onError: fail,
  });

  // Every run on its way, not only the last one started: two monitors can run at once.
  const runningIds = useMutationState({ filters: { mutationKey: ["run-monitor"], status: "pending" }, select: (m) => (m.state.variables as Monitor).id });

  if (personalActive()) {
    return (
      <Layout.Content style={{ padding: "28px var(--rq-page-x)" }}>
        <PageHeader title="Monitors" subtitle="Run a collection on a schedule and get an email when a test fails or a request errors" />
        <Alert
          type="info"
          showIcon
          message="Monitors run on your organization's server"
          description="That way they keep running when your browser is closed. Use a team workspace to create one."
          action={isSignedIn() ? undefined : <Button onClick={() => setSigningIn(true)}>Sign in</Button>}
        />
        <SignInModal open={signingIn} onClose={() => setSigningIn(false)} />
      </Layout.Content>
    );
  }
  return (
    <Layout.Content style={{ overflow: "auto", padding: 0 }}>
      <div ref={paneRef} style={{ padding: `28px ${sidePad}`, minHeight: "100%", boxSizing: "border-box" }}>
        <PageHeader
          title="Monitors"
          subtitle="Run a collection on a schedule and get an email when a test fails or a request errors"
          extra={
            <Button type="primary" onClick={() => setCreating(true)}>
              New monitor
            </Button>
          }
        />
        {/* The table keeps its layout's minimum width and scrolls sideways inside the pane below it (proposal, column widths). */}
        {monitors.error && !monitors.data ? (
          <LoadError what="your monitors" error={monitors.error} retry={() => monitors.refetch()} />
        ) : (
        <div className="rq-mon-table" style={{ "--rq-mon-min": `${layout === "full" ? 876 : layout === "middle" ? 712 : layout === "compact" ? 628 : 0}px` } as CSSProperties}>
          <Table
            size="md"
            fixed
            rowKey="id"
            loading={monitors.isLoading}
            dataSource={monitors.data ?? []}
            locale={{ emptyText: <Empty description="No monitors yet" /> }}
            onRow={(m) => ({ onClick: () => setOpen(m), style: { cursor: "pointer" } })}
            columns={monitorColumns(layout, {
              open: (m) => setOpen(m),
              runNow: (m) => runNow.mutate(m),
              running: (m) => runningIds.includes(m.id),
              toggle: (m) => toggle.mutate(m),
              askDelete: (m) => setPendingDelete(m),
            })}
          />
        </div>
        )}
        <Modal title={pendingDelete ? `Delete ${pendingDelete.name}?` : "Delete"} open={!!pendingDelete} onCancel={() => setPendingDelete(null)} okText="Delete" okButtonProps={{ danger: true }} onOk={() => { if (pendingDelete) remove.mutate(pendingDelete); setPendingDelete(null); }} destroyOnHidden>
          <Typography.Text type="secondary">The monitor and its run history are removed.</Typography.Text>
        </Modal>
        <NewCollectionModal open={newCollection} onClose={() => setNewCollection(false)} onCreated={(id) => form.setFieldsValue({ target: id })} />
        <Modal title="New monitor" open={creating} onCancel={() => setCreating(false)} okText="Create" confirmLoading={create.isPending} onOk={() => form.submit()} destroyOnHidden>
          <Form form={form} layout="vertical" initialValues={{ intervalMin: 60 }} onFinish={(v) => create.mutate(v)}>
            <Form.Item name="name" label="Name" rules={[{ required: true }]}>
              <Input placeholder="Checkout API health" />
            </Form.Item>
            <Form.Item name="target" label="Collection" rules={[{ required: true }]}>
              <Select options={(cols.data ?? []).map((c) => ({ value: c.id, label: c.name }))} emptyAction={{ label: "New collection", onClick: () => setNewCollection(true) }} />
            </Form.Item>
            <Form.Item name="environmentId" label="Environment">
              <Select allowClear options={(envs.data?.items ?? []).filter((e) => !e.isGlobal).map((e) => ({ value: e.id, label: e.name }))} />
            </Form.Item>
            <Form.Item name="intervalMin" label="Run">
              <Select options={INTERVALS} />
            </Form.Item>
            <Form.Item name="notify" label="Email on failure" extra="Comma-separated. Needs email set up on the server.">
              <Input placeholder="oncall@acme.com" />
            </Form.Item>
            <Typography.Text type="secondary" style={{ fontSize: 12 }}>
              The monitor runs as you, with your access to this workspace.
            </Typography.Text>
          </Form>
        </Modal>
        {open && <RunsDrawer monitor={open} onClose={() => setOpen(null)} token={token} />}
      </div>
    </Layout.Content>
  );
}

function RunsDrawer({ monitor, onClose, token }: { monitor: Monitor; onClose: () => void; token: ReturnType<typeof theme.useToken>["token"] }) {
  const runs = useQuery({ queryKey: ["monitor-runs", monitor.id], queryFn: () => get<MonitorRun[]>(`/api/monitors/${monitor.id}/runs`), refetchInterval: 15000 });
  return (
    <Drawer open onClose={onClose} width={640} title={monitor.name}>
      {runs.error && !runs.data ? <LoadError what="this monitor's runs" error={runs.error} retry={() => runs.refetch()} /> : <Table
        size="small"
        rowKey="id"
        loading={runs.isLoading}
        dataSource={runs.data ?? []}
        pagination={{ pageSize: 20, hideOnSinglePage: true }}
        expandable={{
          expandedRowRender: (r) => (
            <div>
              {r.results.map((x, i) => (
                <div key={i} style={{ fontSize: 12, padding: "2px 0" }}>
                  <strong>
                    {x.method} {x.name}
                  </strong>{" "}
                  <span style={{ color: token.colorTextTertiary }}>
                    {x.status || "—"} · {x.durationMs} ms
                  </span>
                  {x.error && <div style={{ color: token.colorError }}>{x.error}</div>}
                  {(x.tests ?? []).map((t, j) => (
                    <div key={j} style={{ marginLeft: 12, color: t.pass ? undefined : token.colorError }}>
                      {t.pass ? "✓" : "✗"} {t.name}
                      {t.error ? `: ${t.error}` : ""}
                    </div>
                  ))}
                </div>
              ))}
            </div>
          ),
        }}
        columns={[
          { title: "When", dataIndex: "startedAt", render: (v: string) => dayjs(v).format("MMM D, HH:mm:ss") },
          { title: "Result", render: (_, r) => (r.failed || r.errors ? <Tag color="error">Failed</Tag> : <Tag color="success">Passed</Tag>) },
          { title: "Tests", render: (_, r) => `${r.passed} ✓ / ${r.failed} ✗` },
          { title: "Errors", dataIndex: "errors" },
          { title: "Time", dataIndex: "durationMs", render: (v: number) => `${(v / 1000).toFixed(1)} s` },
        ]}
      />}
    </Drawer>
  );
}
