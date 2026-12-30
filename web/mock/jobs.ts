// Background jobs for `agent_jobs` requests, and the `/jobs` test control.
import type { J } from "./base";
import { out, setRunningJobs } from "./engine";
import { topics } from "./world";

/** A chat's jobs as the wire lists them, each with what opening it gives (`command`, `output`, …). */
const jobs: Record<string, J[]> = {};
/** Every request, in order. */
let asked: J[] = [];
/** How the next answers go: whole, as an agent whose harness has no words for them, or refused as a server that lacks the request. */
let how = "told";
/** Requests kept back, while they are. */
let holding: { ws: any; frame: J }[] | undefined;

/** Answers `agent_jobs {request, topic?, job?}` with `agent_jobs_result`. */
export function handleAgentJobs(ws: any, frame: J) {
  asked.push({ topic: frame.topic, ...(frame.job ? { job: frame.job } : {}) });
  if (holding) return void holding.push({ ws, frame });
  answer(ws, frame);
}

function answer(ws: any, frame: J) {
  if (how === "refused") return out(ws, JSON.stringify({ type: "error", code: "request", request: frame.type, id: frame.request ?? null, message: "Unsupported request" }));
  const list = jobs[String(frame.topic ?? "")] ?? [];
  const rows = list.map(({ id, kind, title, started_ms }) => (how === "told" ? { id, kind, title, started_ms } : { id, kind }));
  const open = how === "told" && list.find((job) => job.id === frame.job);
  const { id, command, command_truncated, output, output_truncated } = open || {};
  const reply = { jobs: rows, ...(how === "untold" ? { untold: true } : {}), ...(open ? { open: { id, command, command_truncated, output, output_truncated } } : {}) };
  out(ws, JSON.stringify({ type: "agent_jobs_result", request: frame.request, topic: frame.topic, jobs: reply }));
}

/** `/jobs?topic=&jobs=[…]&age={id: ms}&how=told|untold|refused`: a chat's background jobs change. `hold` keeps answers back, `release` gives them; `/jobs-asked`: every request so far. */
export function jobsRoute(url: URL): Response | undefined {
  if (url.pathname === "/jobs-asked") return Response.json(asked);
  if (url.pathname !== "/jobs") return undefined;
  how = url.searchParams.get("how") ?? how;
  if (url.searchParams.has("hold")) holding ??= [];
  if (url.searchParams.has("release")) {
    const held = holding ?? [];
    holding = undefined;
    for (const { ws, frame } of held) answer(ws, frame);
  }
  const topic = url.searchParams.get("topic");
  if (!topic) return new Response("set");
  if (!topics[topic]) return new Response("no such topic", { status: 404 });
  const age: Record<string, number> = JSON.parse(url.searchParams.get("age") ?? "{}");
  jobs[topic] = (JSON.parse(url.searchParams.get("jobs") ?? "[]") as J[]).map((job) => (age[job.id] !== undefined ? { ...job, started_ms: Date.now() - age[job.id] } : job));
  // Its count leaves out the subagents the chat lists.
  setRunningJobs(topic, jobs[topic].filter((job) => job.kind !== "subagent" || !topics[topic].subagents?.length).length);
  return new Response("set");
}

export function resetJobs() {
  for (const topic of Object.keys(jobs)) delete jobs[topic];
  asked = [];
  how = "told";
  holding = undefined;
}

/** The dev mock's: a test run whose output grows while it is watched, a dev server, a watcher. */
export function demoJobs(topic: string) {
  const at = Date.now();
  const suites = ["composer", "voice-notes", "queue", "strip", "transcript", "attachments", "reconnect", "drafts", "mentions", "pins", "search", "snooze"];
  let ran = 7;
  const output = () => ["$ playwright test --project chromium", "", "Running 184 tests using 4 workers", "", ...Array.from({ length: ran }, (_, n) => `  ✓ ${String(n + 1).padStart(3)} e2e/${suites[n % suites.length]}.spec.ts (${(1.1 + ((n * 7) % 23) / 10).toFixed(1)}s)`)].join("\n");
  jobs[topic] = [
    { id: "b1f4c2", kind: "command", title: "Run the browser tests", started_ms: at - 3 * 60_000 - 20_000, command: "cd web && bun run build && \\\n  bun run e2e -- --project chromium --workers 4", output: output() },
    { id: "b7a90d", kind: "server", title: "Start the preview server", started_ms: at - 41 * 60_000, command: "bun run dev --port 5173", output: "  VITE v7.3.0  ready in 412 ms\n\n  ➜  Local:   http://localhost:5173/\n" },
    { id: "b30e55", kind: "watcher", title: "Watch the build log for errors", started_ms: at - 9 * 60_000, command: "tail -F build.log | grep --line-buffered -E 'error|warning'", output: "" },
  ];
  const e2e = jobs[topic][0];
  setInterval(() => {
    if (ran < 184) ran += 1;
    e2e.output = output();
  }, 2500);
  setRunningJobs(topic, jobs[topic].length);
}
