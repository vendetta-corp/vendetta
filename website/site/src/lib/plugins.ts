//! The plugins that ship with Vendetta, read at build from each folder's PLUGIN.md and
//! integrations/plugins.txt. A missing file, key, docs page, or screenshot fails the build.
//! A plugin whose Cargo.toml says `publish = false` is for tests and has no page.
import fs from "node:fs";
import path from "node:path";
import { getMedia, type Manifest } from "./media";
import { docs } from "./site";

const repo = path.resolve(process.cwd(), "../..");

export const CATEGORIES = [
  "Phone and chat",
  "Terminals",
  "Desktop",
  "Voice",
  "Pages",
  "Integrations",
  "Agents",
  "People, sandboxes and hosts",
] as const;

/** How an install gets the plugin, from its group's default in plugins.txt. */
export type Default = "always" | "on" | "detect" | "off";

export interface Group {
  name: string;
  mode: Default;
  label: string;
  needs: string[];
  packages: string[];
}

export interface Plugin {
  /** The page's name: the folder's, or `tui` for the chooser. */
  slug: string;
  folder: string;
  title: string;
  summary: string;
  category: (typeof CATEGORIES)[number];
  platforms: string[];
  requires?: string;
  media: string[];
  docs: string;
  /** Markdown, inline only. */
  turnOn?: string;
  body: string;
  group?: Group;
  /** The other plugins its group installs with it. */
  siblings: string[];
  /** Commands for a plugin no group installs. */
  install?: string;
}

function groups(): Group[] {
  const found: Group[] = [];
  for (const line of fs.readFileSync(path.join(repo, "integrations/plugins.txt"), "utf8").split("\n")) {
    const words = line.trim().split(/\s+/);
    if (!words[0] || words[0].startsWith("#")) continue;
    if (words[0] === "group") {
      found.push({ name: words[1], mode: words[2] as Default, label: words.slice(3).join(" "), needs: [], packages: [] });
    } else if (words[0] === "needs") {
      found.at(-1)!.needs.push(words[1]);
    } else if (words[0] === "bin") {
      const named = words[2] && words[2] !== "-" && !words[2].includes("=") ? words[2] : words[1];
      found.at(-1)!.packages.push(named);
    }
  }
  return found;
}

/** `key: value` frontmatter, then the body. */
function parse(file: string): { meta: Record<string, string>; body: string } {
  const text = fs.readFileSync(file, "utf8");
  const match = text.match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  if (!match) throw new Error(`${file}: no frontmatter`);
  const meta: Record<string, string> = {};
  for (const line of match[1].split("\n")) {
    const at = line.indexOf(": ");
    if (at < 1) throw new Error(`${file}: not \`key: value\`: ${line}`);
    meta[line.slice(0, at)] = line.slice(at + 2).trim();
  }
  return { meta, body: match[2].trim() };
}

/** The docs pages the docs site has: synced from docs/, and its own. */
export function docsPages(): Set<string> {
  const sync = fs.readFileSync(path.join(repo, "website/docs/scripts/sync.ts"), "utf8");
  const pages = new Set([...sync.matchAll(/"[a-z-]+\.md": "([a-z/-]+)"/g)].map((m) => m[1]));
  const content = path.join(repo, "website/docs/src/content/docs");
  for (const file of fs.readdirSync(content, { recursive: true }) as string[]) {
    if (/\.mdx?$/.test(file)) pages.add(file.replace(/\.mdx?$/, ""));
  }
  return pages;
}

function packageOf(folder: string): string | undefined {
  const cargo = path.join(repo, folder, "Cargo.toml");
  if (!fs.existsSync(cargo)) return undefined;
  return fs.readFileSync(cargo, "utf8").match(/^name = "([^"]+)"/m)?.[1];
}

/** A plugin that is never published: a test's, such as provision-fake. */
function testOnly(folder: string): boolean {
  const cargo = path.join(repo, folder, "Cargo.toml");
  return fs.existsSync(cargo) && /^publish = false$/m.test(fs.readFileSync(cargo, "utf8"));
}

function load(): Plugin[] {
  const all = groups();
  const pages = docsPages();
  const folders = [
    ...fs.readdirSync(path.join(repo, "plugins"), { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => `plugins/${entry.name}`)
      .filter((folder) => !testOnly(folder)),
    "apps/tui",
  ];
  const errors: string[] = [];
  const plugins = folders.map((folder): Plugin | undefined => {
    const file = path.join(repo, folder, "PLUGIN.md");
    if (!fs.existsSync(file)) {
      errors.push(`${folder}: no PLUGIN.md`);
      return undefined;
    }
    const { meta, body } = parse(file);
    for (const key of ["title", "summary", "category", "platforms", "docs"]) {
      if (!meta[key]) errors.push(`${folder}/PLUGIN.md: no ${key}`);
    }
    if (!CATEGORIES.includes(meta.category as Plugin["category"])) errors.push(`${folder}/PLUGIN.md: no category ${meta.category}`);
    if (meta.docs && !pages.has(meta.docs.split("#")[0])) errors.push(`${folder}/PLUGIN.md: no docs page ${meta.docs}`);
    if (!body) errors.push(`${folder}/PLUGIN.md: no description`);
    const pkg = packageOf(folder);
    const group = pkg ? all.find((g) => g.packages.includes(pkg)) : undefined;
    if (!group && !meta.install) errors.push(`${folder}: in no group of integrations/plugins.txt, and its PLUGIN.md has no install`);
    return {
      slug: folder === "apps/tui" ? "tui" : path.basename(folder),
      folder,
      title: meta.title,
      summary: meta.summary,
      category: meta.category as Plugin["category"],
      platforms: (meta.platforms ?? "").split(",").map((p) => p.trim()).filter(Boolean),
      requires: meta.requires,
      media: (meta.media ?? "").split(",").map((m) => m.trim()).filter(Boolean),
      docs: meta.docs,
      turnOn: meta["turn-on"],
      body,
      group,
      siblings: [],
      install: meta.install,
    };
  }).filter((p): p is Plugin => p !== undefined);
  for (const plugin of plugins) {
    plugin.siblings = plugins.filter((p) => p !== plugin && p.group && p.group === plugin.group).map((p) => p.title);
  }
  if (errors.length) throw new Error(`plugins:\n  ${errors.join("\n  ")}`);
  return plugins;
}

export const plugins = load();

/** The plugin's screenshots; a slug without a manifest fails the build. */
export function shots(plugin: Plugin, page: string): Manifest[] {
  return plugin.media.map((slug) => {
    const m = getMedia(slug, page);
    if (!m) throw new Error(`plugins/${plugin.slug}: no media ${slug}`);
    return m;
  });
}

export const docsUrl = (slug: string) => {
  const [page, anchor] = slug.split("#");
  return docs(page) + (anchor ? `#${anchor}` : "");
};

const escape = (text: string) => text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

/** Inline Markdown: code and links, the rest escaped. */
export function inline(md: string): string {
  const code = (text: string) => text.split(/`([^`]+)`/).map((part, i) => (i % 2 ? `<code>${escape(part)}</code>` : escape(part))).join("");
  let html = "";
  let at = 0;
  for (const m of md.matchAll(/\[([^\]]+)\]\(([^)\s]+)\)/g)) {
    html += code(md.slice(at, m.index)) + `<a class="link" href="${escape(m[2])}">${code(m[1])}</a>`;
    at = m.index! + m[0].length;
  }
  return html + code(md.slice(at));
}

export const AVAILABILITY: Record<Default, string> = {
  always: "Always installed",
  on: "Installed by default",
  detect: "Installed when found",
  off: "Optional",
};
