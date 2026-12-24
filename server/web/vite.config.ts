import { defineConfig, loadEnv } from "vite";
import react from "@vitejs/plugin-react";
import { devServerSettings } from "./src/devServer.ts";

// The dev UI runs on :5173 and the server on :8080. Proxying keeps the session cookie on
// the app's own origin and makes /auth/callback (Keycloak's redirect) reach it.
// A second copy (a git worktree, say) picks its own with REQUARA_WEB_PORT and REQUARA_API_URL
// (src/devServer.ts; CONTRIBUTING.md's "A second copy on other ports" has the whole recipe).
export default defineConfig(({ mode }) => {
  const { port, backend } = devServerSettings(loadEnv(mode, ".", "REQUARA_"));
  return {
    plugins: [react()],
    server: {
      port,
      // If the port is taken, fail; never move to another one, which Keycloak wouldn't allow.
      strictPort: true,
      // Anchored patterns: a plain "/api" prefix would also swallow the app's own /apis page.
      proxy: {
        "^/api(/|$)": { target: backend },
        "^/auth(/|$)": { target: backend },
        "^/mock(/|$)": { target: backend },
        "^/scim(/|$)": { target: backend },
      },
    },
  };
});
