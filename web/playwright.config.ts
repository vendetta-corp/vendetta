import { defineConfig } from "@playwright/test";

// End-to-end tests drive the dev server against the mock endpoint on their own ports,
// 8798 and 5181 unless E2E_MOCK_PORT and E2E_WEB_PORT name others.
const mock = Number(process.env.E2E_MOCK_PORT) || 8798;
const web = Number(process.env.E2E_WEB_PORT) || 5181;

export default defineConfig({
  testDir: "e2e",
  timeout: 30_000,
  fullyParallel: false,
  workers: 1,
  reporter: [["list"]],
  use: {
    baseURL: `http://localhost:${web}/`,
    viewport: { width: 1600, height: 1000 },
    colorScheme: "dark",
    launchOptions: {
      executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable",
      args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
    },
    permissions: ["microphone", "clipboard-read", "clipboard-write"],
  },
  webServer: [
    { command: `bun mock/server.ts --port ${mock}`, port: mock, reuseExistingServer: false, env: { MOCK_QUIET: "1" } },
    { command: `bunx vite --port ${web} --strictPort`, port: web, reuseExistingServer: false, env: { MUXSCOPE_APP: `ws://127.0.0.1:${mock}` } },
  ],
});
