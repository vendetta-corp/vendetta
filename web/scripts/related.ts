// bun scripts/related.ts [SRC_FILE...]: the gate's web unit tests, on at most four workers.
// Runs the Node unit tests (`*.test.ts`) importing the given files (`vitest related`), or all of them
// with none. Also runs the app-rendering tests (`*.test.tsx`) that changed themselves, import a changed
// file directly, or transitively render it — ordered by import distance and capped at MAX_DOM so the
// gate stays under a minute of test time (the rest run nightly in `bun run test`).
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const MAX_DOM = Number(process.env.VENDETTA_RELATED_DOM_MAX) || 8;
const IMPORT_RE = /(?:import|export)\s+(?:[^'"]*?\s+from\s+)?["'](\.[^"']+)["']|import\(\s*["'](\.[^"']+)["']\s*\)/g;

export function walkSrc(root: string): string[] {
  const out: string[] = [];
  const visit = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) out.push(full);
    }
  };
  visit(root);
  return out;
}

function resolveImport(fromFile: string, spec: string): string | null {
  const base = resolve(dirname(fromFile), spec);
  const candidates = [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    base.replace(/\.js$/, ".ts"),
    base.replace(/\.js$/, ".tsx"),
    join(base, "index.ts"),
    join(base, "index.tsx"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate) && (candidate.endsWith(".ts") || candidate.endsWith(".tsx"))) return candidate;
  }
  return null;
}

export function relatedDomTests(webDir: string, changed: string[], maxDom = MAX_DOM): { selected: string[]; total: number } {
  const srcRoot = resolve(webDir, "src");
  if (!existsSync(srcRoot) || changed.length === 0) return { selected: [], total: 0 };

  const files = walkSrc(srcRoot);
  const importers = new Map<string, Set<string>>();
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    IMPORT_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = IMPORT_RE.exec(text)) !== null) {
      const target = resolveImport(file, match[1] ?? match[2]);
      if (!target) continue;
      let set = importers.get(target);
      if (!set) {
        set = new Set();
        importers.set(target, set);
      }
      set.add(file);
    }
  }

  const dist = new Map<string, number>();
  const queue: string[] = [];
  for (const file of changed) {
    const abs = resolve(webDir, file);
    if (existsSync(abs) && !dist.has(abs)) {
      dist.set(abs, 0);
      queue.push(abs);
    }
  }
  for (let i = 0; i < queue.length; i++) {
    const current = queue[i];
    const nextDist = dist.get(current)! + 1;
    for (const parent of importers.get(current) ?? []) {
      if (!dist.has(parent)) {
        dist.set(parent, nextDist);
        queue.push(parent);
      }
    }
  }

  const found = [...dist.entries()]
    .filter(([file]) => file.endsWith(".test.tsx"))
    .sort(([a, da], [b, db]) => da - db || a.localeCompare(b))
    .map(([file, d]) => ({ rel: relative(webDir, file).replaceAll("\\", "/"), d }));

  // Always include directly changed *.test.tsx files; fill up to maxDom with closest importers.
  const direct = found.filter((item) => item.d === 0).map((item) => item.rel);
  const transitive = found.filter((item) => item.d > 0).map((item) => item.rel);
  const selected = [...direct, ...transitive.slice(0, Math.max(0, maxDom - direct.length))];
  return { selected, total: found.length };
}

function runVitest(argv: string[]): number {
  const res = spawnSync("node_modules/.bin/vitest", argv, { stdio: "inherit" });
  return res.status ?? 1;
}

if (import.meta.main) {
  const files = process.argv.slice(2);
  if (files.length === 0) {
    process.exit(runVitest(["run", "--project", "unit", "--maxWorkers=4"]));
  }
  const unitCode = runVitest(["related", "--run", "--project", "unit", "--passWithNoTests", "--maxWorkers=4", ...files]);
  if (unitCode !== 0) process.exit(unitCode);

  const { selected, total } = relatedDomTests(process.cwd(), files);
  if (selected.length === 0) process.exit(0);
  if (total > selected.length) {
    console.log(`related: running ${selected.length} of ${total} related *.test.tsx files (remaining ${total - selected.length} run nightly)`);
  }
  process.exit(runVitest(["run", "--project", "dom", "--maxWorkers=4", ...selected]));
}
