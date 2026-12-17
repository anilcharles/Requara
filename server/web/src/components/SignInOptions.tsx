import { Alert, Button, Modal, Skeleton, Typography } from "../ui/kit";
import { useEffect, useRef, useState } from "react";

export type Provider = { id: string; name: string; type: string; product?: string; productName?: string };
export type Providers = { org: string; providers: Provider[] };

let cached: Promise<Providers> | null = null;
/** The sign-in options this server offers (GET /auth/providers). */
export function loadProviders(): Promise<Providers> {
  // The reasons read as the Alert's description (the planner's load-error pattern, #992).
  cached ??= fetch("/auth/providers")
    .catch(() => Promise.reject(new Error("The server can't be reached. Check your connection.")))
    .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`The server answered ${r.status}${r.statusText ? ` ${r.statusText}` : ""}.`))));
  cached.catch(() => (cached = null));
  return cached;
}

// Every useProviders on the page loads again together: /signin reads it for the org name and for the buttons.
const reloads = new Set<() => void>();
const retryProviders = () => reloads.forEach((load) => load());

export function useProviders() {
  const [data, setData] = useState<Providers | null>(null);
  const [error, setError] = useState<Error | null>(null);
  useEffect(() => {
    const load = () => {
      setError(null);
      loadProviders()
        .then(setData)
        .catch((e: Error) => setError(e));
    };
    load();
    reloads.add(load);
    return () => void reloads.delete(load);
  }, []);
  return { data, error };
}

// The logo SVGs live in branding/provider-logos, shared with the desktop app; its README has sources and licences.
import googleLogo from "../../../../branding/provider-logos/google.svg";
import microsoftLogo from "../../../../branding/provider-logos/microsoft.svg";
import githubLogo from "../../../../branding/provider-logos/github.svg";
import gitlabLogo from "../../../../branding/provider-logos/gitlab.svg";
import oktaLogo from "../../../../branding/provider-logos/okta.svg";
import auth0Logo from "../../../../branding/provider-logos/auth0.svg";
import keycloakLogo from "../../../../branding/provider-logos/keycloak.svg";
import authentikLogo from "../../../../branding/provider-logos/authentik.svg";
import fusionauthLogo from "../../../../branding/provider-logos/fusionauth.svg";

/** How each identity provider is drawn: its real logo (`mono` logos take the theme's text colour), or a letter square for providers with no logo here. */
type Mark = { logo: string; mono?: boolean } | { bg: string; text: string };
const MARKS: Record<string, Mark> = {
  google: { logo: googleLogo },
  microsoft: { logo: microsoftLogo },
  adfs: { logo: microsoftLogo },
  github: { logo: githubLogo, mono: true },
  gitlab: { logo: gitlabLogo },
  okta: { logo: oktaLogo },
  auth0: { logo: auth0Logo },
  keycloak: { logo: keycloakLogo, mono: true },
  authentik: { logo: authentikLogo },
  fusionauth: { logo: fusionauthLogo },
  zitadel: { bg: "#5469D4", text: "Z" },
  onelogin: { bg: "#1C1F2A", text: "1" },
  jumpcloud: { bg: "#13A8A8", text: "JC" },
  ping: { bg: "#B3282D", text: "P" },
  cognito: { bg: "#DD344C", text: "AWS" },
  dex: { bg: "#3F5AA8", text: "dex" },
  casdoor: { bg: "#443D80", text: "C" },
  email: { bg: "#595959", text: "@" },
};

/** The logo sits in the 22 px slot at 18 px, with no background behind it. */
function ProviderMark({ p }: { p: Provider }) {
  const m = (p.product && MARKS[p.product]) || { bg: "#3D8BFF", text: p.name.trim()[0]?.toUpperCase() ?? "?" };
  if ("logo" in m) {
    const slot = { width: 22, height: 22, flex: "none", display: "inline-grid", placeItems: "center" } as const;
    if (m.mono) {
      // A mask lets the monochrome mark take the theme's text colour in both themes (the mono classes are in ui.css).
      return (
        <span aria-hidden style={slot}>
          <span className={`rq-logo-mono rq-logo-${p.product}`} />
        </span>
      );
    }
    return (
      <span aria-hidden style={slot}>
        <img src={m.logo} alt="" width={18} height={18} style={{ display: "block" }} />
      </span>
    );
  }
  return (
    <span
      aria-hidden
      style={{ minWidth: 22, height: 22, padding: "0 4px", borderRadius: 6, display: "inline-grid", placeItems: "center", fontSize: m.text.length > 2 ? 9 : 11, fontWeight: 600, color: "#fff", background: m.bg, boxShadow: "inset 0 0 0 1px var(--rq-control-line)" }}
    >
      {m.text}
    </span>
  );
}

/** "Continue with Acme SSO" says which identity provider it is when the name doesn't. */
function via(p: Provider): string {
  const product = p.productName ?? "";
  const kind = p.type === "saml" ? "SAML" : p.type === "oidc" && !["google", "microsoft", "gitlab"].includes(p.product ?? "") ? "OpenID Connect" : "";
  if (product && p.name.toLowerCase().includes(product.toLowerCase().split(" ")[0])) return "";
  return [product, kind].filter(Boolean).join(" · ");
}

/** One button per sign-in option the backend has configured. */
export default function SignInOptions({ redirect, error: initialError = "", autoFocus = false }: { redirect: string; error?: string; autoFocus?: boolean }) {
  const { data, error } = useProviders();
  const list = useRef<HTMLDivElement>(null);
  // In the dialog, start on the first option as soon as it exists (never on the close button).
  useEffect(() => {
    if (autoFocus && data?.providers.length) list.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [autoFocus, data]);
  const [shown, setShown] = useState(initialError);
  const [going, setGoing] = useState("");
  // Back from the provider can bring this page back as it was left (the browser's back/forward cache), with every button off.
  useEffect(() => {
    const back = (e: PageTransitionEvent) => e.persisted && setGoing("");
    window.addEventListener("pageshow", back);
    return () => window.removeEventListener("pageshow", back);
  }, []);
  const go = (p: Provider) => {
    setGoing(p.id);
    location.assign(`/auth/login?provider=${encodeURIComponent(p.id)}&redirect=${encodeURIComponent(redirect)}`);
  };
  return (
    <>
      {shown && <Alert type="error" showIcon message={shown} closable onClose={() => setShown("")} style={{ marginBottom: 16 }} />}
      {error && <Alert type="error" showIcon message="Couldn't load the sign-in options" description={error.message} action={<Button size="small" onClick={retryProviders}>Try again</Button>} style={{ marginBottom: 16 }} />}
      {!data && !error && <Skeleton active paragraph={{ rows: 2 }} title={false} />}
      <div ref={list} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        {data?.providers.map((p) => (
          <Button key={p.id} size="large" block icon={<ProviderMark p={p} />} loading={going === p.id} disabled={!!going && going !== p.id} onClick={() => go(p)} style={{ height: via(p) ? 52 : undefined }}>
            <span style={{ display: "inline-flex", flexDirection: "column", alignItems: "flex-start", lineHeight: 1.2 }}>
              <span>Continue with {p.name}</span>
              {via(p) && <span style={{ fontSize: 12, opacity: 0.6 }}>{via(p)}</span>}
            </span>
          </Button>
        ))}
      </div>
      {data && data.providers.length === 0 && <Alert type="warning" showIcon message="No sign-in options are set up on this server yet. Ask your admin." />}
      {data && data.providers.length > 0 && (
        <Typography.Paragraph type="secondary" style={{ fontSize: 13, margin: "16px 0 0" }}>
          Signing in gives you {data.org}'s shared APIs, environments and workspaces.
        </Typography.Paragraph>
      )}
    </>
  );
}

/** "Sign in to your organization": the backend's sign-in options in a dialog. */
export function SignInModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { data } = useProviders();
  return (
    <Modal open={open} onCancel={onClose} footer={null} width={420} title={data?.org ? `Sign in to ${data.org}` : "Sign in to your organization"}
      destroyOnHidden
      // Keep focus in the dialog itself until the first option is there; SignInOptions moves it there.
      onOpenAutoFocus={(e) => {
        e.preventDefault();
        (e.currentTarget as HTMLElement | null)?.focus();
      }}
    >
      <div style={{ paddingTop: 8 }}>
        <SignInOptions redirect={location.pathname + location.search} autoFocus />
      </div>
    </Modal>
  );
}
