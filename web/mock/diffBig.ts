// A large generated change for the diff views' performance test: a 50,000-line
// generated file whose hunks come on request, 2,500 small files, and 2,000
// commits. Built once, the same every time (a seeded generator).

export type Line = [" " | "+" | "-", string];
export interface Hunk {
  header?: string;
  old_start: number;
  new_start: number;
  lines: Line[];
}
export interface BigFile {
  path: string;
  status: "added" | "modified";
  reason?: "generated";
  lazy?: boolean;
  hunks: Hunk[];
}
export interface BigCommit {
  sha: string;
  subject: string;
  author: string;
  time: number;
  add: number;
  del: number;
}

/** A small deterministic generator, so every run draws the same change. */
function seeded(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** A 40-character hex id from any text. */
export function shaOf(text: string): string {
  let out = "";
  let h = 0x811c9dc5;
  for (let round = 0; out.length < 40; round++) {
    for (const c of `${text}:${round}`) h = Math.imul(h ^ c.charCodeAt(0), 0x01000193) >>> 0;
    out += h.toString(16).padStart(8, "0");
  }
  return out.slice(0, 40);
}

const FIELDS = ["id", "name", "createdAt", "updatedAt", "owner", "labels", "state", "version", "parent", "children", "size", "checksum", "region", "quota", "expiresAt"];
const TYPES = ["string", "number", "boolean", "string[]", "Record<string, string>", "Date | null"];

/** The generated schema: `HUNKS` hunks of `PER` lines (each node under 16 KiB), one interface each. */
export const BIG_LINES = 50_000;
const PER = 125;
const HUNKS = BIG_LINES / PER;

function schemaHunks(): Hunk[] {
  const rand = seeded(7);
  const hunks: Hunk[] = [];
  let old = 1;
  let now = 1;
  for (let i = 0; i < HUNKS; i++) {
    const lines: Line[] = [];
    let n = 0;
    while (lines.length < PER) {
      const field = `${FIELDS[n % FIELDS.length]}${Math.floor(n / FIELDS.length) || ""}`;
      const type = TYPES[Math.floor(rand() * TYPES.length)];
      const r = rand();
      if (lines.length === 0) lines.push([" ", `export interface Resource${i} {`]);
      else if (r < 0.55) lines.push([" ", `  /** The resource's ${field}, as the API returns it. */ ${field}: ${type};`]);
      else if (r < 0.75) lines.push(["-", `  ${field}?: ${type};`]);
      else lines.push(["+", `  ${field}: ${type}; // required since v${2 + (i % 5)}.${n % 10}`]);
      n++;
    }
    const oldCount = lines.filter(([op]) => op !== "+").length;
    const newCount = lines.filter(([op]) => op !== "-").length;
    hunks.push({ header: `@@ -${old},${oldCount} +${now},${newCount} @@ export namespace Api {`, old_start: old, new_start: now, lines });
    old += oldCount + 3;
    now += newCount + 3;
  }
  return hunks;
}

const PACKAGES = ["api", "auth", "billing", "cli", "core", "db", "events", "files", "jobs", "mail", "media", "metrics", "notify", "orgs", "pages", "people", "plans", "queue", "search", "server", "sessions", "storage", "sync", "teams", "web"];
const DIRS = ["client", "handlers", "models", "routes", "schema", "services", "store", "tests", "types", "util"];
const NAMES = ["index", "read", "write", "list", "create", "update", "remove", "check", "parse", "format"];

/** 2,500 small files that import the new types. */
function smallFiles(): BigFile[] {
  const files: BigFile[] = [];
  for (const pkg of PACKAGES)
    for (const dir of DIRS)
      for (const name of NAMES) {
        const n = files.length;
        files.push({
          path: `packages/${pkg}/src/${dir}/${name}.ts`,
          status: n % 37 === 0 ? "added" : "modified",
          hunks: [
            {
              header: "@@ -1,5 +1,5 @@",
              old_start: 1,
              new_start: 1,
              lines: [
                [" ", `// ${pkg}/${dir}: ${name}`],
                ["-", `import type { Resource } from "../../legacy/types";`],
                ["+", `import type { Resource${n % HUNKS} as Resource } from "@acme/api/schema.generated";`],
                [" ", ""],
                [" ", `export function ${name}${dir[0].toUpperCase()}${dir.slice(1)}(r: Resource) {`],
                [" ", `  return r.id;`],
              ],
            },
          ],
        });
      }
  return files;
}

const SUBJECTS = ["Schema: regenerate from the API", "Types: required fields since v{v}", "Imports: the generated schema in {pkg}", "Tests: fixtures for Resource{n}", "Docs: what changed in v{v}", "Lint: the new types' names"];

function commits(now: number): BigCommit[] {
  const rand = seeded(11);
  const out: BigCommit[] = [];
  for (let i = 0; i < 2000; i++) {
    const subject = SUBJECTS[i % SUBJECTS.length]
      .replace("{v}", `${2 + (i % 5)}.${i % 10}`)
      .replace("{pkg}", PACKAGES[i % PACKAGES.length])
      .replace("{n}", String(i % HUNKS));
    out.push({ sha: shaOf(`big-${i}`), subject, author: i % 3 ? "Claude" : "Codex", time: now - i * 7 * 60_000, add: Math.floor(rand() * 400), del: Math.floor(rand() * 120) });
  }
  return out;
}

let built: { files: BigFile[]; commits: BigCommit[] } | undefined;

/** The big change's files (the generated one first) and its commits, newest first. */
export function bigChange(now: number): { files: BigFile[]; commits: BigCommit[] } {
  built ??= {
    files: [{ path: "packages/api/src/schema.generated.ts", status: "modified", reason: "generated", lazy: true, hunks: schemaHunks() }, ...smallFiles()],
    commits: commits(now),
  };
  return built;
}
