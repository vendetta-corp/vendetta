import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The dev server proxies the app endpoint, so the page talks to it on its own origin
// exactly as it does when the messaging plugin serves the built files.
const backend = process.env.MUXSCOPE_APP ?? "ws://127.0.0.1:8797";

export default defineConfig({
  plugins: [react()],
  base: "./",
  server: {
    port: 5180,
    proxy: { "/v1": { target: backend, ws: true } },
  },
  build: { outDir: "dist", sourcemap: false, chunkSizeWarningLimit: 900 },
  test: { include: ["src/**/*.test.ts"] },
});
