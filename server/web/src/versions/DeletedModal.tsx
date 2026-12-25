import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import dayjs from "dayjs";
import { useNavigate } from "react-router-dom";
import { get, post } from "../api";
import { timeAgo } from "../lib";
import { App, Modal, Spin } from "../ui/kit";
import { Button } from "../ui";
import { kept, missingNote, type Deleted, type DeletedItem } from "./api";
import { useMe } from "../shell/session";
import "./versions.css";

/** The requests, collections and environments deleted from the workspace, and a way to bring each back. */
export default function DeletedModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { message, modal } = App.useApp();
  const qc = useQueryClient();
  const nav = useNavigate();
  const me = useMe();
  const readOnly = !!me.data && !me.data.canEdit;
  const q = useQuery({ queryKey: ["deleted"], queryFn: () => get<Deleted>("/api/deleted"), enabled: open, staleTime: 0 });
  const restore = useMutation({
    mutationFn: (d: DeletedItem) => post<{ kind: string; id: string; missing: string[] }>(`/api/deleted/${d.id}/restore`, {}),
    onSuccess: (r, d) => {
      qc.invalidateQueries({ queryKey: ["collections"] });
      qc.invalidateQueries({ queryKey: ["environments"] });
      qc.invalidateQueries({ queryKey: ["deleted"] });
      onClose();
      nav(`/${r.kind}s/${r.id}`);
      if (r.missing.length) modal.info({ title: `${d.name} is back`, content: missingNote(r.missing) });
      else message.success(`${d.name} is back`);
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal title="Recently deleted" open={open} onCancel={onClose} width={560} footer={null}>
      {q.isLoading && <Spin />}
      {q.isError && <p role="alert">Couldn't load what was deleted. {q.error.message}</p>}
      {q.data && !q.data.items.length && <p className="rq-ver-empty">Nothing deleted. Deleted requests, collections and environments show up here.</p>}
      <div style={{ maxHeight: "60vh", overflow: "auto" }}>
        {q.data?.items.map((d) => (
          <div key={d.id} className="rq-ver rq-ver-head">
            <div style={{ minWidth: 0, flex: 1 }}>
              <div className="rq-ver-what">
                <b>{d.name}</b>
              </div>
              <div className="rq-ver-when">
                {d.kind === "collection" ? `Collection with ${d.requests} request${d.requests === 1 ? "" : "s"}` : d.kind === "environment" ? `Environment with ${d.place}` : `Request in ${d.place}`}
                {" · deleted "}
                <time dateTime={d.deletedAt} title={dayjs(d.deletedAt).format("MMM D, YYYY HH:mm")}>
                  {timeAgo(d.deletedAt)}
                </time>
                {d.deletedBy && ` by ${d.deletedBy}`}
              </div>
            </div>
            {!readOnly && (
              <Button size="sm" aria-label={`Restore ${d.name}`} loading={restore.isPending && restore.variables?.id === d.id} onClick={() => restore.mutate(d)}>
                Restore
              </Button>
            )}
          </div>
        ))}
      </div>
      {q.data && q.data.items.length > 0 && <p className="rq-ver-empty">{kept(q.data.retentionDays)} Secret values are never kept.</p>}
    </Modal>
  );
}
