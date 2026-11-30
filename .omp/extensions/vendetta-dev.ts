// This repository's development hooks for omp: the same checker Claude's and
// Codex's hooks run (scripts/dev-hooks/check.py). A build or test outside
// tests/slot is refused; a turn ending with files this session edited left
// uncommitted goes back once. Any failure of the checker is silent.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";
import type { ExtensionAPI } from "@oh-my-pi/pi-coding-agent";

function checker(cwd: string): string | null {
  const top = spawnSync("git", ["-C", cwd, "rev-parse", "--show-toplevel"], { encoding: "utf8" });
  if (top.status !== 0) return null;
  const script = join(top.stdout.trim(), "scripts/dev-hooks/check.py");
  return existsSync(script) ? script : null;
}

function ask(cwd: string, args: string[], input = ""): any {
  const script = checker(cwd);
  if (!script) return null;
  const done = spawnSync("python3", [script, ...args], { input, encoding: "utf8", timeout: 20_000 });
  try { return JSON.parse(done.stdout); } catch { return null; }
}

export default function vendettaDev(pi: ExtensionAPI) {
  const edited = new Set<string>();
  pi.on("tool_call", async (event: any, ctx: any) => {
    if (event.toolName === "bash" && typeof event.input?.command === "string") {
      const refuse = ask(ctx.cwd, ["command"], event.input.command)?.refuse;
      if (typeof refuse === "string" && refuse) return { block: true, reason: refuse };
    }
    if (event.toolName === "write" || event.toolName === "edit") {
      const named = [event.input?.path, event.input?.file_path].find((value) => typeof value === "string");
      if (named) edited.add(isAbsolute(named) ? named : resolve(ctx.cwd, named));
    }
  });
  pi.on("session_stop", async (event: any, ctx: any) => {
    if (event.stop_hook_active || !edited.size) return;
    const notice = ask(ctx.cwd, ["dirty", ctx.cwd, ...edited])?.notice;
    if (typeof notice === "string" && notice) return { decision: "block", reason: notice };
  });
}
