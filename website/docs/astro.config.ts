import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import { unified } from "@astrojs/markdown-remark";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { DOCS_URL, REPO_BRANCH, SITE_REPO } from "./src/consts";
import { sidebar } from "./src/sidebar";
import { MISSING_MEDIA, remarkVendetta } from "./src/plugins/remark-vendetta";

const shared = fileURLToPath(new URL("../shared", import.meta.url));

export default defineConfig({
  site: DOCS_URL,
  trailingSlash: "always",
  server: { port: 4431 },
  markdown: {
    processor: unified({ remarkPlugins: [remarkVendetta] }),
    // Tokens are coloured by CSS variables, set from the product's --tok-* in code.css.
    shikiConfig: { theme: "css-variables", wrap: false },
  },
  vite: { server: { fs: { allow: [".", shared] } } },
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
      editLink: { baseUrl: `${SITE_REPO}/edit/${REPO_BRANCH}/docs/` },
      customCss: ["./src/styles/fonts.css", "./src/styles/theme.css", "./src/styles/content.css"],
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
