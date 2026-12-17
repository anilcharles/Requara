import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { App as AntApp, message } from "../ui/kit";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { get, patch, personalActive, retryServer, serverOffline, type Environment, type Me, type Prefs } from "../api";
import { warmCore } from "../personal/core";
import { loadPrefs } from "../personal/backend";

type PrefsCtx = { prefs: Prefs; isDark: boolean; setPrefs: (p: Partial<Prefs>) => void };
const Ctx = createContext<PrefsCtx>({ prefs: {}, isDark: false, setPrefs: () => {} });
export const usePrefs = () => useContext(Ctx);
export const PrefsContext = Ctx;

export function useMe(enabled = true) {
  return useQuery({ queryKey: ["me"], queryFn: () => get<Me>("/api/me"), enabled, staleTime: 60_000, retry: false });
}

export function useEnvironments() {
  return useQuery({
    queryKey: ["environments"],
    queryFn: () => get<{ items: Environment[]; activeId: string }>("/api/environments"),
    staleTime: 30_000,
  });
}

function useSystemDark() {
  const mq = window.matchMedia("(prefers-color-scheme: dark)");
  const [dark, setDark] = useState(mq.matches);
  useEffect(() => {
    const on = (e: MediaQueryListEvent) => setDark(e.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [mq]);
  return dark;
}

// Applies the signed-in user's theme and density to Ant Design.

export function PrefsProvider({ children }: { children: ReactNode }) {
  const qc = useQueryClient();
  const onSignIn = location.pathname.startsWith("/signin");
  const me = useMe(!onSignIn);
  useEffect(() => {
    // The personal workspace's engine downloads once; start it early.
    if (personalActive()) (window.requestIdleCallback ?? setTimeout)(() => warmCore());
  }, [me.data?.workspaceId]);

  // After an outage in My workspace, ask the server again every 10 s (and when the
  // browser comes back online) until it answers, then reload the signed-in data.
  // Once it answers, signed in or not, stop asking.
  useEffect(() => {
    if (!serverOffline()) return;
    const stop = () => {
      clearInterval(id);
      window.removeEventListener("online", tryAgain);
    };
    const tryAgain = () =>
      void retryServer().then((back) => {
        if (serverOffline()) return;
        stop();
        if (back) void qc.invalidateQueries();
      });
    const id = setInterval(tryAgain, 10_000);
    window.addEventListener("online", tryAgain);
    return stop;
  }, [me.data, qc]);

  // /signin does not ask the server who is signed in, so there is no /api/me prefs there. The theme
  // a signed-out visitor chose is kept in this browser; read it so /signin shows it (#727).
  const local = useQuery({ queryKey: ["local-prefs"], queryFn: () => loadPrefs(), enabled: onSignIn && !me.data, staleTime: Infinity });
  const systemDark = useSystemDark();
  const prefs: Prefs = me.data?.prefs ?? (onSignIn ? (local.data as Prefs | undefined) : undefined) ?? {};
  const mode = prefs.theme ?? "dark";
  const isDark = mode === "dark" || (mode === "system" && systemDark);

  const save = useMutation({
    mutationKey: ["save-prefs"],
    mutationFn: (p: Partial<Prefs>) => patch<Prefs>("/api/me/preferences", p),
    onMutate: (p) => {
      const before = { prefs: qc.getQueryData<Me>(["me"])?.prefs, activeId: qc.getQueryData<{ activeId: string }>(["environments"])?.activeId };
      qc.setQueryData<Me>(["me"], (m) => (m ? { ...m, prefs: { ...m.prefs, ...p } } : m));
      if (p.activeEnvironmentId) {
        qc.setQueryData<{ items: Environment[]; activeId: string }>(["environments"], (d) => (d ? { ...d, activeId: p.activeEnvironmentId! } : d));
      }
      return before;
    },
    // Not saved: show what the server still has, so requests aren't sent with another environment than the one shown.
    // Only this save's own keys go back, and only where no later choice has replaced them.
    onError: (e: Error, p, before) => {
      const keys = Object.keys(p) as (keyof Prefs)[];
      qc.setQueryData<Me>(["me"], (m) =>
        m ? { ...m, prefs: { ...m.prefs, ...Object.fromEntries(keys.filter((k) => m.prefs[k] === p[k]).map((k) => [k, before?.prefs?.[k]])) } } : m,
      );
      if (p.activeEnvironmentId) {
        qc.setQueryData<{ items: Environment[]; activeId: string }>(["environments"], (d) => (d && d.activeId === p.activeEnvironmentId ? { ...d, activeId: before?.activeId ?? "" } : d));
        // Two refused in a row would go back to a choice that was never saved; the server knows which is active.
        if (qc.isMutating({ mutationKey: ["save-prefs"] }) <= 1) void qc.invalidateQueries({ queryKey: ["environments"] });
      }
      message.error(`Couldn't save. ${e.message.charAt(0).toUpperCase() + e.message.slice(1)}${/[.!?]$/.test(e.message) ? "" : "."}`);
    },
    onSuccess: (saved) => qc.setQueryData<Me>(["me"], (m) => (m ? { ...m, prefs: saved } : m)),
  });

  // Until the preferences are known, keep the theme public/theme-boot.js put on <html> (the last one
  // this browser showed): applying the default here would flash dark for a light user (#998).
  const known = me.data !== undefined || local.data !== undefined || me.isError || local.isError;
  useEffect(() => {
    if (!known) return;
    const theme = isDark ? "dark" : "light";
    document.documentElement.style.colorScheme = theme;
    document.documentElement.dataset.theme = theme; // src/ui colours
    try {
      localStorage.setItem("requara.theme", theme);
    } catch {
      // Storage blocked: the next load starts dark, as before.
    }
  }, [known, isDark]);
  useEffect(() => {
    document.body.style.background = ""; // ui.css paints it from --rq-frame
    document.documentElement.dataset.density = prefs.density === "compact" ? "compact" : "comfortable";
  }, [prefs.density]);

  return (
    <Ctx.Provider value={{ prefs, isDark, setPrefs: (p) => save.mutate(p) }}>
      <AntApp>{children}</AntApp>
    </Ctx.Provider>
  );
}
