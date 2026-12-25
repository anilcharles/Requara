import { Check, ChevronDown, Menu as MenuIcon, MessageCircleQuestionMark, MonitorDown, Moon, MoreHorizontal, Plus, Search, Share2, SlidersHorizontal, Sun } from "lucide-react";
import { toggleAsk, useAskOpen } from "../ask/store";
import { useAsk } from "../ask/useAsk";
import { openInDesktop } from "./openInDesktop";
import CookiesModal from "./Cookies";
import { envDotColor, openSearch, toggleConsole } from "./topbar";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { App, Input, Modal, topDialog, Typography } from "../ui/kit";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { get, isSignedIn, post, selectWorkspace, serverApi } from "../api";
import { SignInModal } from "../components/SignInOptions";
import { PERSONAL_ID, workspaceKept } from "../personal/backend";
import CopyToTeamModal from "./CopyToTeam";
import { Button, IconButton, Menu, type MenuItem } from "../ui";
import { shortcut } from "../ui/shortcut";
import { NARROW, PHONE, useMedia } from "../ui/useMedia";
import CommandPalette from "./CommandPalette";
import { useEnvironments, useMe, usePrefs } from "./session";
import ShareModal from "./ShareModal";

export function Logo({ size = 22 }: { size?: number }) {
  return (
    // The Requara mark, "Orbit" (branding/requara-icon.svg): a ring with a speck breaking out of it.
    <svg width={size} height={size} viewBox="0 0 64 64" aria-hidden>
      <rect width="64" height="64" rx="14.4" fill="#14161F" />
      <g transform="translate(32 32) scale(0.68) translate(-32 -32)">
        <circle cx="32" cy="32" r="18" fill="none" stroke="#fff" strokeWidth="5" />
        <circle cx="44.7" cy="19.3" r="9" fill="#14161F" />
        <circle cx="44.7" cy="19.3" r="5.5" fill="#3D8BFF" />
      </g>
    </svg>
  );
}

export const initials = (name: string) =>
  name
    .split(/\s+/)
    .map((p) => p[0])
    .join("")
    .slice(0, 2)
    .toUpperCase();

/** Make a workspace (you become its owner) and switch to it. */
export function CreateWorkspaceModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { message } = App.useApp();
  const qc = useQueryClient();
  const [name, setName] = useState("");
  const create = useMutation({
    mutationFn: () => serverApi<{ id: string }>("/api/workspaces", { method: "POST", json: { name } }),
    onSuccess: async (ws) => {
      setName("");
      onClose(); // it exists now: a second Create would make another one
      try {
        await serverApi("/api/me/preferences", { method: "PATCH", json: { workspaceId: ws.id } });
      } catch (e) {
        message.error(`${name} was created but couldn't be opened: ${(e as Error).message}`);
        qc.invalidateQueries({ queryKey: ["workspaces"] });
        return;
      }
      selectWorkspace(ws.id);
      qc.invalidateQueries();
    },
    onError: (e: Error) => message.error(e.message),
  });
  return (
    <Modal title="New workspace" open={open} onCancel={onClose} okText="Create" okButtonProps={{ disabled: !name.trim() }} confirmLoading={create.isPending} onOk={() => create.mutate()}>
      <Typography.Paragraph type="secondary">You'll be its owner and can invite people.</Typography.Paragraph>
      <Input autoFocus placeholder="Platform team" value={name} onChange={(e) => setName(e.target.value)} onPressEnter={() => name.trim() && !create.isPending && create.mutate()} />
    </Modal>
  );
}

/** The sidebar's top row: the workspace mark, its switcher, and search. */
export function WorkspaceSwitcher() {
  const { message } = App.useApp();
  const nav = useNavigate();
  const qc = useQueryClient();
  const me = useMe();
  const workspaces = useQuery({ queryKey: ["workspaces"], queryFn: () => get<{ id: string; name: string; role: string }[]>("/api/workspaces") });
  const instance = useQuery({ queryKey: ["instance"], queryFn: () => get<{ allowWorkspaceCreation: boolean }>("/api/instance"), staleTime: 60_000 });
  const [creating, setCreating] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const signedIn = isSignedIn();
  const ws = workspaces.data ?? [];
  const current = ws.find((x) => x.id === me.data?.workspaceId);
  const check = (on: boolean) => <Check style={{ visibility: on ? "visible" : "hidden" }} />;
  const switchWorkspace = async (key: string) => {
    if (key === "__new") return setCreating(true);
    if (key === "__signin") return setSigningIn(true);
    if (key === me.data?.workspaceId) return;
    // The server answers for the team workspace it has on record, so a team workspace is saved there first.
    if (key !== PERSONAL_ID) {
      try {
        await serverApi("/api/me/preferences", { method: "PATCH", json: { workspaceId: key } });
      } catch (e) {
        message.error(`Couldn't switch workspace: ${(e as Error).message}`);
        return;
      }
    }
    selectWorkspace(key);
    qc.removeQueries();
    nav("/apis");
  };
  return (
    <>
      <div style={{ display: "flex", alignItems: "center", gap: 3, padding: "10px 6px 8px 6px", minWidth: 0 }}>
        <img className="rq-brandicon" src={`${import.meta.env.BASE_URL}favicon.svg`} width={22} height={22} alt="" aria-hidden />
        <Menu
          align="start"
          trigger={
            <Button variant="ghost" style={{ minWidth: 0, flex: 1, justifyContent: "flex-start", fontWeight: 800, fontSize: 14, letterSpacing: "-0.01em", color: "var(--rq-text)", padding: "0 6px" }}>
              <span className="rq-sr-only">Workspace: </span>
              <span style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", textAlign: "left", lineHeight: 1.4 }}>{current?.name ?? "Workspace"}</span>
              <ChevronDown style={{ width: 12, height: 12, color: "var(--rq-mute)" }} />
            </Button>
          }
          items={[
            { type: "label", key: "l1", label: "Personal" },
            ...ws.filter((x) => x.id === PERSONAL_ID).map((x) => ({ key: x.id, label: x.name, icon: check(x.id === me.data?.workspaceId), end: "only you" })),
            { type: "label", key: "l2", label: "Team workspaces" },
            ...(signedIn
              ? ws.filter((x) => x.id !== PERSONAL_ID).map((x) => ({ key: x.id, label: x.name, icon: check(x.id === me.data?.workspaceId), end: x.role }))
              : [{ key: "__signin", label: "Sign in to your organization…", icon: check(false) }]),
            ...(signedIn && instance.data?.allowWorkspaceCreation ? ([{ type: "separator", key: "s" }, { key: "__new", label: "New team workspace…", icon: <Plus /> }] as MenuItem[]) : []),
          ]}
          onSelect={switchWorkspace}
        />
        <IconButton label={`Search requests and APIs (${shortcut("⌘K")})`} icon={<Search />} onClick={openSearch} />
      </div>
      <CreateWorkspaceModal open={creating} onClose={() => setCreating(false)} />
      <SignInModal open={signingIn} onClose={() => setSigningIn(false)} />
    </>
  );
}

/** The user row, pinned to the bottom of the sidebar: account menu, settings, and sign-in when signed out. */
export function SidebarUser() {
  const { message } = App.useApp();
  const nav = useNavigate();
  const qc = useQueryClient();
  const me = useMe();
  const signedIn = isSignedIn();
  const personal = me.data?.workspaceId === PERSONAL_ID;
  const [signingIn, setSigningIn] = useState(false);
  const signOut = async () => {
    let logoutUrl: string;
    try {
      ({ logoutUrl } = await post<{ logoutUrl: string }>("/auth/logout"));
    } catch (e) {
      message.error(`Couldn't sign out: ${(e as Error).message}`);
      return;
    }
    selectWorkspace(PERSONAL_ID);
    qc.clear();
    location.assign(logoutUrl);
  };
  const desktopItem: MenuItem = { key: "desktop", label: "Open in desktop app", icon: <MonitorDown /> };
  const items: MenuItem[] = [
    {
      type: "label",
      key: "who",
      label: (
        <div>
          <div style={{ color: "var(--rq-text)", fontWeight: 500, fontSize: 13 }}>{me.data?.name}</div>
          <div>{signedIn ? `${me.data?.email} · ${personal ? "My workspace" : me.data?.memberRole}` : "Not signed in · kept in this browser"}</div>
        </div>
      ),
    },
    { type: "separator", key: "s1" },
    ...((signedIn
      ? [
          { key: "/settings/profile", label: "Profile" },
          { key: "/settings/keys", label: "API keys" },
          { key: "/settings/preferences", label: "Preferences", end: shortcut("⌘,") },
          ...(me.data?.isAdmin ? [{ type: "separator", key: "s2" }, { key: "/admin/overview", label: "Admin console" }] : []),
          { type: "separator", key: "s3" },
          desktopItem,
          { key: "signout", label: "Sign out", danger: true },
        ]
      : [{ key: "/settings/preferences", label: "Preferences", end: shortcut("⌘,") }, desktopItem, { type: "separator", key: "s4" }, { key: "signin", label: "Sign in to your organization" }]) as MenuItem[]),
  ];
  return (
    // Signed out, "Sign in" takes its own line under the name: beside it, the 232 px sidebar leaves the name about 50 px.
    <div style={{ display: "flex", flexWrap: signedIn ? "nowrap" : "wrap", alignItems: "center", gap: 6, padding: "10px 4px 4px 6px", borderTop: "1px solid var(--rq-line)", marginTop: 8, minWidth: 0 }}>
      <Menu
        align="start"
        trigger={
          <button type="button" className="rq-userbtn">
            <span className="rq-sr-only">Account: </span>
            <span aria-hidden className="rq-avatar">{signedIn && me.data ? initials(me.data.name) : "?"}</span>
            <span style={{ minWidth: 0, flex: 1, textAlign: "left" }}>
              <span style={{ display: "block", fontSize: 13, fontWeight: 600, color: "var(--rq-text)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{signedIn ? me.data?.name ?? "Signed in" : "Not signed in"}</span>
              {/* Storage blocked (#993): the line says so for as long as it is true, not only in the toast; its title says why. */}
              <span title={!signedIn && !workspaceKept() ? "This browser blocks storage for Requara. Allow cookies and site data to keep My workspace." : undefined} style={{ display: "block", fontSize: 11, color: !signedIn && !workspaceKept() ? "var(--rq-warn)" : "var(--rq-text-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {signedIn ? (personal ? "My workspace" : me.data?.memberRole) : workspaceKept() ? "Kept in this browser" : "Lost on page close"}
              </span>
            </span>
          </button>
        }
        items={items}
        onSelect={(k) => (k === "signout" ? signOut() : k === "signin" ? setSigningIn(true) : k === "desktop" ? openInDesktop() : nav(k))}
      />
      <IconButton label="Settings" icon={<SlidersHorizontal />} onClick={() => nav("/settings/preferences")} />
      {!signedIn && (
        <Button size="sm" onClick={() => setSigningIn(true)} style={{ flexBasis: "100%", marginRight: 2 }}>
          Sign in
        </Button>
      )}
      <SignInModal open={signingIn} onClose={() => setSigningIn(false)} />
    </div>
  );
}

/** onMenu opens the sidebar, which a narrow window doesn't show beside the page. */
export default function Header({ setSlot, onMenu }: { setSlot: (el: HTMLElement | null) => void; onMenu?: () => void }) {
  const nav = useNavigate();
  const me = useMe();
  const { isDark, setPrefs } = usePrefs();
  const envs = useEnvironments();
  const [palette, setPalette] = useState(false);
  const [share, setShare] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const [copying, setCopying] = useState(false);
  const [cookies, setCookies] = useState(false);
  const ask = useAsk();
  const askOpen = useAskOpen();
  const signedIn = isSignedIn();
  const personal = me.data?.workspaceId === PERSONAL_ID;
  const narrow = useMedia(NARROW);
  const phone = useMedia(PHONE);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPalette(true);
      }
      if ((e.metaKey || e.ctrlKey) && e.key === ",") {
        e.preventDefault();
        nav("/settings/preferences");
      }
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "j" && ask.on) {
        e.preventDefault();
        // Not from behind another dialog; Ask's own drawer it closes.
        const top = topDialog();
        if (!top || top.classList.contains("rq-ask")) toggleAsk();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [nav, ask.on]);

  const envList = (envs.data?.items ?? []).filter((e) => !e.isGlobal);
  const activeEnv = envList.find((e) => e.id === envs.data?.activeId);


  const cookiesOpen = cookies;
  return (
    <header className="rq-topbar">
      {narrow && onMenu && <IconButton label="Menu" icon={<MenuIcon />} aria-haspopup="dialog" onClick={onMenu} />}
      {/* The left slot: an open page (the request editor) puts its tabs here. */}
      <div ref={(el) => setSlot(el)} className="rq-topbar-slot" />
      {envList.length > 0 && (
        <Menu
          align="end"
          trigger={
            <Button className="rq-envbtn">
              <span className="rq-sr-only">Environment: </span>
              <span className="rq-dot" style={{ width: 7, height: 7, background: envDotColor(activeEnv) }} />
              <span className="rq-envbtn-name">{activeEnv?.name ?? "No environment"}</span>
              <ChevronDown style={{ width: 12, height: 12, color: "var(--rq-mute)" }} />
            </Button>
          }
          items={[
            { type: "label", key: "l", label: "Environment" },
            ...envList.map((e) => ({ key: e.id, label: e.name, icon: <span className="rq-dot" style={{ background: envDotColor(e), margin: "0 3px" }} />, end: e.id === activeEnv?.id ? <Check style={{ width: 13, height: 13 }} /> : undefined })),
            { type: "separator", key: "s" },
            { key: "__manage", label: "Manage environments" },
          ]}
          onSelect={(k) => (k === "__manage" ? nav("/environments") : setPrefs({ activeEnvironmentId: k }))}
        />
      )}
      <Button variant="ghost" icon={isDark ? <Moon /> : <Sun />} aria-label={isDark ? "Switch to light theme" : "Switch to dark theme"} onClick={() => setPrefs({ theme: isDark ? "light" : "dark" })} />
      {ask.on && (
        <Button variant="ghost" icon={<MessageCircleQuestionMark />} title={`Ask Requara (${shortcut("⌘J")})`} aria-expanded={askOpen} className="rq-ask-open" onClick={toggleAsk}>
          Ask
        </Button>
      )}
      {/* On a phone these two are in the More menu. */}
      {phone ? null : !personal ? (
        <Button variant="ghost" icon={<Share2 />} onClick={() => setShare(true)}>
          Share
        </Button>
      ) : signedIn ? (
        <Button variant="ghost" onClick={() => setCopying(true)}>
          Copy to team workspace
        </Button>
      ) : null}
      <Menu
        align="end"
        trigger={<Button variant="ghost" icon={<MoreHorizontal />} aria-label="More" />}
        items={[
          ...(phone && !personal ? [{ key: "share", label: "Share" }] : []),
          ...(phone && personal && signedIn ? [{ key: "copy", label: "Copy to team workspace" }] : []),
          { key: "/apis", label: "APIs" },
          { key: "/monitors", label: "Monitors" },
          { key: "/design", label: "Design" },
          { key: "/docs", label: "Docs" },
          { key: "cookies", label: "Cookies" },
          { key: "console", label: "Console" },
          { key: "/settings/preferences", label: "Settings", end: shortcut("⌘,") },
          ...(signedIn ? [] : [{ type: "separator", key: "sx" }, { key: "signin", label: "Sign in to your organization" }] as MenuItem[]),
        ]}
        onSelect={(k) => {
          if (k === "share") setShare(true);
          else if (k === "copy") setCopying(true);
          else if (k === "cookies") setCookies(true);
          else if (k === "console") toggleConsole();
          else if (k === "signin") setSigningIn(true);
          else nav(k);
        }}
      />
      <CommandPalette open={palette} onClose={() => setPalette(false)} />
      <ShareModal open={share} onClose={() => setShare(false)} />
      <SignInModal open={signingIn} onClose={() => setSigningIn(false)} />
      <CopyToTeamModal open={copying} onClose={() => setCopying(false)} />
      <CookiesModal open={cookiesOpen} onClose={() => setCookies(false)} />
    </header>
  );
}
