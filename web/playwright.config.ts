import { defineConfig } from "@playwright/test";

// End-to-end tests drive the dev server against the mock endpoint on their own ports.
export default defineConfig({
  testDir: "e2e",
  timeout: 30_000,
  fullyParallel: false,
  workers: 1,
  reporter: [["list"]],
  use: {
    baseURL: "http://localhost:5181/",
    viewport: { width: 1600, height: 1000 },
    colorScheme: "dark",
    launchOptions: {
      executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable",
      args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
    },
    permissions: ["microphone", "clipboard-read", "clipboard-write"],
  },
  webServer: [
    { command: "bun mock/server.ts --port 8798", port: 8798, reuseExistingServer: false, env: { MOCK_QUIET: "1" } },
    { command: "bunx vite --port 5181 --strictPort", port: 5181, reuseExistingServer: false, env: { MUXSCOPE_APP: "ws://127.0.0.1:8798" } },
  ],
});
