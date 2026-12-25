// The window where an admin sets up who answers in Ask Requara, and which models people may use (#791).
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import dayjs from "dayjs";
import { Check, CircleAlert, Globe, KeyRound, Laptop } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { del, post, put, type AskModel, type AskProvider, type AskSettings } from "../api";
import { Button, TextInput } from "../ui";
import { App, Modal, Spin } from "../ui/kit";
import "./ask.css";

type Kind = { id: string; name: string; icon: ReactNode; hint: string; key: "needed" | "optional" | "none"; address?: string };
export const KINDS: Kind[] = [
  { id: "anthropic", name: "Anthropic", icon: <KeyRound aria-hidden />, hint: "sk-ant-…", key: "needed" },
  { id: "openrouter", name: "OpenRouter", icon: <KeyRound aria-hidden />, hint: "sk-or-…", key: "needed" },
  { id: "local", name: "Local model", icon: <Laptop aria-hidden />, hint: "", key: "none", address: "http://localhost:11434/v1" },
  { id: "other", name: "Other address", icon: <Globe aria-hidden />, hint: "Optional", key: "optional", address: "" },
];

/** The name of a provider: what it is, or the host it is at. */
export function providerName(p: AskProvider): string {
  const k = KINDS.find((x) => x.id === p.id);
  if (p.id !== "other") return k?.name ?? p.id;
  try {
    return new URL(p.address).host;
  } catch {
    return p.address;
  }
}

export const modelCount = (p?: AskProvider) => (!p ? "Not set up" : p.models.length === 1 ? "1 model" : `${p.models.length} models`);
/** "Dec 17, 2026 by ada@example.com" */
export const keyAdded = (p: AskProvider) => (p.keyAddedAt ? `${dayjs(p.keyAddedAt).format("MMM D, YYYY")}${p.keyAddedBy ? ` by ${p.keyAddedBy}` : ""}` : "");

const SETTINGS = ["admin", "ask"];
type Checked = { settings: AskSettings; models: AskModel[] };

export default function ProviderSetup({ open, first, settings, onClose }: { open: boolean; /** The provider to show at first. */ first: string; settings: AskSettings; onClose: () => void }) {
  return (
    <Modal open={open} width={720} title="Ask Requara providers" onCancel={onClose} footer={null}>
      {open && <Setup first={first} settings={settings} onClose={onClose} />}
    </Modal>
  );
}

function Setup({ first, settings, onClose }: { first: string; settings: AskSettings; onClose: () => void }) {
  const [on, setOn] = useState(first);
  const kind = KINDS.find((k) => k.id === on) ?? KINDS[0];
  return (
    <>
      <p style={{ margin: "-10px 0 14px", color: "var(--rq-dim)" }}>Who answers in every workspace on this server. People choose only among the models you tick.</p>
      <div className="rq-prov">
        <div className="rq-prov-list" role="group" aria-label="Providers">
          {KINDS.map((k) => {
            const p = settings.providers.find((x) => x.id === k.id);
            return (
              <button key={k.id} type="button" aria-current={k.id === on} onClick={() => setOn(k.id)}>
                {k.icon}
                <span>
                  {k.name}
                  <small>{modelCount(p)}</small>
                </span>
                {!!p?.models.length && <Check aria-hidden />}
              </button>
            );
          })}
        </div>
        <Pane key={kind.id} kind={kind} settings={settings} />
      </div>
      <div className="rq-prov-foot">
        <span>Secret values are never sent to a provider, a local one included.</span>
        <Button variant="primary" onClick={onClose}>
          Done
        </Button>
      </div>
    </>
  );
}

const Problem = ({ title, children }: { title: string; children: ReactNode }) => (
  <div className="rq-ask-msg rq-ask-msg--err" role="alert" style={{ marginTop: 10, padding: "8px 10px", fontSize: 12 }}>
    <CircleAlert aria-hidden />
    <div>
      <b style={{ fontWeight: 600 }}>{title}</b> {children}
    </div>
  </div>
);

function Pane({ kind, settings }: { kind: Kind; settings: AskSettings }) {
  const qc = useQueryClient();
  const id = useId();
  const saved = settings.providers.find((p) => p.id === kind.id);
  const [address, setAddress] = useState(saved?.address || kind.address || "");
  const [key, setKey] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const list = ["admin", "ask", "models", kind.id];

  // What the provider offers now, asked with what is stored.
  const offered = useQuery({
    queryKey: list,
    queryFn: async () => (await post<Checked>(`/api/admin/ask/providers/${kind.id}/check`)).models,
    enabled: !!saved,
    staleTime: 5 * 60_000,
    retry: false,
  });
  const check = useMutation({
    mutationFn: () => post<Checked>(`/api/admin/ask/providers/${kind.id}/check`, { key, address: kind.address === undefined ? undefined : address }),
    onSuccess: (r) => {
      qc.setQueryData(list, r.models);
      qc.setQueryData(SETTINGS, r.settings);
      setKey("");
      setReplacing(false);
      setAddress(r.settings.providers.find((p) => p.id === kind.id)?.address || address);
    },
  });
  const remove = useMutation({
    mutationFn: () => del<AskSettings>(`/api/admin/ask/providers/${kind.id}`),
    onSuccess: (s) => {
      setRemoving(false);
      check.reset();
      qc.setQueryData(SETTINGS, s);
      qc.removeQueries({ queryKey: list });
      qc.invalidateQueries({ queryKey: ["ask"] });
    },
  });

  if (removing) {
    const only = settings.providers.every((p) => p.id === kind.id || !p.models.length);
    return (
      <div className="rq-prov-pane">
        <div className="rq-ask-msg rq-ask-msg--warn">
          <CircleAlert aria-hidden />
          <div>
            {saved?.hasKey ? "Remove the key" : "Remove this provider"}?{" "}
            {only && settings.enabled ? "This is the only provider, so Ask Requara turns off for everyone right away." : "People can't use its models any more."}
            <div style={{ display: "flex", gap: 8, marginTop: 8 }}>
              <Button size="sm" autoFocus onClick={() => setRemoving(false)}>
                Cancel
              </Button>
              <Button size="sm" variant="primary" className="rq-ask-danger" loading={remove.isPending} onClick={() => remove.mutate()}>
                {saved?.hasKey ? "Remove key" : "Remove"}
              </Button>
            </div>
            {remove.error && <Problem title="Not removed.">{remove.error.message}</Problem>}
          </div>
        </div>
      </div>
    );
  }

  const moved = !!saved && kind.address !== undefined && address.trim() !== saved.address;
  const askKey = kind.key !== "none" && (!saved?.hasKey || replacing || moved);
  const ready = kind.key === "needed" ? !!key.trim() : !!address.trim();
  const submit = () => ready && !check.isPending && check.mutate();
  const checkButton = (
    <Button disabled={!ready} loading={check.isPending} onClick={submit}>
      {kind.key === "needed" ? "Check key" : "Check"}
    </Button>
  );
  const problem = check.error && <Problem title={kind.key === "needed" ? "Key not saved." : "Not saved."}>{check.error.message}</Problem>;
  const onEnter = (e: React.KeyboardEvent) => e.key === "Enter" && submit();
  return (
    <div className="rq-prov-pane">
      {kind.address !== undefined && (
        <div>
          <label htmlFor={`${id}a`}>Address</label>
          <div className="rq-prov-line">
            <TextInput id={`${id}a`} mono value={address} placeholder="https://llm.example.com/v1" aria-describedby={`${id}ah`} onChange={(e) => (setAddress(e.target.value), check.reset())} onKeyDown={onEnter} />
            {kind.key === "none" && checkButton}
          </div>
          <p className="rq-prov-hint" id={`${id}ah`}>
            {kind.key === "none" ? "As this server reaches it. Ollama uses port 11434." : "Ends in /v1 for most services."}
          </p>
          {kind.key === "none" && problem}
        </div>
      )}
      {kind.key !== "none" && (
        <div>
          {askKey ? <label htmlFor={`${id}k`}>API key</label> : <span className="rq-prov-label">API key</span>}
          <div className="rq-prov-line">
            {askKey ? (
              <>
                <TextInput id={`${id}k`} mono type="password" autoComplete="off" value={key} placeholder={kind.hint} aria-describedby={`${id}kh`} aria-invalid={!!check.error || undefined} onChange={(e) => (setKey(e.target.value), check.reset())} onKeyDown={onEnter} />
                {checkButton}
                {replacing && !moved && <Button variant="ghost" onClick={() => (setReplacing(false), setKey(""), check.reset())}>Cancel</Button>}
              </>
            ) : (
              <>
                <span className="rq-prov-stored">
                  <Check aria-hidden />
                  Stored
                </span>
                <span>{saved?.keyAddedAt ? `Added ${keyAdded(saved)}` : ""}</span>
                <Button size="sm" onClick={() => setReplacing(true)}>
                  Replace
                </Button>
                <Button size="sm" onClick={() => setRemoving(true)}>
                  Remove
                </Button>
              </>
            )}
          </div>
          {problem}
          {askKey && (
            <p className="rq-prov-hint" id={`${id}kh`}>
              {moved && saved?.hasKey ? "The stored key is removed when the address changes, so it never goes to another service." : "Kept in the server's secret store and never shown again. Your organization pays the provider for what people ask."}
            </p>
          )}
        </div>
      )}
      <Models kind={kind} saved={moved ? undefined : saved} offered={offered.data} loading={offered.isFetching && !offered.data} error={offered.error} onRetry={() => offered.refetch()} />
      {saved && !saved.hasKey && !moved && (
        <div>
          <Button size="sm" onClick={() => setRemoving(true)}>
            Remove this provider
          </Button>
        </div>
      )}
    </div>
  );
}

// OpenRouter has hundreds; the rest are found with the search.
const SHOWN = 60;

function Models({ kind, saved, offered, loading, error, onRetry }: { kind: Kind; saved?: AskProvider; offered?: AskModel[]; loading: boolean; error: Error | null; onRetry: () => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const id = useId();
  const [find, setFind] = useState("");
  const [typed, setTyped] = useState("");
  const chosen = saved?.models ?? [];
  const choose = useMutation({
    scope: { id: "ask-models" }, // one after the other, so that the last tick is what stays
    mutationFn: (models: AskModel[]) => put<AskSettings>(`/api/admin/ask/providers/${kind.id}`, { models }),
    onMutate: (models) => {
      // Shown at once; a second tick builds on the first.
      qc.setQueryData<AskSettings>(SETTINGS, (s) => s && { ...s, providers: s.providers.map((p) => (p.id === kind.id ? { ...p, models } : p)) });
    },
    onSuccess: (s) => {
      if (qc.isMutating({ mutationKey: ["ask-models"] }) <= 1) qc.setQueryData(SETTINGS, s);
      qc.invalidateQueries({ queryKey: ["ask"] });
    },
    onError: (e: Error) => {
      message.error(`Not saved: ${e.message}`);
      qc.invalidateQueries({ queryKey: SETTINGS, exact: true });
    },
    mutationKey: ["ask-models"],
  });
  const test = useMutation({
    mutationFn: (model: string) => post(`/api/admin/ask/providers/${kind.id}/check`, { model }),
    onSuccess: (_, model) => {
      setTyped("");
      choose.mutate([...chosen, { id: model, name: model, efforts: [] }]);
    },
  });
  const label = (
    <span className="rq-prov-label" id={`${id}l`}>
      Models people may use
    </span>
  );
  if (!saved)
    return (
      <div>
        {label}
        <span style={{ color: "var(--rq-text-muted)" }}>{kind.key === "needed" ? "Check the key to see its models." : "Check the address to see its models."}</span>
      </div>
    );
  // A chosen model that the provider doesn't list any more can still be unticked.
  const all = [...chosen.filter((c) => !offered?.some((m) => m.id === c.id)), ...(offered ?? [])];
  const words = find.trim().toLowerCase();
  const found = all.filter((m) => `${m.name} ${m.id}`.toLowerCase().includes(words));
  // Without a search, what is chosen comes first in a long list.
  const long = all.length > 8;
  const picked = (m: AskModel) => chosen.some((c) => c.id === m.id);
  const rows = long && !words ? [...found.filter(picked), ...found.filter((m) => !picked(m))] : found;
  const tick = (m: AskModel) => {
    // From the cache: a quick second tick comes before this list is drawn again.
    const now = qc.getQueryData<AskSettings>(SETTINGS)?.providers.find((p) => p.id === kind.id)?.models ?? [];
    choose.mutate(now.some((c) => c.id === m.id) ? now.filter((c) => c.id !== m.id) : [...now, m]);
  };
  return (
    <div>
      {label}
      {loading && <Spin size="small" style={{ margin: "8px 0" }} />}
      {error && (
        <Problem title="Couldn't list the models.">
          {error.message}{" "}
          <button type="button" className="rq-ask-link" onClick={onRetry}>
            Try again
          </button>
        </Problem>
      )}
      {all.length > 0 && (
        <div className="rq-prov-models" role="group" aria-labelledby={`${id}l`} style={error ? { marginTop: 10 } : undefined}>
          {long && <TextInput type="search" aria-label="Search models" placeholder="Search models" value={find} onChange={(e) => setFind(e.target.value)} />}
          <div tabIndex={-1}>
            {rows.slice(0, SHOWN).map((m) => (
              <label key={m.id}>
                <input type="checkbox" checked={picked(m)} disabled={m.tools === false} onChange={() => tick(m)} />
                <span title={m.id}>{m.name}</span>
                <small>{m.tools === false ? "Can't use tools" : m.efforts.length ? "Effort" : ""}</small>
              </label>
            ))}
            {!rows.length && <p className="rq-prov-hint" style={{ margin: 10 }}>Nothing matches.</p>}
          </div>
        </div>
      )}
      {rows.length > SHOWN && <p className="rq-prov-hint">{rows.length - SHOWN} more. Search to find them.</p>}
      {all.length > 0 && !chosen.length && <p className="rq-prov-hint">Tick the models that people may choose.</p>}
      {offered?.length === 0 && (
        <div style={{ marginTop: chosen.length ? 10 : 0 }}>
          <div className="rq-prov-line">
            <TextInput mono aria-label="Model name" placeholder="Model name" value={typed} onChange={(e) => (setTyped(e.target.value), test.reset())} onKeyDown={(e) => e.key === "Enter" && typed.trim() && test.mutate(typed.trim())} />
            <Button disabled={!typed.trim()} loading={test.isPending} onClick={() => test.mutate(typed.trim())}>
              Test
            </Button>
          </div>
          {test.error ? <Problem title="Not added.">{test.error.message}</Problem> : <p className="rq-prov-hint">This service doesn't list its models. Type a name; Test checks that it answers and can use tools.</p>}
        </div>
      )}
    </div>
  );
}
