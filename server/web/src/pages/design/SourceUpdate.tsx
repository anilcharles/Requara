// Update an API from its OpenAPI file: give the file's address, see what differs from the draft,
// then apply. The desktop app has the same dialog (desktop/src/app/design.rs).
import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { ApiError, post, type SourceCheck } from "../../api";
import { Alert, Button, Input, Modal } from "../../ui/kit";
import { ChangeList } from "./ChangeList";

export function SourceUpdate({ id, saved, personal, before, onClose, onApplied }: { id: string; /** The address the API has now. */ saved: string; /** My workspace, where this browser fetches the file. */ personal: boolean; /** Saves the edit on its way; why it couldn't, else "". */ before: () => Promise<string>; onClose: () => void; onApplied: () => void }) {
  const [url, setUrl] = useState(saved);
  const check = useMutation({
    mutationFn: async () => {
      if (await before()) throw new Error("Your last edit wasn't saved. Fix it first.");
      return post<SourceCheck>(`/api/apis/${id}/source/check`, { url: url.trim() });
    },
  });
  const apply = useMutation({
    mutationFn: async () => {
      if (await before()) throw new Error("Your last edit wasn't saved. Fix it first.");
      await post(`/api/apis/${id}/source/apply`, { token: check.data!.token });
    },
    onSuccess: onApplied,
  });
  const found = check.data;
  // What was found no longer holds once the draft or the file moved on.
  const stale = apply.error instanceof ApiError && apply.error.status === 409;
  const ready = !!found && !found.upToDate && !stale;
  const run = () => {
    apply.reset();
    check.mutate();
  };
  return (
    <Modal
      open
      title="Update from OpenAPI file"
      width={560}
      okText="Apply to draft"
      okButtonProps={{ disabled: !ready || check.isPending }}
      confirmLoading={apply.isPending}
      onOk={() => apply.mutate()}
      onCancel={onClose}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div>
          <label className="rq-design-label" style={{ marginTop: 0 }} htmlFor="rq-source-url">File address</label>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
            <Input
              id="rq-source-url"
              autoFocus
              className="rq-mono"
              style={{ flex: "1 1 220px", width: "auto" }}
              placeholder="https://example.com/openapi.yaml"
              value={url}
              onChange={(e) => {
                setUrl(e.target.value);
                check.reset();
                apply.reset();
              }}
              onPressEnter={() => url.trim() && run()}
            />
            <Button loading={check.isPending} disabled={!url.trim()} onClick={run}>Check for updates</Button>
          </div>
          <div style={{ marginTop: 6, fontSize: 13, color: "var(--rq-text-muted)" }}>{personal ? "An address your browser can read, such as a raw file URL from GitHub." : "An address the server can reach, such as a raw file URL from your Git host."}</div>
        </div>
        {check.isError && <Alert type="error" message={check.error.message} />}
        {apply.isError && <Alert type="error" message={apply.error.message} />}
        {found?.upToDate && <Alert type="success" message="Up to date. The file has nothing the draft doesn't." />}
        {ready && (
          <>
            {!found.editsKnown && <Alert type="warning" message="Requara can't tell what was edited here, so everything that differs is replaced by the file." />}
            {found.overwritten.length > 0 && (
              <Alert
                type="warning"
                message="The file changed these too. Applying replaces your edits:"
                description={
                  <ul className="rq-mono" style={{ margin: 0, paddingLeft: 18, fontSize: 12, maxHeight: 120, overflow: "auto", overflowWrap: "anywhere" }}>
                    {found.overwritten.map((o, i) => (
                      <li key={i}>{o}</li>
                    ))}
                  </ul>
                }
              />
            )}
            <div style={{ padding: "8px 12px", borderRadius: 8, background: "var(--rq-raise)", fontSize: 13, maxHeight: 260, overflow: "auto" }}>
              <ChangeList changes={found.changes} />
            </div>
            <div style={{ fontSize: 13, color: "var(--rq-text-muted)" }}>Only the draft changes. Publish when you're ready.</div>
          </>
        )}
      </div>
    </Modal>
  );
}
