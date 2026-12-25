import { Folder, Globe, Layers, Server, ChevronDown, ChevronRight, Filter, History, MoreHorizontal, Plus, Trash2 } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { Alert, Button as AntButton, Drawer, Layout, Result, Spin, topDialog } from "../ui/kit";
import { Button, IconButton, Menu, TextInput, type MenuItem } from "../ui";
import { NARROW, useMedia } from "../ui/useMedia";
import { methodColor } from "../lib";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Navigate, Outlet, useLocation, useNavigate } from "react-router-dom";
import DeletedModal from "../versions/DeletedModal";
import { get, personalActive, type Collection, type CollectionRequest, type Instance } from "../api";
import { downloadCollection, ImportModal, NewCollectionModal, RenameCollectionModal, useDeleteCollection, useDeleteRequest, useNewRequest } from "./CollectionActions";
import AskPanel from "../ask/AskPanel";
import ConsoleDock from "./Console";
import Header, { CreateWorkspaceModal, SidebarUser, WorkspaceSwitcher } from "./Header";
import { useMe } from "./session";
import { type DesignScreen, designPath } from "../pages/design/path";
import { shownMethod, useDraftVersion } from "../pages/requests/drafts";
import { TopbarSlot } from "./topbar";

export const useInstance = () => useQuery({ queryKey: ["instance"], queryFn: () => get<Instance>("/api/instance"), staleTime: 60_000 });

export function useCollections() {
  return useQuery({ queryKey: ["collections"], queryFn: () => get<Collection[]>("/api/collections"), staleTime: 30_000 });
}

// AppLayout: header on every signed-in page.
export function AppLayout() {
  const me = useMe();
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  const loc = useLocation();
  // In a narrow window the sidebar opens over the page, and going anywhere closes it.
  const narrow = useMedia(NARROW);
  const [menu, setMenu] = useState(false);
  useEffect(() => setMenu(false), [loc.key, narrow]);
  if (me.isLoading) {
    return (
      <div style={{ height: "100vh", display: "grid", placeItems: "center" }}>
        <Spin />
      </div>
    );
  }
  if (me.isError) return <Navigate to={`/signin?redirect=${encodeURIComponent(loc.pathname + loc.search)}`} replace />;
  if (me.data && !me.data.workspaceId && !loc.pathname.startsWith("/admin")) return <NoWorkspace />;
  return (
    <Layout className="rq-app" style={{ flexDirection: "column" }}>
      <InstanceBanner />
      <div style={{ flex: 1, minHeight: 0, display: "flex" }}>
        {narrow ? (
          <Drawer open={menu} onClose={() => setMenu(false)} width={300} title="Menu" classNames={{ root: "rq-drawer--menu" }} styles={{ body: { padding: 0, display: "flex", overflow: "hidden" } }}>
            <AppSidebar />
          </Drawer>
        ) : (
          <AppSidebar />
        )}
        <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
          <Header setSlot={setSlot} onMenu={() => setMenu(true)} />
          <TopbarSlot.Provider value={slot}>
            <div style={{ flex: 1, minHeight: 0, display: "flex" }}>
              <Canvas>
                <Outlet />
              </Canvas>
              <AskPanel />
            </div>
          </TopbarSlot.Provider>
        </div>
      </div>
    </Layout>
  );
}

// Navigation at the top of the one sidebar; the collections tree below it.
const PRIMARY = [
  { path: "/requests", icon: <Layers />, label: "Collections" },
  { path: "/history", icon: <History />, label: "History" },
  { path: "/environments", icon: <Globe />, label: "Environments" },
  { path: "/mocks", icon: <Server />, label: "Mock servers" },
];

// The four primary sections, then a collapsed group for the rest.
function NavList() {
  const nav = useNavigate();
  const loc = useLocation();
  const active = (p: string) => loc.pathname.startsWith(p) || (p === "/requests" && /^\/(collections|runner)\//.test(loc.pathname));
  const row = (key: string, icon: ReactNode, label: string, on: boolean, onClick: () => void) => (
    <div key={key} role="link" aria-label={label} tabIndex={0} aria-current={on ? "page" : undefined} onClick={onClick} onKeyDown={(e) => e.key === "Enter" && onClick()} className="rq-row">
      {icon}
      {label}
    </div>
  );
  return (
    <nav aria-label="Sections" style={{ display: "flex", flexDirection: "column", gap: 1, marginTop: 5 }}>
      {PRIMARY.map((n) => row(n.path, n.icon, n.label, active(n.path), () => nav(n.path)))}
    </nav>
  );
}

function AppSidebar() {
  const nav = useNavigate();
  const loc = useLocation();
  const open = loc.pathname.match(/^\/requests\/([^/]+)/)?.[1];
  // In Design and Docs the tree picks endpoints: an API's request shows its endpoint there. Others open as usual.
  const [, screen, api] = loc.pathname.match(/^\/(design|docs)\/([^/]+)/) ?? [];
  const query = new URLSearchParams(loc.search);
  const page = loc.pathname.match(/^\/(?:collections|runner)\/([^/]+)/)?.[1];
  const endpoint = (r: CollectionRequest, c: Collection) => !!api && c.kind === "api" && !!r.operationKey;
  return (
    <CollectionsSider
      onPick={(r, c) => nav(endpoint(r, c) ? designPath(screen as DesignScreen, c.id, r.operationKey, c.id === api && query.get("source") === "draft") : `/requests/${r.id}`)}
      isSelected={(r, c) => (endpoint(r, c) ? c.id === api && r.operationKey === query.get("op") : r.id === open)}
      openCollection={page}
    />
  );
}

// Each section's name, as the page's one h1. It is for screen readers: pages draw their own titles.
const HEADINGS: [prefix: string, title: string][] = [
  ["/apis", "APIs"],
  ["/design", "Design"],
  ["/docs", "Docs"],
  ["/history", "History"],
  ["/environments", "Environments"],
  ["/mocks", "Mock servers"],
  ["/monitors", "Monitors"],
  ["/collections/", "Collection settings"],
  ["/runner/", "Collection runner"],
  ["/settings", "Settings"],
  ["/admin", "Admin console"],
];

// The work area: a rounded panel inset in the window frame. The page is its main landmark; the Console
// docks at the panel's foot, so it has the panel's edges and corners.
function Canvas({ children }: { children: ReactNode }) {
  const { pathname } = useLocation();
  return (
    <div className="rq-canvas">
      <main className="rq-canvas-page">
        <h1 className="rq-sr-only">{HEADINGS.find(([prefix]) => pathname.startsWith(prefix))?.[1] ?? "Collections"}</h1>
        {children}
      </main>
      <ConsoleDock />
    </div>
  );
}

// The admin's banner, on every page.
function InstanceBanner() {
  const inst = useInstance();
  const b = inst.data?.banner;
  if (!b?.enabled || !b.message) return null;
  return <Alert banner type={b.level === "danger" ? "error" : b.level} message={b.message} style={{ flexShrink: 0 }} />;
}

// Someone who signed in but belongs to no workspace yet.
function NoWorkspace() {
  const me = useMe();
  const inst = useInstance();
  const nav = useNavigate();
  const [creating, setCreating] = useState(false);
  return (
    <div style={{ height: "100vh", display: "grid", placeItems: "center" }}>
      <Result
        title="You're not in a workspace yet"
        subTitle={`Ask a workspace owner on ${inst.data?.org ?? "this server"} to invite ${me.data?.email}${inst.data?.allowWorkspaceCreation ? ", or create your own" : ""}.`}
        extra={[
          inst.data?.allowWorkspaceCreation && (
            <AntButton key="new" type="primary" onClick={() => setCreating(true)}>
              Create a workspace
            </AntButton>
          ),
          me.data?.isAdmin && (
            <AntButton key="admin" onClick={() => nav("/admin/overview")}>
              Admin console
            </AntButton>
          ),
          <AntButton key="out" type="link" href="/signin" onClick={() => fetch("/auth/logout", { method: "POST", headers: { "X-Requested-With": "requara" } })}>
            Sign out
          </AntButton>,
        ]}
      />
      <CreateWorkspaceModal open={creating} onClose={() => setCreating(false)} />
    </div>
  );
}

function useStored<T>(key: string, init: T): [T, (v: T) => void] {
  const [v, setV] = useState<T>(() => {
    try {
      const raw = localStorage.getItem(key);
      return raw ? (JSON.parse(raw) as T) : init;
    } catch {
      return init;
    }
  });
  return [
    v,
    (nv: T) => {
      setV(nv);
      try {
        localStorage.setItem(key, JSON.stringify(nv));
      } catch {
        /* storage unavailable */
      }
    },
  ];
}

type SiderProps = {
  selected?: string; // request id, or "apiId|operationKey"
  onPick: (r: CollectionRequest, c: Collection) => void;
  isSelected?: (r: CollectionRequest, c: Collection) => boolean;
  openCollection?: string; // the collection whose settings or runner is open
};

export function CollectionsSider({ onPick, isSelected, openCollection }: SiderProps) {
  useDraftVersion(); // re-render when an open request's unsaved method changes
  const nav = useNavigate();
  const newRequest = useNewRequest();
  const deleteCollection = useDeleteCollection();
  const deleteRequest = useDeleteRequest();
  const canEdit = !!useMe().data?.canEdit;
  const [creating, setCreating] = useState(false);
  const [deleted, setDeleted] = useState(false);
  const [importing, setImporting] = useState<{ collectionId?: string | null } | null>(null);
  const [renaming, setRenaming] = useState<Collection | null>(null);
  const collectionItems = (c: Collection): MenuItem[] => [
    ...(c.kind === "api" ? ([{ key: "design", label: "Open in Design" }, { key: "docs", label: "Open docs" }, { type: "separator", key: "s0" }] as MenuItem[]) : []),
    // A viewer can't change what is here, so they don't get the actions that do.
    ...(canEdit
      ? ([
          { key: "add", label: "Add request" },
          { key: "ws", label: "Add WebSocket request" },
          ...(c.kind === "collection" ? [{ key: "curl", label: "Import cURL here" }] : []),
          { type: "separator", key: "s1" },
        ] as MenuItem[])
      : []),
    { key: "run", label: "Run collection" },
    ...(c.kind !== "scratch" ? [{ key: "settings", label: "Variables, auth and scripts" }] : []),
    { key: "export", label: "Export (Postman v2.1)" },
    { key: "export-files", label: "Export as files (YAML, for Git)" },
    ...(canEdit && c.kind === "collection" ? ([{ type: "separator", key: "s2" }, { key: "rename", label: "Rename" }, { key: "delete", label: "Delete", danger: true }] as MenuItem[]) : []),
  ];
  const onCollection = (c: Collection, key: string) => {
    const target = c.kind === "collection" ? { collectionId: c.id } : c.kind === "api" ? { apiId: c.id } : {};
    if (key === "design" || key === "docs") nav(designPath(key, c.id));
    if (key === "add") newRequest.mutate(target);
    if (key === "ws") newRequest.mutate({ ...target, kind: "websocket" });
    if (key === "curl") setImporting({ collectionId: c.id });
    if (key === "run") nav(`/runner/${c.id}`);
    if (key === "settings") nav(`/collections/${c.id}`);
    if (key === "export") downloadCollection(c.id);
    if (key === "export-files") downloadCollection(c.id, "files");
    if (key === "rename") setRenaming(c);
    if (key === "delete") deleteCollection(c);
  };
  const cols = useCollections();
  const [filter, setFilter] = useState("");
  // The filter row is hidden until asked for: the header's filter button, or "/". Esc hides it again.
  const [filterOpen, setFilterOpen] = useState(false);
  const filterRef = useRef<HTMLInputElement>(null);
  const sidebar = useRef<HTMLElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      // Monaco's input is a plain div with role="textbox" where the browser has EditContext (Chrome, Edge).
      const typing = !!t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable || t.getAttribute?.("role") === "textbox");
      if (e.key === "/" && !typing && !e.metaKey && !e.ctrlKey) {
        // Not behind a dialog. On a phone the sidebar is in a drawer itself.
        const top = topDialog();
        if (top && !top.contains(sidebar.current)) return;
        e.preventDefault();
        setFilterOpen(true);
      } else if (e.key === "Escape" && filterOpen && !e.defaultPrevented) {
        // A dialog, a menu or the console that took this Esc has already prevented it.
        setFilterOpen(false);
        setFilter("");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [filterOpen]);
  useEffect(() => {
    if (filterOpen) filterRef.current?.focus();
  }, [filterOpen]);
  const [open, setOpen] = useStored<Record<string, boolean>>("requara.tree", {});

  const tree = useMemo(() => {
    const f = filter.toLowerCase();
    if (!f) return cols.data ?? [];
    return (cols.data ?? [])
      .map((c) => ({
        ...c,
        folders: c.folders
          .map((fo) => ({ ...fo, requests: fo.requests.filter((r) => (r.name + " " + r.method + " " + r.operationKey).toLowerCase().includes(f)) }))
          .filter((fo) => fo.requests.length),
      }))
      .filter((c) => c.folders.length || c.name.toLowerCase().includes(f));
  }, [cols.data, filter]);

  // Expand the API and folder that hold the selected request, or the collection whose page is open, and scroll it into view,
  // so picking an API elsewhere (APIs table, search, docs links) shows up here too.
  const selectedPath: string[] = [];
  for (const c of cols.data ?? []) {
    if (c.id === openCollection) selectedPath.push("c" + c.id);
    for (const f of c.folders)
      if (f.requests.some((r) => isSelected?.(r, c))) selectedPath.push("c" + c.id, "c" + c.id + "/" + f.name);
  }
  const selectedKey = selectedPath.join("|");
  const selectedRow = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!selectedKey) return;
    if (selectedPath.some((k) => open[k] === false || open[k] === undefined)) {
      setOpen({ ...open, ...Object.fromEntries(selectedPath.map((k) => [k, true])) });
    }
    requestAnimationFrame(() => selectedRow.current?.scrollIntoView({ block: "nearest" }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedKey]);

  const isOpen = (k: string, dflt: boolean) => (filter ? true : (open[k] ?? dflt));
  const toggle = (k: string, dflt: boolean) => setOpen({ ...open, [k]: !isOpen(k, dflt) });

  // The tree's keys: Enter or Space picks or toggles, Up and Down move, Right opens, Left closes or goes to the parent.
  const onRowKey = (e: React.KeyboardEvent<HTMLDivElement>, onClick: () => void, expanded?: boolean) => {
    const el = e.currentTarget;
    if (e.target !== el) return; // from the row's actions button or its menu
    const rows = [...(el.closest('[role="tree"]')?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? [])];
    const at = rows.indexOf(el);
    const level = (r: HTMLElement) => Number(r.getAttribute("aria-level"));
    const go: Record<string, () => void> = {
      Enter: onClick,
      " ": onClick,
      ArrowDown: () => rows[at + 1]?.focus(),
      ArrowUp: () => rows[at - 1]?.focus(),
      Home: () => rows[0]?.focus(),
      End: () => rows[rows.length - 1]?.focus(),
      ArrowRight: () => (expanded === false ? onClick() : expanded && rows[at + 1] && level(rows[at + 1]) > level(el) && rows[at + 1].focus()),
      ArrowLeft: () => (expanded && !filter ? onClick() : rows.slice(0, at).reverse().find((r) => level(r) < level(el))?.focus()),
    };
    if (!go[e.key] || e.metaKey || e.ctrlKey || e.altKey) return;
    e.preventDefault();
    go[e.key]();
  };

  // A folder that is the collection's only one, unnamed, adds nothing: its requests sit under the collection.
  // Folder rows (chevron, folder icon, name) sit 2 px further left with a 7 px gap, as in the design.
  // expanded is given for collections and folders only; label is for a row whose content is more than its name.
  const row = (key: string, depth: number, content: ReactNode, onClick: () => void, { selected = false, expanded, label, level = depth + 1 }: { selected?: boolean; expanded?: boolean; label?: string; level?: number } = {}) => {
    const folder = expanded !== undefined;
    return (
    <div
      key={key}
      ref={selected ? selectedRow : undefined}
      role="treeitem"
      aria-level={level}
      aria-expanded={expanded}
      aria-label={label}
      onClick={onClick}
      onKeyDown={(e) => onRowKey(e, onClick, expanded)}
      tabIndex={0}
      className="rq-row rq-row--tree"
      aria-selected={selected || undefined}
      // The focus ring goes inside the row: the scrolling list would cut its sides off.
      style={{ gap: folder ? 7 : 8, paddingLeft: (folder ? 8 : 10) + depth * 16, outlineOffset: -2 }}
    >
      {content}
    </div>
    );
  };
  const chevron = (o: boolean) => (o ? <ChevronDown style={{ width: 12, height: 12 }} /> : <ChevronRight style={{ width: 12, height: 12 }} />);
  return (
    <aside ref={sidebar} className="rq-sidebar">
      <WorkspaceSwitcher />
      <NavList />
      <div className="rq-section">
        <span>Collections</span>
        <div style={{ display: "flex", alignItems: "center", gap: 2 }}>
          {!personalActive() && <IconButton size="sm" label="Recently deleted" icon={<Trash2 />} onClick={() => setDeleted(true)} />}
          <IconButton size="sm" label="Filter collections" icon={<Filter />} aria-pressed={filterOpen} onClick={() => setFilterOpen((v) => !v)} />
          {canEdit && (
            <Menu
              align="end"
              trigger={<Button variant="ghost" size="sm" icon={<Plus />} aria-label="New" />}
              items={[
                { key: "request", label: "New request" },
                { key: "ws", label: "New WebSocket request" },
                { key: "collection", label: "New collection" },
                { type: "separator", key: "s" },
                { key: "import", label: "Import collection or cURL…" },
                { key: "api", label: "New API from an OpenAPI spec…" },
              ]}
              onSelect={(key) => {
                if (key === "request") newRequest.mutate({});
                if (key === "ws") newRequest.mutate({ kind: "websocket" });
                if (key === "collection") setCreating(true);
                if (key === "import") setImporting({});
                if (key === "api") nav("/apis?new=1");
              }}
            />
          )}
        </div>
      </div>
      {filterOpen && (
        <div style={{ position: "relative", margin: "2px 0 4px" }}>
          <Filter style={{ position: "absolute", left: 10, top: 8, width: 13, height: 13, color: "var(--rq-mute)" }} />
          <TextInput ref={filterRef} placeholder="Filter" value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Filter collections" style={{ paddingLeft: 29, borderColor: "transparent" }} />
        </div>
      )}
      <div {...(tree.length > 0 ? { role: "tree", "aria-label": "Collections" } : {})} style={{ flex: 1, overflowY: "auto", display: "flex", flexDirection: "column", gap: 1 }}>
        {cols.isLoading && <div style={{ padding: 10, color: "var(--rq-mute)" }}>Loading…</div>}
        {tree.map((c, ci) => {
          const ck = "c" + c.id;
          const co = isOpen(ck, ci === 0);
          const flat = c.folders.length === 1 && !c.folders[0].name;
          return (
            <div key={c.id} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              {row(
                ck,
                0,
                <>
                  {chevron(co)}
                  <Folder size={15} aria-hidden style={{ color: "var(--rq-accent)", flexShrink: 0 }} />
                  <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", fontWeight: 600, color: c.status === "deprecated" ? "var(--rq-mute)" : "var(--rq-text)" }}>{c.name}</span>
                  <span className="rq-row-end">
                    {c.version && <span className="rq-mono" style={{ fontSize: 11, color: "var(--rq-mute)" }}>{c.version}</span>}
                    <span onClick={(e) => e.stopPropagation()}>
                      <Menu align="start" trigger={<Button variant="ghost" size="sm" className="rq-reveal" icon={<MoreHorizontal />} aria-label={`${c.name} actions`} style={{ width: 22, height: 22 }} />} items={collectionItems(c)} onSelect={(k) => onCollection(c, k)} />
                    </span>
                  </span>
                </>,
                () => toggle(ck, ci === 0),
                { selected: c.id === openCollection, expanded: co, label: [c.name, c.version].filter(Boolean).join(" ") },
              )}
              {co &&
                c.folders.map((f, fi) => {
                  const fk = ck + "/" + f.name;
                  const fo = flat || isOpen(fk, ci === 0 && fi === 0);
                  const depth = flat ? 0 : 1;
                  return (
                    <div key={fk} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
                      {!flat &&
                        row(
                          fk,
                          1,
                          <>
                            {chevron(fo)}
                            <Folder size={15} aria-hidden style={{ color: "var(--rq-accent)", flexShrink: 0 }} />
                            <span style={{ flex: 1, fontWeight: 600, color: "var(--rq-text)" }}>{f.name || "Requests"}</span>
                            {!fo && <span style={{ fontSize: 11.5, color: "var(--rq-mute)" }}>{f.requests.length}</span>}
                          </>,
                          () => toggle(fk, ci === 0 && fi === 0),
                          { expanded: fo, label: f.name || "Requests" },
                        )}
                      {fo &&
                        f.requests.map((r) => {
                          const sel = isSelected?.(r, c) ?? false;
                          const m = shownMethod(r.id, r.method); // an unsaved method change shows here too (#336)
                          return row(
                            r.id,
                            depth,
                            <>
                              <span className="rq-mlabel" style={{ width: 40, flexShrink: 0, textAlign: "right", color: methodColor[m] ?? "var(--rq-mute)" }}>{m === "DELETE" ? "DEL" : m}</span>
                              <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{r.name}</span>
                              {canEdit && (
                                <span className="rq-row-end rq-row-tuck" onClick={(e) => e.stopPropagation()}>
                                  <Menu
                                    align="start"
                                    trigger={<Button variant="ghost" size="sm" className="rq-reveal" icon={<MoreHorizontal />} aria-label={`${r.name} actions`} style={{ width: 22, height: 22 }} />}
                                    items={[{ key: "delete", label: "Delete", danger: true }]}
                                    onSelect={() => deleteRequest(r)}
                                  />
                                </span>
                              )}
                            </>,
                            () => onPick(r, c),
                            { selected: sel, label: `${m === "DELETE" ? "DEL" : m} ${r.name}`, level: flat ? 2 : 3 }, // a lone unnamed folder is not drawn, so its requests sit one level up
                          );
                        })}
                    </div>
                  );
                })}
            </div>
          );
        })}
        {cols.isError && (
          // Too narrow for the kit Alert: the title, the server's reason in dim, and a small Try again (visual-checker-1, #976).
          <div role="alert" style={{ padding: 10, fontSize: 12.5 }}>
            <div style={{ color: "var(--rq-err)" }}>Couldn't load your collections</div>
            <div style={{ color: "var(--rq-dim)", marginTop: 2 }}>{cols.error.message}</div>
            <Button variant="ghost" size="sm" loading={cols.isFetching} onClick={() => cols.refetch()} style={{ marginTop: 6, marginLeft: -8 }}>
              Try again
            </Button>
          </div>
        )}
        {cols.isSuccess && tree.length === 0 && <div style={{ padding: 10, color: "var(--rq-mute)", fontSize: 12.5 }}>{filter ? "Nothing matches." : canEdit ? "No collections yet. Use + to add a request, a collection or an import." : "No collections yet."}</div>}
      </div>
      <NewCollectionModal open={creating} onClose={() => setCreating(false)} />
      <DeletedModal open={deleted} onClose={() => setDeleted(false)} />
      <ImportModal open={!!importing} collectionId={importing?.collectionId} onClose={() => setImporting(null)} />
      <RenameCollectionModal collection={renaming} onClose={() => setRenaming(null)} />
    <SidebarUser />
    </aside>
  );
}

// WorkspaceLayout: a page beside the app sidebar (the sidebar is AppLayout's).
export function WorkspaceLayout() {
  return (
    <Layout.Content style={{ overflow: "auto" }}>
      <Outlet />
    </Layout.Content>
  );
}

// PageLayout: a rail section that lists its own items (environments, history…).
export function PageLayout() {
  return (
    <Layout.Content style={{ overflow: "auto" }}>
      <Outlet />
    </Layout.Content>
  );
}
