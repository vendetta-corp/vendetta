// bun scripts/test.ts [VITEST ARGS...]: runs the Vitest suite (unit + dom) and records any failed
// test files in test-results-failed/vitest-last.json keyed by the arguments it was given.
// `--failed` runs only the files that failed in the last run of the same arguments (unsharded),
// or all of them when no failed list was recorded (e.g. a crash or timeout).
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";

const LAST = join("test-results-failed", "vitest-last.json");
const rawArgs = process.argv.slice(2);
const rerunFailed = rawArgs.includes("--failed");
let args = rawArgs.filter((arg) => arg !== "--failed");
const asked = args.join(" ");

const readLast = (): Record<string, string[]> => {
  try {
    return JSON.parse(readFileSync(LAST, "utf8")) as Record<string, string[]>;
  } catch {
    return {};
  }
};

const keepFailed = (failed: string[] | null) => {
  const { [asked]: _, ...others } = readLast();
  mkdirSync("test-results-failed", { recursive: true });
  writeFileSync(LAST, JSON.stringify(failed ? { ...others, [asked]: failed } : others));
};

const failedOnly = rerunFailed ? (readLast()[asked] ?? []) : [];
if (!failedOnly.length) keepFailed(null);
if (failedOnly.length) {
  // Unsharded: sharding a subset of failed files could skip some.
  args = [...args.filter((arg) => !arg.startsWith("--shard")), ...failedOnly];
  console.log(`vitest: running the ${failedOnly.length} file(s) that failed last time: ${failedOnly.join(" ")}`);
}

mkdirSync("test-results-failed", { recursive: true });
const report = join("test-results-failed", `vitest-report-${process.pid}.json`);
rmSync(report, { force: true });

const res = spawnSync(
  "node_modules/.bin/vitest",
  ["run", "--reporter=default", "--reporter=json", `--outputFile.json=${report}`, ...args],
  { stdio: "inherit" },
);

const code = res.status ?? (res.signal ? 1 : 1);
try {
  const parsed = JSON.parse(readFileSync(report, "utf8")) as {
    testResults?: Array<{ name: string; status: string }>;
  };
  const failed = (parsed.testResults ?? [])
    .filter((file) => file.status !== "passed")
    .map((file) => relative(process.cwd(), file.name))
    .filter(Boolean);
  keepFailed(code === 0 ? null : failed.length ? failed : null);
} catch {
  // No JSON report written (crash or signal): leave no list so a rerun runs all of it.
  if (code !== 0) keepFailed(null);
} finally {
  rmSync(report, { force: true });
}

process.exit(code);
