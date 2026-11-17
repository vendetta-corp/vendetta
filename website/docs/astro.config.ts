import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import { unified } from "@astrojs/markdown-remark";
import { fileURLToPath } from "node:url";
import { DOCS_URL, REPO_BRANCH, SITE_REPO } from "./src/consts";
import { sidebar } from "./src/sidebar";
import { missingMedia, remarkVendetta } from "./src/plugins/remark-vendetta";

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
        "astro:build:done": ({ logger }) => {
          if (missingMedia.size === 0) return;
          logger.warn(`missing media (pages render without them): ${[...missingMedia].sort().join(", ")}`);
        },
      },
    },
  ],
});
