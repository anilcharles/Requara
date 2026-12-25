// Design: edit an API's endpoints, with the style-guide checks, the list of changes since the last
// published version, and publishing. The desktop app's Design screen (desktop/src/app/design.rs) has
// the same layout and words.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, ArrowRight, X } from "lucide-react";
import { type ReactNode, useCallback, useLayoutEffect, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { ApiError, get, post, type ChangeReport, type LintReport, type Operation, type OperationDetail } from "../../api";
import { Dot } from "../../components/bits";
import { methodColor, pluralize } from "../../lib";
import { PERSONAL_ID } from "../../personal/backend";
import { useMe } from "../../shell/session";
import { IconButton } from "../../ui";
import { Alert, App, Button, Card, Checkbox, Input, Layout, Modal, Select, Spin, Tag } from "../../ui/kit";
import { ChangeList } from "./ChangeList";
import "./design.css";
import { type Draft, draftOf, editsSaved, fitDepths, maxDepth, newRow, type Row, useAutosave } from "./draft";
import { designPath } from "./path";
import { SourceUpdate } from "./SourceUpdate";
import { CodeTag, PickApi, useTarget } from "./target";

type ApiInfo = { id: string; name: string; version: string; sourceUrl?: string };

const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE"];
const TYPES = ["string", "integer", "number", "boolean", "object", "array"];

export default function Design() {
  const { id, key } = useTarget();
  return id ? <Endpoint key={id} id={id} opKey={key} /> : <PickApi screen="design" />;
}

const Page = ({ children }: { children: ReactNode }) => <Layout.Content style={{ padding: "28px var(--rq-page-x)" }}>{children}</Layout.Content>;

/** Loads the endpoint in the address, or the API's first one. */
function Endpoint({ id, opKey }: { id: string; opKey: string }) {
  const [, setParams] = useSearchParams();
  // A new method or path gives the endpoint a new key. The editor stays as it is then: `keys` are
  // the names this endpoint has had while it is open, and only another endpoint loads a new editor.
  const [open, setOpen] = useState({ n: 0, load: opKey, keys: [opKey] });
  if (!open.keys.includes(opKey)) setOpen({ n: open.n + 1, load: opKey, keys: [opKey] });

  const op = useQuery({
    queryKey: ["operation", id, open.load, open.n],
    queryFn: async () => {
      await editsSaved(); // of the endpoint just left
      const key = open.load || (await get<Operation[]>(`/api/apis/${id}/operations`))[0]?.key;
      return key ? get<OperationDetail>(`/api/apis/${id}/operation?key=${encodeURIComponent(key)}`) : null;
    },
    // Always as it is on the server now, and never replaced under the person editing it.
    gcTime: 0,
    staleTime: Infinity,
    refetchOnReconnect: false,
  });
  const rename = useCallback(
    (key: string) => {
      setOpen((o) => (o.keys.includes(key) ? o : { ...o, keys: [...o.keys, key] }));
      setParams({ op: key }, { replace: true });
    },
    [setParams],
  );
  const reload = (key: string) => {
    setOpen((o) => ({ n: o.n + 1, load: key, keys: [key] }));
    setParams(key ? { op: key } : {}, { replace: true });
  };

  if (op.isError)
    return (
      <Page>
        <Alert
          type="error"
          showIcon
          message="Couldn't load the endpoint"
          description={op.error.message}
          action={
            <span style={{ display: "flex", gap: 8 }}>
              {op.error instanceof ApiError && op.error.status === 404 && opKey && <Button size="small" onClick={() => reload("")}>Open the first one</Button>}
              <Button size="small" loading={op.isFetching} onClick={() => op.refetch()}>Try again</Button>
            </span>
          }
        />
      </Page>
    );
  if (op.data === undefined) return <Spin style={{ margin: 40 }} />;
  if (op.data === null) return <Page>This API has no endpoints yet. Import a spec or start from the template.</Page>;
  return <Editor key={open.n} id={id} op={op.data} named={!!opKey} onKey={rename} onReload={reload} />;
}

function Editor({ id, op, named, onKey, onReload }: { id: string; op: OperationDetail; /** The address names the endpoint. */ named: boolean; onKey: (key: string) => void; onReload: (key: string) => void }) {
  const nav = useNavigate();
  const qc = useQueryClient();
  const { message } = App.useApp();
  const me = useMe().data;
  const canEdit = !!me?.canEdit;
  const canPublish = !!me?.canPublish;
  const [draft, setDraft] = useState<Draft>(() => draftOf(op));
  const key = useRef(op.key);
  const [discarding, setDiscarding] = useState(false);
  const [publishing, setPublishing] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [live, setLive] = useState<{ version: string; emailed: boolean } | null>(null);

  useLayoutEffect(() => {
    if (!named) onKey(op.key);
  }, [named, onKey, op.key]);

  // Checks, changes, the sidebar and the list of APIs reflect the saved draft.
  const refresh = () => {
    for (const k of ["api", "api-lint", "api-changes", "api-docs"]) qc.invalidateQueries({ queryKey: [k, id] });
    // The API's saved requests follow its endpoints' names, methods and paths.
    for (const k of ["collections", "request", "apis"]) qc.invalidateQueries({ queryKey: [k] });
  };
  const mounted = useRef(true);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => void (mounted.current = false);
  }, []);
  const { state, save, drop } = useAutosave({
    api: id,
    op,
    draft,
    onSaved: (k) => {
      refresh();
      if (k !== key.current && mounted.current) onKey(k); // left already: the address is another page's
      key.current = k;
    },
    onLost: (why) => message.error(`The last edit to ${draft.summary || key.current} wasn't saved: ${why}`),
  });

  const info = useQuery({ queryKey: ["api", id], queryFn: () => get<ApiInfo>(`/api/apis/${id}`) });
  const lint = useQuery({ queryKey: ["api-lint", id], queryFn: () => get<LintReport>(`/api/apis/${id}/lint`) });
  const changes = useQuery({ queryKey: ["api-changes", id], queryFn: () => get<ChangeReport>(`/api/apis/${id}/changes`) });
  const name = info.data?.name ?? "";
  const version = info.data?.version ?? "";
  const pending = changes.data?.changes.length ?? 0;

  const discard = useMutation({
    mutationFn: async () => {
      await save(); // an edit on its way would arrive after the discard and bring itself back
      await post(`/api/apis/${id}/discard`);
      const left = await get<Operation[]>(`/api/apis/${id}/operations`);
      return left.some((o) => o.key === key.current) ? key.current : "";
    },
    onSuccess: (k) => {
      drop();
      refresh();
      onReload(k);
    },
    onError: (e: Error) => message.error(`Couldn't discard: ${e.message}`),
  });

  // What is published or previewed is what is on the screen: the last edit is saved first.
  const withEdits = async (then: () => void) => {
    if (!(await save())) then();
  };
  const set = (p: Partial<Draft>) => setDraft((d) => ({ ...d, ...p }));

  return (
    <div className="rq-design">
      <header className="rq-design-bar">
        <div className="rq-design-crumb">
          <span>{name}</span>
          <span aria-hidden>/</span>
          {op.tag && (
            <>
              <span>{op.tag}</span>
              <span aria-hidden>/</span>
            </>
          )}
          <h2>{draft.summary || `${draft.method} ${draft.path}`}</h2>
        </div>
        <div className="rq-design-actions">
          <span role="status" style={{ color: "var(--rq-text-muted)", fontSize: 13 }}>
            {state.at === "saving" ? "Saving…" : state.at === "saved" ? "Draft saved" : state.at === "failed" ? "Not saved" : ""}
          </span>
          {pending > 0 ? <Tag color="warning">Unpublished changes</Tag> : version ? <Tag color="success">Published {version}</Tag> : info.data && <Tag>Draft</Tag>}
          {pending > 0 && version && !discarding && (
            <Button type="text" disabled={!canEdit} onClick={() => setDiscarding(true)}>
              Discard
            </Button>
          )}
          {/* My workspace keeps no server copy to fetch for. */}
          {me && me.workspaceId !== PERSONAL_ID && (
            <Button disabled={!canEdit || !info.data} onClick={() => setUpdating(true)}>
              Update from file
            </Button>
          )}
          <Button onClick={() => withEdits(() => nav(designPath("docs", id, key.current, true)))}>Preview docs</Button>
          <Button type="primary" disabled={!canPublish || !changes.data || !info.data || (pending === 0 && !!version)} onClick={() => withEdits(() => setPublishing(true))}>
            {`Publish ${changes.data?.suggestedVersion ?? ""}`.trim()}
          </Button>
        </div>
      </header>
      <div className="rq-design-scroll">
        <div className="rq-design-notes">
          {discarding && (
            <Alert
              type="error"
              message={`Discard ${pluralize(pending, "unpublished change")} across ${name}? You can't undo this.`}
              action={
                <span style={{ display: "flex", gap: 8 }}>
                  <Button size="small" type="primary" danger loading={discard.isPending} onClick={() => discard.mutate()}>Discard</Button>
                  <Button size="small" disabled={discard.isPending} onClick={() => setDiscarding(false)}>Cancel</Button>
                </span>
              }
            />
          )}
          {live && <Alert type="success" message={`${name} ${live.version} is live. Docs are updated${live.emailed ? " and subscribers were emailed" : ""}.`} />}
          {state.at === "failed" && <Alert type="error" message={state.why} />}
          {me && !canPublish && <Alert message="Publishing needs a publisher role or group from your identity provider. Ask your admin." />}
        </div>
        <div className="rq-design-cols">
          <div className="rq-design-main">
            <Card>
              <div className="rq-design-address">
                <Select
                  className="rq-design-method"
                  value={draft.method}
                  disabled={!canEdit}
                  onChange={(method) => set({ method })}
                  options={(METHODS.includes(draft.method) ? METHODS : [draft.method, ...METHODS]).map((m) => ({
                    value: m,
                    label: (
                      <span className="rq-mono" style={{ fontWeight: 700, color: methodColor[m] ?? "var(--rq-dim)" }}>
                        <span className="rq-sr-only">Method </span>
                        {m}
                      </span>
                    ),
                  }))}
                />
                <Input aria-label="Path" className="rq-mono" placeholder="/v1/things/{id}" disabled={!canEdit} value={draft.path} onChange={(e) => set({ path: e.target.value })} />
              </div>
              <label className="rq-design-label" htmlFor="rq-design-summary">Summary</label>
              <Input id="rq-design-summary" placeholder="Short name, e.g. Create a charge" disabled={!canEdit} value={draft.summary} onChange={(e) => set({ summary: e.target.value })} />
              <label className="rq-design-label" htmlFor="rq-design-description">Description</label>
              <Input.TextArea id="rq-design-description" rows={3} placeholder="What this endpoint does" disabled={!canEdit} value={draft.description} onChange={(e) => set({ description: e.target.value })} />
              <div style={{ marginTop: 6, fontSize: 13, color: "var(--rq-text-muted)" }}>Shown at the top of this endpoint's reference page.</div>
            </Card>
            <Fields rows={draft.rows} canEdit={canEdit} onChange={(rows) => set({ rows })} />
            <Card title="Responses" styles={{ body: { padding: "8px 20px" } }}>
              {op.responses.map((r) => (
                <div key={r.status} className="rq-docs-response">
                  <CodeTag status={r.status} />
                  <span>{r.description}</span>
                </div>
              ))}
              {op.responses.length === 0 && <div style={{ padding: "8px 0", color: "var(--rq-text-muted)", fontSize: 13 }}>No responses documented</div>}
            </Card>
          </div>
          <div className="rq-design-side">
            <StyleGuide report={lint.data} error={lint.error} />
            <Changes report={changes.data} error={changes.error} />
          </div>
        </div>
      </div>
      {updating && info.data && (
        <SourceUpdate
          id={id}
          saved={info.data.sourceUrl ?? ""}
          before={save}
          onClose={() => {
            setUpdating(false);
            qc.invalidateQueries({ queryKey: ["api", id] }); // a new address is kept by the check
          }}
          onApplied={async () => {
            drop();
            setUpdating(false);
            message.success("The draft is updated from the file");
            const left = await get<Operation[]>(`/api/apis/${id}/operations`).catch(() => []);
            refresh();
            onReload(left.some((o) => o.key === key.current) ? key.current : "");
          }}
        />
      )}
      {publishing && changes.data && (
        <PublishDialog
          id={id}
          report={changes.data}
          settled={!changes.isFetching}
          emails={me?.workspaceId !== PERSONAL_ID}
          onClose={() => setPublishing(false)}
          onPublished={(v) => {
            setPublishing(false);
            setLive(v);
            refresh();
          }}
        />
      )}
    </div>
  );
}

// ----- the request body -----

function Fields({ rows, canEdit, onChange }: { rows: Row[]; canEdit: boolean; onChange: (rows: Row[]) => void }) {
  const change = (i: number, p: Partial<Row>) => onChange(rows.map((r, j) => (j === i ? { ...r, ...p } : r)));
  const restructure = (i: number, p: Partial<Row>) => onChange(fitDepths(rows.map((r, j) => (j === i ? { ...r, ...p } : r))));
  return (
    <Card
      title="Request body"
      styles={{ body: { padding: 0 } }}
      extra={
        <>
          <span className="rq-mono" style={{ fontSize: 12, color: "var(--rq-text-muted)" }}>application/json</span>
          <Button size="small" disabled={!canEdit} onClick={() => onChange([...rows, newRow()])}>+ Add field</Button>
        </>
      }
    >
      {rows.length === 0 ? (
        <div style={{ padding: 24, textAlign: "center", fontSize: 13, color: "var(--rq-text-muted)" }}>No request body</div>
      ) : (
        <div role="table" aria-label="Request body fields" className="rq-fields">
          <div role="row" className="rq-fields-row rq-fields-row--head">
            <span role="columnheader">Field</span>
            <span role="columnheader">Type</span>
            <span role="columnheader">Required</span>
            <span role="columnheader">Description</span>
            <span role="columnheader"><span className="rq-sr-only">Actions</span></span>
          </div>
          {rows.map((r, i) => {
            const what = r.name || `field ${i + 1}`;
            return (
              <div role="row" key={r.id} className={`rq-fields-row${r.new ? " rq-fields-row--new" : ""}`}>
                <div role="cell" className="rq-fields-name" style={{ paddingLeft: r.depth * 20 }}>
                  {r.depth > 0 && <span aria-hidden style={{ color: "var(--rq-text-muted)" }}>└</span>}
                  {/* A row just added takes the focus: its name comes first. */}
                  <Input variant="borderless" className="rq-mono" aria-label={`Name of ${what}`} autoFocus={r.blank && !r.name} placeholder="name" disabled={!canEdit} value={r.name} onChange={(e) => change(i, { name: e.target.value, ...(e.target.value.trim() ? { blank: false } : {}) })} />
                  {r.new && <Tag color="success">New</Tag>}
                </div>
                <div role="cell" className="rq-fields-type">
                  <Select
                    variant="borderless"
                    size="small"
                    disabled={!canEdit}
                    value={r.options !== null ? "enum" : r.type}
                    onChange={(t) => restructure(i, t === "enum" ? { type: "string", options: r.options ?? "" } : { type: t, options: null })}
                    options={[...(TYPES.includes(r.type) ? TYPES : [r.type, ...TYPES]), "enum"].map((t) => ({
                      value: t,
                      label: (
                        <span className="rq-mono" style={{ color: "var(--rq-accent-text)" }}>
                          <span className="rq-sr-only">Type of {what}: </span>
                          {t === "enum" ? "string · enum" : t}
                        </span>
                      ),
                    }))}
                  />
                </div>
                <div role="cell" className="rq-fields-required">
                  <Checkbox aria-label={`${what} is required`} disabled={!canEdit} checked={r.required} onChange={(e) => change(i, { required: e.target.checked })} />
                </div>
                <div role="cell" className="rq-fields-text">
                  <GrowingText label={`Description of ${what}`} disabled={!canEdit} value={r.description} onChange={(description) => change(i, { description })} />
                  {r.options !== null && (
                    <span style={{ display: "flex", alignItems: "baseline", gap: 6, fontSize: 12, color: "var(--rq-text-muted)" }}>
                      <span style={{ flex: "none" }}>one of</span>
                      <GrowingText mono label={`Values of ${what}`} placeholder="value, other" disabled={!canEdit} value={r.options} onChange={(options) => change(i, { options })} />
                    </span>
                  )}
                </div>
                <div role="cell" className="rq-fields-actions">
                  <IconButton size="sm" label={`Move ${what} out`} icon={<ArrowLeft />} disabled={!canEdit || r.depth === 0} onClick={() => restructure(i, { depth: r.depth - 1 })} />
                  <IconButton size="sm" label={`Nest ${what} in the field above`} icon={<ArrowRight />} disabled={!canEdit || r.depth >= maxDepth(rows[i - 1])} onClick={() => restructure(i, { depth: r.depth + 1 })} />
                  <IconButton size="sm" label={`Remove ${what}`} icon={<X />} disabled={!canEdit} onClick={() => onChange(fitDepths(rows.filter((_, j) => j !== i)))} />
                </div>
              </div>
            );
          })}
        </div>
      )}
    </Card>
  );
}

/** A borderless text box that is as tall as its text, up to eight lines. */
function GrowingText({ label, placeholder = "Description", mono, value, disabled, onChange }: { label: string; placeholder?: string; mono?: boolean; value: string; disabled: boolean; onChange: (v: string) => void }) {
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = box.current!;
    const fit = () => {
      el.style.height = "0";
      el.style.height = `${el.scrollHeight}px`;
    };
    fit();
    if (typeof ResizeObserver === "undefined") return;
    // A narrower column wraps the text into more lines.
    let width = el.offsetWidth;
    const seen = new ResizeObserver(() => {
      if (el.offsetWidth === width) return;
      width = el.offsetWidth;
      fit();
    });
    seen.observe(el);
    return () => seen.disconnect();
  }, [value]);
  return <textarea ref={box} rows={1} className={mono ? "rq-fields-area rq-mono" : "rq-fields-area"} aria-label={label} placeholder={placeholder} disabled={disabled} value={value} onChange={(e) => onChange(e.target.value)} />;
}

// ----- the side cards -----

const SEVERITY: Record<string, string> = { error: "var(--rq-err)", warn: "var(--rq-warn)" };

function StyleGuide({ report, error }: { report?: LintReport; error: Error | null }) {
  const count = (severity: string) => report?.issues.filter((i) => i.severity === severity).length ?? 0;
  const errors = count("error");
  const warnings = count("warn");
  const found = [errors && pluralize(errors, "error"), warnings && pluralize(warnings, "warning")].filter(Boolean).join(", ");
  // Errors and warnings first; each group keeps the report's order.
  const issues = [...(report?.issues ?? [])].sort((a, b) => Number(!SEVERITY[a.severity]) - Number(!SEVERITY[b.severity]));
  const more = Math.max(0, issues.length - 6);
  return (
    <Card title="Style guide" extra={report && (found ? <Tag color={errors ? "error" : "warning"}>{found}</Tag> : <Tag color="success">Passing</Tag>)} styles={{ body: { padding: "8px 20px 16px", fontSize: 13 } }}>
      {issues.slice(0, 6).map((w, i) => (
        <div key={i} style={{ display: "flex", gap: 10, padding: "8px 0" }}>
          <span style={{ paddingTop: 1 }}>
            <Dot color={SEVERITY[w.severity] ?? "var(--rq-text-muted)"} />
          </span>
          <div style={{ minWidth: 0, overflowWrap: "anywhere" }}>
            {w.message}
            <div className="rq-mono" style={{ fontSize: 12, color: "var(--rq-text-muted)" }}>{w.rule}</div>
          </div>
        </div>
      ))}
      <div style={{ paddingTop: 8, color: error && !report ? "var(--rq-err)" : "var(--rq-text-muted)" }}>
        {report ? `${report.passed.length} of ${report.rules} rules passing${more ? ` · ${pluralize(more, "more finding")}` : ""}` : error ? error.message : "Checking…"}
      </div>
    </Card>
  );
}

function Changes({ report, error }: { report?: ChangeReport; error: Error | null }) {
  const note = (text: string) => <div style={{ color: "var(--rq-text-muted)" }}>{text}</div>;
  return (
    <Card title={report?.from ? `Changes since ${report.from}` : "Changes"} styles={{ body: { padding: "14px 20px 16px", fontSize: 13 } }}>
      {!report ? (
        error ? <div style={{ color: "var(--rq-err)" }}>{error.message}</div> : note("Comparing with the published version…")
      ) : (
        <>
          {!report.from ? note("Never published. Everything here is new.") : report.changes.length === 0 && note("No changes since the last publish.")}
          {report.changes.length > 0 && (
            <>
              <ChangeList changes={report.changes} />
              <Alert
                style={{ marginTop: 12 }}
                type={report.breaking ? "warning" : "success"}
                message={report.breaking ? `Breaking. Publishing needs a new major version (${report.suggestedVersion}).` : `Non-breaking. Safe to ship as ${report.suggestedVersion}.`}
              />
            </>
          )}
        </>
      )}
    </Card>
  );
}

// ----- publishing -----

function PublishDialog({ id, report, settled, emails, onClose, onPublished }: { id: string; report: ChangeReport; /** The report is of the draft as it is now. */ settled: boolean; emails: boolean; onClose: () => void; onPublished: (v: { version: string; emailed: boolean }) => void }) {
  // Follows the suggestion, which the last edit can still change, until a version is typed.
  const [typed, setTyped] = useState<string | null>(null);
  const version = typed ?? report.suggestedVersion;
  const [notify, setNotify] = useState(true);
  const emailed = emails && notify;
  const publish = useMutation({
    mutationFn: () => post<{ version: string }>(`/api/apis/${id}/publish`, { version: version.trim(), notify: emailed }),
    onSuccess: (r) => onPublished({ version: r.version, emailed }),
  });
  const n = report.changes.length;
  return (
    <Modal open title={`Publish ${version}?`} okText="Publish" width={460} okButtonProps={{ disabled: !settled || !version.trim() }} confirmLoading={publish.isPending} onOk={() => publish.mutate()} onCancel={onClose}>
      <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div style={{ color: "var(--rq-dim)" }}>
          {report.from
            ? `${n} ${report.breaking ? (n === 1 ? "breaking change" : "changes, including breaking ones,") : `non-breaking ${n === 1 ? "change" : "changes"}`} will go live for everyone using this API.`
            : "This is the first published version. Docs and mock servers will use it."}
        </div>
        {n > 0 && (
          <div style={{ padding: "8px 12px", borderRadius: 8, background: "var(--rq-raise)", fontSize: 13, maxHeight: 240, overflow: "auto" }}>
            <ChangeList changes={report.changes} />
          </div>
        )}
        <div>
          <label className="rq-design-label" style={{ marginTop: 0 }} htmlFor="rq-publish-version">Version</label>
          <Input id="rq-publish-version" className="rq-mono" value={version} onChange={(e) => setTyped(e.target.value)} />
        </div>
        {emails && (
          <Checkbox checked={notify} onChange={(e) => setNotify(e.target.checked)}>
            Email workspace members the changelog
          </Checkbox>
        )}
        {publish.isError && <Alert type="error" message={`Couldn't publish: ${publish.error.message}`} />}
      </div>
    </Modal>
  );
}
