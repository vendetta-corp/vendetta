import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The dev server proxies the app endpoint, so the page talks to it on its own origin
// exactly as it does when the messaging plugin serves the built files.
const backend = process.env.MUXSCOPE_APP ?? "ws://127.0.0.1:8797";

// Every browser that runs the client reads WOFF2; the WOFF fallbacks would only double the inlined fonts.
const woff2Only = {
  name: "woff2-only",
  enforce: "pre" as const,
  transform(code: string, id: string) {
    if (id.includes("@fontsource") && /\.css($|\?)/.test(id)) return code.replace(/,\s*url\([^)]*\.woff\) format\(['"]woff['"]\)/g, "");
  },
};

export default defineConfig({
  plugins: [react(), woff2Only],
  base: "./",
  server: {
    port: 5180,
    proxy: { "/v1": { target: backend, ws: true } },
  },
  // Fonts and icons inline, so the plugin serves only the page, one script, and one stylesheet.
  build: { outDir: "dist", sourcemap: false, chunkSizeWarningLimit: 900, assetsInlineLimit: 100_000 },
  test: { include: ["src/**/*.test.ts"] },
});
