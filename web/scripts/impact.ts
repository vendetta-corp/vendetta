// The web e2e impact map, e2e/impact.jsonl: for each spec, the declarations its tests ran, in
// web/src and web/mock. `bun run e2e:impact` records it (E2E_IMPACT=1, e2e/impact.ts); any
// E2E_IMPACT run updates the specs it ran that passed, so run.py's runs keep it fresh.
//
//   bun scripts/impact.ts merge [DIR]                  fold DIR's records (test-results/impact) into the map
//   bun scripts/impact.ts select BASE [HEAD] [PATH...] the specs the change from BASE to HEAD (default: the working tree) needs, as JSON
//   bun scripts/impact.ts report COMMIT...              what each commit's own change would run, against the whole suite
//
// A changed line counts by the top-level statement it is in, before and after the change: in a
// function, class, or component, the specs that ran that declaration; in an import or a type,
// none; in code that runs as the module loads, every spec. A stylesheet's rule counts by its
// classes: the specs that ran a file writing every class one of its selectors needs. Anything
// the map cannot speak for (config, helpers, the kit, assets) or a spec it has no entry for at
// its current text runs everything, or that spec.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { SCHEME, type Statement, holder, lineOf, statements, withHolders } from "./impact-ast";
import { type Source, rustNeeds } from "./impact-rust";

const WEB = join(dirname(new URL(import.meta.url).pathname), "..");
const ROOT = join(WEB, "..");
const MAP = join(WEB, "e2e/impact.jsonl");

export type Entry = {
  spec: string; // e2e/x.spec.ts
  hash: string; // of the spec's text when it ran
  tests: number;
  seconds: number;
  projects: string[];
  ran: Record<string, string[]>; // repo path -> declarations run ("" for code outside one)
  commit?: string; // HEAD when recorded: a file changed since is matched by its top-level names alone
  dirty?: string[]; // files it ran that differed from that commit
};

// What the map cannot speak for: every spec runs.
const EVERYTHING = [
  /^web\/(playwright\.config\.ts|vite\.config\.ts|tsconfig\.json|index\.html|package\.json|bun\.lock)$/,
  /^web\/e2e\/(?!.*\.spec\.ts$)/, // helpers.ts, impact.ts
  /^web\/mock\/impact\.ts$/,
  /^web\/scripts\/(e2e\.ts|impact[^/]*\.ts|kit\.sh|webkit-server\.sh)$/,
  /^web\/public\//,
  /^crates\/(kit|app-wire)\/(?!src\/)/, // Cargo.toml, build.rs
];
// What no spec runs: the map itself, unit and DOM tests, the kit's tests, its iOS bindings, and the wire's JSON Schema.
const NOTHING = [
  /^web\/e2e\/impact\.jsonl$/,
  /^web\/src\/.*\.test\.tsx?$/, /^web\/src\/test\//, /^web\/scripts\/(live|shots)\.ts$/, /^web\/\.hallmark\//, /(^|\/)\.gitignore$/, /\.md$/,
  /^crates\/(kit|app-wire)\/(tests|examples|benches)\//, /^crates\/kit\/src\/ffi[^/]*\.rs$/, /^crates\/app-wire\/src\/schema\.rs$/,
];

function git(...args: string[]): string {
  return execFileSync("git", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"] });
}

/** A file's text at REV, or in the working tree for null; null when it is not there. */
function text(rev: string | null, path: string): string | null {
  if (rev === null) return existsSync(join(ROOT, path)) ? readFileSync(join(ROOT, path), "utf8") : null;
  try {
    return execFileSync("git", ["show", `${rev}:${path}`], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return null;
  }
}

const hash = (source: string) => createHash("sha1").update(source).digest("hex").slice(0, 12);

// The `"spec": "*"` line holds what every spec ran; each spec's line, the rest.
const EVERY = "*";

export function readMap(path = MAP): Map<string, Entry[]> | null {
  if (!existsSync(path)) return null;
  const map = new Map<string, Entry[]>();
  const every: Record<string, Set<string>> = {};
  // A union merge may keep two lines for a spec: both count, as do two `*` lines.
  for (const line of readFileSync(path, "utf8").split("\n")) {
    if (!line.trim() || line.startsWith("#")) continue;
    const entry = JSON.parse(line) as Entry;
    if (entry.spec === EVERY) {
      if ((entry as Entry & { scheme?: number }).scheme !== SCHEME) return null;
      for (const [file, decls] of Object.entries(entry.ran)) for (const decl of decls) (every[file] ??= new Set()).add(decl);
    } else map.set(entry.spec, [...(map.get(entry.spec) ?? []), entry]);
  }
  for (const entries of map.values()) {
    for (const entry of entries) {
      for (const [file, decls] of Object.entries(every)) entry.ran[file] = [...new Set([...(entry.ran[file] ?? []), ...decls])].sort();
      entry.ran = Object.fromEntries(Object.keys(entry.ran).sort().map((file) => [file, entry.ran[file]]));
    }
  }
  return map;
}

function writeMap(map: Map<string, Entry[]>, path = MAP) {
  const specs = [...map.keys()].filter((spec) => existsSync(join(WEB, spec))).sort();
  const pairs = (entry: Entry) => new Set(Object.entries(entry.ran).flatMap(([file, decls]) => decls.map((decl) => `${file}#${decl}`)));
  const sets = specs.flatMap((spec) => map.get(spec)!.map(pairs));
  const every = sets.length ? [...sets[0]].filter((pair) => sets.every((set) => set.has(pair))) : [];
  const shared = new Set(every);
  const group = (list: string[]) => {
    const ran: Record<string, string[]> = {};
    for (const pair of list.sort()) {
      const at = pair.indexOf("#");
      (ran[pair.slice(0, at)] ??= []).push(pair.slice(at + 1));
    }
    return ran;
  };
  const lines = [
    "# The web e2e impact map (web/scripts/impact.ts): one spec a line, and on `*` what every spec ran. `bun run e2e:impact` records it; runs with E2E_IMPACT=1 update what they ran.",
    JSON.stringify({ spec: EVERY, scheme: SCHEME, ran: group(every) }),
  ];
  for (const spec of specs) {
    // Union merges keep every side's line: one recorded at an older text of the spec goes once
    // one at its text now is there, and a line twice is written once.
    const now = hash(readFileSync(join(WEB, spec), "utf8"));
    const entries = map.get(spec)!;
    const current = entries.some((entry) => entry.hash === now) ? entries.filter((entry) => entry.hash === now) : entries;
    const texts = new Map<string, Entry[]>();
    for (const entry of current) texts.set(entry.hash, [...(texts.get(entry.hash) ?? []), entry]);
    for (const same of texts.values()) {
      const entry = fold(same);
      lines.push(JSON.stringify({ ...entry, ran: group([...pairs(entry)].filter((pair) => !shared.has(pair))) }));
    }
  }
  writeFileSync(path, lines.join("\n") + "\n");
}

type History = {
  /** The newest of these commits; null when one is not in this clone. */
  newest(commits: string[]): string | null;
  /** The files under web/src and web/mock that differ between two commits; null when one is not in this clone. */
  between(from: string, to: string): Set<string> | null;
};

const history: History = {
  newest(commits) {
    try {
      return git("rev-list", "--no-walk", "--date-order", ...commits).split("\n")[0] || null;
    } catch {
      return null;
    }
  },
  between(from, to) {
    try {
      return new Set(git("diff", "--name-only", "--no-renames", from, to, "--", "web/src", "web/mock").split("\n").filter(Boolean));
    } catch {
      return null;
    }
  },
};

/**
 * One line for a spec's lines at one text (union merges keep each side's): what any of them
 * ran, at the newest commit, with every file that differs from another's commit as dirty, so
 * each file any of them saw change still counts as changed. It can only select more.
 */
export function fold(entries: Entry[], git: History = history): Entry {
  const unique = [...new Map(entries.map((entry) => [JSON.stringify(entry), entry])).values()];
  if (unique.length === 1) return unique[0];
  const ran: Record<string, Set<string>> = {};
  for (const entry of unique) for (const [file, decls] of Object.entries(entry.ran)) for (const decl of decls) (ran[file] ??= new Set()).add(decl);
  const commits = [...new Set(unique.map((entry) => entry.commit ?? ""))];
  let commit: string | undefined = commits.includes("") ? undefined : (git.newest(commits) ?? undefined);
  const dirty = new Set(unique.flatMap((entry) => entry.dirty ?? []));
  for (const other of commits) {
    if (commit === undefined || other === commit) continue;
    const changed = git.between(other, commit);
    if (!changed) commit = undefined;
    else for (const file of changed) if (ran[file]) dirty.add(file);
  }
  const folded: Entry = {
    spec: unique[0].spec,
    hash: unique[0].hash,
    tests: Math.max(...unique.map((entry) => entry.tests)),
    seconds: Math.max(...unique.map((entry) => entry.seconds)),
    projects: [...new Set(unique.flatMap((entry) => entry.projects))].sort(),
    ran: Object.fromEntries(Object.keys(ran).sort().map((file) => [file, [...ran[file]].sort()])),
  };
  if (commit !== undefined) {
    folded.commit = commit;
    const files = [...dirty].filter((file) => ran[file]).sort();
    if (files.length) folded.dirty = files;
  }
  return folded;
}

/** The named top-level declaration each line is in, of a file as it is now. */
function namer(path: string): (line: number) => string[] {
  const source = text(null, path);
  if (source === null) return () => [""];
  let body: Statement[];
  try {
    body = statements(source, path).body;
  } catch {
    return () => [""];
  }
  return (line) => {
    const statement = holder(body, line);
    return statement?.kind === "code" && statement.name ? withHolders(statement.name) : [""];
  };
}

type Record_ = { spec: string; project: string; status: string; ms: number; ran?: Record<string, number[]>; mock?: string[] };

/** Folds a run's records into the map. A spec is updated only when every test of it passed or was skipped. */
export function merge(dir: string, path = MAP) {
  if (!existsSync(dir)) return console.log(`impact: no records in ${dir}`);
  const bySpec = new Map<string, Record_[]>();
  for (const name of readdirSync(dir)) {
    if (!name.endsWith(".json") || name.endsWith(".mock.json")) continue;
    const record = JSON.parse(readFileSync(join(dir, name), "utf8")) as Record_;
    const mock = join(dir, name.replace(/\.json$/, ".mock.json"));
    if (existsSync(mock)) record.mock = JSON.parse(readFileSync(mock, "utf8"));
    bySpec.set(record.spec, [...(bySpec.get(record.spec) ?? []), record]);
  }
  const map = readMap(path) ?? new Map<string, Entry[]>();
  const names = new Map<string, (line: number) => string[]>();
  const name = (file: string, line: number) => {
    if (!names.has(file)) names.set(file, namer(file));
    return names.get(file)!(line);
  };
  let updated = 0, failed: string[] = [];
  const head = git("rev-parse", "HEAD").trim();
  const dirty = new Set([...git("diff", "--name-only", "HEAD", "--", "web/src", "web/mock").split("\n"), ...git("ls-files", "--others", "--exclude-standard", "web/src", "web/mock").split("\n")].filter(Boolean));
  for (const [spec, records] of [...bySpec].sort()) {
    if (records.some((r) => r.status !== "passed" && r.status !== "skipped")) {
      failed.push(spec);
      continue;
    }
    const ran: Record<string, Set<string>> = {};
    for (const record of records) {
      for (const [file, lines] of Object.entries(record.ran ?? {})) {
        for (const line of lines) {
          if (line === 0) continue;
          for (const decl of name(file, line)) (ran[file] ??= new Set()).add(decl);
        }
      }
      for (const hit of record.mock ?? []) {
        const [file, decl] = hit.split("#");
        for (const name of decl ? withHolders(decl) : [""]) (ran[file] ??= new Set()).add(name);
      }
    }
    const source = text(null, `web/${spec}`) ?? "";
    const files = Object.keys(ran).filter((file) => dirty.has(file)).sort();
    const entry: Entry = {
      spec,
      hash: hash(source),
      tests: records.length,
      seconds: Math.round(records.reduce((sum, r) => sum + r.ms, 0) / 1000),
      projects: [...new Set(records.map((r) => r.project))].sort(),
      ran: Object.fromEntries(Object.keys(ran).sort().map((file) => [file, [...ran[file]].sort()])),
      commit: head,
      ...(files.length ? { dirty: files } : {}),
    };
    const old = map.get(spec);
    // A run may skip what a timer or a race decides (a debounced save): what the spec ran before
    // in a file unchanged since still counts, so its coverage shrinks only when its code changes.
    for (const previous of old ?? []) {
      if (previous.hash !== entry.hash) continue;
      const moved = drifted(previous, head);
      for (const [file, decls] of Object.entries(previous.ran)) {
        if (moved.has(file) || dirty.has(file)) continue;
        entry.ran[file] = [...new Set([...(entry.ran[file] ?? []), ...decls])].sort();
      }
    }
    entry.ran = Object.fromEntries(Object.keys(entry.ran).sort().map((file) => [file, entry.ran[file]]));
    // Only what changed rewrites a line, so a passing run of the same code leaves the map as it was:
    // what it ran, or a file it ran changing since the commit the line names.
    const plain = (e: Entry) => JSON.stringify({ ...e, seconds: 0, commit: "", dirty: [] });
    const same = old?.length === 1 && plain(old[0]) === plain(entry) && !drifted(old[0], head).size && !files.length;
    if (!same) {
      map.set(spec, [entry]);
      updated++;
    }
  }
  writeMap(map, path);
  console.log(`impact: ${bySpec.size} specs recorded, ${updated} updated in ${relative(process.cwd(), path)}` +
    (failed.length ? `; kept the old entry of ${failed.length} that failed: ${failed.join(", ")}` : ""));
}

// Selection.

export type Selection = { full: string | null; specs: string[]; why: Record<string, string[]>; tests: number; seconds: number; changed: string[] };

/** Line ranges a change touches: old lines (1-based) of BASE, new lines of HEAD. */
function hunks(base: string, head: string | null, path: string): { old: number[]; new: number[] } {
  const args = head === null ? ["diff", "-U0", "--no-renames", base, "--", path] : ["diff", "-U0", "--no-renames", base, head, "--", path];
  const out = { old: [] as number[], new: [] as number[] };
  for (const match of git(...args).matchAll(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/gm)) {
    const [a, n, c, m] = [Number(match[1]), match[2] === undefined ? 1 : Number(match[2]), Number(match[3]), match[4] === undefined ? 1 : Number(match[4])];
    for (let i = 0; i < n; i++) out.old.push(a + i);
    for (let i = 0; i < m; i++) out.new.push(c + i);
  }
  return out;
}

/** "file#Declaration": the specs that ran it; "file#*": that ran anything in the file. */
type Need = { all: string } | { pairs: Set<string> };

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const parsed = new Map<string, Statement[] | null>();
function unitsOf(path: string, source: string): Statement[] | null {
  if (!parsed.has(path)) {
    try {
      parsed.set(path, statements(source, path).body);
    } catch {
      parsed.set(path, null);
    }
  }
  return parsed.get(path)!;
}

/**
 * The declarations whose text matches `re`, in web/src and web/mock as they are now. Matched in
 * code that runs as a module loads, it counts as the whole file's (`load: "file"`), or as needing
 * every spec (`load: "all"`, for a constant read into another: we do not follow the chain).
 */
function users(re: RegExp, load: "file" | "all", skip: (path: string, unit: Statement) => boolean = () => false, own?: { path: string; text: string }): Set<string> | string {
  const out = new Set<string>();
  const pool = own ? [own, ...webSources().filter((s) => s.path !== own.path)] : webSources();
  for (const { path, text: source } of pool) {
    if (!re.test(source)) continue;
    const units = path === own?.path ? statements(source, path).body : unitsOf(path, source);
    if (!units) return `${path} does not parse`;
    const line = lineOf(source);
    for (const match of source.matchAll(new RegExp(re.source, "g"))) {
      const unit = holder(units, line(match.index! + (match[1]?.length ?? 0)));
      if (!unit || unit.kind === "inert" || skip(path, unit)) continue;
      if (unit.kind === "code" && unit.name) out.add(`${path}#${unit.name}`);
      else if (load === "file") out.add(`${path}#*`);
      // Another constant made of it: what reads that one (`scriptNeeds` follows it).
      else if (unit.name) out.add(`${path}#=${unit.exported ? "export " : ""}${unit.name}`);
      else return `${path}:${line(match.index!)} reads it as the module loads`;
    }
  }
  return out;
}

/**
 * The declarations that read a constant (in `file`; `exported`, anyone's), into `pairs`; through
 * any constant made of it, those that read that one. Why every spec, when code that runs as a
 * module loads reads it. `own` is `ownPath`'s text as the change has it.
 */
function constantReaders(file: string, name: string, exported: boolean, ownPath: string, own: string, read: Set<string>, pairs: Set<string>): string | null {
  if (read.has(`${file}#${name}`)) return null;
  read.add(`${file}#${name}`);
  const re = new RegExp(`(^|[^\\w$.])${escape(name)}(?![\\w$])`);
  const readers = users(re, "all", (at, unit) => (at === file && unit.name === name) || (!exported && at !== file), file === ownPath ? { path: ownPath, text: own } : undefined);
  if (typeof readers === "string") return readers;
  for (const pair of readers) {
    const via = /^(.*)#=(export )?(.*)$/.exec(pair);
    if (!via) {
      pairs.add(pair);
      continue;
    }
    const why = constantReaders(via[1], via[3], !!via[2], ownPath, own, read, pairs);
    if (why) return `${via[3]}, which ${why}`;
  }
  return null;
}

/** What a script's change needs: every spec, or the specs that ran these declarations. */
export function scriptNeeds(path: string, before: string | null, after: string | null, lines: { old: number[]; new: number[] }): Need {
  const pairs = new Set<string>();
  let old: Statement[] = [], now: Statement[] = [];
  try {
    if (before !== null) old = statements(before, path).body;
    if (after !== null) now = statements(after, path).body;
  } catch {
    return { all: `${path} does not parse` };
  }
  const existed = new Set(old.filter((s) => s.name).map((s) => s.name));
  const rows = { old: (before ?? "").split("\n"), now: (after ?? "").split("\n") };
  const read = new Set<string>();
  const side = (body: Statement[], line: number, isOld: boolean): string | null => {
    const row = (isOld ? rows.old : rows.now)[line - 1]?.trim() ?? "";
    if (!row || /^(\/\/|\/\*|\*)/.test(row)) return null; // blank, or a comment
    const s = holder(body, line);
    if (!s || s.kind === "inert") return null;
    // A new declaration runs only where a changed caller calls it; a new member, as its class does.
    if (s.name && !isOld && !existed.has(s.name)) {
      // A new function inside one runs as that one does (an effect, a memo); a new member that
      // may override, as its class; any other new declaration only where a changed caller calls it.
      const holders = withHolders(s.name).slice(1);
      const owner = s.name.includes(">") ? holders.find((h) => existed.has(h)) : s.overrides && existed.has(holders[0]) ? holders[0] : undefined;
      if (owner) pairs.add(`${path}#${owner}`);
      return null;
    }
    if (s.kind === "code" && s.name) {
      pairs.add(`${path}#${s.field ? withHolders(s.name)[1] : s.name}`);
      return null;
    }
    if (!s.name) return `${path}:${line} runs as the module loads`;
    // A constant: what reads it. Unexported, its own module's declarations; exported, anyone's;
    // through any constant made of it, what reads that.
    const why = constantReaders(path, s.name, !!s.exported, path, (isOld ? before : after) ?? "", read, pairs);
    return why && `${path}:${line}: ${s.name}, which ${why}`;
  };
  for (const line of lines.old) {
    const all = side(old, line, true);
    if (all) return { all };
  }
  for (const line of lines.new) {
    const all = side(now, line, false);
    if (all) return { all };
  }
  return { pairs };
}

type Rule = { prelude: string; start: number; end: number; parents: string[] };

/** A stylesheet's blocks, with the lines each spans from its prelude's first line to its brace. */
/** The stylesheet with its comments blanked, lines kept. */
const uncomment = (css: string) => css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));

function rules(css: string): Rule[] {
  const clean = uncomment(css);
  const out: Rule[] = [];
  const stack: { prelude: string; start: number }[] = [];
  let line = 1, last = 0;
  for (let i = 0; i < clean.length; i++) {
    const ch = clean[i];
    if (ch === "\n") line++;
    else if (ch === "{") {
      const prelude = clean.slice(last, i).trimStart();
      stack.push({ prelude: prelude.trim(), start: line - (prelude.split("\n").length - 1) });
      last = i + 1;
    } else if (ch === "}") {
      const open = stack.pop();
      if (open) out.push({ prelude: open.prelude, start: open.start, end: line, parents: stack.map((s) => s.prelude) });
      last = i + 1;
    } else if (ch === ";") last = i + 1;
  }
  return out;
}

/** The classes a selector needs present, or null when it needs none we can find (an element, :root, an attribute). */
function classesOf(selector: string): string[] | null {
  // What :not() excludes and :is()/:where()/:has() offer as choices is not needed.
  let plain = selector;
  for (let guard = 0; guard < 10 && /:(not|is|where|has)\(/.test(plain); guard++) plain = plain.replace(/:(not|is|where|has)\([^()]*\)/g, "");
  const classes = [...plain.matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)].map((m) => m[1]);
  return classes.length ? classes : null;
}

function splitList(prelude: string): string[] {
  const out: string[] = [];
  let depth = 0, current = "";
  for (const ch of prelude) {
    if (ch === "(") depth++;
    if (ch === ")") depth--;
    if (ch === "," && depth === 0) {
      out.push(current);
      current = "";
    } else current += ch;
  }
  out.push(current);
  return out.map((s) => s.trim()).filter(Boolean);
}

// The scripts a class or constant may be read in: of the working tree, or of the commit a report looks at.
let sourcesAt: string | null = null;
let sources: { path: string; text: string }[] | null = null;
function webSources(): { path: string; text: string }[] {
  if (sources) return sources;
  const wanted = (f: string) => /\.(ts|tsx)$/.test(f) && f !== "web/mock/impact.ts" && !NOTHING.some((re) => re.test(f));
  if (sourcesAt === null) {
    const files = git("ls-files", "--cached", "--others", "--exclude-standard", "web/src", "web/mock").split("\n").filter(wanted);
    sources = files.flatMap((path) => {
      const t = text(null, path);
      return t === null ? [] : [{ path, text: t }];
    });
  } else {
    const files = git("ls-tree", "-r", "--name-only", sourcesAt, "web/src", "web/mock").split("\n").filter(wanted);
    const out = execFileSync("git", ["cat-file", "--batch"], { cwd: ROOT, input: files.map((f) => `${sourcesAt}:${f}`).join("\n") + "\n", maxBuffer: 1 << 28 });
    sources = [];
    let at = 0;
    for (const path of files) {
      const header = out.toString("utf8", at, out.indexOf(10, at));
      const size = Number(header.split(" ")[2]);
      const start = out.indexOf(10, at) + 1;
      sources.push({ path, text: out.toString("utf8", start, start + size) });
      at = start + size + 1;
    }
  }
  return sources;
}

/**
 * The declarations that write a class: as a whole word, or as a built name's literal start
 * (`row--${state}` or `"row--" + state` for "row--running"). An empty set: nothing writes it.
 * Null: the kit's Rust may (its Markdown HTML), which every spec draws.
 */
const written = new Map<string, Set<string> | null>();
function writers(name: string): Set<string> | null {
  if (written.has(name)) return written.get(name)!;
  const found = new Set<string>();
  const add = (re: RegExp) => {
    const pairs = users(re, "file");
    if (typeof pairs !== "string") for (const pair of pairs) found.add(pair);
  };
  add(new RegExp(`(^|[^\\w-])${escape(name)}(?![\\w-])`));
  for (let i = 2; i < name.length - 1; i++) {
    if (name[i] === "-" || name[i] === "_") add(new RegExp(`(^|[^\\w-])${escape(name.slice(0, i + 1))}(\\$\\{|["'\`]\\s*\\+)`));
  }
  const result = !found.size && kitWrites(name) ? null : found;
  written.set(name, result);
  return result;
}

let kitText: string | null = null;
function kitWrites(name: string): boolean {
  kitText ??= git("ls-files", "crates/kit/src").split("\n").filter((f) => f.endsWith(".rs")).map((f) => text(null, f) ?? "").join("\n");
  return new RegExp(`(^|[^\\w-])${escape(name)}(?![\\w-])`).test(kitText);
}

/** What a stylesheet's change needs: every spec, or per changed selector the classes a spec must have written. */
export function styleNeeds(path: string, before: string | null, after: string | null, lines: { old: number[]; new: number[] }): { all: string } | { selectors: string[][] } {
  const needs: string[][] = [];
  const side = (css: string | null, changed: number[]): string | null => {
    if (css === null) return null;
    const blocks = rules(css);
    for (const line of changed) {
      const inner = blocks.filter((b) => b.start <= line && line <= b.end).sort((a, b) => (b.start - a.start) || (a.end - b.end))[0];
      if (!inner) continue; // between rules: blank, a comment, or an @import we would see as top-level
      if (inner.prelude.startsWith("@") || inner.parents.some((p) => /^@(keyframes|font-face)/.test(p))) {
        // An @media header changes every rule inside; an @keyframes or @font-face, whatever uses it.
        const inside = blocks.filter((b) => b.start >= inner.start && b.end <= inner.end && b !== inner && !b.prelude.startsWith("@"));
        if (/^@(keyframes|font-face|property|import|layer\s*;)/.test(inner.prelude) || !inside.length) return `${path}:${line}: ${inner.prelude.slice(0, 40)}`;
        for (const rule of inside) {
          const all = selectorNeeds(rule.prelude);
          if (typeof all === "string") return `${path}:${line}: ${all}`;
          needs.push(...all);
        }
        continue;
      }
      const all = selectorNeeds(inner.prelude);
      if (typeof all === "string") return `${path}:${line}: ${all}`;
      needs.push(...all);
    }
    return null;
  };
  const all = side(before, lines.old) ?? side(after, lines.new);
  if (all) return { all };
  // Any non-blank change outside every block (an @import, a top-level declaration) is the whole sheet's.
  for (const [css, changed] of [[before, lines.old], [after, lines.new]] as const) {
    if (css === null) continue;
    const blocks = rules(css);
    const rows = uncomment(css).split("\n");
    for (const line of changed) {
      const row = rows[line - 1]?.trim() ?? "";
      if (row && !blocks.some((b) => b.start <= line && line <= b.end)) return { all: `${path}:${line}: ${row.slice(0, 40)}` };
    }
  }
  return { selectors: [...new Map(needs.map((classes) => [classes.join(" "), classes])).values()] };
}

/** Per selector of a rule, the classes it needs; or why it needs every spec. */
function selectorNeeds(prelude: string): string | string[][] {
  const out: string[][] = [];
  for (const selector of splitList(prelude)) {
    const classes = classesOf(selector);
    if (!classes) return `"${selector}" needs no class`;
    let dead = false;
    for (const name of classes) {
      const pairs = writers(name);
      if (!pairs) return `the kit's Rust writes .${name}`;
      if (!pairs.size) dead = true;
    }
    // A selector that needs a class nothing writes matches nothing.
    if (!dead) out.push(classes);
  }
  return out;
}

const changedSince = new Map<string, Set<string> | null>();
/** The files an entry ran whose text may differ from when it was recorded, as of BASE. */
function drifted(entry: Entry, base: string): Set<string> {
  const key = `${entry.commit}..${base}`;
  if (!changedSince.has(key)) {
    try {
      changedSince.set(key, entry.commit ? new Set(git("diff", "--name-only", "--no-renames", entry.commit, base, "--", "web/src", "web/mock").split("\n").filter(Boolean)) : null);
    } catch {
      changedSince.set(key, null); // a commit this clone does not have
    }
  }
  const since = changedSince.get(key);
  return since ? new Set([...since, ...(entry.dirty ?? [])]) : new Set(Object.keys(entry.ran));
}

let driftBase = "HEAD";
/**
 * Whether a spec ran "file#Declaration", or anything in the file for "file#*". In a file that
 * changed since its entry was recorded, a nested name (`Chat>useEffect()#2`) may now name
 * another function: it counts by its top-level declaration.
 */
function ran(entries: Entry[], pair: string) {
  const at = pair.indexOf("#");
  const file = pair.slice(0, at), decl = pair.slice(at + 1);
  return entries.some((e) => {
    if (decl === "*") return (e.ran[file]?.length ?? 0) > 0;
    const names = withHolders(decl);
    const top = names[names.length - 1];
    return e.ran[file]?.includes(drifted(e, driftBase).has(file) ? top : decl);
  });
}

const short = (pair: string) => pair.replace(/^web\//, "");

/** The Rust kit's sources at `rev` (the working tree for null), without its iOS bindings. */
function rustSources(rev: string | null): Source[] {
  const files = git("ls-files", "crates/kit/src", "crates/app-wire/src").split("\n").filter((f) => f.endsWith(".rs") && !/\/ffi[^/]*\.rs$/.test(f));
  return files.flatMap((path) => {
    const t = text(rev, path);
    return t === null ? [] : [{ path, text: t }];
  });
}

/** The names a module's imports from `from` give each imported name, and its namespace imports. */
function importsFrom(source: string, from: RegExp): { names: Map<string, string>; namespaces: string[] } {
  const names = new Map<string, string>(), namespaces: string[] = [];
  for (const m of source.matchAll(/import\s+(type\s+)?([^;]*?)\s+from\s+["']([^"']+)["']/g)) {
    if (m[1] || !from.test(m[3])) continue;
    const clause = m[2];
    const ns = /\*\s+as\s+([\w$]+)/.exec(clause);
    if (ns) namespaces.push(ns[1]);
    const def = /^([\w$]+)\s*(,|$)/.exec(clause.trim());
    if (def) names.set("default", def[1]);
    for (const spec of /\{([^}]*)\}/.exec(clause)?.[1].split(",") ?? []) {
      const [name, local] = spec.trim().replace(/^type\s+/, "").split(/\s+as\s+/);
      if (name && !/^type\s/.test(spec.trim())) names.set(name, local ?? name);
    }
  }
  return { names, namespaces };
}

/** The declarations in one file whose text matches `re`, outside its imports; a match as the module loads counts as the file's. */
function usersIn(path: string, source: string, re: RegExp): Set<string> | string {
  const out = new Set<string>();
  const units = unitsOf(path, source);
  if (!units) return `${path} does not parse`;
  const line = lineOf(source);
  for (const match of source.matchAll(new RegExp(re.source, "g"))) {
    const unit = holder(units, line(match.index! + (match[1]?.length ?? 0)));
    if (!unit || unit.kind === "inert") continue;
    out.add(unit.kind === "code" && unit.name ? `${path}#${unit.name}` : `${path}#*`);
  }
  return out;
}

/** The web's declarations that call these WebAssembly exports, through `kit/rust`'s imports. */
function exportUsers(exports: Set<string>): Set<string> | string {
  const out = new Set<string>();
  if (!exports.size) return out;
  for (const { path, text: source } of webSources()) {
    if (!/kit\/rust["']|\.\/rust["']/.test(source)) continue;
    const { names, namespaces } = importsFrom(source, /(^|\/)rust$/);
    const words = [...exports].flatMap((name) => [...(names.has(name) ? [names.get(name)!] : []), ...namespaces.map((ns) => `${ns}.${name}`)]);
    if (!words.length) continue;
    const re = new RegExp(`(^|[^\\w$.])(${words.map(escape).join("|")})(?![\\w$])`);
    const found = usersIn(path, source, re);
    if (typeof found === "string") return found;
    for (const pair of found) out.add(pair);
  }
  return out;
}

/** The mock's declarations that read a fixture file, by its import or its name. */
function fixtureReaders(file: string): Set<string> | string {
  const name = file.split("/").pop()!;
  const out = new Set<string>();
  for (const { path, text: source } of webSources()) {
    if (!source.includes(name)) continue;
    const { names } = importsFrom(source, new RegExp(`(^|/)${escape(name)}$`));
    // Imported: what reads its name, as a constant of that module's.
    for (const local of names.values()) {
      const why = constantReaders(path, local, false, path, source, new Set(), out);
      if (why) return `${file}: ${local}, which ${why}`;
    }
    if (names.size) continue;
    const found = usersIn(path, source, new RegExp(`()${escape(name)}`));
    if (typeof found === "string") return found;
    for (const pair of found) out.add(pair);
  }
  return out.size ? out : `${file}: nothing in web/mock reads it by name`;
}

export function select(base: string, head: string | null, only?: string[], path = MAP): Selection {
  const map = readMap(path);
  if (sourcesAt !== head) [sourcesAt, sources] = [head, null];
  driftBase = base;
  parsed.clear();
  written.clear();
  const changedFiles = only?.length ? only : (head === null
    ? [...git("diff", "--name-only", "--no-renames", base).split("\n"), ...git("ls-files", "--others", "--exclude-standard").split("\n")]
    : git("diff", "--name-only", "--no-renames", base, head).split("\n")).filter(Boolean);
  const changed = [...new Set(changedFiles)].filter((f) => f.startsWith("web/") || /^crates\/(kit|app-wire)\//.test(f)).sort();
  const result: Selection = { full: null, specs: [], why: {}, tests: 0, seconds: 0, changed };
  const specFiles = readdirSync(join(WEB, "e2e")).filter((f) => f.endsWith(".spec.ts")).map((f) => `e2e/${f}`).sort();
  const add = (spec: string, why: string) => (result.why[spec] ??= []).includes(why) || result.why[spec].push(why);
  const full = (why: string) => {
    result.full ??= why;
  };
  if (!map) full("no impact map: bun run e2e:impact records one");
  const entries = (spec: string) => map?.get(spec) ?? [];
  let relevant = false;
  for (const file of changed) {
    if (result.full) break;
    if (NOTHING.some((re) => re.test(file))) continue;
    if (EVERYTHING.some((re) => re.test(file))) {
      full(`${file} changed`);
      break;
    }
    const spec = /^web\/(e2e\/[^/]+\.spec\.ts)$/.exec(file)?.[1];
    if (spec) {
      if (existsSync(join(WEB, spec))) add(spec, "changed");
      continue;
    }
    const before = text(base, file), after = text(head, file);
    const lines = hunks(base, head, file);
    // A path named with no change of its own: whatever in it any spec ran.
    const whole = !lines.old.length && !lines.new.length;
    if (/^web\/(src|mock)\/.*\.tsx?$/.test(file)) {
      relevant = true;
      const need: Need = whole ? { pairs: new Set([`${file}#*`]) } : scriptNeeds(file, before, after, lines);
      if ("all" in need) {
        full(need.all);
        break;
      }
      for (const spec of specFiles) {
        const hit = [...need.pairs].filter((pair) => ran(entries(spec), pair));
        if (hit.length) add(spec, hit.slice(0, 3).map(short).join(", ") + (hit.length > 3 ? " …" : ""));
      }
      continue;
    }
    if (/^crates\/(kit|app-wire)\/src\/.*\.rs$/.test(file)) {
      relevant = true;
      const need = rustNeeds(file, before, after, lines, rustSources(head));
      if ("all" in need) {
        full(need.all);
        break;
      }
      const pairs = exportUsers(need.exports);
      if (typeof pairs === "string") {
        full(`${file}: ${pairs}`);
        break;
      }
      for (const spec of specFiles) {
        const hit = [...pairs].filter((pair) => ran(entries(spec), pair));
        if (hit.length) add(spec, `${short(file)} → ` + hit.slice(0, 3).map(short).join(", ") + (hit.length > 3 ? " …" : ""));
      }
      continue;
    }
    if (/^web\/mock\/fixtures\//.test(file)) {
      relevant = true;
      const pairs = fixtureReaders(file);
      if (typeof pairs === "string") {
        full(pairs);
        break;
      }
      for (const spec of specFiles) {
        const hit = [...pairs].filter((pair) => ran(entries(spec), pair));
        if (hit.length) add(spec, `${short(file)} → ` + hit.slice(0, 3).map(short).join(", "));
      }
      continue;
    }
    if (/^web\/src\/.*\.css$/.test(file)) {
      relevant = true;
      const need = whole ? { all: `${file}: named with no change` } : styleNeeds(file, before, after, lines);
      if ("all" in need) {
        full(need.all);
        break;
      }
      for (const classes of need.selectors) {
        for (const spec of specFiles) {
          // Every class the selector needs is written by something this spec ran.
          if (classes.every((name) => [...(writers(name) ?? [])].some((pair) => ran(entries(spec), pair)))) add(spec, `${short(file)}: .${classes.join(" .")}`);
        }
      }
      continue;
    }
    full(`${file}: not a script or stylesheet the map speaks for`);
  }
  if (result.full) {
    result.specs = specFiles;
  } else {
    // A report looks at a commit as if the map were recorded just before it.
    if (relevant && head === null) {
      // A spec the map has no entry for at its current text may run anything.
      for (const spec of specFiles) {
        const source = readFileSync(join(WEB, spec), "utf8");
        const known = entries(spec);
        if (!known.length) add(spec, "not in the map");
        else if (!known.some((e) => e.hash === hash(source))) add(spec, "changed since the map recorded it");
      }
    }
    result.specs = Object.keys(result.why).sort();
  }
  for (const spec of result.specs) {
    const known = entries(spec);
    result.tests += Math.max(0, ...known.map((e) => e.tests));
    result.seconds += Math.max(0, ...known.map((e) => e.seconds));
  }
  return result;
}

function totals(path = MAP) {
  const map = readMap(path) ?? new Map<string, Entry[]>();
  let tests = 0, seconds = 0;
  for (const entries of map.values()) {
    tests += Math.max(...entries.map((e) => e.tests));
    seconds += Math.max(...entries.map((e) => e.seconds));
  }
  return { specs: map.size, tests, seconds };
}

if (import.meta.main) {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "merge") merge(rest[0] ?? join(WEB, "test-results/impact"));
  else if (command === "select") {
    const [base, head, ...paths] = rest;
    if (!base) throw new Error("select BASE [HEAD|-] [PATH...]");
    console.log(JSON.stringify(select(base, !head || head === "-" ? null : head, paths)));
  } else if (command === "report") {
    const all = totals();
    console.log(`whole suite: ${all.specs} specs, ${all.tests} tests, ${(all.seconds / 60).toFixed(1)} min of test time`);
    // Each commit is replayed backwards, from it to its parent: the declarations it touched are
    // the same, and where its files have not changed since, the map names them as they were.
    for (const commit of rest) {
      const s = select(commit, `${commit}^`);
      const subject = git("log", "-1", "--format=%h %s", commit).trim().slice(0, 90);
      console.log(`\n${subject}\n  changed: ${s.changed.join(", ")}`);
      console.log(s.full ? `  runs everything: ${s.full}` : `  runs ${s.specs.length} specs, ${s.tests} tests, ${(s.seconds / 60).toFixed(1)} min of test time`);
      if (!s.full) for (const spec of s.specs.slice(0, 8)) console.log(`    ${spec}: ${s.why[spec].slice(0, 2).join("; ")}`);
      if (!s.full && s.specs.length > 8) console.log(`    … ${s.specs.length - 8} more`);
      // What an agent editing only the app's code would run.
      const app = s.changed.filter((f) => /^web\/src\//.test(f) && !NOTHING.some((re) => re.test(f)));
      if (app.length && app.length < s.changed.length) {
        const a = select(commit, `${commit}^`, app);
        console.log(a.full ? `  its web/src alone: everything: ${a.full}` : `  its web/src alone: ${a.specs.length} specs, ${a.tests} tests, ${(a.seconds / 60).toFixed(1)} min`);
      }
    }
  } else {
    console.error("bun scripts/impact.ts merge [DIR] | select BASE [HEAD] [PATH...] | report COMMIT...");
    process.exit(2);
  }
}
