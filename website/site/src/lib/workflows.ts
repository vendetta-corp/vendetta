//! The workflows in this repository's workflows/ folder, read at build from each folder's
//! vendetta-workflow.toml and WORKFLOW.md. A missing file, key, or docs page, or an index
//! entry that differs from its workflow, fails the build.
import fs from "node:fs";
import path from "node:path";
import { docsPages } from "./plugins";
import index from "../../public/plugins.json";

const repo = path.resolve(process.cwd(), "../..");

/** Where `vendetta workflow install` finds a shipped workflow. */
export const sourceOf = (name: string) => `vendetta-corp/vendetta/workflows/${name}`;

export interface Param {
  name: string;
  value: string;
  note?: string;
}

export interface Workflow {
  slug: string;
  folder: string;
  name: string;
  title: string;
  version: string;
  description: string;
  tags: string[];
  /** The manifest's format: 2 may start agents and keep schedules. */
  format: number;
  docs: string;
  /** Flags `install` needs beside the source, such as `--project PROJECT`. */
  installFlags?: string;
  /** Ships in every install, applied everywhere; never removed. */
  builtIn: boolean;
  /** The instruction parts it has text for, beside its roles. */
  parts: string[];
  roles: { name: string; description: string; base: string }[];
  agents: { id: string; name: string; role?: string; manager: boolean }[];
  schedules: { id: string; agent?: string; cron?: string }[];
  params: Param[];
  body: Block[];
}

export type Block =
  | { kind: "heading"; text: string }
  | { kind: "paragraph"; text: string }
  | { kind: "code"; lang: string; code: string };

/** The value of a TOML line, its trailing comment apart. Strings keep no quotes. */
function split(raw: string): { value: string; note?: string } {
  let quote = "";
  for (let i = 0; i < raw.length; i++) {
    const c = raw[i];
    if (quote) {
      if (c === "\\") i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") {
      quote = c;
    } else if (c === "#") {
      return { value: raw.slice(0, i).trim(), note: raw.slice(i + 1).trim() || undefined };
    }
  }
  return { value: raw.trim() };
}

const unquote = (value: string) => (/^"(.*)"$/.test(value) ? JSON.parse(value) as string : value);

/** The few manifest keys the pages show: one-line values under their tables. */
function manifest(file: string): Map<string, Map<string, { value: string; note?: string }>> {
  const tables = new Map<string, Map<string, { value: string; note?: string }>>([["", new Map()]]);
  let table = "";
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    const text = line.trim();
    if (!text || text.startsWith("#")) continue;
    const header = text.match(/^\[([^\]]+)\]/);
    if (header) {
      table = header[1].trim();
      if (!tables.has(table)) tables.set(table, new Map());
      continue;
    }
    const at = text.indexOf("=");
    if (at < 1) continue;
    tables.get(table)!.set(text.slice(0, at).trim(), split(text.slice(at + 1)));
  }
  return tables;
}

/** `key: value` frontmatter, then Markdown of headings, paragraphs, and fenced code. */
function page(file: string): { meta: Record<string, string>; body: Block[] } {
  const text = fs.readFileSync(file, "utf8");
  const match = text.match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  if (!match) throw new Error(`${file}: no frontmatter`);
  const meta: Record<string, string> = {};
  for (const line of match[1].split("\n")) {
    const at = line.indexOf(": ");
    if (at < 1) throw new Error(`${file}: not \`key: value\`: ${line}`);
    meta[line.slice(0, at)] = line.slice(at + 2).trim();
  }
  const body: Block[] = [];
  const lines = match[2].split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line.trim()) continue;
    if (line.startsWith("## ")) {
      body.push({ kind: "heading", text: line.slice(3).trim() });
    } else if (line.startsWith("```")) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].startsWith("```"); i++) code.push(lines[i]);
      body.push({ kind: "code", lang: line.slice(3).trim(), code: code.join("\n") });
    } else {
      const words = [line];
      while (i + 1 < lines.length && lines[i + 1].trim() && !/^(## |```)/.test(lines[i + 1])) words.push(lines[++i]);
      body.push({ kind: "paragraph", text: words.join(" ") });
    }
  }
  return { meta, body };
}

function load(): Workflow[] {
  const pages = docsPages();
  const root = path.join(repo, "workflows");
  const errors: string[] = [];
  const workflows = fs.readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry): Workflow | undefined => {
      const folder = `workflows/${entry.name}`;
      const tomlFile = path.join(repo, folder, "vendetta-workflow.toml");
      const mdFile = path.join(repo, folder, "WORKFLOW.md");
      for (const file of [tomlFile, mdFile]) {
        if (!fs.existsSync(file)) errors.push(`${folder}: no ${path.basename(file)}`);
      }
      if (errors.length) return undefined;
      const tables = manifest(tomlFile);
      const top = tables.get("")!;
      const get = (key: string) => (top.get(key) ? unquote(top.get(key)!.value) : undefined);
      const { meta, body } = page(mdFile);
      for (const key of ["name", "version", "description"]) {
        if (!get(key)) errors.push(`${folder}/vendetta-workflow.toml: no ${key}`);
      }
      if (get("name") !== entry.name) errors.push(`${folder}: named ${get("name")}, not after its folder`);
      for (const key of ["title", "docs"]) {
        if (!meta[key]) errors.push(`${folder}/WORKFLOW.md: no ${key}`);
      }
      if (meta.docs && !pages.has(meta.docs.split("#")[0])) errors.push(`${folder}/WORKFLOW.md: no docs page ${meta.docs}`);
      if (!body.some((b) => b.kind === "paragraph")) errors.push(`${folder}/WORKFLOW.md: no description`);
      const under = (prefix: string) =>
        [...tables].filter(([name]) => name.startsWith(`${prefix}.`)).map(([name, keys]) => {
          const value = (key: string) => (keys.get(key) ? unquote(keys.get(key)!.value) : undefined);
          return { id: name.slice(prefix.length + 1), value };
        });
      const tags = get("tags");
      return {
        slug: entry.name,
        folder,
        name: entry.name,
        title: meta.title,
        version: get("version") ?? "",
        description: get("description") ?? "",
        tags: tags ? (JSON.parse(tags) as string[]) : [],
        format: Number(get("vendetta_workflow") ?? 1),
        docs: meta.docs,
        installFlags: meta.install,
        builtIn: entry.name === "default",
        parts: [...(tables.get("instructions")?.keys() ?? [])],
        roles: under("roles").map((r) => ({ name: r.id, description: r.value("description") ?? "", base: r.value("base") ?? "" })),
        agents: under("agents").map((a) => ({ id: a.id, name: a.value("name") ?? a.id, role: a.value("role"), manager: a.value("manager") === "true" })),
        schedules: under("schedules").map((s) => ({ id: s.id, agent: s.value("agent"), cron: s.value("cron") })),
        params: [...(tables.get("params") ?? [])].map(([name, { value, note }]) => ({ name, value, note })),
        body,
      };
    })
    .filter((w): w is Workflow => w !== undefined);
  // The index lists each one but the built-in, as its manifest describes it.
  for (const workflow of workflows.filter((w) => !w.builtIn)) {
    const listed = index.workflows.find((e) => e.name === workflow.name);
    if (!listed) errors.push(`public/plugins.json: no workflow ${workflow.name}`);
    else if (listed.source !== sourceOf(workflow.name) || listed.description !== workflow.description) {
      errors.push(`public/plugins.json: workflow ${workflow.name} differs from ${workflow.folder}`);
    }
  }
  if (errors.length) throw new Error(`workflows:\n  ${errors.join("\n  ")}`);
  return workflows;
}

export const workflows = load();

/** Index entries that are not ours: other people's workflows. */
export const published = index.workflows
  .filter((entry) => !entry.source.startsWith("vendetta-corp/vendetta/workflows/"))
  .sort((a, b) => a.name.localeCompare(b.name));

/** A cron line in words, for the five-field forms the shipped workflows use. */
export function when(cron?: string): string {
  if (!cron) return "when triggered";
  const [minute, hour, , , days] = cron.split(/\s+/);
  const time = `${hour.padStart(2, "0")}:${minute.padStart(2, "0")}`;
  const named: Record<string, string> = { "*": "every day", "1-5": "weekdays", "1": "Mondays", "0": "Sundays", "6": "Saturdays" };
  return `${named[days] ?? `cron ${cron}`} at ${time}`;
}
