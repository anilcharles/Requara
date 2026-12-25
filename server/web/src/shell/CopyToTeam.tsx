import { useQuery } from "@tanstack/react-query";
import { Alert, App, Checkbox, Modal, Progress, Select, Space, Typography } from "../ui/kit";
import { useEffect, useRef, useState } from "react";
import { isSignedIn, serverApi } from "../api";
import { snapshot } from "../personal/backend";
import { pluralize } from "../lib";

type Snapshot = Awaited<ReturnType<typeof snapshot>>;

/**
 * Copies things from My workspace (this browser) into a team workspace on the
 * organization's server: APIs (with their specs; the server makes their saved
 * requests), collections (whole, so their requests keep the auth they inherit),
 * scratch requests and environments. Secret variables' values and saved
 * examples stay behind.
 */
export default function CopyToTeamModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { message } = App.useApp();
  const teams = useQuery({
    queryKey: ["team-workspaces"],
    queryFn: () => serverApi<{ id: string; name: string; role: string }[]>("/api/workspaces"),
    enabled: open && isSignedIn(),
  });
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [target, setTarget] = useState<string>();
  const [pick, setPick] = useState<Set<string>>(new Set());
  const [progress, setProgress] = useState<number | null>(null);
  const [errors, setErrors] = useState<string[]>([]);
  const [snapError, setSnapError] = useState("");
  // What already reached the chosen workspace, so trying again copies only the rest.
  const copied = useRef({ done: new Set<string>(), envIds: new Map<string, string>(), collectionIds: new Map<string, string>(), apiIds: new Map<string, string>() });
  const forget = () => {
    copied.current = { done: new Set(), envIds: new Map(), collectionIds: new Map(), apiIds: new Map() };
    setErrors([]);
    setProgress(null);
  };

  useEffect(() => {
    if (!open) return;
    forget();
    setSnapError("");
    snapshot().then((s) => {
      setSnap(s);
      setPick(new Set([...s.apis.map((a) => "api:" + a.id), ...s.collections.map((c) => "collection:" + c.id), ...(s.scratch.length ? ["scratch"] : []), ...s.environments.map((e) => "env:" + e.name)]));
    }, (e: Error) => setSnapError(e.message));
  }, [open]);
  const writable = (teams.data ?? []).filter((w) => w.role !== "viewer");
  useEffect(() => {
    if (!target && writable[0]) setTarget(writable[0].id);
  }, [writable, target]);

  const copy = async () => {
    if (!snap || !target) return;
    const ws = { "X-Workspace": target };
    const { done, envIds, collectionIds, apiIds } = copied.current;
    const all: [key: string, label: string, run: () => Promise<unknown>][] = [];
    for (const a of snap.apis.filter((a) => pick.has("api:" + a.id))) {
      all.push([
        "api:" + a.id,
        `API ${a.name}`,
        async () => {
          let id = apiIds.get(a.id);
          if (!id) {
            const fd = new FormData();
            fd.append("file", new Blob([JSON.stringify(a.spec)], { type: "application/json" }), `${a.name}.json`);
            id = (await serverApi<{ id: string }>("/api/apis/import", { method: "POST", body: fd, headers: ws })).id;
            apiIds.set(a.id, id);
          }
          // So that Update from file on the copy knows the address and which edits are ours.
          await serverApi(`/api/apis/${id}/source`, { method: "PUT", headers: ws, json: { url: a.sourceUrl ?? "", spec: a.sourceSpec ?? null } });
        },
      ]);
    }
    for (const { id: from, requests, ...settings } of snap.collections.filter((c) => pick.has("collection:" + c.id))) {
      all.push([
        "collection:" + from,
        `Collection ${settings.name}`,
        async () => {
          const id = collectionIds.get(from) ?? (await serverApi<{ id: string }>("/api/collections", { method: "POST", headers: ws, json: { name: settings.name, description: settings.description } })).id;
          collectionIds.set(from, id);
          await serverApi(`/api/collections/${id}/settings`, { method: "PUT", headers: ws, json: settings });
        },
      ]);
      for (const r of requests) {
        all.push([
          "request:" + r.id,
          `Request ${r.name}`,
          async () => {
            const collectionId = collectionIds.get(from);
            if (!collectionId) return "skipped"; // its collection couldn't be made, which is the error shown
            await serverApi("/api/requests", { method: "POST", headers: ws, json: { ...r, apiId: null, collectionId } });
          },
        ]);
      }
    }
    if (pick.has("scratch")) {
      for (const r of snap.scratch) {
        all.push(["request:" + r.id, `Request ${r.name}`, () => serverApi("/api/requests", { method: "POST", headers: ws, json: { ...r, apiId: null, folder: r.folder || "Scratch" } })]);
      }
    }
    for (const e of snap.environments.filter((e) => pick.has("env:" + e.name))) {
      all.push([
        "env:" + e.name,
        `Environment ${e.name}`,
        async () => {
          const id = envIds.get(e.name) ?? (await serverApi<{ id: string }>("/api/environments", { method: "POST", headers: ws, json: { name: e.name, color: e.color } })).id;
          envIds.set(e.name, id);
          await serverApi(`/api/environments/${id}/variables`, {
            method: "PUT",
            headers: ws,
            json: e.variables.map((v) => ({ key: v.key, value: v.kind === "secret" ? "" : v.value, kind: v.kind, enabled: v.enabled })),
          });
        },
      ]);
    }
    const steps = all.filter(([key]) => !done.has(key));
    const failed: string[] = [];
    setErrors([]);
    for (let i = 0; i < steps.length; i++) {
      setProgress(Math.round((i / steps.length) * 100));
      try {
        if ((await steps[i][2]()) !== "skipped") done.add(steps[i][0]);
      } catch (err) {
        failed.push(`${steps[i][1]}: ${(err as Error).message}`);
      }
    }
    setProgress(100);
    setErrors(failed);
    if (!failed.length) {
      message.success(`Copied ${steps.length} item${steps.length === 1 ? "" : "s"} to ${writable.find((w) => w.id === target)?.name}`);
      onClose();
    }
  };

  const toggle = (k: string, on: boolean) => {
    const next = new Set(pick);
    if (on) next.add(k);
    else next.delete(k);
    setPick(next);
  };

  return (
    <Modal
      title="Copy to a team workspace"
      open={open}
      onCancel={onClose}
      // After a partial failure the button sends only what failed (copied keeps what reached the team).
      okText={errors.length ? "Try again" : "Copy"}
      okButtonProps={{ disabled: !target || pick.size === 0 || progress !== null && progress < 100 }}
      confirmLoading={progress !== null && progress < 100}
      onOk={copy}
      width={520}
    >
      <Typography.Paragraph type="secondary">
        Your personal workspace stays as it is. Team members see the copies. Values of secret variables and saved examples aren't copied; enter the secrets again in the team workspace. Tokens and passwords typed into a request's or collection's auth are copied, and so is an API's OpenAPI file address, with any token in it.
      </Typography.Paragraph>
      {teams.isError && <Alert type="error" showIcon message={teams.error.message} />}
      {snapError && <Alert type="error" showIcon message={snapError} style={{ marginBottom: 12 }} />}
      {teams.isSuccess && writable.length === 0 && <Alert type="info" showIcon message="You can't edit any team workspace. Ask an owner to invite you as an editor, or create a team workspace." />}
      {writable.length > 0 && (
        <Space direction="vertical" style={{ width: "100%" }} size={16}>
          <Select value={target} disabled={progress !== null && progress < 100} onChange={(v) => (setTarget(v), forget())} style={{ width: "100%" }} options={writable.map((w) => ({ value: w.id, label: w.name }))} />
          <div style={{ maxHeight: 280, overflow: "auto" }}>
            {snap?.apis.map((a) => (
              <div key={a.id}>
                <Checkbox checked={pick.has("api:" + a.id)} onChange={(e) => toggle("api:" + a.id, e.target.checked)}>
                  API: {a.name}
                </Checkbox>
              </div>
            ))}
            {snap?.collections.map((c) => (
              <div key={c.id}>
                <Checkbox checked={pick.has("collection:" + c.id)} onChange={(e) => toggle("collection:" + c.id, e.target.checked)}>
                  Collection: {c.name} ({pluralize(c.requests.length, "request")})
                </Checkbox>
              </div>
            ))}
            {!!snap?.scratch.length && (
              <div>
                <Checkbox checked={pick.has("scratch")} onChange={(e) => toggle("scratch", e.target.checked)}>
                  Scratch requests ({snap.scratch.length})
                </Checkbox>
              </div>
            )}
            {snap?.environments.map((e) => (
              <div key={e.name}>
                <Checkbox checked={pick.has("env:" + e.name)} onChange={(ev) => toggle("env:" + e.name, ev.target.checked)}>
                  Environment: {e.name} ({pluralize(e.variables.length, "variable")})
                </Checkbox>
              </div>
            ))}
            {snap && !snap.apis.length && !snap.collections.length && !snap.scratch.length && !snap.environments.length && <Typography.Text type="secondary">Your personal workspace is empty.</Typography.Text>}
          </div>
          {progress !== null && <Progress percent={progress} size="small" status={errors.length ? "exception" : undefined} />}
          {errors.length > 0 && <Alert type="warning" showIcon message="Some items weren't copied" description={errors.map((e) => <div key={e}>{e}</div>)} />}
        </Space>
      )}
    </Modal>
  );
}
