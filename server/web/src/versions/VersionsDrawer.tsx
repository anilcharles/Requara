import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import dayjs from "dayjs";
import { useState } from "react";
import { get, post, type RequestDoc } from "../api";
import { timeAgo } from "../lib";
import { App, Drawer, Spin } from "../ui/kit";
import { Button } from "../ui";
import { kept, missingNote, summary, type RestoredVersion, type Version, type Versions } from "./api";
import "./versions.css";

/** The versions of a saved request, newest first, with what each save changed and a way back. */
export default function VersionsDrawer({ requestId, open, dirty, readOnly, onClose, onRestored }: { requestId: string; open: boolean; dirty: boolean; readOnly: boolean; onClose: () => void; onRestored: (r: RequestDoc) => void }) {
  const { message, modal } = App.useApp();
  const qc = useQueryClient();
  const [shown, setShown] = useState<string | null>(null);
  const q = useQuery({ queryKey: ["versions", requestId], queryFn: () => get<Versions>(`/api/requests/${requestId}/versions`), enabled: open, staleTime: 0 });
  const restore = useMutation({
    mutationFn: (v: Version) => post<RestoredVersion>(`/api/requests/${requestId}/versions/${v.id}/restore`, {}),
    onSuccess: ({ request, missing }) => {
      onRestored(request);
      qc.invalidateQueries({ queryKey: ["versions", requestId] });
      qc.invalidateQueries({ queryKey: ["collections"] });
      if (missing.length) modal.info({ title: "Restored", content: missingNote(missing) });
      else message.success("Restored");
      onClose();
    },
    onError: (e: Error) => message.error(e.message),
  });
  const ask = (v: Version) =>
    modal.confirm({
      title: "Restore this version?",
      content: `Everyone in the workspace gets the request as it was saved ${dayjs(v.createdAt).format("MMM D, HH:mm")}.${dirty ? " Your unsaved changes are dropped." : ""} Secret values stay as they are now.`,
      okText: "Restore",
      onOk: () => restore.mutateAsync(v).catch(() => undefined),
    });
  return (
    <Drawer open={open} onClose={onClose} width={560} title="Versions">
      {q.isLoading && <Spin />}
      {q.isError && <p role="alert">Couldn't load the versions. {q.error.message}</p>}
      {q.data && !q.data.versions.length && <p className="rq-ver-empty">No earlier versions yet. Each save that changes this request is kept here.</p>}
      {q.data?.versions.map((v, i) => (
        <section key={v.id} className="rq-ver">
          <div className="rq-ver-head">
            <div style={{ minWidth: 0, flex: 1 }}>
              <div className="rq-ver-what">
                {v.author && <b>{v.author} </b>}
                {v.author ? summary(v).replace(/^./, (c) => c.toLowerCase()) : summary(v)}
              </div>
              <div className="rq-ver-when">
                <time dateTime={v.createdAt} title={dayjs(v.createdAt).format("MMM D, YYYY HH:mm")}>
                  {timeAgo(v.createdAt)}
                </time>
                {i === 0 && " · Current"}
                {v.secretsChanged && v.changes.length > 0 && " · A secret value changed too"}
              </div>
            </div>
            {v.changes.length > 0 && (
              <Button variant="ghost" size="sm" aria-expanded={shown === v.id} onClick={() => setShown(shown === v.id ? null : v.id)}>
                {shown === v.id ? "Hide changes" : "Show changes"}
              </Button>
            )}
            {i > 0 && !readOnly && (
              <Button size="sm" loading={restore.isPending && restore.variables?.id === v.id} onClick={() => ask(v)}>
                Restore
              </Button>
            )}
          </div>
          {shown === v.id &&
            v.changes.map((c) => (
              <div key={c.field} className="rq-ver-change">
                <div className="rq-ver-field">{c.field}</div>
                <pre className="rq-ver-before" aria-label={`${c.field} before`}>
                  {c.before || "(empty)"}
                </pre>
                <pre className="rq-ver-after" aria-label={`${c.field} after`}>
                  {c.after || "(empty)"}
                </pre>
              </div>
            ))}
        </section>
      ))}
      {q.data && q.data.versions.length > 0 && <p className="rq-ver-empty">{kept(q.data.retentionDays)} Secret values are never kept.</p>}
    </Drawer>
  );
}
