import { useQuery } from "@tanstack/react-query";
import { ApiError, get, isSignedIn, type AskInfo } from "../api";
import { PERSONAL_ID } from "../personal/backend";
import { useMe } from "../shell/session";

/** Whether Ask Requara can be used here: signed in, in a team workspace, and turned on by an admin. */
export function useAsk() {
  const me = useMe();
  const ws = me.data?.workspaceId ?? "";
  const team = !!ws && ws !== PERSONAL_ID && isSignedIn();
  const info = useQuery({
    queryKey: ["ask", ws],
    queryFn: () =>
      get<AskInfo>("/api/ask").catch((e) => {
        // A server from before the chat has no such page: that is off, too.
        if (e instanceof ApiError && e.status < 500) return { enabled: false } as AskInfo;
        throw e;
      }),
    enabled: team,
    staleTime: 60_000,
  });
  const models = info.data?.models ?? [];
  return { on: team && !!info.data?.enabled && models.length > 0, ws: team ? ws : "", known: info.isSuccess, models, defaultModel: info.data?.defaultModel ?? "" };
}
