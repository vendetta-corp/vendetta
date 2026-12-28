// bun test scripts/e2e.test.ts: scripts/e2e.ts's `--failed`, against a stand-in Playwright that
// prints its arguments and fails the tests it is told to.
import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const script = join(import.meta.dir, "e2e.ts");

// Runs the script once for each of `runs`, in one folder with a stand-in Playwright: its arguments and the tests
// each of its shards fails (null: it dies before it names any).
const run = (...runs: { args: string[]; fails?: (string[] | null)[] }[]) => {
  const dir = mkdtempSync(join(tmpdir(), "vt-e2e-"));
  try {
    mkdirSync(join(dir, "node_modules/.bin"), { recursive: true });
    const playwright = join(dir, "node_modules/.bin/playwright");
    writeFileSync(playwright, `#!/usr/bin/env bun
const { mkdirSync, readFileSync, rmSync, writeFileSync } = require("node:fs");
const args = process.argv.slice(2);
const out = process.env.E2E_OUTPUT_DIR ?? "test-results";
const shard = Number(/--shard=(\\d+)/.exec(args.join(" "))?.[1] ?? 1);
const failed = JSON.parse(process.env.FAILS)[shard - 1];
const again = args.includes("--last-failed") ? " " + JSON.parse(readFileSync(out + "/.last-run.json", "utf8")).failedTests : "";
console.log("args: " + args.join(" ") + again + "\\ne2e-count: 1");
mkdirSync(out, { recursive: true });
rmSync(out + "/.last-run.json", { force: true });
if (failed !== null) writeFileSync(out + "/.last-run.json", JSON.stringify({ status: "", failedTests: failed ?? [] }));
process.exit(failed === null || failed?.length ? 1 : 0);
`);
    chmodSync(playwright, 0o755);
    return runs.map(({ args, fails = [] }) => {
      const env = { ...process.env, E2E_SHARDS: "", E2E_OUTPUT_DIR: undefined, FAILS: JSON.stringify(fails) };
      const done = spawnSync("bun", [script, ...args], { cwd: dir, encoding: "utf8", env });
      return { code: done.status, lines: done.stdout.split("\n").flatMap((line) => line.split("args: ")[1] ?? []) };
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

const whole = (lines: string[]) => {
  expect(lines.length).toBe(4);
  expect(lines.every((line) => line.includes("--shard=") && !line.includes("failed"))).toBe(true);
};

test("--failed runs only the last run's failed tests, from every shard, once and unsharded", () => {
  const [first, again] = run({ args: [], fails: [["a"], [], ["b", "a"]] }, { args: ["--failed"] });
  expect(first!.code).toBe(1);
  expect(again).toEqual({ code: 0, lines: ["test --last-failed a,b"] });
});

test("another check run in between leaves the list as it was, and has its own", () => {
  const spec = ["e2e/x.spec.ts", "--project=chrome"];
  const ran = run({ args: [], fails: [["a"]] }, { args: spec, fails: [["x"]] }, { args: spec }, { args: ["--failed"] });
  expect(ran.at(-1)!.lines).toEqual(["test --last-failed a"]);
  const other = run({ args: spec, fails: [["x"]] }, { args: [] }, { args: [...spec, "--failed"] });
  expect(other.at(-1)!.lines).toEqual(["test e2e/x.spec.ts --project=chrome --last-failed x"]);
});

test("a shard's failed tests run again unsharded, by its own arguments", () => {
  const part = (k: number) => ["e2e/x.spec.ts", `--shard=${k}/4`];
  const ran = run({ args: part(3), fails: [null, null, ["x"]] }, { args: part(4) }, { args: [...part(3), "--failed"] });
  expect(ran.at(-1)!.lines).toEqual(["test e2e/x.spec.ts --last-failed x"]);
});

test("a rerun that fails leaves what it failed", () => {
  const ran = run({ args: [], fails: [["a", "b"]] }, { args: ["--failed"], fails: [["b"]] }, { args: ["--failed"] });
  expect(ran.at(-1)!.lines).toEqual(["test --last-failed b"]);
});

test("--failed runs the whole suite, sharded, where none failed or a shard died", () => {
  whole(run({ args: ["--failed"] })[0]!.lines);
  whole(run({ args: [] }, { args: ["--failed"] })[1]!.lines);
  whole(run({ args: [], fails: [["a"]] }, { args: [], fails: [["a"], null] }, { args: ["--failed"] })[2]!.lines);
});

test("without --failed the suite runs sharded whatever failed before", () => {
  whole(run({ args: [], fails: [["a"]] }, { args: [] })[1]!.lines);
});
