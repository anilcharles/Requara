// The reference page of an API, generated from its document, with code samples. The desktop app's
// Docs screen (desktop/src/app/design.rs) has the same layout and words.
import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { downloadSpec, get, type Docs as DocsData, type DocsOperation } from "../../api";
import { Method, mono } from "../../components/bits";
import { Tabs } from "../../ui";
import { Alert, App, Button, Layout, Spin, Typography } from "../../ui/kit";
import "./design.css";
import { designPath } from "./path";
import { CodeTag, PickApi, useTarget } from "./target";

export default function Docs() {
  const { id, key, draft } = useTarget();
  return id ? <Reference key={`${id} ${draft}`} id={id} opKey={key} draft={draft} /> : <PickApi screen="docs" />;
}

function Reference({ id, opKey, draft }: { id: string; opKey: string; draft: boolean }) {
  const { message } = App.useApp();
  const nav = useNavigate();
  const docs = useQuery({ queryKey: ["api-docs", id, draft], queryFn: () => get<DocsData>(`/api/apis/${id}/docs?source=${draft ? "draft" : ""}`) });
  const d = docs.data;
  const [, setParams] = useSearchParams();
  // An address without an endpoint (the email about a new version links to one) gets the first one's, so the sidebar marks it.
  const first = opKey ? undefined : d?.operations[0]?.key;
  useEffect(() => {
    if (first) setParams({ op: first, ...(draft ? { source: "draft" } : {}) }, { replace: true });
  }, [first, draft, setParams]);
  if (!d) {
    if (!docs.isError) return <Spin style={{ margin: 40 }} />;
    return (
      <Layout.Content style={{ padding: "28px var(--rq-page-x)" }}>
        <Alert type="error" showIcon message="Couldn't load the docs" description={docs.error.message} action={<Button size="small" loading={docs.isFetching} onClick={() => docs.refetch()}>Try again</Button>} />
      </Layout.Content>
    );
  }
  const op = d.operations.find((o) => o.key === opKey) ?? d.operations[0];
  if (!op) return <Layout.Content style={{ padding: "80px var(--rq-page-x)", textAlign: "center", color: "var(--rq-text-muted)" }}>No endpoints to document yet.</Layout.Content>;
  const download = (format: "yaml" | "json") => downloadSpec(id, format).catch((e: Error) => message.error(`Couldn't download the spec: ${e.message}`));

  return (
    <Layout.Content className="rq-design-scroll">
      <div className="rq-docs">
        <article className="rq-docs-article">
          {d.draft && <Alert type="warning" message="Preview of unpublished changes. Readers see the last published version." style={{ marginBottom: 20 }} />}
          {opKey && op.key !== opKey && <Alert type="info" message={`${opKey} isn't in ${d.version}. This is the first endpoint that is.`} style={{ marginBottom: 20 }} />}
          <div style={{ fontSize: 13, color: "var(--rq-text-muted)" }}>
            {d.name}
            {op.tag && ` / ${op.tag}`}
          </div>
          <Typography.Title level={2} style={{ fontSize: 28, margin: "10px 0 12px", overflowWrap: "anywhere" }}>
            {op.summary || op.key}
          </Typography.Title>
          <div className="rq-docs-url">
            <Method method={op.method} width="auto" />
            <span className="rq-mono">
              {d.baseUrl}
              {op.path}
            </span>
          </div>
          {op.description && <p className="rq-docs-text">{op.description}</p>}
          {op.params.length > 0 && (
            <Section title="Parameters">
              {op.params.map((p) => (
                <Entry key={`${p.in} ${p.name}`} name={p.name} type={`${p.type} · ${p.in}`} required={p.required} description={p.description} />
              ))}
            </Section>
          )}
          {op.fields.length > 0 && (
            <Section title="Body parameters">
              {op.fields.map((f, i) => (
                <Entry key={i} name={f.name} type={f.type} required={f.required} description={f.description} depth={f.depth} options={f.enum} />
              ))}
            </Section>
          )}
          <Section title="Responses">
            {op.responses.map((r) => (
              <div key={r.status} className="rq-docs-response">
                <CodeTag status={r.status} />
                <span>{r.description}</span>
              </div>
            ))}
          </Section>
          <div className="rq-docs-links">
            <Button onClick={() => nav(designPath("design", id, op.key))}>Open in Design</Button>
            <Button onClick={() => download("yaml")}>OpenAPI (YAML)</Button>
            <Button onClick={() => download("json")}>JSON</Button>
            {d.mockUrl && (
              <span style={{ minWidth: 0, color: "var(--rq-text-muted)", fontSize: 13 }}>
                Mock:{" "}
                <Typography.Text copyable={{ text: d.mockUrl }} style={{ ...mono, fontSize: 12, color: "var(--rq-text)", overflowWrap: "anywhere" }}>
                  {d.mockUrl}
                </Typography.Text>
              </span>
            )}
          </div>
        </article>
        <Samples op={op} />
      </div>
    </Layout.Content>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h3 className="rq-docs-section">{title}</h3>
      {children}
    </section>
  );
}

function Entry({ name, type, required, description, depth = 0, options = [] }: { name: string; type: string; required: boolean; description: string; depth?: number; options?: string[] }) {
  return (
    <div className="rq-docs-entry" style={{ paddingLeft: depth * 24 }}>
      <div className="rq-docs-entry-head">
        <span className="rq-mono" style={{ fontWeight: 600 }}>
          {name}
        </span>
        <span style={{ color: "var(--rq-text-muted)" }}>{type}</span>
        {required && <span style={{ fontSize: 12, color: "var(--rq-text-muted)" }}>required</span>}
      </div>
      {description && <div className="rq-docs-entry-text">{description}</div>}
      {options.length > 0 && (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginTop: 6 }}>
          {options.map((o) => (
            <span key={o} className="rq-code">
              {o}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** The request in each language and the documented answers, beside the text. */
function Samples({ op }: { op: DocsOperation }) {
  const [picked, setLang] = useState("cURL");
  const [status, setStatus] = useState("");
  const langs = Object.keys(op.samples).sort((a, b) => Number(b === "cURL") - Number(a === "cURL") || a.localeCompare(b));
  const lang = langs.includes(picked) ? picked : langs[0];
  const response = op.responses.find((r) => r.status === status) ?? op.responses.find((r) => r.status.startsWith("2")) ?? op.responses[0];
  return (
    <aside className="rq-docs-samples" aria-label="Examples">
      {lang && <CodePanel title="Request" tabs={langs} active={lang} onPick={setLang} code={op.samples[lang]} />}
      {response && <CodePanel title="Response" tabs={op.responses.map((r) => r.status)} active={response.status} onPick={setStatus} code={response.example || "(no body)"} />}
    </aside>
  );
}

function CodePanel({ title, tabs, active, onPick, code }: { title: string; tabs: string[]; active: string; onPick: (tab: string) => void; code: string }) {
  return (
    <section className="rq-docs-code" aria-label={title}>
      <header>
        <span>{title}</span>
        <Tabs size="sm" label={title} value={active} onChange={onPick} items={tabs.map((t) => ({ key: t, label: t }))} />
      </header>
      {/* Focusable, so the keyboard can scroll it. */}
      <pre className="rq-mono" tabIndex={0}>
        {code}
      </pre>
    </section>
  );
}
