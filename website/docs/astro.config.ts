import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import { unified } from "@astrojs/markdown-remark";
import { createReadStream, existsSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { extname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { DOCS_URL, MEDIA_DIR } from "./src/consts";
import { sidebar } from "./src/sidebar";
import { MISSING_MEDIA, remarkVendetta } from "./src/plugins/remark-vendetta";

const shared = fileURLToPath(new URL("../shared", import.meta.url));
// The app's tokens, which shared/look.css builds on.
const tokens = fileURLToPath(new URL("../../web/src/styles", import.meta.url));

// MEDIA_BASE as a folder: the dev server answers /media/ from it, and a build links
// dist/media to it so `bun run preview` shows the same files. Never deploy that build.
const localMedia = MEDIA_DIR === undefined ? undefined : resolve(MEDIA_DIR, "media");
const MEDIA_TYPES: Record<string, string> = {
  ".mp4": "video/mp4",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".webp": "image/webp",
  ".vtt": "text/vtt",
};

export default defineConfig({
  site: DOCS_URL,
  trailingSlash: "always",
  server: { port: 4431 },
  markdown: {
    processor: unified({ remarkPlugins: [remarkVendetta] }),
    // Tokens are coloured by CSS variables, set from the product's --tok-* in content.css.
    shikiConfig: { theme: "css-variables", wrap: false },
  },
  // The oldest browsers that know light-dark(): Safari 17 still needs its prefix for the blur under the bar.
  vite: { build: { cssTarget: ["chrome123", "firefox120", "safari17.5"] }, server: { fs: { allow: [".", shared, tokens] } } },
  integrations: [
    starlight({
      title: "Vendetta docs",
      description: "Documentation for Vendetta, remote control for coding agents running on your own computer.",
      favicon: "/favicon.svg",
      credits: false,
      expressiveCode: false,
      pagefind: true,
      lastUpdated: true,
      pagination: true,
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 3 },
      customCss: ["./src/styles/theme.css", "./src/styles/content.css"],
      sidebar: sidebar(),
      components: {
        Header: "./src/components/Header.astro",
        PageTitle: "./src/components/PageTitle.astro",
        Footer: "./src/components/Footer.astro",
        MobileMenuFooter: "./src/components/MobileMenuFooter.astro",
        ThemeSelect: "./src/components/Nothing.astro",
        LanguageSelect: "./src/components/Nothing.astro",
      },
    }),
    {
      name: "vendetta-local-media",
      hooks: {
        // Astro keeps rendered Markdown, media addresses included: drop it when MEDIA_BASE changes.
        "astro:config:setup": () => {
          const stamp = fileURLToPath(new URL("node_modules/.vendetta-media-base", import.meta.url));
          const now = process.env.MEDIA_BASE ?? "";
          if (existsSync(stamp) && readFileSync(stamp, "utf8") === now) return;
          for (const cache of [".astro", "node_modules/.astro"]) {
            rmSync(fileURLToPath(new URL(cache, import.meta.url)), { recursive: true, force: true });
          }
          if (existsSync(fileURLToPath(new URL("node_modules", import.meta.url)))) writeFileSync(stamp, now);
        },
        "astro:server:setup": ({ server }) => {
          if (!localMedia) return;
          server.middlewares.use("/media", (req, res, next) => {
            const file = join(localMedia, decodeURIComponent((req.url ?? "/").split("?")[0]!));
            if (!file.startsWith(localMedia + sep) || !existsSync(file) || !statSync(file).isFile()) return next();
            const size = statSync(file).size;
            // Video players ask for byte ranges.
            const range = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? "");
            const start = range?.[1] ? Number(range[1]) : 0;
            const end = range?.[2] ? Math.min(Number(range[2]), size - 1) : size - 1;
            res.writeHead(range ? 206 : 200, {
              "Content-Type": MEDIA_TYPES[extname(file)] ?? "application/octet-stream",
              "Content-Length": end - start + 1,
              "Accept-Ranges": "bytes",
              ...(range ? { "Content-Range": `bytes ${start}-${end}/${size}` } : {}),
            });
            createReadStream(file, { start, end }).pipe(res);
          });
        },
        "astro:build:done": ({ dir, logger }) => {
          if (!localMedia) return;
          const link = fileURLToPath(new URL("media", dir));
          rmSync(link, { recursive: true, force: true });
          symlinkSync(localMedia, link);
          logger.warn(`media comes from ${localMedia} through a link in dist/; this build is for preview only`);
        },
      },
    },
    {
      name: "vendetta-missing-media",
      hooks: {
        "astro:build:done": ({ dir, pages, logger }) => {
          const missing = new Set<string>();
          for (const page of pages) {
            const file = new URL(`${page.pathname}${page.pathname.endsWith(".html") ? "" : "index.html"}`, dir);
            let html = "";
            try {
              html = readFileSync(file, "utf8");
            } catch {
              continue;
            }
            for (const match of html.matchAll(new RegExp(`<!-- ${MISSING_MEDIA}([a-z0-9-]+) -->`, "g"))) {
              missing.add(match[1]!);
            }
          }
          if (missing.size > 0) {
            logger.warn(`missing media (pages render without them): ${[...missing].sort().join(", ")}`);
          }
        },
      },
    },
  ],
});
