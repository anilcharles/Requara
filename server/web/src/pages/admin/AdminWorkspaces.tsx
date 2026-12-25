import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { App, Button, Checkbox, Drawer, Form, Input, Modal, Popconfirm, Select, Space, Table, Tag, Typography, type InputRef } from "../../ui/kit";
import { useRef, useState } from "react";
import { del, get, patch, post, put, type AdminUser, type AdminWorkspace, type WorkspaceMember } from "../../api";
import { PageHeader } from "../../components/bits";
import { timeAgo } from "../../lib";
import { LabelledSwitch, LoadError, SelectLabel } from "./parts";

const roles = [
  { value: "owner", label: "Owner" },
  { value: "editor", label: "Can edit" },
  { value: "viewer", label: "Can view" },
];

export default function AdminWorkspaces() {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const list = useQuery({ queryKey: ["admin", "workspaces"], queryFn: () => get<AdminWorkspace[]>("/api/admin/workspaces") });
  const [creating, setCreating] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  // From the list, so the drawer follows a rename.
  const open = list.data?.find((w) => w.id === openId);
  const [form] = Form.useForm<{ name: string; autoJoin: boolean; ownerEmail: string }>();
  const create = useMutation({
    mutationFn: (v: { name: string; autoJoin: boolean; ownerEmail: string }) => post("/api/admin/workspaces", v),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["admin"] });
      qc.invalidateQueries({ queryKey: ["workspaces"] });
      setCreating(false);
      form.resetFields();
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <>
      <PageHeader
        title="Workspaces"
        subtitle="Every workspace on this server"
        extra={
          <Button type="primary" onClick={() => setCreating(true)}>
            New workspace
          </Button>
        }
      />
      {list.isError && !list.data ? (
        <LoadError what="workspaces" query={list} />
      ) : (
        <Table
          size="middle"
          rowKey="id"
          loading={list.isLoading}
          dataSource={list.data ?? []}
          onRow={(w) => ({ onClick: () => setOpenId(w.id), style: { cursor: "pointer" } })}
          columns={[
            {
              title: "Name",
              ellipsis: true,
              minWidth: 120,
              tooltip: (w) => w.name,
              render: (_, w) => (
                <Space style={{ maxWidth: "100%" }}>
                  <span style={{ fontWeight: 500, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis" }}>{w.name}</span>
                  {w.autoJoin && <Tag color="blue">Auto-join · viewer</Tag>}
                  {w.owners === 0 && <Tag color="warning">No owner</Tag>}
                </Space>
              ),
            },
            { title: "Members", dataIndex: "members", width: 100, align: "right", render: (v: number) => <span style={{ fontVariantNumeric: "tabular-nums" }}>{v}</span> },
            { title: "APIs", dataIndex: "apis", width: 80, align: "right", render: (v: number) => <span style={{ fontVariantNumeric: "tabular-nums" }}>{v}</span> },
            { title: "Requests", dataIndex: "requests", width: 100, align: "right", render: (v: number) => <span style={{ fontVariantNumeric: "tabular-nums" }}>{v}</span> },
            { title: "Invites", dataIndex: "invites", width: 90, align: "right", render: (v: number) => <span style={{ fontVariantNumeric: "tabular-nums" }}>{v}</span> },
            { title: "Created", dataIndex: "createdAt", render: (v: string) => timeAgo(v) },
          ]}
        />
      )}
      <Modal title="New workspace" open={creating} onCancel={() => setCreating(false)} okText="Create" confirmLoading={create.isPending} onOk={() => form.submit()}>
        <Form form={form} layout="vertical" initialValues={{ autoJoin: false }} onFinish={(v) => create.mutate(v)}>
          <Form.Item name="name" label="Name" rules={[{ required: true, message: "Name the workspace" }]}>
            <Input placeholder="Platform team" />
          </Form.Item>
          <Form.Item name="ownerEmail" label="Owner (optional)" extra="Someone who has signed in before. Leave empty and invite an owner afterwards.">
            <Input placeholder="ana@acme.com" />
          </Form.Item>
          <Form.Item name="autoJoin" valuePropName="checked">
            <Checkbox>Everyone who signs up joins this workspace</Checkbox>
          </Form.Item>
        </Form>
      </Modal>
      {open && <WorkspaceDrawer key={open.id} ws={open} onClose={() => setOpenId(null)} />}
    </>
  );
}

function WorkspaceDrawer({ ws, onClose }: { ws: AdminWorkspace; onClose: () => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const members = useQuery({ queryKey: ["admin", "ws-members", ws.id], queryFn: () => get<WorkspaceMember[]>(`/api/admin/workspaces/${ws.id}/members`) });
  const users = useQuery({ queryKey: ["admin", "users", "", "active"], queryFn: () => get<AdminUser[]>("/api/admin/users?status=active") });
  const [name, setName] = useState(ws.name);
  const [autoJoin, setAutoJoin] = useState(ws.autoJoin);
  const [deleting, setDeleting] = useState(false);
  const [typed, setTyped] = useState("");
  const confirmName = useRef<InputRef>(null);
  const [adding, setAdding] = useState<{ userId?: string; role: string }>({ role: "editor" });
  const refresh = () => {
    qc.invalidateQueries({ queryKey: ["admin"] });
    qc.invalidateQueries({ queryKey: ["workspaces"] });
  };
  const fail = (e: Error) => message.error(e.message);
  const update = useMutation({ mutationFn: (v: { name?: string; autoJoin?: boolean }) => patch(`/api/admin/workspaces/${ws.id}`, v), onSuccess: refresh, onError: fail });
  const setRole = useMutation({ mutationFn: (v: { userId: string; role: string }) => put(`/api/admin/workspaces/${ws.id}/members/${encodeURIComponent(v.userId)}`, { role: v.role }), onSuccess: refresh, onError: fail });
  const remove = useMutation({ mutationFn: (userId: string) => del(`/api/admin/workspaces/${ws.id}/members/${encodeURIComponent(userId)}`), onSuccess: refresh, onError: fail });
  const destroy = useMutation({
    mutationFn: () => del(`/api/admin/workspaces/${ws.id}`),
    onSuccess: () => {
      refresh();
      onClose();
    },
    onError: fail,
  });
  const memberIds = new Set((members.data ?? []).map((m) => m.userId));
  return (
    <Drawer open onClose={onClose} width={640} title={ws.name}>
      <Space.Compact block style={{ marginBottom: 12 }}>
        <Input aria-label="Workspace name" value={name} onChange={(e) => setName(e.target.value)} />
        <Button disabled={!name.trim() || name.trim() === ws.name} onClick={() => update.mutate({ name: name.trim() })}>
          Rename
        </Button>
      </Space.Compact>
      <Space style={{ marginBottom: 24 }}>
        <LabelledSwitch
          checked={autoJoin}
          onChange={(v) => {
            setAutoJoin(v);
            update.mutate({ autoJoin: v }, { onError: () => setAutoJoin(!v) });
          }}
        >
          Everyone who signs up joins this workspace (as a viewer)
        </LabelledSwitch>
      </Space>
      <Typography.Title level={5}>Members</Typography.Title>
      <SelectLabel id="rq-ws-add-person">Person to add</SelectLabel>
      <SelectLabel id="rq-ws-add-role">Their role</SelectLabel>
      <Space.Compact block style={{ marginBottom: 12 }}>
        <Select
          id="rq-ws-add-person"
          showSearch
          placeholder="Add someone who has signed in"
          style={{ flex: 1 }}
          value={adding.userId}
          onChange={(userId) => setAdding({ ...adding, userId })}
          optionFilterProp="label"
          options={(users.data ?? []).filter((u) => !memberIds.has(u.id)).map((u) => ({ value: u.id, label: u.name ? `${u.name} <${u.email}>` : u.email }))}
        />
        <Select id="rq-ws-add-role" value={adding.role} onChange={(role) => setAdding({ ...adding, role })} options={roles} style={{ width: 120 }} />
        <Button
          type="primary"
          disabled={!adding.userId}
          onClick={() => setRole.mutate({ userId: adding.userId!, role: adding.role }, { onSuccess: () => setAdding({ role: adding.role }) })}
        >
          Add
        </Button>
      </Space.Compact>
      {members.isError && !members.data ? (
        <LoadError what="this workspace's members" query={members} />
      ) : (
        <Table
          size="small"
          rowKey="userId"
          loading={members.isLoading}
          dataSource={members.data ?? []}
          pagination={{ pageSize: 20, hideOnSinglePage: true }}
          columns={[
            {
              title: "Person",
              render: (_, m) => (
                <div>
                  <div style={{ fontWeight: 500 }}>
                    {m.name} {m.disabled && <Tag color="error">Deactivated</Tag>}
                  </div>
                  <div style={{ fontSize: 12, opacity: 0.6 }}>{m.email}</div>
                </div>
              ),
            },
            {
              title: "Role",
              width: 130,
              render: (_, m) => (
                <>
                  <SelectLabel id={`rq-ws-role-${m.userId}`}>Role of {m.name || m.email}</SelectLabel>
                  <Select id={`rq-ws-role-${m.userId}`} size="small" value={m.role} options={roles} style={{ width: 115 }} onChange={(role) => setRole.mutate({ userId: m.userId, role })} />
                </>
              ),
            },
            {
              title: "",
              width: 80,
              align: "right",
              render: (_, m) => (
                <Popconfirm title={`Remove ${m.name || m.email} from ${ws.name}?`} okText="Remove" okButtonProps={{ danger: true }} onConfirm={() => remove.mutate(m.userId)}>
                  <Button size="small" type="text" danger>
                    Remove
                  </Button>
                </Popconfirm>
              ),
            },
          ]}
        />
      )}
      <Typography.Title level={5} style={{ marginTop: 32 }} type="danger">
        Delete workspace
      </Typography.Title>
      <Typography.Paragraph type="secondary">Deletes its APIs, requests, environments, history and mock servers for everyone. It can't be undone.</Typography.Paragraph>
      <Button
        danger
        onClick={() => {
          setTyped("");
          setDeleting(true);
        }}
      >
        Delete workspace
      </Button>
      <Modal
        open={deleting}
        title={`Delete ${ws.name}?`}
        width={420}
        okText="Delete workspace"
        okButtonProps={{ danger: true }}
        confirmLoading={destroy.isPending}
        onCancel={() => setDeleting(false)}
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          confirmName.current?.focus();
        }}
        onOk={() => (typed === ws.name ? destroy.mutate() : message.error("The name doesn't match"))}
      >
        <div style={{ color: "var(--rq-dim)" }}>
          <p id="rq-ws-delete-label">
            Type <strong>{ws.name}</strong> to confirm.
          </p>
          <Input ref={confirmName} aria-labelledby="rq-ws-delete-label" value={typed} onChange={(e) => setTyped(e.target.value)} />
        </div>
      </Modal>
    </Drawer>
  );
}
