import { DeleteOutlined, LockOutlined } from "../ui/icons";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Card, Checkbox, Empty, Input, Modal, Select, Space, Spin, Tag, theme, Typography } from "../ui/kit";
import { useEffect, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import { ApiError, get, patch, personalActive, post, type Variable } from "../api";
import { ColorSwatches, defaultEnvColor } from "../ui/swatches";
import { Dot, mono, PageHeader } from "../components/bits";
import { useEnvironments, useMe } from "../shell/session";
import DeletedModal from "../versions/DeletedModal";
import VersionsDrawer from "../versions/VersionsDrawer";
import { isEmptyPatch, type Row, secretsDropped, variablesPatch, withKind } from "./variablesPatch";

const toRows = (vars: Variable[]): Row[] => vars.map((v) => ({ ...v, keep: v.kind === "secret" && v.hasValue }));
const changed = (rows: Row[], vars: Variable[]) =>
  JSON.stringify(rows.map(({ id: _id, hasValue: _h, ...r }) => r)) !==
  JSON.stringify(vars.map((v) => ({ key: v.key, value: v.value, kind: v.kind, enabled: v.enabled, keep: v.kind === "secret" && v.hasValue })));

// Sends only what differs from base. With nothing to send it re-reads the list rather than
// returning base, so the caller never writes a stale list into the query cache.
export const saveVariables = (envId: string, base: Variable[], rows: Row[]) => {
  const body = variablesPatch(base, rows);
  if (isEmptyPatch(body)) return get<Variable[]>(`/api/environments/${envId}/variables`);
  return patch<Variable[]>(`/api/environments/${envId}/variables`, body);
};

// A list that didn't load says so, instead of looking empty or loading forever.
const LoadError = ({ what, error, retry }: { what: string; error: Error; retry: () => void }) => (
  <Alert type="error" showIcon message={`Couldn't load ${what}`} description={error.message} action={<Button size="small" onClick={retry}>Try again</Button>} />
);

// The right pane: a spinner only while the list loads; an id that isn't in the
// workspace (or no environments at all) says so instead of spinning forever (#413).
// With no id in the URL and no environments, there is nothing to find: say the list is empty.
export function EnvironmentPane({ loading, hasId, children }: { loading: boolean; hasId: boolean; children: React.ReactNode }) {
  if (children) return <>{children}</>;
  if (loading) return <Spin />;
  if (!hasId)
    return (
      <Card>
        <Empty description="No environments yet" />
        <Typography.Paragraph type="secondary" style={{ textAlign: "center", marginTop: -16, marginBottom: 16 }}>
          Use New environment to add one.
        </Typography.Paragraph>
      </Card>
    );
  return (
    <Card>
      <Empty description="Environment not found" />
      <div style={{ textAlign: "center", marginTop: -16, paddingBottom: 16 }}>
        <Link to="/environments">Back to environments</Link>
      </div>
    </Card>
  );
}

export default function Environments() {
  const { envId } = useParams();
  const { token } = theme.useToken();
  const nav = useNavigate();
  const envs = useEnvironments();
  const [creating, setCreating] = useState(false);
  const [deleted, setDeleted] = useState(false);
  const selected = envId ?? envs.data?.activeId ?? envs.data?.items[0]?.id;
  const env = envs.data?.items.find((e) => e.id === selected);

  return (
    <div style={{ padding: "28px var(--rq-page-x) 32px" }}>
      <PageHeader title="Environments" subtitle="Variables resolve in URLs, headers, bodies and scripts as {{name}}." extra={
          <>
            {/* My workspace lives in this browser and keeps no history. */}
            {!personalActive() && <Button onClick={() => setDeleted(true)}>Recently deleted</Button>}
            <Button type="primary" onClick={() => setCreating(true)}>New environment</Button>
          </>
        } />
      <div className="rq-envs">
        {/* A list that didn't load leaves no empty box: the error beside it says so. */}
        {!(envs.error && !envs.data) && (
          <Card className="rq-envs-list" styles={{ body: { padding: 4 } }}>
            {envs.data?.items.map((e) => (
              <button
                key={e.id}
                type="button"
                role="link"
                aria-current={e.id === selected ? "page" : undefined}
                className="rq-name-btn"
                onClick={() => nav(`/environments/${e.id}`)}
                style={{ display: "flex", alignItems: "center", gap: 10, height: 36, padding: "0 12px", borderRadius: 6, cursor: "pointer", background: e.id === selected ? token.controlItemBgActive : undefined, color: e.id === selected ? token.colorPrimary : undefined }}
              >
                {!e.isGlobal && <Dot color={e.color} />}
                <span style={{ flex: 1, fontWeight: e.id === selected ? 500 : 400 }}>{e.name}</span>
                <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                  {e.count}
                </Typography.Text>
              </button>
            ))}
          </Card>
        )}
        <div className="rq-envs-pane">
          <EnvironmentPane loading={envs.isLoading} hasId={!!envId}>
            {env ? (
              <Variables key={env.id} envId={env.id} name={env.name} active={env.id === envs.data?.activeId} global={env.isGlobal} />
            ) : envs.error && !envs.data ? (
              <LoadError what="your environments" error={envs.error} retry={() => envs.refetch()} />
            ) : null}
          </EnvironmentPane>
        </div>
      </div>
      <DeletedModal open={deleted} onClose={() => setDeleted(false)} />
      <NewEnv open={creating} onClose={() => setCreating(false)} onCreated={(id) => nav(`/environments/${id}`)} />
    </div>
  );
}

function Variables({ envId, name, active, global }: { envId: string; name: string; active: boolean; global: boolean }) {
  const { token } = theme.useToken();
  const { message, modal } = App.useApp();
  const qc = useQueryClient();
  const me = useMe();
  const vars = useQuery({ queryKey: ["variables", envId], queryFn: () => get<Variable[]>(`/api/environments/${envId}/variables`) });
  const [rows, setRows] = useState<Row[] | null>(null);
  const [showVersions, setShowVersions] = useState(false);
  // The list the rows were loaded from: saving sends only what differs from it.
  const base = useRef<Variable[]>([]);
  const load = (v: Variable[]) => {
    base.current = v;
    setRows(toRows(v));
  };
  // Refetches (e.g. a script set a variable during Send) refresh the table only if you have no unsaved edits.
  useEffect(() => {
    if (vars.data && (rows === null || !changed(rows, base.current))) load(vars.data);
  }, [vars.data]);
  const save = useMutation({
    mutationFn: () => saveVariables(envId, base.current, rows!),
    onSuccess: (v) => {
      load(v);
      qc.setQueryData(["variables", envId], v);
      qc.invalidateQueries({ queryKey: ["environments"] });
      qc.invalidateQueries({ queryKey: ["versions", envId] });
      message.success("Variables saved");
    },
    // A 409 is a rename onto a name someone else has since taken; your edits stay on screen.
    onError: (e: Error) => message.error(e instanceof ApiError && e.status === 409 ? `${e.message}. Someone may have added it meanwhile: choose another name and save again.` : e.message),
  });
  if (!rows) return vars.error ? <LoadError what="this environment's variables" error={vars.error} retry={() => vars.refetch()} /> : <Spin />;
  const personal = personalActive();
  const canEdit = !!me.data?.canEdit;
  const dirty = changed(rows, base.current);
  const set = (i: number, p: Partial<Row>) => setRows(rows.map((r, j) => (j === i ? { ...r, ...p } : r)));
  const all = [...rows, { key: "", value: "", kind: "default", enabled: true } as Row];
  // A stored secret switched to "set by script" is dropped on save: ask once, naming them all.
  // Cancel keeps the secrets and the edits, unsaved.
  const saveAsking = () => {
    const dropped = secretsDropped(base.current, rows);
    if (!dropped.length) return save.mutate();
    const names = dropped.length === 1 ? dropped[0] : `${dropped.slice(0, -1).join(", ")} and ${dropped[dropped.length - 1]}`;
    modal.confirm({
      title: dropped.length === 1 ? `Remove the stored secret of ${names}?` : `Remove the stored secrets of ${names}?`,
      content: dropped.length === 1 ? "Scripts set its value when they run." : "Scripts set their values when they run.",
      okText: "Remove",
      okButtonProps: { danger: true },
      onOk: () => save.mutate(),
    });
  };

  return (
    <Space direction="vertical" size={12} style={{ width: "100%" }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <Typography.Text strong style={{ fontSize: 16, flex: 1 }}>
          {name}
        </Typography.Text>
        {active && <Tag color="success">Active</Tag>}
        {global && <Tag>Applies to every environment</Tag>}
        {!personal && <Button onClick={() => setShowVersions(true)}>Versions</Button>}
        <Button type="primary" disabled={!dirty || !canEdit} loading={save.isPending} onClick={saveAsking}>
          Save
        </Button>
      </div>
      {/* No edits while a save is on its way: its answer replaces the rows and would drop them. */}
      <div inert={save.isPending} className="rq-vars" style={{ position: "relative", background: token.colorBgContainer, border: `1px solid ${token.colorSplit}`, borderRadius: 8, overflow: "hidden" }}>
        <div className="rq-var-row rq-var-row--head" style={{ background: token.colorFillQuaternary, fontSize: 13, fontWeight: 600, color: token.colorTextSecondary }}>
          <span />
          <span style={{ padding: "0 12px" }}>Variable</span>
          <span style={{ padding: "0 12px" }}>Value</span>
          <span style={{ padding: "0 12px" }}>Type</span>
          <span />
        </div>
        {all.map((r, i) => {
          const blank = i === rows.length;
          const named = r.key.trim() || "new variable";
          const update = (p: Partial<Row>) => (blank ? setRows([...rows, { ...r, ...p }]) : set(i, p));
          return (
            <div key={i} className="rq-var-row" style={{ borderTop: `1px solid ${token.colorSplit}` }}>
              <span style={{ display: "grid", placeItems: "center" }}>{!blank && <Checkbox checked={r.enabled} disabled={!canEdit} onChange={(e) => set(i, { enabled: e.target.checked })} style={{ gap: 0 }}><span className="rq-sr-only">{`Enable ${named}`}</span></Checkbox>}</span>
              <Input variant="borderless" placeholder="Add variable" aria-label={blank ? "New variable name" : `Name of ${named}`} value={r.key} disabled={!canEdit} onChange={(e) => update({ key: e.target.value })} style={{ ...mono, fontSize: 13 }} />
              {r.kind === "secret" ? (
                <Input.Password
                  variant="borderless"
                  prefix={<LockOutlined style={{ color: token.colorTextTertiary }} />}
                  placeholder={r.keep ? `•••••••••••• stored ${personal ? "in this browser" : "on the server"} · type to replace` : "Enter a secret value"}
                  aria-label={`Secret value of ${named}`}
                  value={r.newValue ?? ""}
                  disabled={!canEdit}
                  visibilityToggle={false}
                  onChange={(e) => update({ newValue: e.target.value || undefined })}
                  style={{ ...mono, fontSize: 13 }}
                />
              ) : (
                <Input variant="borderless" placeholder="Value" aria-label={`Value of ${named}`} value={r.value} disabled={!canEdit} onChange={(e) => update({ value: e.target.value })} style={{ ...mono, fontSize: 13 }} />
              )}
              <span id={`${envId}-type-${i}-label`} className="rq-sr-only">{`Type of ${named}`}</span>
              <Select
                id={`${envId}-type-${i}`}
                variant="borderless"
                value={r.kind}
                disabled={!canEdit}
                onChange={(kind) => update(withKind(r, kind, base.current))}
                options={[
                  { value: "default", label: "default" },
                  { value: "secret", label: "secret" },
                  { value: "script", label: "set by script" },
                ]}
              />
              <span style={{ display: "grid", placeItems: "center" }}>{!blank && canEdit && <Button type="text" size="small" icon={<DeleteOutlined />} aria-label="Delete variable" onClick={() => setRows(rows.filter((_, j) => j !== i))} />}</span>
            </div>
          );
        })}
      </div>
      {!personal && (
        <VersionsDrawer
          kind="environment"
          id={envId}
          open={showVersions}
          dirty={dirty}
          readOnly={!canEdit}
          onClose={() => setShowVersions(false)}
          onRestored={async () => {
            qc.invalidateQueries({ queryKey: ["environments"] });
            // Unsaved edits go: the rows are read again from what was restored.
            const v = await get<Variable[]>(`/api/environments/${envId}/variables`);
            load(v);
            qc.setQueryData(["variables", envId], v);
          }}
        />
      )}
      <Alert type="warning" showIcon message={personal ? "Environments in My workspace are kept in this browser, secret values included." : "Secret values are encrypted on the server and never sent back to the browser, written to history, or included in shared links."} />
    </Space>
  );
}

function NewEnv({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: (id: string) => void }) {
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const envs = useEnvironments();
  const [color, setColor] = useState(() => defaultEnvColor(envs.data?.items ?? []));
  const [picked, setPicked] = useState(false);
  const qc = useQueryClient();
  // Each time the dialog opens, start again from the first colour no environment uses yet.
  useEffect(() => {
    if (open) {
      setPicked(false);
      setError("");
    }
  }, [open]);
  // Follow the list (it may load after the dialog opens) until the person picks a colour.
  useEffect(() => {
    if (open && !picked) setColor(defaultEnvColor(envs.data?.items ?? []));
  }, [open, picked, envs.data]);
  const pickColor = (hex: string) => {
    setPicked(true);
    setColor(hex);
  };
  const create = useMutation({
    mutationFn: () => post<{ id: string }>("/api/environments", { name, color }),
    onSuccess: ({ id }) => {
      qc.invalidateQueries({ queryKey: ["environments"] });
      setName("");
      onClose();
      onCreated(id);
    },
    onError: (e: Error) => setError(e.message),
  });
  const submit = () => name.trim() && !create.isPending && create.mutate();
  return (
    <Modal open={open} title="New environment" okText="Create" width={420} okButtonProps={{ disabled: !name.trim() }} onOk={submit} confirmLoading={create.isPending} onCancel={onClose} destroyOnHidden>
      <div onKeyDown={(e) => { if (e.key === "Enter" && (e.target as HTMLElement).getAttribute("role") === "radio") submit(); }}>
        <label className="rq-label" htmlFor="new-env-name" style={{ display: "block" }}>Name</label>
        <Input id="new-env-name" autoFocus placeholder="QA" value={name} onChange={(e) => setName(e.target.value)} onPressEnter={submit} aria-invalid={!!error || undefined} aria-describedby={error ? "new-env-err" : undefined} style={{ height: 28 }} />
        {error && <div id="new-env-err" role="alert" style={{ marginTop: 6, fontSize: 12, lineHeight: "16px", color: "var(--rq-err)" }}>{error}</div>}
        <div style={{ marginTop: 14 }}>
          <ColorSwatches label="Color" value={color} onChange={pickColor} />
        </div>
      </div>
    </Modal>
  );
}
