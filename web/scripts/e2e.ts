// bun scripts/e2e.ts [PLAYWRIGHT ARGS...]: the end-to-end suite as E2E_SHARDS (4) Playwright runs
// at once, `--shard i/N` each. Shard i (from 0) has its own mock, vite, and WebKit server, on the
// ports playwright.config.ts reads plus 100 * i, so shards share no mock state, and its own
// results folder and vite cache. Each output line names its shard; the exit code is the worst.
// `--shard` given, or E2E_SHARDS=1, runs Playwright once, as it is.
// E2E_IMPACT=1 records what each test ran and folds it into e2e/impact.jsonl (scripts/impact.ts).
import { spawn } from "node:child_process";
import { rmSync } from "node:fs";
import { createInterface } from "node:readline";
import { merge } from "./impact";

const args = process.argv.slice(2);
const shards = args.some((arg) => arg.startsWith("--shard")) ? 1 : Math.max(1, Number(process.env.E2E_SHARDS) || 4);
const port = (name: string, fallback: number) => Number(process.env[name]) || fallback;
const ports = { E2E_MOCK_PORT: port("E2E_MOCK_PORT", 8798), E2E_WEB_PORT: port("E2E_WEB_PORT", 5181), E2E_WEBKIT_PORT: port("E2E_WEBKIT_PORT", 8796) };

const impact = process.env.E2E_IMPACT ? (process.env.E2E_IMPACT_DIR ??= "test-results/impact") : null;
if (impact) rmSync(impact, { recursive: true, force: true });

const children = Array.from({ length: shards }, (_, i) => {
  const env: Record<string, string | undefined> = { ...process.env };
  const argv = ["test", ...args];
  if (shards > 1) {
    for (const [name, base] of Object.entries(ports)) env[name] = String(base + 100 * i);
    env.E2E_OUTPUT_DIR = `test-results/shard-${i + 1}`;
    env.VITE_CACHE_DIR = `node_modules/.vite-e2e-${i + 1}`;
    argv.push(`--shard=${i + 1}/${shards}`, "--pass-with-no-tests");
  }
  const child = spawn("node_modules/.bin/playwright", argv, { env, stdio: ["ignore", "pipe", "pipe"] });
  const tag = shards > 1 ? `[${i + 1}/${shards}] ` : "";
  for (const stream of [child.stdout, child.stderr]) {
    createInterface({ input: stream }).on("line", (line) => process.stdout.write(tag + line + "\n"));
  }
  return child;
});

// Stopping the runner stops every shard, whose servers stop with it (WebKit's removes its container).
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
  process.on(signal, () => {
    for (const child of children) if (child.exitCode === null) child.kill("SIGTERM");
  });
}

const codes = await Promise.all(children.map((child) =>
  new Promise<number>((resolve) => child.on("close", (code) => resolve(code ?? 1)))));
if (shards > 1) {
  const failed = codes.flatMap((code, i) => (code === 0 ? [] : [i + 1]));
  console.log(failed.length ? `e2e: shard ${failed.join(", ")} of ${shards} failed` : `e2e: all ${shards} shards passed`);
}
// Specs that failed keep their old entry; the rest are what this run ran.
if (impact) merge(impact);
process.exit(Math.max(0, ...codes));
