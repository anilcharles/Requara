import { DeleteOutlined, SettingOutlined } from "../ui/icons";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Card, Empty, Form, Input, InputNumber, Modal, Select, Space, Switch, Table, Tag, theme, Typography } from "../ui/kit";
import dayjs from "dayjs";
import { useEffect, useState } from "react";
import { del, get, mocksPath, subscribeMockCalls, patch, post, type ApiSummary, type Mock, type MockCall } from "../api";
import { Dot, Method, mono, PageHeader, StatusTag } from "../components/bits";

export default function Mocks() {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const qc = useQueryClient();
  const mocks = useQuery({ queryKey: ["mocks"], queryFn: () => get<Mock[]>(mocksPath()) });
  const calls = useQuery({ queryKey: ["mock-calls"], queryFn: () => get<MockCall[]>("/api/mocks/calls") });
  const [live, setLive] = useState(false);
  const [edit, setEdit] = useState<Mock | "new" | null>(null);
  const [removing, setRemoving] = useState<Mock | null>(null);

  // Live log of calls to the mock servers.
  useEffect(() => {
    let dropped = false;
    return subscribeMockCalls(
      (c) => {
        // A refetch can already hold this call.
        if (qc.getQueryData<MockCall[]>(["mock-calls"])?.some((x) => x.id === c.id)) return;
        qc.setQueryData<MockCall[]>(["mock-calls"], (old) => [c, ...(old ?? [])].slice(0, 50));
        // A call names its server, not its id: when two share the name, only the backend knows which one it was.
        if ((qc.getQueryData<Mock[]>(["mocks"]) ?? []).filter((m) => m.name === c.mockName).length > 1) qc.invalidateQueries({ queryKey: ["mocks"] });
        else qc.setQueryData<Mock[]>(["mocks"], (old) => old?.map((m) => (m.name === c.mockName ? { ...m, callsToday: m.callsToday + 1 } : m)));
      },
      (on) => {
        setLive(on);
        // The stream doesn't replay what was missed while it was down.
        if (on && dropped) {
          qc.invalidateQueries({ queryKey: ["mock-calls"] });
          qc.invalidateQueries({ queryKey: ["mocks"] });
        }
        dropped = !on;
      },
    );
  }, [qc]);

  const toggle = useMutation({
    mutationFn: (m: Mock) => patch(`/api/mocks/${m.id}`, { enabled: !m.enabled }),
    onMutate: (m) => qc.setQueryData<Mock[]>(["mocks"], (old) => old?.map((x) => (x.id === m.id ? { ...x, enabled: !x.enabled } : x))),
    onError: (e: Error) => (message.error(e.message), qc.invalidateQueries({ queryKey: ["mocks"] })),
  });

  return (
    <div style={{ padding: "28px var(--rq-page-x) 32px" }}>
      <PageHeader title="Mock servers" subtitle="Serve example responses from your specs. Send Prefer: code=402 to get a specific documented response." extra={<Button type="primary" onClick={() => setEdit("new")}>New mock server</Button>} />
      {mocks.isError && !mocks.data && <Alert type="error" showIcon message="Couldn't load your mock servers" description={mocks.error?.message} action={<Button size="small" loading={mocks.isFetching} onClick={() => mocks.refetch()}>Try again</Button>} />}
      {mocks.data?.length === 0 && <Empty description="No mock servers yet" />}
      <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(340px, 1fr))", gap: 16, marginBottom: 20 }}>
        {mocks.data?.map((m) => (
          <Card key={m.id} loading={mocks.isLoading}>
            <div style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
              {/* A long name without spaces breaks, so it never covers the buttons. */}
              <div style={{ flex: 1, minWidth: 0, overflowWrap: "anywhere" }}>
                <Typography.Text strong style={{ fontSize: 16 }}>
                  {m.name}
                </Typography.Text>
                <div style={{ fontSize: 13, color: token.colorTextTertiary }}>
                  {m.apiName} {m.apiVersion}
                </div>
              </div>
              <Button type="text" size="small" icon={<SettingOutlined />} aria-label="Mock settings" onClick={() => setEdit(m)} />
              <Button type="text" size="small" icon={<DeleteOutlined />} aria-label="Delete mock server" onClick={() => setRemoving(m)} />
              <Switch checked={m.enabled} onChange={() => toggle.mutate(m)} aria-label={m.enabled ? "Stop" : "Start"} />
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, margin: "14px 0", padding: "6px 10px", background: token.colorFillQuaternary, border: `1px solid ${token.colorSplit}`, borderRadius: 6 }}>
              <Typography.Text copyable={{ text: m.url }} style={{ ...mono, fontSize: 12, flex: 1, color: m.enabled ? undefined : token.colorTextQuaternary }} ellipsis>
                {m.url.replace(/^https?:\/\//, "")}
              </Typography.Text>
            </div>
            <div style={{ display: "flex" }}>
              {[
                ["Calls today", String(m.callsToday)],
                ["Added latency", m.latencyMs ? `${m.latencyMs} ms` : "—"],
                ["Error injection", `${m.errorRate}%`],
              ].map(([l, v]) => (
                <div key={l} style={{ flex: 1 }}>
                  <div style={{ fontSize: 12, color: token.colorTextTertiary }}>{l}</div>
                  <div style={{ fontSize: 18, fontWeight: 600, fontVariantNumeric: "tabular-nums", color: m.enabled ? undefined : token.colorTextQuaternary }}>{v}</div>
                </div>
              ))}
            </div>
            <Space size={8} style={{ marginTop: 14 }}>
              <Dot color={m.enabled ? "var(--rq-ok)" : "var(--rq-text-muted)"} />
              <Typography.Text type="secondary">{m.enabled ? "Running" : "Stopped"}</Typography.Text>
            </Space>
          </Card>
        ))}
      </div>
      <Card title="Recent mock calls" extra={live ? <Tag color="success">Live</Tag> : <Tag>Reconnecting</Tag>} styles={{ body: { padding: 0 } }}>
        {calls.isError && !calls.data ? (
          <Alert type="error" showIcon message="Couldn't load recent mock calls" description={calls.error?.message} style={{ margin: 16 }} action={<Button size="small" loading={calls.isFetching} onClick={() => calls.refetch()}>Try again</Button>} />
        ) : <Table
          rowKey="id"
          dataSource={calls.data}
          loading={calls.isLoading}
          pagination={false}
          size="middle"
          showHeader={false}
          locale={{ emptyText: "No calls yet. Send a request to a mock URL." }}
          columns={[
            { width: 116, onCell: () => ({ style: { paddingLeft: 24 } }), render: (_, c) => <span style={{ ...mono, fontSize: 12, color: token.colorTextTertiary }}>{dayjs(c.createdAt).format("HH:mm:ss")}</span> },
            { width: 70, render: (_, c) => <Method method={c.method} width="auto" /> },
            { ellipsis: true, tooltip: (c) => c.path, onCell: () => ({ style: { minWidth: 160 } }), render: (_, c) => <span style={{ ...mono, fontSize: 13 }}>{c.path}</span> },
            { width: 80, render: (_, c) => <StatusTag status={c.status} /> },
            { width: 196, align: "right", ellipsis: true, tooltip: (c) => c.mockName, onCell: () => ({ style: { paddingRight: 24, minWidth: 120 } }), render: (_, c) => <Typography.Text type="secondary">{c.mockName}</Typography.Text> },
          ]}
        />}
      </Card>
      <MockModal mock={edit} onClose={() => setEdit(null)} />
      <DeleteMockDialog mock={removing} onClose={() => setRemoving(null)} />
    </div>
  );
}

export function MockModal({ mock, onClose }: { mock: Mock | "new" | null; onClose: () => void }) {
  // One form each: a form keeps the rules of fields it no longer shows, so after "New mock server"
  // a shared one would hold back Save in the settings over the API field, which isn't there.
  const [newForm] = Form.useForm();
  const [editForm] = Form.useForm();
  const qc = useQueryClient();
  const { message } = App.useApp();
  const apis = useQuery({ queryKey: ["apis", "all"], queryFn: () => get<{ items: ApiSummary[] }>("/api/apis?status="), enabled: mock === "new" });
  const isNew = mock === "new";
  const form = isNew ? newForm : editForm;
  useEffect(() => {
    if (mock && mock !== "new") form.setFieldsValue({ name: mock.name, latencyMs: mock.latencyMs, errorRate: mock.errorRate });
    else form.resetFields();
  }, [mock, form]);
  const save = useMutation({
    mutationFn: (v: { apiId?: string; name: string; latencyMs: number; errorRate: number }) => (isNew ? post("/api/mocks", v) : patch(`/api/mocks/${(mock as Mock).id}`, v)),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["mocks"] });
      qc.invalidateQueries({ queryKey: ["mock-calls"] }); // they show the server's name
      message.success(isNew ? "Mock server created" : "Saved");
      onClose();
    },
    onError: (e: Error) => message.error(e.message),
  });
  const submit = (v: { apiId?: string; name?: string; latencyMs: number | null; errorRate: number | null }) => {
    const name = (v.name ?? "").trim();
    if (!isNew && !name && v.name) {
      // Only spaces: empty the field, so its own rule reports it.
      form.setFieldsValue({ name: "" });
      return form.submit();
    }
    // An emptied number means none; the server would keep the old value for null.
    save.mutate({ ...v, name, latencyMs: v.latencyMs ?? 0, errorRate: v.errorRate ?? 0 });
  };
  return (
    <Modal open={!!mock} title={isNew ? "New mock server" : "Mock server settings"} okText={isNew ? "Create" : "Save"} onOk={() => form.submit()} onCancel={onClose} confirmLoading={save.isPending} destroyOnHidden>
      <Form form={form} layout="vertical" requiredMark={false} initialValues={{ latencyMs: 0, errorRate: 0 }} onFinish={submit} style={{ marginTop: 16 }}>
        {isNew && (
          <Form.Item name="apiId" label="API" rules={[{ required: true, message: "Pick the API to mock" }]}>
            <Select placeholder="Pick an API" options={apis.data?.items.map((a) => ({ value: a.id, label: `${a.name} ${a.version}` }))} />
          </Form.Item>
        )}
        <Form.Item name="name" label="Name" rules={isNew ? undefined : [{ required: true, message: "Give it a name" }]}>
          <Input placeholder="Payments sandbox" />
        </Form.Item>
        <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: 16 }}>
          <Form.Item name="latencyMs" label="Added latency" tooltip="Delay added before each mock response">
            <InputNumber min={0} max={10000} suffix="ms" />
          </Form.Item>
          <Form.Item name="errorRate" label="Error injection" tooltip="Share of calls that get a 500">
            <InputNumber min={0} max={100} suffix="%" />
          </Form.Item>
        </div>
      </Form>
    </Modal>
  );
}

/** Confirms deleting a mock server; its recorded calls go with it. */
export function DeleteMockDialog({ mock, onClose }: { mock: Mock | null; onClose: () => void }) {
  const qc = useQueryClient();
  const { message } = App.useApp();
  const remove = useMutation({
    mutationFn: (m: Mock) => del(`/api/mocks/${m.id}`),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["mocks"] });
      qc.invalidateQueries({ queryKey: ["mock-calls"] });
      message.success("Mock server deleted");
      onClose();
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal
      open={!!mock}
      title={`Delete ${mock?.name ?? "mock server"}?`}
      onCancel={onClose}
      footer={
        <>
          <Button onClick={onClose} autoFocus>
            Cancel
          </Button>
          <Button type="primary" danger loading={remove.isPending} onClick={() => mock && remove.mutate(mock)}>
            Delete
          </Button>
        </>
      }
    >
      <Typography.Text type="secondary">Its URL stops working and its call history is deleted too. This can't be undone.</Typography.Text>
    </Modal>
  );
}
