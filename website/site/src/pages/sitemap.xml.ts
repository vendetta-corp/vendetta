//! The sitemap: every public page.
import type { APIRoute } from "astro";
import { SITE_URL } from "../lib/site";
import { usecases } from "../data/usecases";
import { plugins } from "../lib/plugins";
import { workflows } from "../lib/workflows";

const paths = [
  "/",
  ...usecases.map((usecase) => `/${usecase.id}`),
  "/use-cases",
  "/install",
  "/security",
  "/press",
  "/plugins",
  ...plugins.map((plugin) => `/plugins/${plugin.slug}`),
  "/workflows",
  ...workflows.map((workflow) => `/workflows/${workflow.slug}`),
  "/changelog",
  "/privacy",
  "/licence",
];

export const GET: APIRoute = () => {
  const urls = paths.map((path) => `  <url><loc>${new URL(path, SITE_URL).href}</loc></url>`).join("\n");
  return new Response(
    `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls}\n</urlset>\n`,
    { headers: { "content-type": "application/xml; charset=utf-8" } },
  );
};
