import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// Unit tests (npm test). Browser end-to-end tests live in e2e/ and are not run here.
export default defineConfig({
  plugins: [react()],
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    exclude: ["e2e/**", "node_modules/**", "dist/**"],
    setupFiles: ["src/test/setup.ts"],
    // CSS is normally emptied in tests; the kit's stylesheet is read as text by src/ui/menu.test.tsx.
    css: { include: /src\/ui\/ui\.css/ },
    restoreMocks: true,
    unstubGlobals: true,
  },
});
