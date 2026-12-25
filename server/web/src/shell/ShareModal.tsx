import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Avatar, Button, Input, Modal, Select, Space, Spin, Tag, theme, Typography } from "../ui/kit";
import { useState } from "react";
import { del, get, patch, post, type Member } from "../api";
import { initials } from "./Header";
import { useMe } from "./session";

export default function ShareModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const qc = useQueryClient();
  const me = useMe();
  const members = useQuery({ queryKey: ["members"], queryFn: () => get<Member[]>("/api/members"), enabled: open });
  const [email, setEmail] = useState("");
  const [role, setRole] = useState("editor");
  const invite = useMutation({
    mutationFn: (to: string) => post("/api/members/invite", { email: to, role }),
    onSuccess: (_, to) => {
      message.success(`Invite sent to ${to}`);
      setEmail("");
      qc.invalidateQueries({ queryKey: ["members"] });
    },
    onError: (e: Error) => message.error(e.message),
  });
  const address = email.trim();
  const sendInvite = () => address && !invite.isPending && invite.mutate(address);
  const copyLink = async () => {
    try {
      await navigator.clipboard.writeText(location.origin + location.pathname);
      message.success("Link copied");
    } catch {
      // Blocked by the browser, or a server on plain http, where there is no clipboard.
      message.error("Couldn't copy the link. Copy it from the address bar.");
    }
  };
  const isOwner = me.data?.memberRole === "owner";
  const refresh = () => qc.invalidateQueries({ queryKey: ["members"] });
  const change = useMutation({
    mutationFn: ({ m, role }: { m: Member; role: string }) =>
      role === "remove"
        ? m.pending
          ? del(`/api/members/invite?email=${encodeURIComponent(m.email)}`)
          : del(`/api/members/${encodeURIComponent(m.userId)}`)
        : m.pending
          ? post("/api/members/invite", { email: m.email, role })
          : patch(`/api/members/${encodeURIComponent(m.userId)}`, { role }),
    onSuccess: refresh,
    onError: (e: Error) => message.error(e.message),
  });
  const workspaces = useQuery({ queryKey: ["workspaces"], queryFn: () => get<{ id: string; name: string; role: string }[]>("/api/workspaces") });
  const wsName = workspaces.data?.find((w) => w.id === me.data?.workspaceId)?.name;

  return (
    <Modal
      open={open}
      onCancel={onClose}
      title={wsName ? `Share ${wsName}` : "Share workspace"}
      width={520}
      footer={[
        <Button
          key="copy"
          onClick={copyLink}
        >
          Copy link
        </Button>,
        <Button key="done" type="primary" onClick={onClose}>
          Done
        </Button>,
      ]}
    >
      {/* A kit Select with an id takes its name from "<id>-label", then its value. */}
      <span id="share-role-label" className="rq-sr-only">Role for new people</span>
      <Space.Compact style={{ width: "100%", marginTop: 8 }}>
        <Input
          aria-label={isOwner ? "Add people by email" : undefined}
          placeholder={isOwner ? "Add people by email" : "Only workspace owners can invite"}
          disabled={!isOwner}
          style={{ flex: "1 1 0", width: "auto", minWidth: 0 }}
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          onPressEnter={sendInvite}
        />
        <Select id="share-role" className="rq-share-role" value={role} onChange={setRole} disabled={!isOwner} style={{ width: 120 }} options={[{ value: "owner", label: "Owner" }, { value: "editor", label: "Can edit" }, { value: "viewer", label: "Can view" }]} />
        <Button type="primary" disabled={!isOwner || !address} loading={invite.isPending} onClick={sendInvite}>
          Invite
        </Button>
      </Space.Compact>
      <Typography.Text type="secondary" style={{ display: "block", margin: "20px 0 12px", fontSize: 13, fontWeight: 500 }}>
        People with access
      </Typography.Text>
      {members.isLoading && <Spin />}
      {members.isError && <Alert type="error" showIcon message="Couldn't load the people with access" description={members.error.message} action={<Button size="small" loading={members.isFetching} onClick={() => members.refetch()}>Try again</Button>} />}
      <Space direction="vertical" size={12} style={{ width: "100%" }}>
        {(members.data ?? []).map((m, i) => {
          return (
            <div key={m.email} style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "4px 12px" }}>
              <Avatar style={{ fontSize: 12, fontWeight: 500 }}>{initials(m.name || m.email)}</Avatar>
              <div style={{ flex: "1 1 200px", minWidth: 0, overflowWrap: "anywhere" }}>
                <div style={{ fontWeight: 500 }}>
                  {m.name || m.email}
                  {m.email === me.data?.email && <span style={{ color: token.colorTextTertiary, fontWeight: 400 }}> (you)</span>}
                </div>
                <div style={{ fontSize: 12, color: token.colorTextTertiary }}>{m.email}</div>
              </div>
              {/* On a phone the role goes under a long address, on the right. */}
              <div style={{ display: "flex", alignItems: "center", gap: 12, marginLeft: "auto" }}>
              {m.pending && <Tag>Invited</Tag>}
              {isOwner && m.email !== me.data?.email ? (
                <>
                <span id={`share-role-${i}-label`} className="rq-sr-only">Role for {m.name || m.email}</span>
                <Select
                  id={`share-role-${i}`}
                  size="small"
                  variant="borderless"
                  value={m.role}
                  style={{ width: 120 }}
                  onChange={(role) => change.mutate({ m, role })}
                  options={[
                    { value: "owner", label: "Owner" },
                    { value: "editor", label: "Can edit" },
                    { value: "viewer", label: "Can view" },
                    { value: "remove", label: <span style={{ color: token.colorError }}>{m.pending ? "Cancel invite" : "Remove"}</span> },
                  ]}
                />
                </>
              ) : (
                <Typography.Text type="secondary">{m.role === "owner" ? "Owner" : m.role === "editor" ? "Can edit" : "Can view"}</Typography.Text>
              )}
              </div>
            </div>
          );
        })}
      </Space>
    </Modal>
  );
}
