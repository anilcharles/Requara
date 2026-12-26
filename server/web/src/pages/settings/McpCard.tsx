import { useMutation, useQueryClient } from "@tanstack/react-query";
import dayjs from "dayjs";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { patch, post, type ApiKey, type Me, type Prefs } from "../../api";
import { Button, Card, Checkbox, Input, Segmented, Select, Switch } from "../../ui/kit";

// Settings › Preferences › AI assistants (design/proposals/2026-12-06-settings-mcp-beta.md).
export const MCP_SCOPES: [string, boolean][] = [
  ["collections:read", true],
  ["collections:write", false],
  ["environments:read", true],
  ["environments:write", false],
  ["history:read", true],
  ["runs:write", false],
];
const EXPIRES = [
  { value: 90, label: "In 90 days" },
  { value: 30, label: "In 30 days" },
  { value: 365, label: "In 1 year" },
];
/** The server releases, which carry requara-cli: where "Install it" goes when the OS or CPU is unknown. */
export const CLI_RELEASES = "https://github.com/anilcharles/Requara/releases?q=server-v&expanded=true";

/**
 * The requara-cli download for this computer (#407): the server's own /api/downloads file, which
 * redirects to its release. Arm or Intel is read from the user agent, or from Chromium's
 * userAgentData when it is given; a Mac in Firefox or Safari doesn't say, so it gets the releases page.
 */
export function cliDownloadUrl(ua: string, arch?: string): string {
  const a = (arch ?? "").toLowerCase();
  const file = (name: string) => `/api/downloads/requara-cli-${name}`;
  if (/Windows/i.test(ua)) return file("windows-amd64.zip");
  const cpu = a === "arm" || /aarch64|arm64/i.test(ua) ? "arm64" : a === "x86" || /x86_64|amd64|x64/i.test(ua) ? "amd64" : "";
  if (/Mac OS X|Macintosh/i.test(ua) && arch) return cpu ? file(`darwin-${cpu}.tar.gz`) : CLI_RELEASES;
  if (/Linux/i.test(ua) && !/Android/i.test(ua) && cpu) return file(`linux-${cpu}.tar.gz`);
  return CLI_RELEASES;
}

type UAData = { getHighEntropyValues?: (hints: string[]) => Promise<{ architecture?: string }> };
function useCliDownloadUrl(): string {
  const [arch, setArch] = useState<string | undefined>();
  useEffect(() => {
    const data = (navigator as Navigator & { userAgentData?: UAData }).userAgentData;
    data?.getHighEntropyValues?.(["architecture"]).then((v) => setArch(v.architecture || undefined), () => {});
  }, []);
  return cliDownloadUrl(navigator.userAgent, arch);
}

/** The assistants the card writes the command for. Both take the same arguments after their own name. */
const ASSISTANTS = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
];
export function mcpCommand(assistant: string, server: string, key: string) {
  return `${assistant} mcp add requara -- requara-cli mcp --server ${server} --key ${key}`;
}

export function McpCard({ prefs, signedOut = false }: { prefs: Prefs; signedOut?: boolean }) {
  const qc = useQueryClient();
  // MCP clients sign in with an API key, which needs an account.
  const on = !!prefs.mcpAccess && !signedOut;
  const [wasOn, setWasOn] = useState(false);
  const save = useMutation({
    mutationFn: (mcpAccess: boolean) => patch<Prefs>("/api/me/preferences", { mcpAccess }),
    onSuccess: (saved, mcpAccess) => {
      qc.setQueryData<Me>(["me"], (m) => (m ? { ...m, prefs: { ...m.prefs, ...saved, mcpAccess } } : m));
      if (!mcpAccess) setWasOn(true);
    },
  });
  return (
    <Card
      className="rq-mcp"
      title={<span style={{ display: "inline-flex", gap: 8, alignItems: "center", fontSize: 14, fontWeight: 600 }}>AI assistants <span className="rq-newtag">New</span></span>}
      styles={{ header: { padding: "12px 24px" }, body: { padding: 0 } }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 24, padding: "14px 24px" }}>
        <div style={{ flex: 1 }}>
          <div style={{ fontWeight: 500 }} id="mcp-label">MCP access</div>
          <div className="rq-mcp-muted">Let Claude Code, Codex and other MCP clients read and change your collections, environments and history with an API key.</div>
          {signedOut && <div className="rq-mcp-muted" style={{ marginTop: 4 }}>Sign in to a Requara server to turn this on.</div>}
          {save.isError && <div className="rq-mcp-err" role="alert">Couldn't save. Check your connection and try again.</div>}
          {!on && wasOn && (
            <div className="rq-mcp-muted" style={{ marginTop: 4 }}>
              Keys you made still work until revoked. <Link to="/settings/keys" className="rq-mcp-link">Manage in API keys</Link>
            </div>
          )}
        </div>
        {save.isPending && <div className="rq-mcp-spin" role="status" aria-label="Saving" />}
        <Switch checked={save.isPending ? !!save.variables : on} disabled={save.isPending || signedOut} onChange={(v) => save.mutate(v)} aria-labelledby="mcp-label" />
      </div>
      {on && <McpSetup />}
    </Card>
  );
}

function McpSetup() {
  const qc = useQueryClient();
  const cliUrl = useCliDownloadUrl();
  const [scopes, setScopes] = useState(MCP_SCOPES.filter(([, c]) => c).map(([s]) => s));
  const [name, setName] = useState("AI assistant on laptop");
  const [days, setDays] = useState(90);
  const [assistant, setAssistant] = useState("claude");
  const [copied, setCopied] = useState<"" | "ok" | "fail">("");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const create = useMutation({
    mutationFn: () => post<{ key: string; apiKey: ApiKey }>("/api/me/keys", { name: name.trim() || "AI assistant on laptop", scopes, expiresInDays: days }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["keys"] }),
  });
  const made = create.data;
  const server = location.origin;
  const key = made?.key ?? "<key>";
  const copy = async () => {
    let ok = true;
    try {
      await navigator.clipboard.writeText(mcpCommand(assistant, server, key));
    } catch {
      ok = false;
    }
    setCopied(ok ? "ok" : "fail");
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopied(""), 1200);
  };
  return (
    <div className="rq-mcp-setup">
      {made ? (
        <div className="rq-mcp-step">
          <div className="rq-mcp-num rq-mcp-num--done" aria-hidden>✓</div>
          <div>
            <div className="rq-mcp-st">Key created: {made.apiKey.name}</div>
            <div className="rq-mcp-muted">
              {made.apiKey.scopes.map((s, i) => (
                <span key={s}>{i > 0 && " · "}<code>{s}</code></span>
              ))}
              {" · "}
              {made.apiKey.expiresAt ? `expires in ${Math.round(dayjs(made.apiKey.expiresAt).diff(dayjs(), "day", true))} days` : "never expires"}
            </div>
          </div>
        </div>
      ) : (
        <div className="rq-mcp-step">
          <div className="rq-mcp-num">1</div>
          <div>
            <div className="rq-mcp-st">Create an API key for it</div>
            <div className="rq-mcp-muted">Pick what the assistant may do.</div>
            <div className="rq-mcp-scopes" role="group" aria-label="Scopes">
              <Checkbox.Group value={scopes} onChange={setScopes} style={{ display: "contents" }}>
                {MCP_SCOPES.map(([s]) => (
                  <Checkbox key={s} value={s}>
                    <code>{s}</code>
                  </Checkbox>
                ))}
              </Checkbox.Group>
            </div>
            <div className="rq-mcp-form">
              <Input value={name} onChange={(e) => setName(e.target.value)} aria-label="Key name" style={{ width: 220 }} />
              <Select value={days} onChange={setDays} options={EXPIRES} aria-label="Expires" />
              <Button type="primary" loading={create.isPending} disabled={!scopes.length} onClick={() => create.mutate()}>
                Create key
              </Button>
            </div>
            {create.isError && (
              <div className="rq-mcp-msg rq-mcp-msg--err" role="alert">
                <b aria-hidden>×</b>
                <span>Couldn't create the key. You may not have permission to create API keys; ask your admin.</span>
              </div>
            )}
          </div>
        </div>
      )}
      <div className="rq-mcp-step">
        <div className="rq-mcp-num">2</div>
        <div>
          <div className="rq-mcp-st">Run this in a terminal</div>
          <Segmented value={assistant} onChange={(v) => { setAssistant(v); setCopied(""); }} options={ASSISTANTS} style={{ marginBottom: 8 }} />
          <div className="rq-mcp-cmd">
            <code>
              {assistant} mcp add requara <span className="rq-mcp-flag">--</span> requara-cli mcp <span className="rq-mcp-flag">--server</span> <b>{server}</b> <span className="rq-mcp-flag">--key</span> <b>{key}</b>
            </code>
            <Button size="small" onClick={copy}>
              {copied === "ok" ? "Copied" : copied === "fail" ? "Copy failed" : "Copy"}
            </Button>
          </div>
          {made ? (
            <div className="rq-mcp-msg rq-mcp-msg--warn">
              <b aria-hidden>!</b>
              <span>Copy it now. The key won't be shown again; if you lose it, create a new one.</span>
            </div>
          ) : (
            <div className="rq-mcp-muted" style={{ marginTop: 6 }}>
              Needs requara-cli.{" "}
              <a href={cliUrl} {...(cliUrl.startsWith("http") ? { target: "_blank", rel: "noreferrer" } : { download: "" })}>
                Install it
              </a>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
