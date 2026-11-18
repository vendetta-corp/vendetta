import { defineConfig } from "astro/config";
import fs from "node:fs";
import path from "node:path";

const report = path.resolve(".media-report.json");

/** Prints the slugs pages asked for that have no manifest or no file yet. */
function mediaReport() {
  return {
    name: "media-report",
    hooks: {
      "astro:build:start": () => fs.rmSync(report, { force: true }),
      "astro:build:done": ({ logger }) => {
        if (!fs.existsSync(report)) return logger.info("media: nothing missing");
        const { missing } = JSON.parse(fs.readFileSync(report, "utf8"));
        const slugs = Object.keys(missing).sort();
        if (!slugs.length) return logger.info("media: nothing missing");
        logger.warn(`missing media (${slugs.length}):`);
        for (const slug of slugs) {
          const { reason, pages } = missing[slug];
          logger.warn(`  ${slug} (${reason}) on ${pages.sort().join(", ")}`);
        }
      },
    },
  };
}

export default defineConfig({
  site: "https://vendetta.sh",
  trailingSlash: "ignore",
  // page.html, so Pages serves /install itself, matching the canonical URLs, instead of redirecting to /install/.
  build: { format: "file" },
  devToolbar: { enabled: false },
  integrations: [mediaReport()],
  vite: { server: { fs: { allow: [".."] } } },
});
