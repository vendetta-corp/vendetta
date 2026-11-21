import { defineConfig } from "@playwright/test";
import { readFileSync } from "node:fs";

// End-to-end tests drive the dev server against the mock endpoint on their own ports,
// 8798 and 5181 unless E2E_MOCK_PORT and E2E_WEB_PORT name others. `bun run e2e` runs
// scripts/e2e.ts, which runs E2E_SHARDS of these at once, each on its own ports.
const mock = Number(process.env.E2E_MOCK_PORT) || 8798;
const web = Number(process.env.E2E_WEB_PORT) || 5181;

// WebKit runs in Playwright's own image (scripts/webkit-server.sh), whose Ubuntu has the
// libraries it needs, as a browser server on the host network at E2E_WEBKIT_PORT (8796); the
// tests and servers stay here. E2E_WEBKIT=local runs the WebKit `bunx playwright install webkit` put here.
const webkitPort = Number(process.env.E2E_WEBKIT_PORT) || 8796;
const webkitContainer = process.env.E2E_WEBKIT !== "local";
const projects = process.argv.flatMap((arg, i, all) =>
  arg === "--project" ? [all[i + 1]] : arg.startsWith("--project=") ? [arg.slice("--project=".length)] : []);
const webkitRuns = webkitContainer && (projects.length === 0 || projects.includes("webkit"));
const version = JSON.parse(readFileSync(new URL("node_modules/playwright-core/package.json", import.meta.url), "utf8")).version;

export default defineConfig({
  testDir: "e2e",
  // scripts/e2e.ts gives each shard its own.
  outputDir: process.env.E2E_OUTPUT_DIR ?? "test-results",
  timeout: 30_000,
  fullyParallel: false,
  workers: 1,
  reporter: [["list"]],
  use: {
    baseURL: `http://localhost:${web}/`,
    viewport: { width: 1600, height: 1000 },
    colorScheme: "dark",
    permissions: ["microphone", "clipboard-read", "clipboard-write"],
    // The suite covers everything, so its pages start in Advanced; e2e/simple.spec.ts starts fresh, in Simple.
    storageState: { cookies: [], origins: [{ origin: `http://localhost:${web}`, localStorage: [{ name: "vendetta.simple", value: "false" }] }] },
  },
  projects: [
    {
      name: "chrome",
      use: {
        browserName: "chromium",
        launchOptions: {
          executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable",
          args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
        },
      },
    },
    // iOS Safari and Brave draw with WebKit, whose font metrics differ: layout checks run there too.
    {
      name: "webkit",
      testMatch: /(centring|qa-ui|simple|advanced-new-project)\.spec\.ts/,
      use: {
        browserName: "webkit",
        permissions: [],
        ...(webkitContainer ? { connectOptions: { wsEndpoint: `ws://127.0.0.1:${webkitPort}/` } } : {}),
      },
    },
  ],
  webServer: [
    { command: `bun mock/server.ts --port ${mock}`, port: mock, reuseExistingServer: false, env: { MOCK_QUIET: "1" } },
    // vite as the server process itself, so stopping the server stops vite.
    { command: `node node_modules/.bin/vite --port ${web} --strictPort`, port: web, reuseExistingServer: false, env: { VENDETTA_APP: `ws://127.0.0.1:${mock}` } },
    // Stopped by SIGTERM, on which it removes its container; a first pull takes minutes.
    ...(webkitRuns
      ? [{ command: `sh scripts/webkit-server.sh ${webkitPort} ${version}`, url: `http://127.0.0.1:${webkitPort}/`, reuseExistingServer: false, timeout: 600_000, gracefulShutdown: { signal: "SIGTERM" as const, timeout: 10_000 } }]
      : []),
  ],
});
