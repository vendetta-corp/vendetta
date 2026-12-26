// Tasks and schedules: the `task` and `schedule` requests.

import { type J, newId, now } from "./base";
import { later, out } from "./engine";
import { custom } from "./custom";
import { silentWorker } from "./fleet";
import { keyOf, schedulerRunning, schedules, setSchedulerRunning, setSchedules, tasks } from "./world";

/** The scheduler's next run and cron in words, as its status reports them. */
export function timing(record: J): J {
  const s = record.schedule;
  const words: Record<string, string> = { "0 9 * * *": "Every day at 09:00", "30 7 * * 1-5": "Weekdays at 07:30", "0 3 * * *": "Every day at 03:00", "0 9 * * 1": "Mondays at 09:00" };
  const next = s.enabled && !record.recovery_needed ? (s.cron ? new Date(now + 3 * 3_600_000).toISOString() : record.last_claimed_at === s.at ? null : s.at) : null;
  const { ran: _ran, ...status } = record;
  return { ...status, next_run: next, description: s.cron ? words[s.cron] ?? null : null, ...custom.timing?.(record) };
}

/** A schedule's config as `create` and `update` take it, stored as the scheduler stores it; or why the scheduler refuses it. */
function scheduleFrom(args: J, previous?: J): J | string {
  if ([args.cron, args.at, args.on_demand === true].filter(Boolean).length !== 1) return "Choose exactly one of --cron, --at, and --on-demand";
  if ([args.new === true, args.reuse === true, !!args.session_id].filter(Boolean).length !== 1) return "Choose exactly one of --new, --reuse, and --session-id";
  const provider = args.provider ?? (args.session_id ? undefined : "claude");
  if (!provider) return "Provider is required for an existing conversation";
  if (args.reuse && !["omp", "codex", "claude"].includes(provider)) return "Only omp, Codex, and Claude Code schedules can reuse their agent";
  const { new: _new, on_demand: _demand, reuse, ...rest } = args;
  const schedule: J = { ...rest, provider, session_id: args.session_id ?? null, enabled: previous?.schedule.enabled ?? true };
  if (reuse) schedule.reuse = true;
  const record: J = { ...(previous ?? { recovery_needed: false }), schedule };
  // Another provider, folder, or target forgets the agent a reusing schedule remembered.
  const kept = previous?.conversation && reuse && previous.schedule.reuse && previous.schedule.provider === provider && previous.schedule.cwd === args.cwd;
  if (!kept) delete record.conversation;
  return record;
}

export function handleTask(ws: any, frame: J) {
  const { id: taskId, expected_hash, patch } = frame.args ?? {};
  let task = tasks.find((t) => t.id === taskId);
  if (taskId && task && expected_hash !== task.hash) {
    return out(ws, JSON.stringify({ type: "task_result", request: frame.request, action: "mutate", ok: false, uncertain: false, message: "conflict: expected_hash does not match" }));
  }
  if (!task) {
    task = { id: "task-" + newId(), status: "open", priority: "normal" };
    tasks.push(task);
  }
  Object.assign(task, patch);
  for (const k of Object.keys(patch)) if (patch[k] === null) delete task[k];
  task.hash = "h" + newId();
  return setTimeout(() => out(ws, JSON.stringify({ type: "task_result", request: frame.request, action: "mutate", ok: true, value: { id: task!.id, hash: task!.hash } })), 300);
}

export function handleSchedule(ws: any, frame: J) {
  const args = frame.args ?? {};
  const ok = (value: J = {}) => setTimeout(() => out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: true, value })), 300);
  const find = () => schedules.find((s) => s.schedule.id === args.id);
  switch (frame.action) {
    case "list":
      return ok({ running: schedulerRunning, schedules: schedules.map(timing) });
    case "preview": {
      if (!args.cron && !args.at) return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: "preview", ok: false, uncertain: false, message: "Nothing to preview: give cron or at" }));
      if (args.cron && args.cron.trim().split(/\s+/).length !== 5) {
        return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: "preview", ok: false, uncertain: false, message: "Use five numeric fields: minute hour day month weekday" }));
      }
      return ok({ next_run: new Date(now + 3_600_000).toISOString(), description: args.cron === "0 9 * * *" ? "Every day at 09:00" : null });
    }
    case "history":
      if (custom.scheduleHistory?.(args.id)) return ok({ history: custom.scheduleHistory(args.id) });
      // Every run but those made here since is the silent worker's.
      if (silentWorker()) return ok({ history: find()?.ran ?? [], missing: [`${silentWorker()} did not answer; the runs it keeps are missing. It did not answer in time.`] });
      return ok({
        history: [
          // A reusing schedule's runs: one a webhook ran, and one that found its agent deleted and started another.
          ...(find()?.schedule.reuse
            ? [
                { id: args.id, occurrence: "minute:7", status: "submitted", started_ms: now - 50 * 3_600_000, finished_ms: now - 50 * 3_600_000 + 3000, receipt: { action: "new", tmux_session: find()!.schedule.tmux_session, replaced: { session_id: "sess-old", reason: "deleted" } } },
                { id: args.id, occurrence: "webhook:deploy:run-7", status: "submitted", started_ms: now - 40 * 3_600_000, finished_ms: now - 40 * 3_600_000 + 2000, receipt: { action: "prompted", tmux_session: find()!.schedule.tmux_session } },
              ]
            : []),
          { id: args.id, occurrence: "minute:1", status: "succeeded", started_ms: now - 30 * 3_600_000, finished_ms: now - 30 * 3_600_000 + 4000, receipt: { tmux_session: schedules.find((r) => r.schedule.id === args.id)?.schedule.tmux_session ?? "vendetta" }, topic: "t4" },
          { id: args.id, occurrence: "manual-1", status: "failed", started_ms: now - 6 * 3_600_000, finished_ms: now - 6 * 3_600_000 + 2000, error: "The project session is gone" },
          ...(find()?.ran ?? []),
        ],
      });
    case "create":
    case "update": {
      const refuse = (message: string) => out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message }));
      const previous = find();
      if (frame.action === "create" && previous) return refuse("Schedule ID already exists");
      if (frame.action === "update" && !previous) return refuse("Schedule ID not found");
      if (previous?.schedule.source) return refuse("read_only: its project's vendetta.toml declares it; edit the file");
      if (String(args.id ?? "").startsWith("file-")) return refuse("Schedule IDs starting with file- are the project files'");
      const record = scheduleFrom(args, previous);
      if (typeof record === "string") return refuse(record);
      setSchedules(previous ? schedules.map((r) => (r === previous ? record : r)) : [...schedules, record]);
      return ok();
    }
    case "enable":
      find()!.schedule.enabled = true;
      if (args.acknowledge_uncertain) find()!.recovery_needed = false;
      return ok();
    case "disable":
      find()!.schedule.enabled = false;
      return ok();
    case "run": {
      // A reusing schedule's first run starts its agent, which it remembers; here Product photos' conversation stands in for it.
      const record = find();
      if (record?.schedule.reuse && !record.conversation) {
        later(() => (record.conversation = { provider: record.schedule.provider, session_id: `sess-${record.schedule.id}`, conversation_key: keyOf("t5"), since_ms: Date.now() }), 1000);
      }
      const started = Date.now();
      return setTimeout(() => {
        if (record) {
          (record.ran ??= []).push({ id: args.id, occurrence: `manual-${started}`, status: "submitted", started_ms: started, finished_ms: Date.now(), receipt: { action: "prompted", tmux_session: record.schedule.tmux_session } });
          record.last_outcome = { status: "submitted", at_ms: started, occurrence: `manual-${started}` };
        }
        ok({ status: "submitted" });
      }, 1500);
    }
    case "delete":
      if (find()?.schedule.source) return out(ws, JSON.stringify({ type: "schedule_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message: "read_only: its project's vendetta.toml declares it; edit the file" }));
      setSchedules(schedules.filter((s) => s.schedule.id !== args.id));
      return ok();
    case "start":
      setSchedulerRunning(true);
      return ok();
  }
  return;
}
