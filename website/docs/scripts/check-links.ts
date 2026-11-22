// Checks every link in the built site (dist/): pages, files, and #anchors that point
// inside the site must exist. Links to other sites are listed with --external but not
// fetched. Exits 1 when anything is broken. Run `bun run build` first.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { DOCS_URL } from "../src/consts";

const dist = resolve(dirname(fileURLToPath(import.meta.url)), "../dist");
if (!existsSync(dist)) {
  console.error("check:links: no dist/ here; run `bun run build` first");
  process.exit(1);
}

function htmlFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "pagefind" ? [] : htmlFiles(path);
    return name.endsWith(".html") ? [path] : [];
  });
}

const decode = (text: string) =>
  text
    .replace(/&amp;/g, "&")
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&#x27;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">");

const idsOf = new Map<string, Set<string>>();
function ids(file: string): Set<string> {
  let found = idsOf.get(file);
  if (!found) {
    const html = readFileSync(file, "utf8");
    found = new Set([...html.matchAll(/\s(?:id|name)="([^"]*)"/g)].map((match) => decode(match[1]!)));
    idsOf.set(file, found);
  }
  return found;
}

/** The file a site path is served from, if there is one. */
function fileFor(path: string): string | undefined {
  const target = join(dist, decodeURIComponent(path));
  if (!target.startsWith(dist)) return undefined;
  if (existsSync(target) && statSync(target).isFile()) return target;
  const index = join(target, "index.html");
  return existsSync(index) ? index : undefined;
}

const broken: string[] = [];
const external = new Map<string, number>();
let checked = 0;

for (const file of htmlFiles(dist)) {
  // Code is text, not links.
  const html = readFileSync(file, "utf8").replace(/<pre\b[\s\S]*?<\/pre>/g, "");
  const page = `/${relative(dist, file).replace(/index\.html$/, "")}`;
  for (const match of html.matchAll(/<(?:a|link|img|script|video|source)\b[^>]*?\s(?:href|src|poster)="([^"]*)"/g)) {
    let link = decode(match[1]!);
    if (link.startsWith(DOCS_URL)) link = link.slice(DOCS_URL.length) || "/";
    if (/^(mailto:|tel:|data:|javascript:)/.test(link) || link === "") continue;
    if (/^([a-z][a-z0-9+.-]*:)?\/\//i.test(link) || /^[a-z][a-z0-9+.-]*:/i.test(link)) {
      external.set(link, (external.get(link) ?? 0) + 1);
      continue;
    }
    // Starlight's 404 page names itself as /404/; hosts serve it as 404.html.
    if (page === "/404.html" && link === "/404/") continue;
    checked += 1;
    const [pathAndQuery = "", fragment] = link.split("#");
    const path = pathAndQuery.split("?")[0]!;
    const target = path === "" ? file : fileFor(path.startsWith("/") ? path : join(dirname(page + "x"), path));
    if (!target) {
      broken.push(`${page}  →  ${link}  (no such page)`);
      continue;
    }
    if (fragment && target.endsWith(".html") && !ids(target).has(decodeURIComponent(fragment))) {
      broken.push(`${page}  →  ${link}  (no such anchor)`);
    }
  }
}

if (process.argv.includes("--external")) {
  for (const [link, count] of [...external].sort()) console.log(`${count}\t${link}`);
}
console.log(`check:links: ${checked} links inside the site, ${external.size} addresses outside it (not fetched)`);
if (broken.length > 0) {
  console.log(`check:links: ${broken.length} broken`);
  for (const line of broken) console.log(`  ${line}`);
  process.exit(1);
}
console.log("check:links: none broken");
