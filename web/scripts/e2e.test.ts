// bun test scripts/e2e.test.ts: scripts/e2e.ts's `--failed`, against a stand-in Playwright that
// prints its arguments.
import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const script = join(import.meta.dir, "e2e.ts");

// A folder with a stand-in Playwright and the given .last-run.json files ({folder: [failed ids]}).
const run = (lastRuns: Record<string, string[]>, args: string[], old: string[] = []) => {
  const dir = mkdtempSync(join(tmpdir(), "vt-e2e-"));
  try {
    mkdirSync(join(dir, "node_modules/.bin"), { recursive: true });
    const playwright = join(dir, "node_modules/.bin/playwright");
    writeFileSync(playwright, '#!/bin/sh\necho "args: $*"\necho "e2e-count: 1"\n');
    chmodSync(playwright, 0o755);
    for (const [folder, failed] of Object.entries(lastRuns)) {
      mkdirSync(join(dir, folder), { recursive: true });
      const file = join(dir, folder, ".last-run.json");
      writeFileSync(file, JSON.stringify({ status: failed.length ? "failed" : "passed", failedTests: failed }));
      // A run from a day ago.
      if (old.includes(folder)) utimesSync(file, new Date(Date.now() - 86_400_000), new Date(Date.now() - 86_400_000));
    }
    const done = spawnSync("bun", [script, ...args], { cwd: dir, encoding: "utf8", env: { ...process.env, E2E_SHARDS: "" } });
    let written: unknown = null;
    try {
      written = JSON.parse(readFileSync(join(dir, "test-results/.last-run.json"), "utf8"));
    } catch {}
    return { code: done.status, lines: done.stdout.split("\n").filter((line) => line.includes("args: ")), written };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("--failed runs only the last run's failed tests, from every shard, once and unsharded", () => {
  const { code, lines, written } = run(
    { "test-results/shard-1": ["a"], "test-results/shard-2": [], "test-results/shard-3": ["b", "a"], "test-results": ["stale"] },
    ["--failed"],
    ["test-results"],
  );
  expect(code).toBe(0);
  expect(lines).toEqual(["args: test --last-failed"]);
  expect(written).toEqual({ status: "failed", failedTests: ["a", "b"] });
});

test("--failed with no failure recorded runs the whole suite, sharded", () => {
  const { lines } = run({ "test-results/shard-1": [] }, ["--failed"]);
  expect(lines.length).toBe(4);
  expect(lines.every((line) => line.includes("--shard=") && !line.includes("--failed") && !line.includes("--last-failed"))).toBe(true);
});

test("without --failed the suite runs sharded whatever failed before", () => {
  const { lines } = run({ "test-results/shard-1": ["a"] }, []);
  expect(lines.length).toBe(4);
  expect(lines.some((line) => line.includes("--last-failed"))).toBe(false);
});
