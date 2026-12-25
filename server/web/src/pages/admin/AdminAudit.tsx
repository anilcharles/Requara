import { DownloadOutlined } from "../../ui/icons";
import { useInfiniteQuery } from "@tanstack/react-query";
import { Button, DatePicker, Input, Select, Space, Table, Tag, Tooltip, Typography } from "../../ui/kit";
import dayjs, { type Dayjs } from "dayjs";
import { useMemo, useState } from "react";
import { get, type AuditEvent } from "../../api";
import { mono, PageHeader } from "../../components/bits";
import { PHONE, useMedia } from "../../ui/useMedia";
import { LoadError, SelectLabel } from "./parts";

const AREAS = [
  { value: "", label: "All events" },
  { value: "auth.", label: "Sign-ins and sign-outs" },
  { value: "user.", label: "Accounts" },
  { value: "invite.", label: "Invites" },
  { value: "member.", label: "Workspace members" },
  { value: "workspace.", label: "Workspaces" },
  { value: "api_key.", label: "API keys" },
  { value: "admin_token.", label: "Admin tokens" },
  { value: "scim.", label: "SCIM provisioning" },
  { value: "settings.", label: "Settings" },
  { value: "ask.", label: "Ask Requara" },
  { value: "api.", label: "API publishing" },
];

/** A readable sentence for each action. */
const VERB: Record<string, string> = {
  "auth.signin": "signed in",
  "auth.signout": "signed out",
  "auth.email_link": "requested a sign-in link",
  "user.deactivated": "deactivated",
  "user.reactivated": "reactivated",
  "user.signed_out": "signed out everywhere",
  "user.deleted": "deleted",
  "invite.created": "invited",
  "invite.revoked": "revoked the invite for",
  "member.role_set": "set the role of",
  "member.removed": "removed",
  "member.left": "left the workspace",
  "workspace.created": "created workspace",
  "workspace.updated": "updated workspace",
  "workspace.deleted": "deleted workspace",
  "api_key.created": "created API key",
  "api_key.revoked": "revoked an API key",
  "admin_token.created": "created admin token",
  "admin_token.revoked": "revoked admin token",
  "scim.user_created": "provisioned",
  "scim.user_updated": "updated directory user",
  "scim.user_deleted": "deprovisioned",
  "settings.updated": "changed settings",
  "ask.settings_updated": "changed the settings of",
  "ask.provider_saved": "set up a provider for",
  "ask.models_updated": "chose the models of",
  "ask.provider_removed": "removed a provider from",
  "history.purged": "deleted all request history",
  "audit.exported": "exported the audit log",
  "api.published": "published",
  "session.revoked": "signed out a session of",
  "api.created": "created API",
  "api.imported": "imported API",
  "api.updated_from_source": "took the file's changes into",
  "api.discarded": "discarded the draft of",
  "api.operation_updated": "updated an operation in",
  "collection.created": "created collection",
  "collection.updated": "updated collection",
  "collection.renamed": "renamed collection",
  "collection.deleted": "deleted collection",
  "collection.imported": "imported collection",
  "collection.run": "ran collection",
  "collection.restored": "restored deleted collection",
  "collection.version_restored": "restored an earlier version of collection",
  "request.created": "created request",
  "request.updated": "updated request",
  "request.deleted": "deleted request",
  "request.imported": "imported request",
  "request.sent": "sent request",
  "request.restored": "restored deleted request",
  "request.version_restored": "restored an earlier version of request",
  "environment.created": "created environment",
  "environment.updated": "updated environment",
  "environment.deleted": "deleted environment",
  "environment.variables_changed": "changed environment variables",
  "environment.restored": "restored deleted environment",
  "environment.version_restored": "restored an earlier version of environment",
  "mock.created": "created mock server",
  "mock.updated": "updated mock server",
  "mock.deleted": "deleted mock server",
  "monitor.created": "created monitor",
  "monitor.updated": "updated monitor",
  "monitor.deleted": "deleted monitor",
  "monitor.run": "ran a monitor",
  "history.cleared": "cleared request history",
  "example.created": "saved example",
  "example.deleted": "deleted example",
  "cookies.deleted": "deleted cookies",
  "account.preferences_changed": "changed their preferences",
  "account.keys_changed": "changed their API keys",
  "account.sessions_changed": "signed out one of their sessions",
  "oauth2.authorize_requested": "requested an OAuth 2.0 authorization",
  "oauth2.token_requested": "requested an OAuth 2.0 token",
};

/** The sentence for an action: its own words, or for one added later, "thing.verb_words" read as "verb words thing". */
export function verbFor(action: string): string {
  if (VERB[action]) return VERB[action];
  const dot = action.indexOf(".");
  if (dot < 0) return action.replace(/_/g, " ");
  const thing = action.slice(0, dot).replace(/_/g, " ");
  return `${action.slice(dot + 1).replace(/_/g, " ")} ${thing}`;
}

export default function AdminAudit() {
  const phone = useMedia(PHONE);
  const [area, setArea] = useState("");
  const [outcome, setOutcome] = useState("");
  const [q, setQ] = useState("");
  const [range, setRange] = useState<[Dayjs | null, Dayjs | null] | null>(null);
  const filter = useMemo(() => {
    const p = new URLSearchParams();
    if (area) p.set("action", area);
    if (outcome) p.set("outcome", outcome);
    if (q) p.set("q", q);
    if (range?.[0]) p.set("from", range[0].startOf("day").toISOString());
    if (range?.[1]) p.set("to", range[1].endOf("day").toISOString());
    return p;
  }, [area, outcome, q, range]);
  const events = useInfiniteQuery({
    queryKey: ["admin", "audit", filter.toString()],
    initialPageParam: 0,
    queryFn: ({ pageParam }) => {
      const p = new URLSearchParams(filter);
      if (pageParam) p.set("before", String(pageParam));
      return get<{ items: AuditEvent[]; more: boolean; retentionDays: number }>(`/api/admin/audit?${p}`);
    },
    getNextPageParam: (last) => (last.more ? last.items[last.items.length - 1]?.id : undefined),
  });
  const rows = events.data?.pages.flatMap((p) => p.items) ?? [];
  const retention = events.data?.pages[0]?.retentionDays;
  return (
    <>
      <PageHeader
        title="Audit log"
        subtitle={retention === undefined ? " " : retention ? `Kept for ${retention} days (REQUARA_AUDIT_RETENTION_DAYS)` : "Kept forever"}
        extra={
          <Button icon={<DownloadOutlined />} href={`/api/admin/audit.csv?${filter}`}>
            Export CSV
          </Button>
        }
      />
      <SelectLabel id="rq-audit-events">Events</SelectLabel>
      <SelectLabel id="rq-audit-outcome">Outcome</SelectLabel>
      <Space wrap style={{ marginBottom: 12 }}>
        <Select id="rq-audit-events" value={area} onChange={setArea} options={AREAS} style={{ width: 220 }} />
        <Select
          id="rq-audit-outcome"
          value={outcome}
          onChange={setOutcome}
          style={{ width: 140 }}
          options={[
            { value: "", label: "Any outcome" },
            { value: "success", label: "Succeeded" },
            { value: "failure", label: "Failed" },
          ]}
        />
        <DatePicker.RangePicker value={range} onChange={(v) => setRange(v as [Dayjs | null, Dayjs | null] | null)} />
        <Input.Search allowClear aria-label="Search the audit log" placeholder="Search people, targets, details" onSearch={setQ} style={{ width: 280 }} />
      </Space>
      {events.isError && !events.data ? (
        <LoadError what="the audit log" query={events} />
      ) : (
        <Table
          size="md"
          rowKey="id"
          fixed
          loading={events.isLoading}
          dataSource={rows}
          pagination={false}
          expandable={{
            expandedRowRender: (e) => (
              <div style={{ ...mono, fontSize: 12, whiteSpace: "pre-wrap" }}>
                {JSON.stringify({ action: e.action, actor: { kind: e.actorKind, id: e.actorId }, target: { type: e.targetType, id: e.targetId }, workspaceId: e.workspaceId, ip: e.ip, userAgent: e.userAgent, ...e.details }, null, 2)}
              </div>
            ),
          }}
          columns={[
            {
              title: "Time",
              dataIndex: "at",
              width: 150,
              render: (v: string) => (
                <Tooltip title={dayjs(v).format("YYYY-MM-DD HH:mm:ss Z")}>
                  <span>{dayjs(v).format("MMM D, HH:mm:ss")}</span>
                </Tooltip>
              ),
            },
            {
              title: "Event",
              ellipsis: !phone, // a phone has no room for the sentence on one line, and no hover to read the rest
              onCell: () => (phone ? { style: { whiteSpace: "normal", overflowWrap: "anywhere", paddingBlock: 6 } } : {}),
              // The rest of the row (#1001): a cut cell has no width of its own, so without this the fixed columns took the spare room.
              width: "100%",
              minWidth: 160,
              // No tooltip prop: the cut cell's tooltip is its whole rendered text (#595 review).
              render: (_, e) => (
                <span>
                  {/* In the sentence, not a column of its own: the sentence gets the room (#1001). */}
                  {e.outcome === "failure" && <Tag color="error" style={{ marginRight: 6 }}>Failed</Tag>}
                  <strong>{e.actorLabel || (e.actorKind === "anonymous" ? "Someone" : e.actorKind)}</strong>
                  {e.actorKind === "token" && <Tag style={{ marginLeft: 6 }}>token</Tag>} {verbFor(e.action)} {e.targetLabel && e.action !== "member.left" && <strong>{e.targetLabel}</strong>}
                  {e.details.client === "chat" && <Typography.Text type="secondary"> with Ask Requara</Typography.Text>}
                  {typeof e.details.role === "string" && <span> as {e.details.role}</span>}
                  {typeof e.details.provider === "string" && <Typography.Text type="secondary"> · {e.details.provider}</Typography.Text>}
                  {typeof e.details.reason === "string" && <Typography.Text type="danger"> · {e.details.reason}</Typography.Text>}
                </span>
              ),
            },
            // No Action or outcome column (#1001): the sentence needs the room; the raw action name is in the expanded row and in the Events filter, a failure is tagged in the sentence.
            { title: "IP", dataIndex: "ip", width: 130, hideNarrow: true, render: (v: string) => <span style={{ fontSize: 12 }}>{v}</span> },
          ]}
        />
      )}
      {events.hasNextPage && (
        <div style={{ textAlign: "center", marginTop: 16 }}>
          <Button loading={events.isFetchingNextPage} onClick={() => events.fetchNextPage()}>
            Load older events
          </Button>
        </div>
      )}
    </>
  );
}
