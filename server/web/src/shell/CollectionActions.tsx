import { InboxOutlined } from "../ui/icons";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Alert, App, Input, message as toast, Modal, Segmented, Typography, Upload } from "../ui/kit";
import { useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { del, patch, personalActive, post, type Collection, type RequestDoc } from "../api";
import { pluralize } from "../lib";
import { openTabs, storeDraft } from "../pages/requests/drafts";
import { exportCollection } from "../personal/backend";

/** Downloads a collection as a Postman v2.1 file, or as a zip of YAML files for Git. */
export async function downloadCollection(id: string, format: "postman" | "files" = "postman") {
  try {
    const { name, blob, leftOut } = personalActive() ? await personalExport(id, format) : await teamExport(id, format);
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    if (leftOut) toast.warning(leftOut, 8);
  } catch (e) {
    toast.error((e as Error).message);
  }
}

async function personalExport(id: string, format: "postman" | "files") {
  const f = await exportCollection(id, format);
  const slug = f.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "untitled";
  return format === "files"
    ? { name: `${slug}.zip`, blob: new Blob([Uint8Array.from(atob(f.text), (ch) => ch.charCodeAt(0))], { type: "application/zip" }), leftOut: f.leftOut }
    : { name: `${slug}.postman_collection.json`, blob: new Blob([f.text], { type: "application/json" }), leftOut: f.leftOut };
}

// Fetched, not opened: a refused export (session ended, collection gone) would replace the app with its error.
async function teamExport(id: string, format: "postman" | "files") {
  const res = await fetch(`/api/collections/${id}/export${format === "files" ? "?format=files" : ""}`, { credentials: "same-origin", headers: { "X-Requested-With": "requara" } });
  if (!res.ok) throw new Error((await res.json().catch(() => null))?.error || `The server answered ${res.status}`);
  const name = /filename="([^"]+)"/.exec(res.headers.get("Content-Disposition") ?? "")?.[1];
  return { name: name ?? (format === "files" ? "collection.zip" : "collection.postman_collection.json"), blob: await res.blob(), leftOut: res.headers.get("X-Requara-Left-Out") ?? "" };
}

/** The requests a collection run sends, in sidebar order (HTTP only). */
export const runOrder = (c: Collection) => c.folders.flatMap((f) => f.requests).filter((r) => r.method !== "WS");

export function useNewRequest() {
  const nav = useNavigate();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: { collectionId?: string | null; apiId?: string | null; folder?: string; kind?: "http" | "websocket" }) =>
      post<RequestDoc>("/api/requests", {
        name: v.kind === "websocket" ? "WebSocket request" : "Untitled request",
        method: "GET",
        url: v.kind === "websocket" ? "wss://" : "",
        folder: v.folder ?? (v.collectionId || v.apiId ? "" : "Scratch"),
        collectionId: v.collectionId ?? null,
        apiId: v.apiId ?? null,
        kind: v.kind ?? "http",
      }),
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      nav(`/requests/${r.id}`);
    },
    onError: (e: Error) => toast.error(e.message),
  });
}

export function NewCollectionModal({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated?: (id: string) => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const nav = useNavigate();
  const [name, setName] = useState("");
  const create = useMutation({
    mutationFn: () => post<{ id: string }>("/api/collections", { name }),
    onSuccess: (c) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      setName("");
      onClose();
      if (onCreated) onCreated(c.id);
      else nav(`/collections/${c.id}`);
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal title="New collection" open={open} onCancel={onClose} okText="Create" okButtonProps={{ disabled: !name.trim() }} confirmLoading={create.isPending} onOk={() => create.mutate()} destroyOnHidden>
      <Typography.Paragraph type="secondary">Group requests, and give them shared variables, auth and scripts.</Typography.Paragraph>
      <Input autoFocus placeholder="Orders" value={name} onChange={(e) => setName(e.target.value)} onPressEnter={() => name.trim() && !create.isPending && create.mutate()} />
    </Modal>
  );
}

export function RenameCollectionModal({ collection, onClose }: { collection: Collection | null; onClose: () => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const [name, setName] = useState("");
  const rename = useMutation({
    mutationFn: () => patch(`/api/collections/${collection!.id}`, { name }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      qc.invalidateQueries({ queryKey: ["collection-settings", collection!.id] }); // the settings page shows and saves the name
      onClose();
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal
      title="Rename collection"
      open={!!collection}
      onCancel={onClose}
      okText="Rename"
      afterOpenChange={(o) => o && setName(collection?.name ?? "")}
      okButtonProps={{ disabled: !name.trim() }}
      confirmLoading={rename.isPending}
      onOk={() => rename.mutate()}
    >
      <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} onPressEnter={() => name.trim() && rename.mutate()} />
    </Modal>
  );
}

/** Import a Postman, Bruno or Insomnia collection (a file or its pasted text) or a cURL command.
 * The server tells the formats apart by their content; the form's "postman" is any of them. */
export function ImportModal({ open, onClose, collectionId }: { open: boolean; onClose: () => void; collectionId?: string | null }) {
  const { message, modal } = App.useApp();
  const qc = useQueryClient();
  const nav = useNavigate();
  const [kind, setKind] = useState<"postman" | "curl">("postman");
  const [text, setText] = useState("");
  const [zip, setZip] = useState<{ name: string; data: string } | null>(null); // Export as files, base64
  const [err, setErr] = useState("");
  const run = useMutation({
    mutationFn: () =>
      post<{ id?: string; requestId?: string; name: string; requests?: number; environments?: number; leftOut?: string[] }>(
        "/api/collections/import",
        kind === "postman" && zip ? { format: "files", data: zip.data } : { format: kind, data: text, collectionId },
      ),
    onSuccess: (r) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      setText("");
      setZip(null);
      setErr("");
      onClose();
      if (r.requestId) nav(`/requests/${r.requestId}`);
      else {
        const envs = r.environments ? ` and ${pluralize(r.environments, "environment")}` : "";
        message.success(`Imported ${r.name} with ${pluralize(r.requests ?? 0, "request")}${envs}`);
        if (r.environments) qc.invalidateQueries({ queryKey: ["environments"] });
        nav(`/collections/${r.id}`);
        // What the file had that the collection doesn't, until it is read.
        if (r.leftOut?.length)
          modal.info({
            title: "Not carried over",
            content: (
              <ul style={{ paddingLeft: 18, margin: 0 }}>
                {r.leftOut.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            ),
          });
      }
    },
    onError: (e: Error) => setErr(e.message),
  });
  return (
    <Modal title="Import" open={open} onCancel={() => (setErr(""), onClose())} okText="Import" width={620} okButtonProps={{ disabled: !text.trim() && !(kind === "postman" && zip) }} confirmLoading={run.isPending} onOk={() => run.mutate()} destroyOnHidden>
      <Segmented
        value={kind}
        onChange={(v) => (setKind(v as "postman" | "curl"), setErr(""))}
        options={[
          { value: "postman", label: "Collection" },
          { value: "curl", label: "cURL command" },
        ]}
        style={{ marginBottom: 16 }}
      />
      {kind === "postman" ? (
        <>
          <Upload.Dragger
            accept=".json,application/json,.yaml,.yml,.zip,application/zip"
            showUploadList={false}
            beforeUpload={(f) => {
              if (f.name.toLowerCase().endsWith(".zip")) {
                f.arrayBuffer().then((b) => {
                  let bin = "";
                  new Uint8Array(b).forEach((x) => (bin += String.fromCharCode(x)));
                  setZip({ name: f.name, data: btoa(bin) });
                  setText("");
                });
              } else {
                setZip(null);
                f.text().then(setText);
              }
              return false;
            }}
          >
            <p className="rq-dz-icon">
              <InboxOutlined />
            </p>
            <p className="rq-dz-text">{zip ? zip.name : "Drop a Postman, Bruno or Insomnia collection here, or click to choose it"}</p>
            <p className="rq-dz-hint">Postman v2.0 or v2.1, Bruno export or OpenCollection, Insomnia YAML or JSON. For a folder of files (Bruno, or Requara’s Export as files), zip it first.</p>
          </Upload.Dragger>
          <Input.TextArea autoFocus rows={5} style={{ marginTop: 12, fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace", fontSize: 12 }} placeholder="…or paste the collection’s JSON or YAML" value={text} onChange={(e) => (setText(e.target.value), setZip(null))} />
        </>
      ) : (
        <Input.TextArea
          rows={8}
          autoFocus
          style={{ fontFamily: "'JetBrains Mono Variable', ui-monospace, Menlo, monospace", fontSize: 12 }}
          placeholder={"curl -X POST 'https://api.example.com/v1/orders' \\\n  -H 'Authorization: Bearer …' \\\n  -d '{\"sku\": \"A1\"}'"}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
      )}
      {err && <Alert type="error" showIcon message={err} style={{ marginTop: 12 }} />}
    </Modal>
  );
}

/** What follows a delete: the lists reload, unsaved edits go, and a page that showed something
 * deleted makes way for the last open tab. Any other page stays. */
function useAfterDelete() {
  const qc = useQueryClient();
  const nav = useNavigate();
  const { pathname } = useLocation();
  return async (gone: string[], collection?: string) => {
    gone.forEach((id) => storeDraft(id, null));
    qc.invalidateQueries({ queryKey: ["deleted"] });
    // Awaited: /requests opens the first request of the list, which must not be one that is gone.
    await qc.invalidateQueries({ queryKey: ["collections"] });
    const [, page, id] = pathname.match(/^\/(requests|collections|runner)\/([^/]+)/) ?? [];
    if (!id || (page === "requests" ? !gone.includes(id) : id !== collection)) return;
    const left = (qc.getQueryData<Collection[]>(["collections"]) ?? []).flatMap((c) => c.folders).flatMap((f) => f.requests);
    const next = openTabs().filter((t) => !gone.includes(t) && left.some((r) => r.id === t)).pop();
    nav(next ? `/requests/${next}` : "/requests");
  };
}

/** Asks, then deletes a saved request. */
export function useDeleteRequest() {
  const { modal } = App.useApp();
  const after = useAfterDelete();
  return (r: { id: string; name: string }) =>
    modal.confirm({
      title: `Delete ${r.name}?`,
      content: personalActive()
        ? "Its saved examples are deleted too. You can't undo this."
        : "Its saved examples are deleted too. You can bring it back from Recently deleted; secret values typed into it are not kept.",
      okText: "Delete",
      okButtonProps: { danger: true },
      onOk: async () => {
        try {
          await del(`/api/requests/${r.id}`);
        } catch (e) {
          toast.error((e as Error).message);
          return;
        }
        await after([r.id]);
      },
    });
}

export function useDeleteCollection() {
  const { modal } = App.useApp();
  const after = useAfterDelete();
  return (c: Collection) =>
    modal.confirm({
      title: `Delete ${c.name}?`,
      content: personalActive()
        ? "Its requests, examples and settings are deleted too."
        : "Its requests, examples and settings are deleted too. You can bring it back from Recently deleted; secret values typed into it are not kept.",
      okText: "Delete",
      okButtonProps: { danger: true },
      onOk: async () => {
        try {
          await del(`/api/collections/${c.id}`);
        } catch (e) {
          toast.error((e as Error).message);
          return;
        }
        await after(c.folders.flatMap((f) => f.requests).map((r) => r.id), c.id);
      },
    });
}
