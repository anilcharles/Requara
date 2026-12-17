import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Avatar, Button, Descriptions, Drawer, Form, Input, Modal, Popconfirm, Select, Space, Table, Tabs, Tag, theme, Tooltip, Typography, type FormInstance } from "../../ui/kit";
import { useEffect, useLayoutEffect, useRef, useState, type ReactElement } from "react";
import { del, get, post, type AdminInvite, type AdminUser, type AdminUserDetail, type AdminWorkspace } from "../../api";
import { PageHeader } from "../../components/bits";
import { timeAgo } from "../../lib";
import { initials } from "../../shell/Header";
import { useMe } from "../../shell/session";
import { LoadError, SelectLabel } from "./parts";
import { useServerInfo } from "./Admin";

const tagWhole = { flexShrink: 0, whiteSpace: "nowrap" };

// The Status cell shows Admin and the state tag whole, then as many optional tags (SCIM, unverified email) as fit.
// The rest fold into one "+n" tag whose title and accessible name list them (#594). The column is a fixed width,
// so one measurement per row is enough; the row remounts when its tags change.
function StatusTags({ u }: { u: AdminUser }) {
  const optional: { label: string; node: ReactElement }[] = [];
  if (u.directoryActive !== null) {
    const label = u.directoryActive ? "SCIM" : "SCIM: deactivated";
    optional.push({ label, node: <Tag key="scim" style={tagWhole}>{label}</Tag> });
  }
  if (!u.emailVerified) {
    optional.push({
      label: "Unverified email",
      node: (
        <Tooltip key="unverified" title="The sign-in provider didn't confirm this email address">
          <span style={{ flexShrink: 0, display: "inline-flex" }}>
            <Tag color="warning" style={tagWhole}>Unverified email</Tag>
          </span>
        </Tooltip>
      ),
    });
  }
  const [fit, setFit] = useState(optional.length);
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && fit > 0 && el.scrollWidth > el.clientWidth + 0.5) setFit(fit - 1);
  });
  const hidden = optional.slice(fit).map((o) => o.label);
  return (
    <div ref={box} style={{ display: "flex", alignItems: "center", gap: 4, minWidth: 0, maxWidth: "100%", overflow: "hidden" }}>
      {u.isAdmin && <Tag color="purple" style={tagWhole}>Admin</Tag>}
      {u.disabledAt ? <Tag color="error" style={tagWhole}>Deactivated</Tag> : <Tag color="success" style={tagWhole}>Active</Tag>}
      {optional.slice(0, fit).map((o) => o.node)}
      {hidden.length > 0 && (
        <Tag title={hidden.join(", ")} aria-label={`${hidden.length} more: ${hidden.join(", ")}`} style={tagWhole}>
          +{hidden.length}
        </Tag>
      )}
    </div>
  );
}

const roleLabel: Record<string, string> = { owner: "Owner", editor: "Can edit", viewer: "Can view" };

export default function AdminUsers() {
  const [q, setQ] = useState("");
  const [status, setStatus] = useState("all");
  const [open, setOpen] = useState<string | null>(null);
  const [inviting, setInviting] = useState(false);
  const users = useQuery({
    queryKey: ["admin", "users", q, status],
    queryFn: () => get<AdminUser[]>(`/api/admin/users?q=${encodeURIComponent(q)}&status=${status}`),
    placeholderData: (prev) => prev,
  });
  const invites = useQuery({ queryKey: ["admin", "invites"], queryFn: () => get<AdminInvite[]>("/api/admin/invites") });
  const info = useServerInfo();
  const providerName = (id: string) => info.data?.server.providers.find((p) => p.id === id)?.name ?? id;
  return (
    <>
      <PageHeader
        title="Users"
        subtitle="Everyone who has signed in to this server"
        extra={
          <Button type="primary" onClick={() => setInviting(true)}>
            Invite people
          </Button>
        }
      />
      <Tabs
        items={[
          {
            key: "users",
            label: `People${users.data ? ` (${users.data.length})` : ""}`,
            children: (
              <>
                <SelectLabel id="rq-users-status">Status</SelectLabel>
                <Space wrap style={{ marginBottom: 12, maxWidth: "100%" }}>
                  <Input.Search allowClear aria-label="Search people" placeholder="Search name or email" onSearch={setQ} style={{ width: 280, maxWidth: "100%" }} />
                  <Select
                    id="rq-users-status"
                    value={status}
                    onChange={setStatus}
                    style={{ width: 160 }}
                    options={[
                      { value: "all", label: "Everyone" },
                      { value: "active", label: "Active" },
                      { value: "deactivated", label: "Deactivated" },
                      { value: "admins", label: "Admins" },
                    ]}
                  />
                </Space>
                {users.isError && !users.data ? (
                  <LoadError what="people" query={users} />
                ) : (
                  <Table
                    size="middle"
                    rowKey="id"
                    loading={users.isLoading}
                    dataSource={users.data ?? []}
                    fixed
                    onRow={(u) => ({ onClick: () => setOpen(u.id), style: { cursor: "pointer" } })}
                    pagination={{ pageSize: 50, hideOnSinglePage: true }}
                    columns={[
                      {
                        title: "Name",
                        ellipsis: true,
                        minWidth: 140,
                        tooltip: (u) => [u.name, u.email].filter(Boolean).join(" · "),
                        render: (_, u) => (
                          // One line (#642, layout/L6): "name · email" in a row that can shrink; the end of the line is an "…" (#625).
                          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                            <Avatar size="small" style={{ fontSize: 11, flexShrink: 0 }}>
                              {initials(u.name || u.email)}
                            </Avatar>
                            <div style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                              <span style={{ fontWeight: 500 }}>{u.name || u.email}</span>
                              {u.name && u.email && <span style={{ fontSize: 12, opacity: 0.6 }}>{` · ${u.email}`}</span>}
                            </div>
                          </div>
                        ),
                      },
                      { title: "Signs in with", dataIndex: "provider", hideNarrow: true, render: (id: string) => providerName(id) },
                      {
                        title: "Status",
                        width: 196,
                        render: (_, u) => <StatusTags key={`${u.id}-${u.directoryActive}-${u.emailVerified}-${u.disabledAt ?? ""}-${u.isAdmin}`} u={u} />,
                      },
                      { title: "Workspaces", dataIndex: "workspaces", width: 110 },
                      { title: "Last sign-in", dataIndex: "lastLoginAt", hideNarrow: true, render: (v: string) => timeAgo(v) },
                    ]}
                  />
                )}
              </>
            ),
          },
          {
            key: "invites",
            label: `Pending invites${invites.data ? ` (${invites.data.length})` : ""}`,
            children: invites.isError && !invites.data ? <LoadError what="invites" query={invites} /> : <Invites invites={invites.data ?? []} loading={invites.isLoading} />,
          },
        ]}
      />
      <UserDrawer id={open} onClose={() => setOpen(null)} />
      <InviteModal open={inviting} onClose={() => setInviting(false)} />
    </>
  );
}

function Invites({ invites, loading }: { invites: AdminInvite[]; loading: boolean }) {
  const qc = useQueryClient();
  const { message } = App.useApp();
  const revoke = useMutation({
    mutationFn: (id: string) => del(`/api/admin/invites/${id}`),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin"] }),
    onError: (e: Error) => message.error(e.message),
  });
  const copyLink = async (email: string) => {
    const link = `${location.origin}/signin`;
    try {
      // Browsers offer the clipboard only over https or on localhost.
      await navigator.clipboard.writeText(link);
      message.success(`Sign-in link copied. Send it to ${email}; they sign in with that address.`);
    } catch {
      message.error(`Couldn't copy the link. Send ${email} this address: ${link}`, 10);
    }
  };
  return (
    <Table
      size="middle"
      rowKey="id"
      loading={loading}
      dataSource={invites}
      columns={[
        { title: "Email", dataIndex: "email" },
        { title: "Workspace", dataIndex: "workspace" },
        { title: "Role", dataIndex: "role", render: (r: string) => roleLabel[r] ?? r },
        { title: "Invited", render: (_, i) => `${timeAgo(i.createdAt)}${i.invitedBy ? ` by ${i.invitedBy}` : ""}` },
        {
          title: "",
          align: "right",
          render: (_, i) => (
            <Space>
              <Button
                size="small"
                onClick={() => copyLink(i.email)}
              >
                Copy link
              </Button>
              <Popconfirm title={`Cancel the invite for ${i.email}?`} okText="Cancel invite" okButtonProps={{ danger: true }} onConfirm={() => revoke.mutate(i.id)}>
                <Button size="small" danger>
                  Revoke
                </Button>
              </Popconfirm>
            </Space>
          ),
        },
      ]}
    />
  );
}

function InviteModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const [form] = Form.useForm<{ emails: string; workspaceId: string; role: string }>();
  const workspaces = useQuery({ queryKey: ["admin", "workspaces"], queryFn: () => get<AdminWorkspace[]>("/api/admin/workspaces"), enabled: open });
  // The list can arrive after the form is shown, so the first choice is made when it does.
  const defaultWorkspace = workspaces.data?.find((w) => w.autoJoin)?.id ?? workspaces.data?.[0]?.id;
  const [result, setResult] = useState<{ invited: string[]; link: string; emailed: boolean } | null>(null);
  const invite = useMutation({
    mutationFn: (v: { emails: string; workspaceId: string; role: string }) =>
      post<{ invited: string[]; link: string; emailed: boolean }>("/api/admin/invites", { emails: [v.emails], workspaceId: v.workspaceId, role: v.role }),
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["admin"] });
      form.resetFields();
      if (r.emailed) {
        message.success(`Invited ${r.invited.length} ${r.invited.length === 1 ? "person" : "people"}`);
        onClose();
      } else setResult(r);
    },
    onError: (e: Error) => message.error(e.message),
  });
  const close = () => {
    setResult(null);
    onClose();
  };
  return (
    <Modal title="Invite people" open={open} onCancel={close} okText="Invite" confirmLoading={invite.isPending} onOk={() => (result ? close() : form.submit())} cancelButtonProps={{ style: result ? { display: "none" } : undefined }}>
      {result ? (
        <Alert
          type="success"
          showIcon
          message={`Invited ${result.invited.join(", ")}`}
          description={
            <>
              Email isn't set up on this server, so send them the sign-in link yourself:{" "}
              <Typography.Text copyable>{result.link}</Typography.Text>
            </>
          }
        />
      ) : (
        <Form
          form={form}
          layout="vertical"
          initialValues={{ role: "editor" }}
          onFinish={(v) => invite.mutate(v)}
        >
          <Form.Item name="emails" label="Email addresses" rules={[{ required: true, message: "Enter at least one address" }]} extra="Separate several with commas or new lines.">
            <Input.TextArea rows={3} placeholder="ana@acme.com, ben@acme.com" />
          </Form.Item>
          <Space.Compact block>
            <Form.Item name="workspaceId" label="Workspace" style={{ flex: 1 }} rules={[{ required: true }]}>
              <Select options={(workspaces.data ?? []).map((w) => ({ value: w.id, label: w.name }))} />
            </Form.Item>
            <Form.Item name="role" label="Role" style={{ width: 150 }}>
              <Select options={Object.entries(roleLabel).map(([value, label]) => ({ value, label }))} />
            </Form.Item>
          </Space.Compact>
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            Invited people may sign in even when their email domain isn't in REQUARA_ALLOWED_DOMAINS.
          </Typography.Text>
          {/* Last, so its effect runs after the fields above listen for changes. */}
          <DefaultWorkspace id={defaultWorkspace} form={form} />
        </Form>
      )}
    </Modal>
  );
}

/** Picks a workspace once the form is there and none is chosen yet. */
function DefaultWorkspace({ id, form }: { id?: string; form: FormInstance }) {
  useEffect(() => {
    if (id && !form.getFieldValue("workspaceId")) form.setFieldsValue({ workspaceId: id });
  }, [id, form]);
  return null;
}

function UserDrawer({ id, onClose }: { id: string | null; onClose: () => void }) {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const qc = useQueryClient();
  const me = useMe();
  const detail = useQuery({ queryKey: ["admin", "user", id], queryFn: () => get<AdminUserDetail>(`/api/admin/users/${encodeURIComponent(id!)}`), enabled: !!id });
  const act = useMutation({
    mutationFn: (a: "deactivate" | "reactivate" | "signout" | "delete") =>
      a === "delete" ? del(`/api/admin/users/${encodeURIComponent(id!)}`) : post(`/api/admin/users/${encodeURIComponent(id!)}/${a}`),
    onSuccess: (_, a) => {
      qc.invalidateQueries({ queryKey: ["admin"] });
      message.success({ deactivate: "Deactivated and signed out", reactivate: "Reactivated", signout: "Signed out everywhere", delete: "Deleted" }[a]);
      if (a === "delete") onClose();
    },
    onError: (e: Error) => message.error(e.message),
  });
  const u = detail.data?.user;
  const self = u?.id === me.data?.id;
  return (
    <Drawer open={!!id} onClose={onClose} width={560} title={u ? u.name || u.email : detail.isError ? "User" : " "} loading={detail.isLoading}>
      {detail.isError && !u && <LoadError what="this person" query={detail} />}
      {u && (
        <>
          {u.isAdmin && (
            <Alert
              type="info"
              showIcon
              style={{ marginBottom: 16 }}
              message="Instance admin"
              description="Listed in REQUARA_ADMIN_EMAILS on the server. To take admin rights away, remove the address there and restart."
            />
          )}
          <Descriptions column={1} size="small" labelStyle={{ width: 140, color: token.colorTextSecondary }}>
            <Descriptions.Item label="Email">
              {u.email} {!u.emailVerified && <Tag color="warning">Unverified</Tag>}
            </Descriptions.Item>
            <Descriptions.Item label="Signs in with">{u.provider}</Descriptions.Item>
            <Descriptions.Item label="Account id">
              {/* One line, as tall as the other rows: a long id shrinks with an ellipsis; the copy icon stays
                  beside it (centred on the line, not growing it) and copies the full id. */}
              <span style={{ display: "flex", alignItems: "center", minWidth: 0, height: "1lh" }}>
                <Typography.Text ellipsis title={u.id} style={{ fontSize: 12 }}>
                  {u.id}
                </Typography.Text>
                <Typography.Text copyable={{ text: u.id }} style={{ flexShrink: 0 }} />
              </span>
            </Descriptions.Item>
            <Descriptions.Item label="Joined">{timeAgo(u.createdAt)}</Descriptions.Item>
            <Descriptions.Item label="Last sign-in">{timeAgo(u.lastLoginAt)}</Descriptions.Item>
            <Descriptions.Item label="Status">{u.disabledAt ? <Tag color="error">Deactivated {timeAgo(u.disabledAt)}</Tag> : <Tag color="success">Active</Tag>}</Descriptions.Item>
          </Descriptions>
          <Typography.Title level={5} style={{ marginTop: 24 }}>
            Workspaces
          </Typography.Title>
          <Table
            size="small"
            pagination={false}
            rowKey="workspaceId"
            dataSource={detail.data?.memberships}
            locale={{ emptyText: "Not in any workspace" }}
            columns={[
              // Kit table sizing: a long name ends in an ellipsis (full name on hover), Role keeps its own floor (#624).
              { title: "Workspace", dataIndex: "name", ellipsis: true, minWidth: 120 },
              { title: "Role", dataIndex: "role", minWidth: 72, render: (r: string) => roleLabel[r] },
            ]}
          />
          <Typography.Title level={5} style={{ marginTop: 24 }}>
            Signed in on
          </Typography.Title>
          <Table
            size="small"
            pagination={false}
            rowKey={(s) => s.createdAt + s.device}
            dataSource={detail.data?.sessions}
            locale={{ emptyText: "No active sessions" }}
            columns={[
              // Kit table sizing: Device takes the spare width and ends in an ellipsis (#624).
              // A long IPv6 address is cut with an ellipsis, the full value in its title (#497).
              { title: "Device", dataIndex: "device", ellipsis: true, minWidth: 120 },
              {
                title: "IP",
                dataIndex: "ip",
                ellipsis: true,
                minWidth: 120,
                render: (v: string) => (
                  <span className="rq-mono" title={v} style={{ fontSize: 12, display: "block", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {v}
                  </span>
                ),
              },
              { title: "Last seen", dataIndex: "lastSeenAt", ellipsis: true, minWidth: 96, render: (v: string) => timeAgo(v) },
            ]}
          />
          <Space style={{ marginTop: 24 }} wrap>
            <Button disabled={!u.sessions} loading={act.isPending && act.variables === "signout"} onClick={() => act.mutate("signout")}>
              Sign out everywhere
            </Button>
            {u.disabledAt ? (
              <Button onClick={() => act.mutate("reactivate")} loading={act.isPending && act.variables === "reactivate"}>
                Reactivate
              </Button>
            ) : (
              <Popconfirm
                title={`Deactivate ${u.name || u.email}?`}
                description="They're signed out and can't sign in until reactivated. Their work stays."
                okText="Deactivate"
                okButtonProps={{ danger: true }}
                disabled={u.isAdmin || self}
                onConfirm={() => act.mutate("deactivate")}
              >
                <Button danger disabled={u.isAdmin || self}>
                  Deactivate
                </Button>
              </Popconfirm>
            )}
            <Popconfirm
              title={`Delete ${u.name || u.email}?`}
              description="Removes the account, its API keys and request history. APIs and requests they made stay in their workspaces. If they can still sign in, they get a new, empty account."
              okText="Delete"
              okButtonProps={{ danger: true }}
              disabled={u.isAdmin || self}
              onConfirm={() => act.mutate("delete")}
            >
              <Button danger type="text" disabled={u.isAdmin || self}>
                Delete account
              </Button>
            </Popconfirm>
          </Space>
        </>
      )}
    </Drawer>
  );
}
