// Settings of the Vite dev server (vite.config.ts), read from the environment so a second copy
// of the UI (from a git worktree, say) can run next to the first without editing files.
//
//   REQUARA_WEB_PORT  the port the dev UI listens on (default 5173)
//   REQUARA_API_URL   the Go server the UI's /api, /auth, /mock and /scim calls go to
//                     (default http://localhost:8080)
//
// The app itself never imports this; it is here so the unit tests cover it.

export const DEFAULT_WEB_PORT = 5173;
export const DEFAULT_API_URL = "http://localhost:8080";

export type DevServerSettings = { port: number; backend: string };

export function devServerSettings(env: Record<string, string | undefined>): DevServerSettings {
  const rawPort = env.REQUARA_WEB_PORT?.trim();
  const port = rawPort ? Number(rawPort) : DEFAULT_WEB_PORT;
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error(`REQUARA_WEB_PORT must be a port number, got "${env.REQUARA_WEB_PORT}"`);
  }

  const rawBackend = env.REQUARA_API_URL?.trim();
  let backend = DEFAULT_API_URL;
  if (rawBackend) {
    let url: URL | undefined;
    try {
      url = new URL(rawBackend);
    } catch {
      // reported below
    }
    if (!url || (url.protocol !== "http:" && url.protocol !== "https:")) {
      throw new Error(`REQUARA_API_URL must be an http(s) address such as http://localhost:8090, got "${env.REQUARA_API_URL}"`);
    }
    backend = url.origin;
  }
  return { port, backend };
}
