// bun scripts/e2e.ts [PLAYWRIGHT ARGS...]: the end-to-end suite as E2E_SHARDS (4) Playwright runs
// at once, `--shard i/N` each. Shard i (from 0) has its own mock, vite, and WebKit server, on the
// ports playwright.config.ts reads plus 100 * i, so shards share no mock state, and its own
// results folder and vite cache. Each output line names its shard; the exit code is the worst.
// `--shard` given, or E2E_SHARDS=1, runs Playwright once, as it is.
// E2E_IMPACT=1 records what each test ran and folds it into e2e/impact.jsonl (scripts/impact.ts).
// The run stops, failing, after VENDETTA_TEST_E2E_MS (90 minutes). Each failed test's folder
// (error context, trace) is copied to test-results-failed/TIME/, so a rerun keeps it.
// `--failed` runs once, unsharded, only the tests that failed in the last run of the same arguments
// (test-results-failed/last.json), or all of them when it names none: the rerun of a failed check.
import { spawn, type ChildProcess } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

if (!existsSync("node_modules/.bin/playwright")) {
  console.error("e2e: web dependencies are not installed: run `bun install --frozen-lockfile` in web/");
  process.exit(1);
}

let children: ChildProcess[] = [];
const closed = new Map<ChildProcess, Promise<number>>();
// Stops every shard, whose servers stop with them (WebKit's removes its container), then
// exits with `code`, at once if a shard does not stop within 30 s.
let stopping = false;
const stop = (code: number) => {
  if (stopping) return;
  stopping = true;
  for (const child of children) if (child.exitCode === null && child.signalCode === null) child.kill("SIGINT");
  setTimeout(() => {
    for (const child of children) if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    process.exit(code);
  }, 30_000).unref();
  Promise.all(children.map((child) => closed.get(child))).then(() => process.exit(code));
};
// Bun spins at full CPU instead of exiting on an uncaught error while shards are awaited.
process.on("uncaughtException", (error) => {
  console.error("e2e:", error);
  stop(1);
});
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) process.on(signal, () => stop(1));
const limit = Number(process.env.VENDETTA_TEST_E2E_MS) || 90 * 60_000;
setTimeout(() => {
  console.log(`e2e: still running after ${Math.round(limit / 1000)} s (VENDETTA_TEST_E2E_MS); stopping`);
  stop(1);
}, limit).unref();

let args = process.argv.slice(2).filter((arg) => arg !== "--failed");
// The failed tests of the last run of each set of arguments: a check run between another and its rerun
// empties Playwright's own .last-run.json files.
const LAST = join("test-results-failed", "last.json");
const asked = args.join(" ");
const readFailed = (file: string): unknown => {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch {
    return null;
  }
};
const lastRuns = () => (readFailed(LAST) ?? {}) as Record<string, string[]>;
// null: how the run ended is not known.
const keepFailed = (failed: string[] | null) => {
  const { [asked]: _, ...others } = lastRuns();
  mkdirSync("test-results-failed", { recursive: true });
  writeFileSync(LAST, JSON.stringify(failed ? { ...others, [asked]: failed } : others));
};
const failedOnly = process.argv.includes("--failed") ? (lastRuns()[asked] ?? []) : [];
// One that ends halfway leaves no list, so its rerun runs all of it.
if (!failedOnly.length) keepFailed(null);
if (failedOnly.length) {
  mkdirSync("test-results", { recursive: true });
  // Which Playwright's --last-failed reads.
  writeFileSync(join("test-results", ".last-run.json"), JSON.stringify({ status: "failed", failedTests: failedOnly }));
  // Unsharded: a part of the failed ones would leave some out.
  args = [...args.filter((arg) => !arg.startsWith("--shard=")), "--last-failed"];
  console.log(`e2e: running the ${failedOnly.length} test(s) that failed last time`);
}
const shards = failedOnly.length || args.some((arg) => arg.startsWith("--shard")) ? 1 : Math.max(1, Number(process.env.E2E_SHARDS) || 4);
const port = (name: string, fallback: number) => Number(process.env[name]) || fallback;
const ports = { E2E_MOCK_PORT: port("E2E_MOCK_PORT", 8798), E2E_WEB_PORT: port("E2E_WEB_PORT", 5181), E2E_WEBKIT_PORT: port("E2E_WEBKIT_PORT", 8796) };

const impact = process.env.E2E_IMPACT ? (process.env.E2E_IMPACT_DIR ??= "test-results/impact") : null;
if (impact) rmSync(impact, { recursive: true, force: true });

let tests = 0;
children = Array.from({ length: shards }, (_, i) => {
  const env: Record<string, string | undefined> = { ...process.env, E2E_COUNT: "1" };
  const argv = ["test", ...args];
  if (shards > 1) {
    for (const [name, base] of Object.entries(ports)) env[name] = String(base + 100 * i);
    env.E2E_OUTPUT_DIR = `test-results/shard-${i + 1}`;
    env.VITE_CACHE_DIR = `node_modules/.vite-e2e-${i + 1}`;
    argv.push(`--shard=${i + 1}/${shards}`, "--pass-with-no-tests");
  }
  const child = spawn("node_modules/.bin/playwright", argv, { env, stdio: ["ignore", "pipe", "pipe"] });
  closed.set(child, new Promise<number>((resolve) => {
    child.on("error", (error) => console.error(`e2e: shard ${i + 1}: ${error.message}`));
    // A shard that could not start closes with a negative errno.
    child.on("close", (code) => resolve(code === null || code < 0 ? 1 : code));
  }));
  const tag = shards > 1 ? `[${i + 1}/${shards}] ` : "";
  for (const stream of [child.stdout, child.stderr]) {
    createInterface({ input: stream }).on("line", (line) => {
      const count = /^e2e-count: (\d+)$/.exec(line);
      if (count) tests += Number(count[1]);
      else process.stdout.write(tag + line + "\n");
    });
  }
  return child;
});

const codes = await Promise.all(children.map((child) => closed.get(child)!));
if (stopping) await new Promise(() => {});
const ran = children.map((_, i) => readFailed(join("test-results", shards > 1 ? `shard-${i + 1}` : "", ".last-run.json")) as { failedTests?: string[] } | null);
// A shard that failed and names no test did not get to its end.
keepFailed(ran.some((run, i) => codes[i] !== 0 && !run?.failedTests?.length) ? null : [...new Set(ran.flatMap((run, i) => (codes[i] === 0 ? [] : run!.failedTests!)))]);
// Each shard passes with no tests, so a selection that matches none would pass whole.
const none = codes.every((code) => code === 0) && tests === 0;
if (none) console.log(`e2e: no test matches ${args.length ? args.join(" ") : "the suite"}; failing`);
else if (shards > 1) {
  const failed = codes.flatMap((code, i) => (code === 0 ? [] : [i + 1]));
  console.log(failed.length ? `e2e: shard ${failed.join(", ")} of ${shards} failed` : `e2e: all ${shards} shards passed`);
}
// Playwright empties its results folder as a run starts: keep the failed tests' folders.
const failures = (dir: string): string[] => existsSync(dir)
  ? readdirSync(dir, { withFileTypes: true }).flatMap((entry) => !entry.isDirectory() ? []
    : existsSync(join(dir, entry.name, "error-context.md")) ? [join(dir, entry.name)] : failures(join(dir, entry.name)))
  : [];
// Only this run's folders: a sharded run leaves test-results/ itself as it was.
const kept = (shards > 1 ? children.flatMap((_, i) => failures(`test-results/shard-${i + 1}`)) : failures("test-results"))
  .filter((dir) => !dir.startsWith(join("test-results", "impact")));
if (kept.length) {
  const to = join("test-results-failed", new Date().toISOString().replace(/[:.]/g, "-"));
  for (const dir of kept) cpSync(dir, join(to, dir.slice("test-results/".length)), { recursive: true });
  console.log(`e2e: the failed tests' output is kept in web/${to}`);
}
// Specs that failed keep their old entry; the rest are what this run ran.
if (impact) (await import("./impact")).merge(impact);
process.exit(Math.max(none ? 1 : 0, ...codes));
