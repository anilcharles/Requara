// Admin console, Settings: Ask Requara on or off, its providers and the default model (#791).
import { Plus } from "lucide-react";
import { useState } from "react";
import type { AskSettings } from "../api";
import { LabelledSwitch, SelectLabel } from "../pages/admin/parts";
import { Button } from "../ui";
import { Card, Select } from "../ui/kit";
import "./ask.css";
import ProviderSetup, { keyAdded, KINDS, modelCount, providerName } from "./ProviderSetup";

/** settings is what is stored; enabled and defaultModel are what the page shows and Save stores. */
export default function AskCard({ settings, enabled, defaultModel, onChange }: { settings: AskSettings; enabled: boolean; defaultModel: string; onChange: (p: { enabled?: boolean; defaultModel?: string }) => void }) {
  const [setup, setSetup] = useState<string | null>(null);
  const [shown, setShown] = useState("anthropic");
  const open = (id: string) => (setShown(id), setSetup(id));
  const models = settings.providers.flatMap((p) => p.models.map((m) => ({ value: `${p.id}/${m.id}`, label: m.name })));
  return (
    <Card size="small" title="Ask Requara" style={{ marginBottom: 16 }}>
      <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
        <LabelledSwitch checked={enabled} disabled={!models.length} onChange={(v) => onChange({ enabled: v })}>
          Let people ask about their workspace
        </LabelledSwitch>
      </div>
      {settings.providers.length > 0 && !models.length && (
        <p style={{ margin: "4px 0 0 38px", color: "var(--rq-warn)" }}>To turn this on, first tick a model: click Edit next to {settings.providers.length === 1 ? providerName(settings.providers[0]) : "a provider"}.</p>
      )}
      <p style={{ margin: "4px 0 0 38px", maxWidth: "68ch", color: "var(--rq-text-muted)" }}>
        The provider of the chosen model gets the parts of requests, environments and History it needs to answer, and suggests changes. Each change waits for the person to click Apply. Secret values are never sent.
      </p>
      <div style={{ marginTop: 14 }}>
        <span className="rq-prov-label">Providers</span>
        {settings.providers.length === 0 && <span style={{ color: "var(--rq-dim)" }}>None yet. Add one to turn this on.</span>}
        {settings.providers.map((p) => (
          <div key={p.id} className="rq-prov-row">
            {KINDS.find((k) => k.id === p.id)?.icon}
            <div>
              {providerName(p)}
              <p>
                {modelCount(p)}. {p.hasKey ? (p.keyAddedAt ? `Key added ${keyAdded(p)}` : "Key stored") : "No key"}
              </p>
            </div>
            <Button size="sm" aria-label={`Edit ${providerName(p)}`} onClick={() => open(p.id)}>
              Edit
            </Button>
          </div>
        ))}
        {settings.providers.length < KINDS.length && (
          <div style={{ marginTop: 8 }}>
            <Button size="sm" icon={<Plus />} onClick={() => open(KINDS.find((k) => !settings.providers.some((p) => p.id === k.id))!.id)}>
              Add provider
            </Button>
          </div>
        )}
      </div>
      {models.length > 0 && (
        <div style={{ marginTop: 14, maxWidth: 360 }}>
          <span className="rq-prov-label" aria-hidden>
            Default model
          </span>
          <SelectLabel id="ask-default">Default model</SelectLabel>
          <Select id="ask-default" style={{ width: "100%" }} value={defaultModel} options={models} onChange={(v: string) => onChange({ defaultModel: v })} />
        </div>
      )}
      <ProviderSetup open={setup !== null} first={shown} settings={settings} onClose={() => setSetup(null)} />
    </Card>
  );
}
