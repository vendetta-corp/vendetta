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
import { type Statement, holder, lineOf, statements, withHolders } from "./impact-ast";

const WEB = join(dirname(new URL(import.meta.url).pathname), "..");
const ROOT = join(WEB, "..");
const MAP = join(WEB, "e2e/impact.jsonl");

export type Entry = {
  spec: string; // e2e/x.spec.ts
  hash: string; // of the spec's text when it ran
  tests: number;
  seconds: number;
  projects: string[];
  ran: Record<string, string[]>; // repo path -> top-level declarations run ("" for code outside one)
};

// What the map cannot speak for: every spec runs.
const EVERYTHING = [
  /^web\/(playwright\.config\.ts|vite\.config\.ts|tsconfig\.json|index\.html|package\.json|bun\.lock)$/,
  /^web\/e2e\/(?!.*\.spec\.ts$)/, // helpers.ts, impact.ts, the map itself
  /^web\/mock\/(impact\.ts|fixtures\/)/,
  /^web\/scripts\/(e2e\.ts|impact[^/]*\.ts|kit\.sh|webkit-server\.sh)$/,
  /^web\/public\//,
  /^crates\/(kit|app-wire)\//,
];
// What no spec runs.
const NOTHING = [/^web\/src\/.*\.test\.ts$/, /^web\/src\/test\//, /^web\/scripts\/(live|shots)\.ts$/, /^web\/\.hallmark\//, /(^|\/)\.gitignore$/, /\.md$/];

function git(...args: string[]): string {
  return execFileSync("git", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });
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
    JSON.stringify({ spec: EVERY, ran: group(every) }),
  ];
  for (const spec of specs) {
    for (const entry of map.get(spec)!) lines.push(JSON.stringify({ ...entry, ran: group([...pairs(entry)].filter((pair) => !shared.has(pair))) }));
  }
  writeFileSync(path, lines.join("\n") + "\n");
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
    const entry: Entry = {
      spec,
      hash: hash(source),
      tests: records.length,
      seconds: Math.round(records.reduce((sum, r) => sum + r.ms, 0) / 1000),
      projects: [...new Set(records.map((r) => r.project))].sort(),
      ran: Object.fromEntries(Object.keys(ran).sort().map((file) => [file, [...ran[file]].sort()])),
    };
    const old = map.get(spec);
    // Only what changed rewrites a line, so a passing run of the same code leaves the map as it was.
    const same = old?.length === 1 && JSON.stringify({ ...old[0], seconds: 0 }) === JSON.stringify({ ...entry, seconds: 0 });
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
function users(re: RegExp, load: "file" | "all", skip: (path: string, unit: Statement) => boolean = () => false): Set<string> | string {
  const out = new Set<string>();
  for (const { path, text: source } of webSources()) {
    if (!re.test(source)) continue;
    const units = unitsOf(path, source);
    if (!units) return `${path} does not parse`;
    const line = lineOf(source);
    for (const match of source.matchAll(new RegExp(re.source, "g"))) {
      const unit = holder(units, line(match.index! + (match[1]?.length ?? 0)));
      if (!unit || unit.kind === "inert" || skip(path, unit)) continue;
      if (unit.kind === "code" && unit.name) out.add(`${path}#${unit.name}`);
      else if (load === "file") out.add(`${path}#*`);
      else return `${path}:${line(match.index!)} reads it as the module loads`;
    }
  }
  return out;
}

/** What a script's change needs: every spec, or the specs that ran these declarations. */
function scriptNeeds(path: string, before: string | null, after: string | null, lines: { old: number[]; new: number[] }): Need {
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
      const owner = withHolders(s.name)[1];
      if (owner && existed.has(owner)) pairs.add(`${path}#${owner}`);
      return null;
    }
    if (s.kind === "code" && s.name) {
      pairs.add(`${path}#${s.name}`);
      return null;
    }
    if (!s.name) return `${path}:${line} runs as the module loads`;
    // A constant: what reads it. Unexported, its own module's declarations; exported, anyone's.
    if (read.has(s.name)) return null;
    read.add(s.name);
    const name = new RegExp(`(^|[^\\w$.])${escape(s.name)}(?![\\w$])`);
    const readers = users(name, "all", (file, unit) => (file === path && unit.name === s.name) || (!s.exported && file !== path));
    if (typeof readers === "string") return `${path}:${line}: ${s.name}, which ${readers}`;
    for (const pair of readers) pairs.add(pair);
    return null;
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
function rules(css: string): Rule[] {
  const clean = css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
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

let sources: { path: string; text: string }[] | null = null;
function webSources(): { path: string; text: string }[] {
  if (sources) return sources;
  const files = git("ls-files", "--cached", "--others", "--exclude-standard", "web/src", "web/mock").split("\n")
    .filter((f) => /\.(ts|tsx)$/.test(f) && f !== "web/mock/impact.ts" && !NOTHING.some((re) => re.test(f)));
  sources = files.flatMap((path) => {
    const t = text(null, path);
    return t === null ? [] : [{ path, text: t }];
  });
  return sources;
}

/** The declarations that write a class: as a whole word, or as a template's literal part ("row--${state}" for "row--running"). */
function writers(name: string): Set<string> | null {
  const found = new Set<string>();
  const add = (re: RegExp) => {
    const pairs = users(re, "file");
    if (typeof pairs !== "string") for (const pair of pairs) found.add(pair);
  };
  add(new RegExp(`(^|[^\\w-])${escape(name)}(?![\\w-])`));
  const dash = name.lastIndexOf("-");
  if (dash > 0) add(new RegExp(`(^|[^\\w-])${escape(name.slice(0, dash + 1))}\\$\\{`));
  return found.size ? found : null;
}

/** What a stylesheet's change needs: every spec, or per changed selector the classes a spec must have written. */
function styleNeeds(path: string, before: string | null, after: string | null, lines: { old: number[]; new: number[] }): { all: string } | { selectors: string[][] } {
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
    const rows = css.split("\n");
    for (const line of changed) {
      const row = rows[line - 1]?.trim() ?? "";
      if (row && !row.startsWith("/*") && !row.startsWith("*") && !blocks.some((b) => b.start <= line && line <= b.end)) return { all: `${path}:${line}: ${row.slice(0, 40)}` };
    }
  }
  return { selectors: needs };
}

/** Per selector of a rule, the classes it needs; or why it needs every spec. */
function selectorNeeds(prelude: string): string | string[][] {
  const out: string[][] = [];
  for (const selector of splitList(prelude)) {
    const classes = classesOf(selector);
    if (!classes) return `"${selector}" needs no class`;
    for (const name of classes) {
      const files = writers(name);
      if (!files) return `no source writes .${name}`;
    }
    out.push(classes);
  }
  return out;
}

/** Whether a spec ran "file#Declaration", or anything in the file for "file#*". */
function ran(entries: Entry[], pair: string) {
  const at = pair.indexOf("#");
  const file = pair.slice(0, at), decl = pair.slice(at + 1);
  return entries.some((e) => (decl === "*" ? (e.ran[file]?.length ?? 0) > 0 : e.ran[file]?.includes(decl)));
}

const short = (pair: string) => pair.replace(/^web\//, "");

export function select(base: string, head: string | null, only?: string[], path = MAP): Selection {
  const map = readMap(path);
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
    if (relevant) {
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
    for (const commit of rest) {
      const s = select(`${commit}^`, commit);
      const subject = git("log", "-1", "--format=%h %s", commit).trim().slice(0, 90);
      console.log(`\n${subject}\n  changed: ${s.changed.join(", ")}`);
      console.log(s.full ? `  runs everything: ${s.full}` : `  runs ${s.specs.length} specs, ${s.tests} tests, ${(s.seconds / 60).toFixed(1)} min of test time`);
      if (!s.full) for (const spec of s.specs) console.log(`    ${spec}: ${s.why[spec].slice(0, 2).join("; ")}`);
    }
  } else {
    console.error("bun scripts/impact.ts merge [DIR] | select BASE [HEAD] [PATH...] | report COMMIT...");
    process.exit(2);
  }
}
