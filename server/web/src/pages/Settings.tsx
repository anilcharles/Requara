import { ExportOutlined, KeyOutlined, LeftOutlined, SlidersOutlined, UserOutlined } from "../ui/icons";
import { CODE_FONTS, codeFontChoice } from "../components/codeFonts";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Avatar, Button, Card, Checkbox, Descriptions, Form, Input, InputNumber, Layout, Modal, Segmented, Select, Space, Switch, Table, Tag, theme, Typography } from "../ui/kit";
import dayjs from "dayjs";
import { useState, type CSSProperties, type ReactNode } from "react";
import { Link, Navigate, useParams } from "react-router-dom";
import { del, get, post, type ApiKey, type Me, type Session } from "../api";
import { mono, PageHeader } from "../components/bits";
import { timeAgo } from "../lib";
import { initials } from "../shell/Header";
import { PERSONAL_ID } from "../personal/backend";
import { useMe, usePrefs } from "../shell/session";
import { shortcut } from "../ui/shortcut";
import { McpCard } from "./settings/McpCard";
import { SignedOut } from "./settings/SignedOut";

const SECTIONS = [
  { key: "profile", label: "Profile", icon: <UserOutlined /> },
  { key: "preferences", label: "Preferences", icon: <SlidersOutlined /> },
  { key: "keys", label: "API keys", icon: <KeyOutlined /> },
];

export default function Settings() {
  const { section } = useParams();
  const { token } = theme.useToken();
  if (!SECTIONS.some((s) => s.key === section)) return <Navigate to="/settings/profile" replace />;
  return (
    <>
      <Layout.Sider className="rq-subnav" width={240}>
        {/* The padding below the link is a margin, so its focus ring is drawn around the text. */}
        <Link to="/apis" className="rq-link" style={{ display: "flex", gap: 8, alignItems: "center", padding: "6px 8px", marginBottom: 8, borderRadius: 6, outlineOffset: -2, textDecoration: "none", color: token.colorTextSecondary }}>
          <LeftOutlined style={{ fontSize: 12 }} /> Back to workspace
        </Link>
        <div style={{ fontSize: 12, color: token.colorTextTertiary, padding: "4px 12px 6px" }}>Account</div>
        <nav aria-label="Settings">
          {SECTIONS.map((s) => (
            <Link
              key={s.key}
              to={`/settings/${s.key}`}
              className="rq-link"
              aria-current={section === s.key ? "page" : undefined}
              // The focus ring goes inside the row, clear of the "Account" label (as tree rows, #976).
              style={{ display: "flex", gap: 10, alignItems: "center", height: 36, padding: "0 12px", borderRadius: 6, outlineOffset: -2, textDecoration: "none", background: section === s.key ? token.controlItemBgActive : undefined, color: section === s.key ? token.colorPrimary : "inherit", fontWeight: section === s.key ? 500 : 400 }}
            >
              {s.icon}
              {s.label}
            </Link>
          ))}
        </nav>
      </Layout.Sider>
      <Layout.Content style={{ overflow: "auto", padding: "28px var(--rq-page-x) 32px" }}>
        <div style={{ maxWidth: section === "keys" ? 1000 : 800 }}>{section === "profile" ? <Profile /> : section === "preferences" ? <Preferences /> : <Keys />}</div>
      </Layout.Content>
    </>
  );
}

/** "Couldn't load …" with a way to ask again, in place of an empty list that would look like "you have none". */
function LoadError({ what, error, retry, style }: { what: string; error: Error; retry: () => void; style?: CSSProperties }) {
  return <Alert type="error" showIcon message={`Couldn't load your ${what}`} description={error.message} action={<Button onClick={retry}>Try again</Button>} style={style} />;
}

function Profile() {
  const me = useMe();
  if (!me.data) return null;
  if (me.data.id === PERSONAL_ID) {
    return <SignedOut title="Profile" message="You're not signed in" description="Your profile, roles and active sessions come from your organization's server." />;
  }
  return <SignedInProfile m={me.data} />;
}

function SignedInProfile({ m }: { m: Me }) {
  const { token } = theme.useToken();
  const { message, modal } = App.useApp();
  const qc = useQueryClient();
  const fail = (e: Error) => message.error(`Couldn't sign out: ${e.message}`);
  const sessions = useQuery({ queryKey: ["sessions"], queryFn: () => get<Session[]>("/api/me/sessions") });
  const signOut = useMutation({ mutationFn: (id: string) => del(`/api/me/sessions/${id}`), onSuccess: () => qc.invalidateQueries({ queryKey: ["sessions"] }), onError: fail });
  const signOutOthers = useMutation({
    mutationFn: () => del<{ signedOut: number }>("/api/me/sessions"),
    onSuccess: (r) => (message.success(`Signed out ${r?.signedOut ?? 0} other ${r?.signedOut === 1 ? "session" : "sessions"}`), qc.invalidateQueries({ queryKey: ["sessions"] })),
    onError: fail,
  });
  return (
    <>
      <PageHeader title="Profile" subtitle={`Your identity comes from ${m.identityProvider}. Change it there and Requara picks up the changes at your next sign-in.`} />
      <Space direction="vertical" size={16} style={{ width: "100%" }}>
        <Card>
          <div style={{ display: "flex", alignItems: "center", gap: 16 }}>
            <Avatar size={64} style={{ background: token.colorPrimaryBg, color: token.colorPrimaryText, fontSize: 22 }}>
              {initials(m.name)}
            </Avatar>
            <div style={{ flex: 1 }}>
              <Space>
                <Typography.Text strong style={{ fontSize: 20 }}>
                  {m.name}
                </Typography.Text>
                <Tag color="blue">{m.memberRole === "owner" ? "Owner" : m.memberRole === "editor" ? "Editor" : "Viewer"}</Tag>
              </Space>
              <div style={{ color: token.colorTextTertiary }}>{m.email}</div>
            </div>
            {m.accountUrl && (
              <Button icon={<ExportOutlined />} iconPosition="end" href={m.accountUrl} target="_blank" rel="noreferrer">
                Manage account
              </Button>
            )}
          </div>
        </Card>
        <Card title="Identity" extra={<Typography.Text type="secondary">Read-only, synced from {m.identityProvider}</Typography.Text>}>
          <Descriptions column={1} labelStyle={{ width: 180 }}>
            <Descriptions.Item label="Username">{m.username}</Descriptions.Item>
            <Descriptions.Item label="Email">
              {m.email} <Tag color="success" style={{ marginLeft: 8 }}>Verified</Tag>
            </Descriptions.Item>
            <Descriptions.Item label="Identity provider">{m.identityProvider}</Descriptions.Item>
            <Descriptions.Item label="Subject ID">
              <Typography.Text copyable style={mono}>
                {m.id}
              </Typography.Text>
            </Descriptions.Item>
            <Descriptions.Item label="Last sign-in">{dayjs(m.lastLoginAt).format("MMM D, HH:mm")}</Descriptions.Item>
          </Descriptions>
        </Card>
        <Card title="Roles and groups" extra={<Typography.Text type="secondary">Ask your identity provider's admin to change them</Typography.Text>}>
          <Descriptions column={1} labelStyle={{ width: 180 }}>
            <Descriptions.Item label="Roles">
              {m.roles.filter((r) => !r.startsWith("default-roles")).length ? (
                m.roles
                  .filter((r) => !r.startsWith("default-roles"))
                  .map((r) => (
                    <Tag key={r} color="blue">
                      {r}
                    </Tag>
                  ))
              ) : (
                <Typography.Text type="secondary">None</Typography.Text>
              )}
            </Descriptions.Item>
            <Descriptions.Item label="Groups">{m.groups.length ? m.groups.map((g) => <Tag key={g}>{g}</Tag>) : <Typography.Text type="secondary">None</Typography.Text>}</Descriptions.Item>
            <Descriptions.Item label="Can publish APIs">{m.canPublish ? "Yes" : "No (needs a publisher role or group; ask your admin)"}</Descriptions.Item>
          </Descriptions>
        </Card>
        <Card title="Active sessions" styles={{ body: { padding: 0 } }}>
          {sessions.isError && <LoadError what="sessions" error={sessions.error} retry={() => sessions.refetch()} style={{ margin: "14px 24px 0" }} />}
          {sessions.data?.map((s) => (
            <div key={s.id} style={{ display: "flex", alignItems: "center", gap: 12, padding: "14px 24px", borderBottom: `1px solid ${token.colorSplit}` }}>
              <div style={{ flex: 1 }}>
                <div style={{ fontWeight: 500 }}>{s.device}</div>
                <Typography.Text type="secondary" style={{ fontSize: 13 }}>
                  {s.ip} · started {timeAgo(s.createdAt)} · last active {timeAgo(s.lastSeenAt)}
                </Typography.Text>
              </div>
              {s.current ? <Tag color="success">This device</Tag> : <Button type="text" danger aria-label={`Sign out ${s.device}`} onClick={() => signOut.mutate(s.id)}>Sign out</Button>}
            </div>
          ))}
          <div style={{ padding: "12px 24px" }}>
            <Button
              type="link"
              danger
              style={{ padding: 0 }}
              disabled={(sessions.data?.length ?? 0) < 2}
              onClick={() => modal.confirm({ title: "Sign out of all other sessions?", okText: "Sign out", okButtonProps: { danger: true }, onOk: () => signOutOthers.mutateAsync() })}
            >
              Sign out of all other sessions
            </Button>
          </div>
        </Card>
      </Space>
    </>
  );
}

/** A setting. Its label has the id `${id}-label`: controls take it with aria-labelledby (a Select with this id does so itself). */
function Row({ id, label, desc, children, last }: { id: string; label: string; desc?: string; children: ReactNode; last?: boolean }) {
  const { token } = theme.useToken();
  return (
    <div className="rq-setting" style={{ display: "flex", alignItems: "center", gap: 24, padding: "14px 24px", borderBottom: last ? undefined : `1px solid ${token.colorSplit}` }}>
      <div style={{ flex: 1 }}>
        <div id={`${id}-label`} style={{ fontWeight: 500 }}>{label}</div>
        {desc && <Typography.Text type="secondary" style={{ fontSize: 13 }}>{desc}</Typography.Text>}
      </div>
      {children}
    </div>
  );
}

/** Names a Segmented, which has no label of its own, with its Row's label. */
const Named = ({ by, children }: { by: string; children: ReactNode }) => (
  <div role="group" aria-labelledby={`${by}-label`}>
    {children}
  </div>
);

const TIMEOUT = { min: 1000, max: 300000 };
/** Keeps what is typed, saves it once it is in range, and goes to the nearest allowed value on blur. */
function DefaultTimeout({ value, onSave }: { value: number; onSave: (ms: number) => void }) {
  const [typed, setTyped] = useState<number | null | undefined>(); // undefined: not being edited
  const save = (v: number) => v !== value && onSave(v);
  return (
    <InputNumber
      aria-label="Default timeout"
      value={typed === undefined ? value : typed}
      {...TIMEOUT}
      clamp={false}
      step={1000}
      suffix="ms"
      style={{ width: 160 }}
      onChange={(v) => {
        setTyped(v);
        if (v !== null && Number.isInteger(v) && v >= TIMEOUT.min && v <= TIMEOUT.max) save(v);
      }}
      onBlur={() => {
        if (typed != null) save(Math.min(TIMEOUT.max, Math.max(TIMEOUT.min, Math.round(typed))));
        setTyped(undefined);
      }}
    />
  );
}

function Preferences() {
  const { prefs, setPrefs } = usePrefs();
  const signedOut = useMe().data?.id === PERSONAL_ID;
  const card = { styles: { body: { padding: 0 } } };
  return (
    <>
      <PageHeader title="Preferences" subtitle={signedOut ? "Kept in this browser." : "Saved to your account and applied on every device."} />
      <Space direction="vertical" size={16} style={{ width: "100%" }}>
        <Card title="Appearance" {...card}>
          <Row id="pref-theme" label="Theme">
            <Named by="pref-theme">
              <Segmented value={prefs.theme ?? "dark"} onChange={(v) => setPrefs({ theme: v as "light" })} options={[{ value: "light", label: "Light" }, { value: "dark", label: "Dark" }, { value: "system", label: "System" }]} />
            </Named>
          </Row>
          <Row id="pref-density" label="Density" desc="Compact fits more rows in tables and the sidebar.">
            <Named by="pref-density">
              <Segmented value={prefs.density ?? "comfortable"} onChange={(v) => setPrefs({ density: v as "compact" })} options={[{ value: "comfortable", label: "Comfortable" }, { value: "compact", label: "Compact" }]} />
            </Named>
          </Row>
          <Row id="pref-font" label="Code font" last>
            <Space.Compact>
              <Select id="pref-font" value={codeFontChoice(prefs.codeFont)} style={{ width: 170 }} onChange={(v) => setPrefs({ codeFont: v })} options={CODE_FONTS} />
              {/* Reads "Code font size, 13 px": the Select looks for its id + "-label". */}
              <span id="pref-font-size-label" hidden>Code font size</span>
              <Select id="pref-font-size" value={prefs.codeFontSize ?? 13} style={{ width: 80 }} onChange={(v) => setPrefs({ codeFontSize: v })} options={[12, 13, 14, 15, 16].map((n) => ({ value: n, label: `${n} px` }))} />
            </Space.Compact>
          </Row>
        </Card>
        <Card title="Requests" {...card}>
          <Row id="pref-send" label={`Send with ${shortcut("⌘↵")}`} desc={`Otherwise ${shortcut("⌘↵")} inserts a new line in the body editor.`}>
            <Switch aria-labelledby="pref-send-label" checked={prefs.sendWithCmdEnter !== false} onChange={(v) => setPrefs({ sendWithCmdEnter: v })} />
          </Row>
          <Row id="pref-save" label="Save responses to history" desc={signedOut ? "History stays in this browser." : "Bodies over 64 KB go to object storage."}>
            <Switch aria-labelledby="pref-save-label" checked={prefs.saveResponses !== false} onChange={(v) => setPrefs({ saveResponses: v })} />
          </Row>
          <Row id="pref-timeout" label="Default timeout" last>
            <DefaultTimeout value={prefs.defaultTimeoutMs ?? 30000} onSave={(v) => setPrefs({ defaultTimeoutMs: v })} />
          </Row>
        </Card>
        <AgentCard card={card} />
        <Card title="Email notifications" {...card}>
          <Row id="pref-published" label="An API in my workspace is published">
            <Switch aria-labelledby="pref-published-label" checked={prefs.notifyPublished !== false} onChange={(v) => setPrefs({ notifyPublished: v })} />
          </Row>
          <Row id="pref-mock" label="A mock server stops">
            <Switch aria-labelledby="pref-mock-label" checked={prefs.notifyMockStopped !== false} onChange={(v) => setPrefs({ notifyMockStopped: v })} />
          </Row>
          <Row id="pref-digest" label="Weekly usage digest" last>
            <Switch aria-labelledby="pref-digest-label" checked={!!prefs.weeklyDigest} onChange={(v) => setPrefs({ weeklyDigest: v })} />
          </Row>
        </Card>
        <McpCard prefs={prefs} signedOut={signedOut} />
      </Space>
    </>
  );
}

type Agent = { enabled: boolean; url: string; token: string };
const AGENT_KEY = "requara.agent";
function loadAgent(): Agent {
  try {
    return { enabled: false, url: "http://127.0.0.1:47321", token: "", ...JSON.parse(localStorage.getItem(AGENT_KEY) ?? "{}") };
  } catch {
    return { enabled: false, url: "http://127.0.0.1:47321", token: "" };
  }
}

/** Pairs this browser with requara-agent, which sends My workspace's requests without CORS limits. */
function AgentCard({ card }: { card: object }) {
  const { message } = App.useApp();
  const [a, setA] = useState<Agent>(loadAgent);
  const [status, setStatus] = useState<"" | "ok" | "down">("");
  const save = (p: Partial<Agent>) => {
    const next = { ...a, ...p };
    setA(next);
    if (p.url !== undefined || p.token !== undefined) setStatus(""); // "Connected" was about the old address and token
    localStorage.setItem(AGENT_KEY, JSON.stringify(next));
  };
  const test = async () => {
    try {
      const r = await fetch(a.url.replace(/\/$/, "") + "/send", {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Requara-Agent-Token": a.token },
        body: JSON.stringify({ method: "GET", url: a.url.replace(/\/$/, "") + "/health", headers: {}, body: "" }),
      });
      if (r.status === 401) throw new Error("The token doesn't match. Copy it again from the agent's window.");
      if (!r.ok) throw new Error(`The agent answered ${r.status}`);
      setStatus("ok");
      message.success("Connected to the Requara agent");
    } catch (e) {
      setStatus("down");
      message.error((e as Error).message.includes("token") ? (e as Error).message : "Couldn't reach the agent. Is requara-agent running?");
    }
  };
  return (
    <Card title="Local agent" {...card}>
      <Typography.Paragraph type="secondary" style={{ margin: "12px 24px" }}>
        In My workspace, requests are sent by this browser, so APIs that don't allow other websites (CORS), cookies and some headers don't work. Run <Typography.Text code>requara-agent</Typography.Text> on your
        computer and paste the token it prints: Requara then sends My workspace's requests through it. Team workspaces send from your organization's server and don't need it.
      </Typography.Paragraph>
      <Row id="agent-on" label="Send through the agent">
        <Switch aria-labelledby="agent-on-label" checked={a.enabled} disabled={!a.token} onChange={(enabled) => save({ enabled })} />
      </Row>
      <Row id="agent-url" label="Agent address">
        <Input aria-labelledby="agent-url-label" value={a.url} onChange={(e) => save({ url: e.target.value })} style={{ width: 260, fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace" }} />
      </Row>
      <Row id="agent-token" label="Pairing token" last>
        <Space.Compact>
          <Input.Password aria-labelledby="agent-token-label" value={a.token} onChange={(e) => save({ token: e.target.value.trim() })} placeholder="ska_…" style={{ width: 260 }} />
          <Button onClick={test} disabled={!a.token}>
            {status === "ok" ? "Connected" : "Test"}
          </Button>
        </Space.Compact>
      </Row>
    </Card>
  );
}

export const SCOPES = [
  { value: "collections:read", desc: "Read collections and requests" },
  { value: "collections:write", desc: "Create and edit requests" },
  { value: "environments:read", desc: "Read environments" },
  { value: "environments:write", desc: "Create and edit environments" },
  { value: "history:read", desc: "Read History" },
  { value: "runs:write", desc: "Send requests" },
  { value: "metrics:read", desc: "Read history and mock calls" },
  { value: "full access", desc: "Everything you can do" },
];

function Keys() {
  const me = useMe();
  if (!me.data) return null;
  if (me.data.id === PERSONAL_ID) {
    return <SignedOut title="API keys" subtitle={KEYS_SUBTITLE} message="API keys belong to an organization account" description="Sign in to your organization to create one." />;
  }
  return <SignedInKeys />;
}

const KEYS_SUBTITLE = "Personal keys call the Requara API as you. Use them in CI and scripts.";

function SignedInKeys() {
  const { token } = theme.useToken();
  const { modal, message } = App.useApp();
  const qc = useQueryClient();
  const keys = useQuery({ queryKey: ["keys"], queryFn: () => get<ApiKey[]>("/api/me/keys") });
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<{ key: string; apiKey: ApiKey } | null>(null);
  const revoke = useMutation({ mutationFn: (id: string) => del(`/api/me/keys/${id}`), onSuccess: () => qc.invalidateQueries({ queryKey: ["keys"] }), onError: (e: Error) => message.error(e.message) });
  const dead = (k: ApiKey) => !!k.revokedAt || (!!k.expiresAt && dayjs(k.expiresAt).isBefore(dayjs()));

  return (
    <>
      <PageHeader title="API keys" subtitle={KEYS_SUBTITLE} extra={<Button type="primary" onClick={() => setCreating(true)}>Create key</Button>} />
      <Alert type="info" showIcon message={<span>Keys inherit your roles and groups. Send them as <Typography.Text code>Authorization: Bearer rk_live_…</Typography.Text>. Revoked keys stop working immediately.</span>} style={{ marginBottom: 16 }} />
      {keys.isError && <LoadError what="keys" error={keys.error} retry={() => keys.refetch()} style={{ marginBottom: 16 }} />}
      {(keys.data || !keys.isError) && <Table<ApiKey>
        rowKey="id"
        loading={keys.isLoading}
        dataSource={keys.data}
        pagination={false}
        locale={{ emptyText: "No keys yet" }}
        columns={[
          { title: "Name", ellipsis: true, minWidth: 110, tooltip: (k) => k.name, render: (_, k) => <span style={{ fontWeight: 500, color: dead(k) ? token.colorTextQuaternary : undefined }}>{k.name}</span> },
          { title: "Key", width: 200, render: (_, k) => <span style={{ ...mono, fontSize: 12, color: dead(k) ? token.colorTextQuaternary : token.colorTextSecondary }}>{k.prefix}…{k.last4}</span> },
          { title: "Scopes", render: (_, k) => k.scopes.map((s) => <Tag key={s} color={dead(k) ? undefined : s === "full access" ? "warning" : undefined}>{s}</Tag>) },
          { title: "Last used", width: 120, render: (_, k) => <Typography.Text type="secondary">{k.lastUsedAt ? timeAgo(k.lastUsedAt) : "Never"}</Typography.Text> },
          {
            title: "Expires",
            width: 130,
            render: (_, k) =>
              k.revokedAt ? <Typography.Text type="secondary">Revoked</Typography.Text> : !k.expiresAt ? <Typography.Text type="warning">Never</Typography.Text> : dead(k) ? <Typography.Text type="secondary">Expired</Typography.Text> : dayjs(k.expiresAt).format("MMM D, YYYY"),
          },
          {
            width: 90,
            align: "right",
            render: (_, k) => (
              <Button
                type="link"
                danger
                aria-label={`${dead(k) ? "Delete" : "Revoke"} ${k.name}`}
                style={{ padding: 0 }}
                onClick={() =>
                  dead(k)
                    ? revoke.mutate(k.id)
                    : modal.confirm({
                        title: `Revoke ${k.name}?`,
                        content: `Anything using ${k.prefix}…${k.last4} will start getting 401 errors. You can't undo this.`,
                        okText: "Revoke key",
                        okButtonProps: { danger: true },
                        onOk: () => revoke.mutateAsync(k.id).then(() => message.success("Key revoked")),
                      })
                }
              >
                {dead(k) ? "Delete" : "Revoke"}
              </Button>
            ),
          },
        ]}
      />}
      <CreateKey open={creating} onClose={() => setCreating(false)} onCreated={(c) => (setCreating(false), setCreated(c), qc.invalidateQueries({ queryKey: ["keys"] }))} />
      {/* Only Done closes it: a click outside, Escape or a stray X would lose a key that can't be shown again. */}
      <Modal open={!!created} title="Copy your new key" closable={false} footer={<Button type="primary" onClick={() => setCreated(null)}>Done</Button>}>
        <Alert type="warning" showIcon message="This is the only time you'll see the full key. Store it in your secrets manager." style={{ margin: "12px 0" }} />
        <Input readOnly aria-label="New API key" value={created?.key} style={mono} addonAfter={<Typography.Text copyable={{ text: created?.key ?? "" }} />} />
        <Typography.Text type="secondary" style={{ display: "block", marginTop: 12, fontSize: 13 }}>
          {created?.apiKey.name} · {created?.apiKey.scopes.join(", ")} · {created?.apiKey.expiresAt ? `expires ${dayjs(created.apiKey.expiresAt).format("MMM D, YYYY")}` : "never expires"}
        </Typography.Text>
      </Modal>
    </>
  );
}

export function CreateKey({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: (c: { key: string; apiKey: ApiKey }) => void }) {
  const [form] = Form.useForm();
  const { message } = App.useApp();
  const create = useMutation({
    mutationFn: (v: { name: string; scopes: string[]; expiresInDays: number }) => post<{ key: string; apiKey: ApiKey }>("/api/me/keys", v),
    onSuccess: (c) => (form.resetFields(), onCreated(c)),
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal open={open} title="Create API key" okText="Create key" onOk={() => form.submit()} onCancel={onClose} confirmLoading={create.isPending} width={520}>
      <Form form={form} layout="vertical" requiredMark={false} initialValues={{ scopes: ["collections:read", "runs:write"], expiresInDays: 90 }} onFinish={(v) => create.mutate(v)} style={{ marginTop: 16 }}>
        <Form.Item name="name" label="Name" rules={[{ required: true, message: "Name the key after where it's used" }]}>
          <Input placeholder="Staging deploy bot" autoFocus />
        </Form.Item>
        <Form.Item name="scopes" label="Scopes" rules={[{ required: true, message: "Pick at least one scope" }]}>
          <Checkbox.Group style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {SCOPES.map((s) => (
              <Checkbox key={s.value} value={s.value}>
                <span style={{ ...mono, fontSize: 13 }}>{s.value}</span> <Typography.Text type="secondary" style={{ fontSize: 13 }}>{s.desc}</Typography.Text>
              </Checkbox>
            ))}
          </Checkbox.Group>
        </Form.Item>
        <Form.Item name="expiresInDays" label="Expires">
          <Select options={[{ value: 30, label: "In 30 days" }, { value: 90, label: "In 90 days" }, { value: 365, label: "In 1 year" }, { value: 0, label: "Never (not recommended)" }]} />
        </Form.Item>
      </Form>
    </Modal>
  );
}
