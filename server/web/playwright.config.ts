import { defineConfig, devices } from "@playwright/test";

// End-to-end tests (see e2e/README.md).
//
//   npm run e2e          set A: the signed-out app from the built UI, on Chromium and Firefox.
//                        The APIs the requests go to are stubbed; no server, Docker or internet.
//   npm run e2e:stack    set B: signed in, against a running server (REQUARA_E2E_URL).
//   npm run screenshots  retakes docs/screenshots/web-dark.png and web-light.png.
//
// Only e2e/ is searched, so the unit tests under src/ are never picked up.

// The port the built UI is served on: 4319 unless REQUARA_E2E_PORT says otherwise (the e2e server
// script has its own REQUARA_E2E_SERVER_PORT). CI sets it to
// a free port per job run (ci.yml), because its two runners share one Mac and so one localhost.
const port = Number(process.env.REQUARA_E2E_PORT || 4319);
if (!Number.isInteger(port) || port < 1 || port > 65535) {
  throw new Error(`REQUARA_E2E_PORT must be a port number, got "${process.env.REQUARA_E2E_PORT}"`);
}
const local = `http://localhost:${port}`;
// Set B talks to a running server and doesn't need the built UI served.
const stackOnly = process.argv.filter((a) => a.startsWith("--project=")).every((a) => a.startsWith("--project=stack")) &&
  process.argv.some((a) => a.startsWith("--project=stack"));

export default defineConfig({
  testDir: "e2e",
  testMatch: "**/*.spec.ts",
  outputDir: "test-results",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  // Two CI runners share one Mac, so another job may be running, and each test loads the wasm engine.
  workers: process.env.CI ? 2 : undefined,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : [["list"]],
  use: {
    baseURL: local,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [
    { name: "chromium", testIgnore: ["stack/**", "screenshots.spec.ts"], use: { ...devices["Desktop Chrome"] } },
    { name: "firefox", testIgnore: ["stack/**", "screenshots.spec.ts"], use: { ...devices["Desktop Firefox"] } },
    {
      name: "stack",
      testMatch: "stack/**/*.spec.ts",
      // One at a time (--workers=1 in the script): the server remembers each person's current
      // workspace, so two tests signed in as the same person would change it under each other.
      fullyParallel: false,
      use: { ...devices["Desktop Chrome"], baseURL: process.env.REQUARA_E2E_URL },
    },
    {
      // The same signed-in tests in Firefox. npm run e2e:stack runs both projects, one test at a time.
      name: "stack-firefox",
      testMatch: "stack/**/*.spec.ts",
      fullyParallel: false,
      use: { ...devices["Desktop Firefox"], baseURL: process.env.REQUARA_E2E_URL },
    },
    {
      name: "screenshots",
      testMatch: "screenshots.spec.ts",
      use: {
        ...devices["Desktop Chrome"],
        viewport: { width: 1440, height: 900 },
        deviceScaleFactor: 1,
        // Drawn the same way on every run and machine: no GPU, no partial redraws.
        launchOptions: { args: ["--disable-gpu", "--disable-partial-raster", "--disable-skia-runtime-opts", "--disable-lcd-text", "--font-render-hinting=none"] },
      },
    },
  ],
  webServer: stackOnly
    ? undefined
    : {
        // The built UI (npm run build, with the engine from npm run core). --strictPort: if the
        // port is taken, fail; never move to another port or test someone else's server.
        // Its output goes to e2e-logs/vite-preview.log (uploaded with the report on failure),
        // so a server that dies or resets connections leaves its own trace in CI.
        command: `mkdir -p e2e-logs && npx vite preview --port ${port} --strictPort > e2e-logs/vite-preview.log 2>&1`,
        url: local,
        reuseExistingServer: !process.env.CI,
        timeout: 60_000,
      },
});
