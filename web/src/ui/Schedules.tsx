// Vendetta's native schedules. Failed or uncertain runs block a schedule until
// the owner checks the agent and starts it again; nothing is retried.
import { ChevronRight, Pencil, Play, Plus, RotateCw, Trash2 } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { type RunStatus, type Schedule, type ScheduleConversation, type ScheduleRun, type ScheduleTarget, type TimingPreview, missingRuns, once, parseRuns, runLabel, scheduleConfig, scheduleName, scheduleOn, target, targetLabel, targetProviders } from "../kit/schedules";
import { dayString, formatDay, formatMoment, formatTime, localZone, otherClock, stamp } from "../kit/time";
import { shortPath } from "../kit/launch";
import { routePath, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, ProviderIcon, RuledRow, RuledTable, SectionLabel, Segmented, SkeletonRows, Spinner, Switch, TeamTags, cx, providerName } from "./common";
import { ProjectSquare } from "./plugin/AgentCard";
import { usePullToRefresh } from "./touch";
import { useNarrow } from "./viewport";

/** A moment in the middle of a sentence: "yesterday 09:00". */
function when(date: Date): string {
  return formatMoment(date).replace(/^(Today|Tomorrow|Yesterday)/, (day) => day.toLowerCase());
}

/** The zone a repeating schedule's hours are in. */
const zoneOf = (schedule: Schedule): string | undefined => (schedule.cron ? schedule.timezone || "UTC" : undefined);

/** When it runs, in words, in its own time zone. */
function timing(schedule: Schedule): string {
  if (schedule.onDemand) return "On demand";
  if (schedule.cron) return schedule.description ?? `Cron ${schedule.cron}`;
  const at = once(schedule);
  return at ? `Once, ${when(at)}` : schedule.at ?? "";
}

/** The scheduler's reading of a draft cron, checked as it is typed, and whether a check is still out. */
function useTimingPreview(cron?: string, timezone?: string): { preview?: TimingPreview | { problem: string }; checking: boolean } {
  const [preview, setPreview] = useState<TimingPreview | { problem: string }>();
  const [checking, setChecking] = useState(false);
  useEffect(() => {
    setChecking(!!cron);
    if (!cron) return setPreview(undefined);
    let current = true;
    const timer = setTimeout(async () => {
      const result = await store.previewSchedule(timezone ? { cron, timezone } : { cron });
      if (!current) return;
      setPreview(result);
      setChecking(false);
    }, 250);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [cron, timezone]);
  return { preview, checking };
}

const OUTCOME_TONE: Record<string, string> = { failed: "tone-alarm", uncertain: "tone-ask" };

/** How a run ended, as a sign: a disc like an agent's state, in colour only when it failed or nobody knows. */
function OutcomeSign({ status }: { status: RunStatus }) {
  return (
    <span className={cx("state-dot", "outcome-sign", OUTCOME_TONE[status] ?? "tone-quiet")} aria-hidden>
      <svg viewBox="0 0 16 16">
        <circle className="state-dot__disc" cx={8} cy={8} r={8} />
        {status === "failed" ? (
          <path className="state-dot__sign" d="m5.4 5.4 5.2 5.2m0-5.2-5.2 5.2" />
        ) : status === "uncertain" ? (
          <>
            <path className="state-dot__sign" d="M6.1 6.2a1.95 1.95 0 1 1 2.9 1.7c-.6.35-1 .7-1 1.35" />
            <circle className="state-dot__stop" cx={8} cy={11.6} r={0.95} />
          </>
        ) : status === "suppressed" ? (
          <path className="state-dot__sign" d="M5 8h6" />
        ) : (
          <path className="state-dot__sign" d="m4.9 8.2 2.1 2.1 4.1-4.4" />
        )}
      </svg>
    </span>
  );
}

/** One schedule: when it runs next, its name and how its last run ended, then how it repeats and where. */
function ScheduleRow({ schedule, selected, project }: { schedule: Schedule; selected: boolean; project?: string }) {
  const next = schedule.nextRun;
  const outcome = schedule.lastOutcome;
  // Beside a time on the viewer's clock, a rule on another one says whose.
  const zone = zoneOf(schedule);
  const rule = zone && otherClock(zone) ? `${timing(schedule)}, ${zone}` : timing(schedule);
  const facts = [rule, ...(schedule.reuse ? ["Same agent"] : []), ...(project === undefined ? [schedule.tmuxSession] : [])];
  return (
    <a
      className={cx("item", "schedule-row", selected && "is-on", !schedule.enabled && !schedule.recoveryNeeded && "is-off")}
      href={`#/${routePath({ kind: "schedule", id: schedule.id, project })}`}
      aria-current={selected ? "page" : undefined}
    >
      <span className="schedule-row__time">
        {schedule.recoveryNeeded ? (
          <OutcomeSign status={outcome?.status === "failed" ? "failed" : "uncertain"} />
        ) : next ? (
          <time dateTime={stamp(next)} title={`Runs ${when(next)}`}>
            {formatTime(next)}
          </time>
        ) : null}
      </span>
      <span className="item__body">
        <span className="item__line">
          <span className="item__title">{scheduleName(schedule)}</span>
          {outcome && (
            <span className={cx("item__end", "outcome", OUTCOME_TONE[outcome.status])} title={`Last run ${when(outcome.at)}: ${runLabel(outcome.status)}`}>
              {!schedule.recoveryNeeded && <OutcomeSign status={outcome.status} />}
              {runLabel(outcome.status)}
            </span>
          )}
        </span>
        <span className="item__sub schedule-row__details">
          {facts.join(" · ")}
          {schedule.file && (
            <>
              {" · "}
              <span className="declared-mark" title="From the project's vendetta.toml: edit the file to change it; you can pause it and run it now">
                vendetta.toml
              </span>
            </>
          )}
        </span>
      </span>
    </a>
  );
}

/** A day's heading: "Today · Tue 22 Dec". */
function dayTitle(day: Date): string {
  const named = formatDay(day);
  if (named !== "Today" && named !== "Tomorrow") return named;
  return `${named} · ${new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short" }).format(day)}`;
}

function ScheduleSection({ title, label, note, children, count }: { title: string; label?: string; note?: string; children: ReactNode; count?: number }) {
  return (
    <section className={cx("schedule-group", note && "is-asking")} aria-label={label ?? title}>
      <SectionLabel
        title={
          <>
            {title}
            {count !== undefined && <span className="num"> {count}</span>}
          </>
        }
      />
      {note && <p className="schedule-group__note">{note}</p>}
      <div className="rows">{children}</div>
    </section>
  );
}

/** Enabled schedules by the day of their next run, earliest first; those with no next run after them. */
function agenda(schedules: Schedule[]): { key: string; day?: Date; label?: string; schedules: Schedule[] }[] {
  const zone = localZone();
  const timed = schedules.filter((s) => s.nextRun).sort((a, b) => a.nextRun!.getTime() - b.nextRun!.getTime());
  const days: { key: string; day?: Date; label?: string; schedules: Schedule[] }[] = [];
  for (const s of timed) {
    const key = dayString(s.nextRun!, zone);
    const last = days[days.length - 1];
    if (last?.key === key) last.schedules.push(s);
    else days.push({ key, day: s.nextRun!, schedules: [s] });
  }
  const demand = schedules.filter((s) => !s.nextRun && s.onDemand);
  const untimed = schedules.filter((s) => !s.nextRun && !s.onDemand);
  if (demand.length) days.push({ key: "demand", label: "On demand", schedules: demand });
  if (untimed.length) days.push({ key: "untimed", label: "No next run", schedules: untimed });
  return days;
}

function RunRow({ run }: { run: ScheduleRun }) {
  const linked = useApp((s) => !!run.topic && !!s.state.topics[run.topic]);
  const facts = [run.manual && "Run by hand", run.trigger && `Run by ${run.trigger}`, run.tmuxSession].filter(Boolean);
  const body = (
    <>
      <span className="item__lead">
        <OutcomeSign status={run.status} />
      </span>
      <span className="item__body">
        <span className="item__line">
          <span className="item__title">{!run.finished && run.status === "uncertain" ? "Started, outcome unknown" : runLabel(run.status)}</span>
          <span className="item__end num">{formatMoment(run.started)}</span>
        </span>
        {facts.length > 0 && <span className="item__sub">{facts.join(" · ")}</span>}
        {run.replaced && (
          <span className="item__sub is-prose">
            Started a new agent: the last one {run.replaced.words}
          </span>
        )}
        {run.error && <span className="item__sub is-prose run__error">{run.error}</span>}
      </span>
    </>
  );
  return linked ? (
    <a className="item run run--linked" href={`#/topic/${encodeURIComponent(run.topic!)}`} title="Opens the chat this run started">
      {body}
      <ChevronRight size={14} className="run__go" aria-hidden />
    </a>
  ) : (
    <div className="item run">
      {body}
      <span className="run__go" />
    </div>
  );
}

/** A reusing schedule's agent: its chat, when history gives it one, else its session. */
function RememberedAgent({ conversation }: { conversation?: ScheduleConversation }) {
  const key = conversation?.conversationKey;
  const topic = useApp((s) => (key ? s.history?.find((e) => e.conversationKey === key)?.topic : undefined));
  const title = useApp((s) => (topic && s.state.topics[topic] ? s.state.topics[topic].title : undefined));
  const known = useApp((s) => !!s.history);
  useEffect(() => {
    if (key && !known && !store.historyLoading) void store.refreshHistory();
  }, [key, known]);
  if (!conversation) return <>The first run starts it</>;
  return (
    <>
      {topic && title ? (
        <>
          <a href={`#/topic/${encodeURIComponent(topic)}`} title="Open its chat">
            {title}
          </a>{" "}
          <TeamTags topic={topic} />
        </>
      ) : (
        <span className="mono">{conversation.sessionId}</span>
      )}
      <span className="muted"> since {when(conversation.since)}</span>
    </>
  );
}

function Detail({ id, project }: { id: string; project?: string }) {
  const schedules = useApp((s) => s.schedules);
  const schedule = schedules?.schedules.find((s) => s.id === id);
  const [runs, setRuns] = useState<ScheduleRun[]>();
  const [missing, setMissing] = useState<string[]>([]);
  const [historyError, setHistoryError] = useState<string>();
  const [busy, setBusy] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [editing, setEditing] = useState(false);
  const loadHistory = useCallback(async () => {
    const outcome = await store.call("schedule", "history", { id });
    if (outcome.kind === "done") {
      setRuns(parseRuns(outcome.value));
      setMissing(missingRuns(outcome.value));
      setHistoryError(undefined);
    } else setHistoryError(outcome.message);
  }, [id]);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // The runs are read with the list: when it opens or reconnects, on Refresh, and after a change made here.
    if (online && schedules) loadHistory();
  }, [loadHistory, online, schedules]);
  const perform = async (action: string, args: Record<string, unknown>, success: string, then?: () => void, key = action) => {
    setBusy(key);
    const outcome = await store.changeSchedule(action, args, success);
    setBusy(null);
    if (outcome.kind === "done") then?.();
  };
  if (!schedule) return schedules ? <Empty title="Schedule removed">The scheduler no longer has it.</Empty> : <SkeletonRows count={3} label="Loading the schedule" />;
  const next = schedule.nextRun;
  const name = scheduleName(schedule);
  const recovery = () => {
    const outcome = schedule.lastOutcome;
    if (!outcome) return "The last run did not finish cleanly. Check whether its prompt reached the agent.";
    return outcome.status === "failed"
      ? `The last run (${when(outcome.at)}) failed. Check the agent before you go on.`
      : `The last run (${when(outcome.at)}) may or may not have reached the agent. Check the agent's conversation before you go on.`;
  };
  // The owner looked at the last run: what turning it on again does, then that.
  const startAgain = () =>
    setConfirm({
      title: schedule.consumed ? `Mark ${name} as checked?` : `Start ${name} again?`,
      message: `${schedule.consumed ? "It already ran, so it stays off." : schedule.onDemand ? "It runs again when you or a webhook run it." : "It runs again at its next time."} The last prompt is not sent again.`,
      confirm: schedule.consumed ? "Mark as checked" : "Start again",
      onConfirm: () => perform("enable", { id, acknowledge_uncertain: true }, schedule.consumed ? "Checked" : "Started again", undefined, "start"),
    });
  return (
    <div className="screen__col schedule-detail">
      <header className="schedule-detail__head">
        <h2>{name}</h2>
        <span className="schedule-detail__actions">
          {(busy === "enable" || busy === "disable") && <Spinner size={14} label="Saving" />}
          <Switch
            checked={schedule.enabled && !schedule.recoveryNeeded}
            label="Enabled"
            disabled={!!busy || (schedule.consumed && !schedule.recoveryNeeded)}
            onChange={(on) => (schedule.recoveryNeeded ? startAgain() : perform(on ? "enable" : "disable", { id }, on ? "Enabled" : "Disabled"))}
          />
          <span className="schedule-detail__on" aria-hidden>
            {schedule.recoveryNeeded ? "Paused" : schedule.enabled ? "On" : "Off"}
          </span>
          {!schedule.file && (
            <>
              <Button variant="ghost" label="Edit" icon={<Pencil size={16} />} onClick={() => setEditing(true)} disabled={!!busy} />
              <Button
                variant="ghost"
                label="Delete"
                icon={<Trash2 size={16} />}
                disabled={!!busy}
                busy={busy === "delete"}
                onClick={() =>
                  setConfirm({
                    title: `Delete ${id}?`,
                    message: "The schedule is removed. Its run history stays.",
                    confirm: "Delete",
                    danger: true,
                    onConfirm: () => perform("delete", { id }, "Schedule deleted", () => store.show({ kind: "schedules", project })),
                  })
                }
              />
            </>
          )}
          <Button
            variant={schedule.recoveryNeeded ? "secondary" : "primary"}
            icon={<Play size={15} />}
            busy={busy === "run"}
            disabled={!!busy || schedule.recoveryNeeded}
            title={schedule.recoveryNeeded ? "Check the last run first" : undefined}
            onClick={() =>
              setConfirm({
                title: `Run ${name} now?`,
                message: schedule.file?.agent ? "Sends the prompt once now to its declared agent, only while that agent runs, even if the schedule is off. A sent prompt means the agent received it, not that the work is done." : "Starts or resumes the agent and sends the prompt once now, even if the schedule is off. A sent prompt means the agent received it, not that the work is done.",
                confirm: "Run now",
                onConfirm: () => perform("run", { id }, "Prompt sent"),
              })
            }
          >
            Run now
          </Button>
        </span>
      </header>
      {schedule.file && (
        <p className="schedule-detail__file">
          Declared in <span className="mono">{shortPath(schedule.file.folder)}/vendetta.toml</span>. Edit the file to change or remove it.
        </p>
      )}
      {schedule.recoveryNeeded && (
        <section className="card schedule-detail__check" aria-label="Paused">
          <div className="card__head">
            <OutcomeSign status={schedule.lastOutcome?.status === "failed" ? "failed" : "uncertain"} />
            <h3 className="card__title">Paused: check the last run</h3>
          </div>
          <p>{recovery()} It does not run again until you do.</p>
          <div className="card__actions">
            <Button
              variant="primary"
              disabled={!!busy}
              busy={busy === "start"}
              onClick={startAgain}
            >
              I checked it
            </Button>
          </div>
        </section>
      )}
      <section aria-label="When">
        <SectionLabel title="When" as="h3" />
        <RuledTable>
          <RuledRow label="Runs">
            {timing(schedule)}
            {zoneOf(schedule) && <span className="muted">, {zoneOf(schedule)}</span>}
          </RuledRow>
          {schedule.cron && (
            <RuledRow label="Cron" mono>
              {schedule.cron}
            </RuledRow>
          )}
          {(next || schedule.consumed || schedule.onDemand) && <RuledRow label="Next run">{next ? formatMoment(next) : schedule.consumed ? "Already ran" : "When run by hand or a webhook"}</RuledRow>}
        </RuledTable>
      </section>
      <section aria-label="Agent">
        <SectionLabel title="Agent" as="h3" />
        <RuledTable>
          {schedule.file?.agent ? (
            <RuledRow label="Prompts">
              Declared agent <span className="mono">{schedule.file.agent}</span>, while it runs
            </RuledRow>
          ) : (
            <RuledRow label="Conversation">{targetLabel(target(schedule))}</RuledRow>
          )}
          {schedule.reuse && (
            <RuledRow label="Current agent">
              <RememberedAgent conversation={schedule.conversation} />
            </RuledRow>
          )}
          <RuledRow label="Harness">
            {schedule.provider ? (
              <span className="schedule-provider">
                <ProviderIcon provider={schedule.provider} decorative /> {providerName(schedule.provider)}
              </span>
            ) : (
              "Default"
            )}
          </RuledRow>
          {schedule.sessionId && (
            <RuledRow label="Session" mono>
              {schedule.sessionId}
            </RuledRow>
          )}
          <RuledRow label="Project">{schedule.tmuxSession}</RuledRow>
          <RuledRow label="Folder" mono>
            {schedule.cwd}
          </RuledRow>
        </RuledTable>
      </section>
      <section aria-label="Prompt">
        <SectionLabel title="Prompt" as="h3" />
        <p className="schedule-detail__prompt">{schedule.prompt}</p>
      </section>
      <section aria-label="Runs">
        <SectionLabel title="Runs" as="h3" />
        {runs && missing.map((said) => (
          <p key={said} className="schedule-detail__none">
            {said}
          </p>
        ))}
        {runs ? (
          runs.length ? (
            <div className="rows runs">
              {runs.map((r) => (
                <RunRow key={r.key} run={r} />
              ))}
            </div>
          ) : (
            !missing.length && <p className="schedule-detail__none">It has not run yet.</p>
          )
        ) : historyError ? (
          <p className="schedule-detail__none">{historyError}</p>
        ) : (
          <SkeletonRows count={2} label="Loading runs" />
        )}
      </section>
      {editing && <ScheduleEditor original={schedule} onClose={() => setEditing(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </div>
  );
}

type Repeat = "daily" | "weekdays" | "weekly" | "hourly" | "custom";
const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** Creates a schedule or replaces one's configuration. */
export function ScheduleEditor({ original, project, onClose }: { original?: Schedule; project?: string; onClose: () => void }) {
  const groups = useApp((s) => s.state.groups);
  // Projects the server can start in carry their folders.
  const sessions = useApp((s) => s.projects);
  useEffect(() => {
    if (!store.projects) store.refreshProjects();
  }, []);
  const projects = [...new Set([...Object.values(groups).map((g) => g.name), ...(sessions ?? []).map((p) => p.name)])].sort();
  const folderOf = (name: string) => sessions?.find((p) => p.name === name)?.cwd;
  const pinned = !!original?.recoveryNeeded;
  const initial = (() => {
    const base = { repeat: "daily" as Repeat, time: "09:00", weekday: 1, cron: "0 9 * * *" };
    const text = original?.cron;
    if (!text) return base;
    const f = text.split(" ");
    const m = Number(f[0]);
    if (f.length !== 5 || !/^\d+$/.test(f[0]) || f[2] !== "*" || f[3] !== "*") return { ...base, repeat: "custom" as Repeat, cron: text };
    if (f[1] === "*" && f[4] === "*") return { ...base, repeat: "hourly" as Repeat, time: `00:${String(m).padStart(2, "0")}`, cron: text };
    if (!/^\d+$/.test(f[1])) return { ...base, repeat: "custom" as Repeat, cron: text };
    const time = `${f[1].padStart(2, "0")}:${String(m).padStart(2, "0")}`;
    if (f[4] === "*") return { ...base, repeat: "daily" as Repeat, time, cron: text };
    if (f[4] === "1-5") return { ...base, repeat: "weekdays" as Repeat, time, cron: text };
    if (/^[0-6]$/.test(f[4])) return { ...base, repeat: "weekly" as Repeat, time, weekday: Number(f[4]), cron: text };
    return { ...base, repeat: "custom" as Repeat, cron: text };
  })();
  const [id, setId] = useState(original?.id ?? "");
  const [when_, setWhen] = useState<"repeat" | "once" | "demand">(original?.onDemand ? "demand" : original?.at && !original.cron ? "once" : "repeat");
  const isOnce = when_ === "once";
  const onDemand = when_ === "demand";
  const [repeat, setRepeat] = useState<Repeat>(initial.repeat);
  const [time, setTime] = useState(initial.time);
  const [weekday, setWeekday] = useState(initial.weekday);
  const [cron, setCron] = useState(initial.cron);
  const [timezone, setTimezone] = useState(original?.cron ? original.timezone ?? "" : localZone());
  const [at, setAt] = useState(() => {
    const d = (original && once(original)) ?? new Date(Date.now() + 3_600_000);
    const local = new Date(d.getTime() - d.getTimezoneOffset() * 60_000);
    return local.toISOString().slice(0, 16);
  });
  const [mode, setMode] = useState<ScheduleTarget>(original ? target(original) : "new");
  const isNew = mode !== "resume";
  const [provider, setProvider] = useState(original?.provider ?? "");
  const [sessionId, setSessionId] = useState(original?.sessionId ?? "");
  const [cwd, setCwd] = useState(original?.cwd ?? "");
  const [tmuxSession, setTmux] = useState(original?.tmuxSession ?? project ?? projects[0] ?? "");
  // The host's Agents window is the admin's own projects' word; sandboxes and app-only people get plain ones.
  const terminal = store.launchPlace(tmuxSession) === "terminal";
  // A folder the form filled in follows the project; one typed by hand stays.
  const [filled, setFilled] = useState(!original);
  useEffect(() => {
    const folder = folderOf(tmuxSession.trim());
    if (filled && folder && folder !== cwd) setCwd(folder);
  }, [tmuxSession, sessions, filled]);
  const [prompt, setPrompt] = useState(original?.prompt ?? "");
  const [saving, setSaving] = useState(false);
  const [h, mi] = time.split(":").map(Number);
  const built = repeat === "daily" ? `${mi} ${h} * * *` : repeat === "weekdays" ? `${mi} ${h} * * 1-5` : repeat === "weekly" ? `${mi} ${h} * * ${weekday}` : repeat === "hourly" ? `${mi} * * * *` : cron.trim();
  const draft: Schedule = {
    ...(original ?? { id: id.trim(), isNew: true, cwd: "", tmuxSession: "", prompt: "", enabled: true, recoveryNeeded: false, consumed: false }),
    enabled: true,
    recoveryNeeded: false,
    cron: isOnce || onDemand ? undefined : built,
    timezone: isOnce || onDemand ? undefined : timezone.trim() || undefined,
    // Keep an unchanged one-time value exactly, so a metadata edit does not rearm it.
    at: isOnce ? (original?.at && original && Math.abs((once(original)?.getTime() ?? 0) - new Date(at).getTime()) < 60_000 ? original.at : stamp(new Date(at))) : undefined,
    onDemand,
    isNew: mode === "new",
    reuse: mode === "reuse",
    provider: provider || undefined,
    sessionId: isNew ? undefined : sessionId.trim(),
    sessionFile: isNew ? undefined : original?.sessionFile,
    cwd: cwd.trim(),
    tmuxSession: tmuxSession.trim(),
    prompt,
  };
  // On demand has no time to check: the scheduler's preview refuses it.
  const { preview, checking } = useTimingPreview(isOnce || onDemand ? undefined : built, timezone.trim() || undefined);
  // The server takes a new or changed one-time run only in the future.
  const passed = isOnce && draft.at !== original?.at && new Date(at).getTime() <= Date.now();
  const timingProblem = onDemand ? undefined : isOnce ? (passed ? `${when(new Date(at))} has passed` : undefined) : preview && "problem" in preview ? preview.problem : undefined;
  const problem =
    (!original && !id.trim() && "id") ||
    timingProblem ||
    (!prompt.trim() && "prompt") ||
    ((!cwd.trim() || !tmuxSession.trim()) && "place") ||
    (!isNew && (!provider || !sessionId.trim()) && "session") ||
    (original && JSON.stringify(scheduleConfig(draft)) === JSON.stringify(scheduleConfig(original)) && "unchanged") ||
    undefined;
  const next = !isOnce && !onDemand && preview && "next" in preview ? preview.next : undefined;
  const save = async () => {
    if (problem || saving) return;
    setSaving(true);
    const outcome = await store.changeSchedule(original ? "update" : "create", scheduleConfig(draft), original ? "Saved" : "Schedule added");
    setSaving(false);
    if (outcome.kind === "done") onClose();
  };
  const providers = targetProviders(mode);
  return (
    <Dialog
      title={original ? "Edit schedule" : "New schedule"}
      onClose={onClose}
      dismissable={!saving}
      wide
      footer={
        <>
          <Button onClick={onClose} disabled={saving}>
            Cancel
          </Button>
          <Button variant="primary" onClick={save} disabled={!!problem} busy={saving}>
            {original ? "Save" : "Add"}
          </Button>
        </>
      }
    >
      <form
        className="form form--columns schedule-editor"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <div className="form__column">
          {!original && (
            <label className="field">
              <span className="field__label">Name</span>
              <input value={id} onChange={(e) => setId(e.target.value)} placeholder="daily-health-check" autoComplete="off" spellCheck={false} autoFocus />
            </label>
          )}
          <fieldset className="field">
            <legend className="field__label">When</legend>
            <Segmented
              label="Runs"
              value={when_}
              onChange={setWhen}
              options={[
                { value: "repeat", label: "Repeatedly" },
                { value: "once", label: "Once" },
                { value: "demand", label: "On demand", title: "No time of its own: Run now or a webhook runs it" },
              ]}
            />
            {onDemand ? null : isOnce ? (
              <input type="datetime-local" value={at} onChange={(e) => setAt(e.target.value)} aria-label="At" />
            ) : (
              <div className="schedule-editor__fields">
                <label className="field">
                  <span className="field__label">Repeat</span>
                  <select value={repeat} onChange={(e) => setRepeat(e.target.value as Repeat)}>
                    <option value="daily">Every day</option>
                    <option value="weekdays">Weekdays</option>
                    <option value="weekly">Weekly</option>
                    <option value="hourly">Hourly</option>
                    <option value="custom">Custom</option>
                  </select>
                </label>
                {repeat === "weekly" && (
                  <label className="field">
                    <span className="field__label">Day</span>
                    <select value={weekday} onChange={(e) => setWeekday(Number(e.target.value))}>
                      {WEEKDAYS.map((d, i) => (
                        <option key={d} value={i}>
                          {d}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {repeat === "custom" ? (
                  <label className="field">
                    <span className="field__label">Cron</span>
                    <input className="mono" value={cron} onChange={(e) => setCron(e.target.value)} placeholder="Minute hour day month weekday" spellCheck={false} />
                  </label>
                ) : repeat === "hourly" ? (
                  <label className="field">
                    <span className="field__label">At minute</span>
                    <input type="number" min={0} max={59} value={mi} onChange={(e) => setTime(`00:${String(Math.min(59, Math.max(0, Number(e.target.value)))).padStart(2, "0")}`)} />
                  </label>
                ) : (
                  <label className="field">
                    <span className="field__label">Time</span>
                    <input type="time" value={time} onChange={(e) => setTime(e.target.value)} />
                  </label>
                )}
                <label className="field">
                  <span className="field__label">Time zone</span>
                  <input value={timezone} onChange={(e) => setTimezone(e.target.value)} placeholder="Europe/Athens" spellCheck={false} />
                </label>
              </div>
            )}
            <span className={cx("field__help", timingProblem && !checking && "is-error")}>
              {checking ? (
                <span className="field__checking">
                  <Spinner size={12} label="Checking the timing" /> Checking the timing
                </span>
              ) : (
                (timingProblem ?? (onDemand ? "Runs only when you press Run now, or a webhook calls it." : isOnce ? "Runs once. If the scheduler is stopped then, it runs once when it starts." : next ? `Next run: ${when(next)}. Missed runs while the scheduler is stopped are skipped.` : ""))
              )}
            </span>
          </fieldset>
        </div>
        <div className="form__column">
          <fieldset className="field" disabled={pinned}>
            <legend className="field__label">Agent</legend>
            <Segmented
              label="Conversation"
              value={mode}
              onChange={(v) => {
                setMode(v);
                if (v !== "resume" && !targetProviders(v).includes(provider)) setProvider("");
              }}
              options={[
                { value: "new", label: targetLabel("new") },
                { value: "reuse", label: targetLabel("reuse"), title: "The first run starts an agent; later runs prompt that same one, resuming it if it exited" },
                { value: "resume", label: targetLabel("resume") },
              ]}
            />
            <div className="schedule-editor__fields is-pair">
              <label className="field">
                <span className="field__label">Harness</span>
                <select value={provider} onChange={(e) => setProvider(e.target.value)}>
                  {isNew ? <option value="">Default harness</option> : <option value="">Choose a harness</option>}
                  {providers.map((p) => (
                    <option key={p} value={p}>
                      {providerName(p)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="field">
                <span className="field__label">Project</span>
                <input list="schedule-projects" value={tmuxSession} onChange={(e) => setTmux(e.target.value)} spellCheck={false} />
              </label>
              {!isNew && (
                <label className="field is-whole">
                  <span className="field__label">Session ID</span>
                  <input className="mono" value={sessionId} onChange={(e) => setSessionId(e.target.value)} spellCheck={false} />
                </label>
              )}
              <label className="field is-whole">
                <span className="field__label">Folder</span>
                <input
                  className="mono"
                  value={cwd}
                  onChange={(e) => {
                    setCwd(e.target.value);
                    setFilled(false);
                  }}
                  placeholder="/home/you/projects/app"
                  spellCheck={false}
                />
              </label>
            </div>
            <datalist id="schedule-projects">
              {projects.map((p) => (
                <option key={p} value={p} />
              ))}
            </datalist>
            <span className="field__help">
              {pinned
                ? "The agent is locked until you check its last run, so it stays with the original conversation."
                : mode === "reuse"
                  ? `${terminal ? "The first run starts an agent in the project's Agents window" : "The first run starts an agent"}; later runs prompt that same one, resuming it if it exited. ${original?.reuse && original.conversation ? "Changing the harness or folder starts a new one." : ""}`.trim()
                  : terminal
                    ? "New and resumed agents open in the project's Agents window. Approvals still need you at the terminal."
                    : "Each run starts an agent in the project, or resumes one."}
            </span>
          </fieldset>
        </div>
        <label className="field schedule-editor__prompt">
          <span className="field__label">Prompt</span>
          <textarea value={prompt} onChange={(e) => setPrompt(e.target.value)} rows={6} placeholder="What the agent should do" />
        </label>
      </form>
    </Dialog>
  );
}

/** Every schedule, or with `project` only those that run in that project. */
export function Schedules({ selected, project }: { selected?: string; project?: string }) {
  const status = useApp((s) => s.schedules);
  const error = useApp((s) => s.schedulesError);
  const loading = useApp((s) => s.schedulesLoading);
  const online = useApp((s) => s.link.kind === "online");
  const [creating, setCreating] = useState(false);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [starting, setStarting] = useState(false);
  const pull = usePullToRefresh(() => store.refreshSchedules());
  useEffect(() => {
    // Reconnects already reread the list.
    if (online && !store.schedulesLoading) store.refreshSchedules();
  }, [online]);
  const schedules = status?.schedules.filter((s) => project === undefined || s.tmuxSession === project) ?? [];
  const paused = schedules.filter((s) => s.recoveryNeeded);
  const active = schedules.filter(scheduleOn);
  const off = schedules.filter((s) => !s.recoveryNeeded && (!s.enabled || s.consumed));
  const narrow = useNarrow();
  const days = agenda(active);
  // Beside the list something is always open: what needs a check, else what runs next. It stays, whatever a switch
  // or a run does to the order, until the owner opens another or it is gone. Short of room, one or the other.
  const [kept, setKept] = useState(selected);
  const open = selected ?? (schedules.some((s) => s.id === kept) ? kept : (paused[0] ?? days[0]?.schedules[0] ?? off[0])?.id);
  if (status && open !== kept) setKept(open);
  const shown = narrow ? selected : open;
  const row = (s: Schedule) => <ScheduleRow key={s.id} schedule={s} selected={s.id === shown} project={project} />;
  return (
    <main className="screen screen--schedules" aria-label="Schedules">
      <header className="screen__head">
        {project !== undefined && <ProjectSquare project={project} />}
        <h1>{project ?? "Schedules"}</h1>
        {schedules.length > 0 && <span className="screen__sub">{project !== undefined ? `${schedules.length} ${schedules.length === 1 ? "schedule" : "schedules"}` : [`${active.length} on`, paused.length && `${paused.length} paused`, off.length && `${off.length} off`].filter(Boolean).join(" · ")}</span>}
        {project !== undefined && (
          <Button variant="ghost" size="sm" onClick={() => store.show({ kind: "schedules" })}>
            All schedules
          </Button>
        )}
        <span className="screen__spacer" />
        <Button variant="ghost" label="Refresh" icon={loading ? <Spinner /> : <RotateCw size={16} />} onClick={() => store.refreshSchedules()} />
        <Button variant="secondary" className="screen__add" icon={<Plus size={16} />} onClick={() => setCreating(true)} disabled={!status}>
          New schedule
        </Button>
      </header>
      <div className={cx("screen__body", schedules.length > 0 && "screen__body--split")}>
        {!(narrow && selected) && (
          <div className="schedules" ref={pull.ref}>
            {pull.indicator}
            {status ? (
              <>
                {!status.running && (
                  <section className="card schedules__stopped" aria-label="Scheduler stopped">
                    <div className="item__body">
                      <h2 className="card__title">Scheduler stopped</h2>
                      <p>Nothing runs on its own until it starts.</p>
                    </div>
                    <Button
                      busy={starting}
                      onClick={() =>
                        setConfirm({
                          title: "Start the scheduler?",
                          message: "Every enabled schedule will run at its time, and enabled one-time schedules that are overdue run once now.",
                          confirm: "Start",
                          onConfirm: async () => {
                            setStarting(true);
                            await store.changeSchedule("start", undefined, "Scheduler started");
                            setStarting(false);
                          },
                        })
                      }
                    >
                      Start
                    </Button>
                  </section>
                )}
                {!schedules.length && <Empty title="No schedules">A schedule prompts an agent at set times. New schedule adds one{project !== undefined ? ` in ${project}` : ""}.</Empty>}
                {paused.length > 0 && (
                  <ScheduleSection title="Paused" count={paused.length} note="Check the last run, then start it again.">
                    {paused.map(row)}
                  </ScheduleSection>
                )}
                {days.map((group) => (
                  <ScheduleSection key={group.key} title={group.day ? dayTitle(group.day) : group.label!} label={group.day ? formatDay(group.day) : group.label}>
                    {group.schedules.map(row)}
                  </ScheduleSection>
                ))}
                {off.length > 0 && (
                  <ScheduleSection title="Off" count={off.length}>
                    {off.map(row)}
                  </ScheduleSection>
                )}
              </>
            ) : error ? (
              <Empty title="Schedules unavailable" action={<Button onClick={() => store.refreshSchedules()}>Try again</Button>}>
                {error}
              </Empty>
            ) : (
              <SkeletonRows count={4} label="Loading schedules" />
            )}
          </div>
        )}
        {shown && (
          <div className="schedules__detail">
            <Detail key={shown} id={shown} project={project} />
          </div>
        )}
      </div>
      {creating && <ScheduleEditor project={project} onClose={() => setCreating(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
