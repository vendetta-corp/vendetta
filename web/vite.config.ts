import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { execSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// The settings screen names the build: the client's version and the commit it came from.
function commit(): string {
  try {
    return execSync("git rev-parse --short HEAD", { stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
  } catch {
    return "unknown";
  }
}

// The dev server proxies the app endpoint, so the page talks to it on its own origin
// exactly as it does when the messaging plugin serves the built files.
const backend = process.env.VENDETTA_APP ?? "ws://127.0.0.1:8797";

// Every browser that runs the client reads WOFF2; the WOFF fallbacks would only be files never fetched.
const woff2Only = {
  name: "woff2-only",
  enforce: "pre" as const,
  transform(code: string, id: string) {
    if (id.includes("@fontsource") && /\.css($|\?)/.test(id)) return code.replace(/,\s*url\([^)]*\.woff\) format\(['"]woff['"]\)/g, "");
  },
};

// The kit's WebAssembly downloads beside the script and stylesheet instead of after the script runs;
// rust.ts's fetch takes the preloaded response.
const preloadKit = {
  name: "preload-kit",
  transformIndexHtml: {
    order: "post" as const,
    handler(_html: string, ctx: { bundle?: Record<string, { fileName: string }> }) {
      const wasm = Object.values(ctx.bundle ?? {}).find((file) => file.fileName.endsWith(".wasm"));
      if (!wasm) return;
      return [{ tag: "link", attrs: { rel: "preload", href: `./${wasm.fileName}`, as: "fetch", type: "application/wasm", crossorigin: "" }, injectTo: "head" as const }];
    },
  },
};

// `?policy=ORIGIN,…` serves the page with the app plugin's policy (policy.txt), naming those
// origins as the workers it may reach, as a coordinator's page is (e2e/fleet.spec.ts).
const policy = {
  name: "policy",
  configureServer(server: { middlewares: { use(fn: (req: { url?: string }, res: { setHeader(name: string, value: string): void }, next: () => void) => void): void } }) {
    server.middlewares.use((req, res, next) => {
      const workers = new URL(req.url ?? "/", "http://dev").searchParams.get("policy");
      if (workers !== null) {
        const sources = workers.split(",").filter(Boolean).map((origin) => ` ${origin}`).join("");
        res.setHeader("Content-Security-Policy", readFileSync(new URL("./policy.txt", import.meta.url), "utf8").trim().replaceAll(" {workers}", sources));
      }
      next();
    });
  },
};

// The service worker's lists of the build's files (public/sw.js): what the page loads by itself, with
// the fonts, the kit and public/, and the rest, which only voice loads.
const keptFiles = {
  name: "kept-files",
  writeBundle(options: { dir?: string }, bundle: Record<string, { type: string; fileName: string; isEntry?: boolean; imports?: string[] }>) {
    const dir = options.dir!;
    const app = new Set<string>();
    const take = (file: string) => {
      if (app.has(file)) return;
      app.add(file);
      bundle[file]?.imports?.forEach(take);
    };
    const later: string[] = [];
    const files = Object.values(bundle);
    files.filter((file) => file.isEntry).forEach((file) => take(file.fileName));
    for (const { fileName } of files) {
      if (!fileName.startsWith("assets/") || app.has(fileName)) continue;
      if (/\.(css|woff2)$|\/kit_bg-[^/]*\.wasm$/.test(fileName)) app.add(fileName);
      else later.push(fileName);
    }
    const assets = [...app].filter((file) => file.startsWith("assets/")).sort();
    const beside = readdirSync("public").filter((file) => file !== "sw.js").sort();
    const hash = createHash("sha256");
    for (const file of ["index.html", ...beside, ...assets]) hash.update(file).update(readFileSync(join(dir, file)));
    const lists = { BUILD: hash.digest("hex").slice(0, 16), APP: ["./", ...beside, ...assets], LATER: later.sort() };
    let worker = readFileSync(join(dir, "sw.js"), "utf8");
    for (const [name, value] of Object.entries(lists)) {
      const line = new RegExp(`^const ${name} = .*;$`, "m");
      if (!line.test(worker)) throw new Error(`public/sw.js has no ${name}`);
      worker = worker.replace(line, () => `const ${name} = ${JSON.stringify(value)};`);
    }
    writeFileSync(join(dir, "sw.js"), worker);
  },
};

export default defineConfig({
  plugins: [react(), woff2Only, preloadKit, policy, keptFiles],
  define: {
    __APP_VERSION__: JSON.stringify(process.env.npm_package_version ?? "0.1.0"),
    __APP_COMMIT__: JSON.stringify(commit()),
  },
  base: "./",
  // Each end-to-end shard's dev server optimizes its dependencies into its own folder.
  cacheDir: process.env.VITE_CACHE_DIR ?? "node_modules/.vite",
  server: {
    port: 5180,
    // Recording what each end-to-end test ran (e2e/impact.ts) counts a module once its own code runs; Fast Refresh's registration would run in every one.
    ...(process.env.E2E_IMPACT ? { hmr: false } : {}),
    // Media streams on the same port as the socket, as the plugin serves it.
    proxy: {
      "/v1": { target: backend, ws: true },
      "/media": { target: backend.replace(/^ws/, "http") },
    },
  },
  // Icons inline. Fonts are files the browser fetches only for the scripts and weights a page
  // shows, cached for good under their hashed names (assets/), and swapped in when they arrive;
  // the kit's WebAssembly is a file too, which the page's policy lets it fetch but not read from a data URL.
  build: {
    outDir: "dist",
    sourcemap: false,
    chunkSizeWarningLimit: 900,
    assetsInlineLimit: (file: string, content: Buffer) =>
      // A worklet loads only from a file: the page's policy takes no script from a data URL.
      !file.endsWith(".wasm") && !file.endsWith(".woff2") && !file.endsWith(".worklet.js") && content.length < 100_000,
  },
  // The module cache keeps a test's old glob, which would skip new server fixtures.
  // `*.test.ts` runs in Node; `*.test.tsx` renders the app in happy-dom against a mock endpoint of its own (src/test/dom.ts).
  // At most 4 workers: vitest's default (one per core, read past the tests slice's CPU cap) ran
  // ~30 node processes and loaded the whole host.
  test: {
    fsModuleCache: false,
    maxWorkers: 4,
    projects: [
      { extends: true, test: { name: "unit", include: ["src/**/*.test.ts"] } },
      { extends: true, test: { name: "dom", include: ["src/**/*.test.tsx"], environment: "happy-dom", setupFiles: ["src/test/dom.ts"], testTimeout: 60_000 } },
    ],
  },
});
