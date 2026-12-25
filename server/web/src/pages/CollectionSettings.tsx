import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Button, Input, Layout, Segmented, Space, Spin, Tabs, theme, Typography } from "../ui/kit";
import { useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { ApiError, get, personalActive, put, type CollectionSettings as Settings } from "../api";
import AuthEditor from "../components/AuthEditor";
import { PageHeader } from "../components/bits";
import CodeEditor from "../components/CodeEditor";
import KeyValueTable from "../components/KeyValueTable";
import { downloadCollection } from "../shell/CollectionActions";
import { useMe } from "../shell/session";
import VersionsDrawer from "../versions/VersionsDrawer";

// Unsaved edits per collection, kept while you look at other pages (like a request's draft).
// Only the edited parts: the rest always comes from the saved settings.
const unsaved = new Map<string, Partial<Settings>>();
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
/** Keeps the edits that differ from `base`; one typed back to it is no edit any more. */
function keepEdits(id: string, edits: Partial<Settings>, base: Settings) {
  const left = Object.entries(edits).filter(([k, v]) => !same(v, base[k as keyof Settings]));
  if (left.length) unsaved.set(id, Object.fromEntries(left));
  else unsaved.delete(id);
}

/** A collection's variables, auth and scripts, which its requests inherit. */
export default function CollectionSettings() {
  const { id } = useParams();
  const { token } = theme.useToken();
  const { message } = App.useApp();
  const nav = useNavigate();
  const qc = useQueryClient();
  const me = useMe();
  const saved = useQuery({ queryKey: ["collection-settings", id], queryFn: () => get<Settings>(`/api/collections/${id}/settings`), enabled: !!id });
  const [, redraw] = useState(0);
  const [tab, setTab] = useState("variables");
  const [script, setScript] = useState<"pre" | "post">("pre");
  const [showVersions, setShowVersions] = useState(false);
  // Counts restores: the authorization editor starts again from what came back.
  const [restores, setRestores] = useState(0);
  const save = useMutation({
    mutationFn: (v: { id: string; settings: Settings }) => put<Settings>(`/api/collections/${v.id}/settings`, v.settings),
    onSuccess: (s, sent) => {
      qc.setQueryData(["collection-settings", sent.id], s);
      // What was typed while this was saving is still unsaved.
      keepEdits(sent.id, unsaved.get(sent.id) ?? {}, sent.settings);
      qc.invalidateQueries({ queryKey: ["collections"] });
      qc.invalidateQueries({ queryKey: ["versions", sent.id] });
      message.success("Saved");
    },
    onError: (e: Error) => message.error(e.message),
  });
  if (saved.isError && (!saved.data || (saved.error instanceof ApiError && saved.error.status === 404)))
    return (
      <Layout.Content style={{ padding: 40 }}>
        {saved.error instanceof ApiError && saved.error.status === 404 ? (
          "Collection not found."
        ) : (
          // The couldn't-load state of every page (planner, #977): the kit Alert with the reason and Try again.
          <Alert type="error" showIcon message="Couldn't load this collection's settings" description={saved.error.message} action={<Button size="small" onClick={() => saved.refetch()} loading={saved.isFetching}>Try again</Button>} />
        )}
      </Layout.Content>
    );
  if (!id || !saved.data) return <Spin style={{ margin: 40 }} />;
  const edits = unsaved.get(id);
  const draft: Settings = { ...saved.data, ...edits };
  const readOnly = me.data && !me.data.canEdit;
  const dirty = !same(draft, saved.data);
  const set = (p: Partial<Settings>) => {
    const next = { ...unsaved.get(id), ...p };
    // During a save, going back to the old value is an edit too: the save is about to replace it.
    if (save.isPending) unsaved.set(id, next);
    else keepEdits(id, next, saved.data);
    redraw((n) => n + 1);
  };
  const key = script === "pre" ? "preScript" : "postScript";
  return (
    <Layout.Content style={{ overflow: "auto", padding: "28px var(--rq-page-x)", background: token.colorBgContainer, minHeight: "100%" }}>
      <PageHeader
        title={draft.name}
        subtitle={draft.kind === "api" ? "API collection · settings every request in it inherits" : "Collection · settings every request in it inherits"}
        extra={
          <>
            <Button onClick={() => nav(`/runner/${id}`)}>Run</Button>
            <Button onClick={() => downloadCollection(id)}>Export</Button>
            {!personalActive() && <Button onClick={() => setShowVersions(true)}>Versions</Button>}
            <Button type="primary" disabled={!dirty || !!readOnly} loading={save.isPending} onClick={() => save.mutate({ id, settings: draft })}>
              Save
            </Button>
          </>
        }
      />
      <Tabs
        activeKey={tab}
        onChange={setTab}
        items={[
          {
            key: "variables",
            label: `Variables${draft.variables.length ? ` (${draft.variables.length})` : ""}`,
            children: (
              <>
                <Typography.Paragraph type="secondary">
                  Available as {"{{name}}"} in every request of this collection. An environment's variable with the same name wins; iteration data from the runner wins over both.
                </Typography.Paragraph>
                <KeyValueTable rows={draft.variables} onChange={(variables) => set({ variables })} readOnly={!!readOnly} keyLabel="Variable" />
              </>
            ),
          },
          {
            key: "auth",
            label: "Authorization",
            children: (
              <>
                <Typography.Paragraph type="secondary">Requests set to "Inherit from collection" use this.</Typography.Paragraph>
                <AuthEditor key={`${id}-${restores}`} auth={draft.auth} onChange={(auth) => set({ auth })} inheritLabel="None set (requests use their own)" readOnly={!!readOnly} collectionId={draft.id} />
              </>
            ),
          },
          {
            key: "scripts",
            label: "Scripts",
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={12}>
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <Segmented value={script} onChange={(v) => setScript(v as "pre" | "post")} options={[{ value: "pre", label: "Pre-request" }, { value: "post", label: "Post-response" }]} />
                  <Typography.Text type="secondary" style={{ fontSize: 13 }}>
                    Runs before each request's own script. Postman's pm.* API works here.
                  </Typography.Text>
                </div>
                <div style={{ height: 320, border: `1px solid ${token.colorBorder}`, borderRadius: 8, overflow: "hidden" }}>
                  <CodeEditor path={`requara://collection/${id}-${script}.js`} language="javascript" value={draft[key]} onChange={(v) => set({ [key]: v })} readOnly={!!readOnly} />
                </div>
              </Space>
            ),
          },
          {
            key: "overview",
            label: "Description",
            children: <Input.TextArea rows={8} value={draft.description} onChange={(e) => set({ description: e.target.value })} placeholder="What this collection is for" disabled={!!readOnly} />,
          },
        ]}
      />
      {!personalActive() && (
        <VersionsDrawer
          kind="collection"
          id={draft.id}
          open={showVersions}
          dirty={dirty}
          readOnly={!!readOnly}
          onClose={() => setShowVersions(false)}
          onRestored={async () => {
            unsaved.delete(id);
            await qc.invalidateQueries({ queryKey: ["collection-settings", id] });
            setRestores((n) => n + 1);
          }}
        />
      )}
    </Layout.Content>
  );
}
