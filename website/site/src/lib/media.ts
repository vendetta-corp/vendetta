//! Reads media manifests at build and records every slug a page asked for that isn't there.
import fs from "node:fs";
import path from "node:path";

export interface Manifest {
  slug: string;
  kind: "clip" | "film" | "still";
  surface?: string;
  src: string;
  srcLight?: string;
  poster?: string;
  captions?: string;
  width: number;
  height: number;
  seconds?: number;
  alt: string;
  frame: "phone" | "browser" | "terminal" | "none";
  /** The take made at phone size, shown under 760 px: a slug, several to stack, or its own slug when it already reads at that size. */
  phone?: string | string[];
}

const root = process.cwd();
const manifestDir = process.env.MEDIA_MANIFEST_DIR ?? path.resolve(root, "../media/manifest");
const filesDir = process.env.MEDIA_FILES_DIR ?? path.resolve(root, "public/media");
const sizedDir = path.resolve(root, "public/m");
const reportFile = path.resolve(root, ".media-report.json");

/** The WebP copies scripts/media-sizes.mjs made of a poster or still, as a srcset. */
export function srcset(url: string | undefined): string | undefined {
  if (!url || !fs.existsSync(sizedDir)) return undefined;
  const base = path.basename(url).replace(/\.\w+$/, "");
  const sized = fs
    .readdirSync(sizedDir)
    .map((file) => file.match(/^(.+)-(\d+)\.webp$/))
    .filter((match) => match?.[1] === base)
    .map((match) => Number(match![2]))
    .sort((a, b) => a - b);
  return sized.length ? sized.map((w) => `/m/${base}-${w}.webp ${w}w`).join(", ") : undefined;
}

function fileExists(url: string | undefined): boolean {
  if (!url) return true;
  return fs.existsSync(path.join(filesDir, url.replace(/^\/media\//, "")));
}

function load(slug: string): { manifest?: Manifest; reason?: string } {
  const file = path.join(manifestDir, `${slug}.json`);
  if (!fs.existsSync(file)) return { reason: "no manifest" };
  let manifest: Manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return { reason: "manifest is not JSON" };
  }
  if (!manifest.src || !manifest.width || !manifest.height) return { reason: "manifest incomplete" };
  for (const url of [manifest.src, manifest.srcLight, manifest.poster]) {
    if (!fileExists(url)) return { reason: `no file ${url}` };
  }
  return { manifest };
}

function record(slug: string, reason: string, page: string) {
  const report = fs.existsSync(reportFile)
    ? JSON.parse(fs.readFileSync(reportFile, "utf8"))
    : { missing: {} };
  const entry = (report.missing[slug] ??= { reason, pages: [] });
  entry.reason = reason;
  if (!entry.pages.includes(page)) entry.pages.push(page);
  fs.writeFileSync(reportFile, JSON.stringify(report, null, 2));
}

const pageName = (pathname: string) => pathname.replace(/(.)\/$/, "$1");

/** The manifest for a slug, or undefined, in which case the slug is reported for this page. */
export function getMedia(slug: string, pathname: string): Manifest | undefined {
  // The native capture first; a still gives way to a recording of the web client at phone width.
  let { manifest, reason } = load(slug);
  const web = load(`${slug}-web`).manifest;
  if (web && (!manifest || (manifest.kind === "still" && web.kind !== "still"))) manifest = web;
  if (!manifest) record(slug, reason!, pageName(pathname));
  return manifest;
}

/** Whether a slug can be shown. Reports it when it can't, so layouts may ask without rendering. */
export function hasMedia(slug: string, pathname: string): boolean {
  return getMedia(slug, pathname) !== undefined;
}

/** Whether a slug has its manifest and files, without reporting it: for a capture a page prefers but can do without. */
export function mediaReady(slug: string): boolean {
  return load(slug).manifest !== undefined;
}

/** The takes a capture shows under 760 px, from its manifest's `phone`. Empty when it names none or only itself. */
export function phoneTakes(m: Manifest, pathname: string): Manifest[] {
  const slugs = m.phone === undefined ? [] : [m.phone].flat();
  return slugs.filter((slug) => slug !== m.slug).map((slug) => getMedia(slug, pathname)).filter((take) => take !== undefined);
}

/** Whether a capture was made for a wide screen and has more to show when enlarged on a phone. */
export function isDesktopTake(m: Manifest): boolean {
  return m.frame !== "phone" && m.phone !== m.slug;
}
