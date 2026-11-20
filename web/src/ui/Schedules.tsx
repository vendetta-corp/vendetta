// Vendetta's native schedules. Failed or uncertain runs block a schedule until
// the owner checks the agent and acknowledges; nothing is retried.
import { AlertTriangle, ArrowRight, CircleHelp, FastForward, OctagonX, Pencil, Play, Plus, Repeat, RotateCw, Send, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { type RunStatus, type Schedule, type ScheduleConversation, type ScheduleRun, type ScheduleTarget, type TimingPreview, once, parseRuns, runLabel, scheduleConfig, target, targetProviders } from "../kit/schedules";
import { dayString, formatDay, formatMoment, formatTime, localZone, stamp } from "../kit/time";
import { shortPath } from "../kit/launch";
import { routePath, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Dialog, Empty, ProjectBar, ProviderIcon, RuledRow, RuledTable, SectionLabel, Segmented, Spinner, Switch, TeamTags, cx, providerName } from "./common";
import { usePullToRefresh } from "./touch";

function when(date: Date): string {
  return formatMoment(date);
}

/** What each target reads as, in the editor and the schedule's details. */
const TARGETS: Record<ScheduleTarget, string> = { new: "New each time", reuse: "Same agent each time", resume: "Resumes one conversation" };

function timing(schedule: Schedule): string {
  if (schedule.onDemand) return "On demand";
  if (schedule.cron) return `${schedule.description ?? `Cron ${schedule.cron}`} (${schedule.timezone || "UTC"})`;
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

function OutcomeLabel({ status, at }: { status: RunStatus; at?: Date }) {
  const icon =
    status === "succeeded" || status === "submitted" ? <Send size={12} /> : status === "suppressed" ? <FastForward size={12} /> : status === "failed" ? <OctagonX size={12} /> : status === "uncertain" ? <CircleHelp size={12} /> : null;
  return (
    <span className={cx("outcome", `outcome--${status}`)}>
      {icon} {runLabel(status)}
      {at && <span className="muted"> {when(at)}</span>}
    </span>
  );
}

/** A file schedule goes by its id in the file; the scheduler's own id carries the folder's hash. */
const scheduleName = (schedule: Schedule): string => schedule.file?.id ?? schedule.id;

/** A schedule from a project's vendetta.toml: read-only here but for pause and run now. */
function FileTag() {
  return (
    <span className="team-tag declared-mark" title="From the project’s vendetta.toml: edit the file to change it; you can pause it and run it now">
      vendetta.toml
    </span>
  );
}

/** One schedule on the agenda: its time in mono, the name, how it repeats, and its project. */
function ScheduleRow({ schedule, selected, project }: { schedule: Schedule; selected: boolean; project?: string }) {
  const next = schedule.nextRun;
  return (
    <a className={cx("schedule-row", selected && "is-selected", !schedule.enabled && !schedule.recoveryNeeded && "is-off")} href={`#/${routePath({ kind: "schedule", id: schedule.id, project })}`} aria-current={selected ? "page" : undefined}>
      <span className="schedule-row__time">
        {schedule.recoveryNeeded ? (
          <AlertTriangle size={14} className={schedule.lastOutcome?.status === "failed" ? "tone-alarm-text" : "tone-ask-text"} aria-label="Needs attention" />
        ) : next ? (
          <time dateTime={stamp(next)} title={when(next)}>
            {formatTime(next)}
          </time>
        ) : (
          <span aria-hidden>–</span>
        )}
      </span>
      <span className="schedule-row__main">
        <span className="schedule-row__title">
          <span className="schedule-row__name">{scheduleName(schedule)}</span>
          {schedule.file && <FileTag />}
        </span>
        <span className="schedule-row__details">
          <span className="schedule-row__timing">{timing(schedule)}</span>
          {schedule.reuse && (
            <span className="detail">
              <Repeat size={12} aria-hidden /> Same agent
            </span>
          )}
          {schedule.lastOutcome && <OutcomeLabel status={schedule.lastOutcome.status} at={schedule.lastOutcome.at} />}
        </span>
      </span>
      <span className="schedule-row__project" title={schedule.tmuxSession}>
        <ProjectBar project={schedule.tmuxSession} small className="schedule-row__bar" />
        {schedule.tmuxSession}
      </span>
    </a>
  );
}

/** A day on the agenda as Things heads it: the date's numeral large, the weekday muted beside it. */
function DayHeader({ day }: { day: Date }) {
  const named = formatDay(day);
  const weekday = new Intl.DateTimeFormat(undefined, { weekday: "long" }).format(day);
  const sameMonth = day.getMonth() === new Date().getMonth() && day.getFullYear() === new Date().getFullYear();
  const month = sameMonth ? "" : new Intl.DateTimeFormat(undefined, { month: "short" }).format(day);
  return (
    <h2 className="schedule-day">
      <span className="schedule-day__numeral">{day.getDate()}</span>
      <span className="schedule-day__name">
        {named === "Today" || named === "Tomorrow" ? named : weekday}
        {month && <span className="schedule-day__month"> {month}</span>}
      </span>
    </h2>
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
  const body = (
    <>
      <span className="run__top">
        {!run.finished && run.status === "uncertain" ? <span className="outcome outcome--uncertain"><CircleHelp size={12} /> Started, outcome unknown</span> : <OutcomeLabel status={run.status} />}
        <span className="muted num">{when(run.started)}</span>
      </span>
      <span className="run__meta muted small">
        {run.manual && <span>Run by hand</span>}
        {run.trigger && <span>Run by {run.trigger}</span>}
        {run.tmuxSession && <span>{run.tmuxSession}</span>}
      </span>
      {run.replaced && (
        <span className="run__meta muted small">
          Started a new agent: the last one {run.replaced.reason === "deleted" ? "was deleted" : run.replaced.reason === "missing" ? "was gone from its provider" : `was replaced (${run.replaced.reason})`}
        </span>
      )}
      {run.error && <span className="run__error">{run.error}</span>}
    </>
  );
  return linked ? (
    <a className="run run--linked" href={`#/topic/${encodeURIComponent(run.topic!)}`} title="Opens the chat this run started">
      {body}
      <ArrowRight size={14} className="run__go" aria-hidden />
    </a>
  ) : (
    <div className="run">{body}</div>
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
  if (!conversation) return <span className="muted">The first run starts it</span>;
  return (
    <>
      {topic && title ? (
        <>
          <a href={`#/topic/${encodeURIComponent(topic)}`} title="Open its chat">
            {title}
          </a>
          <TeamTags topic={topic} className="schedule-agent__tag" />
        </>
      ) : (
        <span className="mono">{conversation.sessionId}</span>
      )}
      <span className="muted small"> since {when(conversation.since)}</span>
    </>
  );
}

function Detail({ id, project }: { id: string; project?: string }) {
  const schedules = useApp((s) => s.schedules);
  const schedule = schedules?.schedules.find((s) => s.id === id);
  const [runs, setRuns] = useState<ScheduleRun[]>();
  const [historyError, setHistoryError] = useState<string>();
  const [busy, setBusy] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [editing, setEditing] = useState(false);
  const loadHistory = useCallback(async () => {
    const outcome = await store.call("schedule", "history", { id });
    if (outcome.kind === "done") {
      setRuns(parseRuns(outcome.value));
      setHistoryError(undefined);
    } else setHistoryError(outcome.message);
  }, [id]);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    // History is read once the connection is up, and again after a reconnect.
    setRuns(undefined);
    if (online) loadHistory();
  }, [loadHistory, online]);
  const perform = async (action: string, args: Record<string, unknown>, success: string, then?: () => void, key = action) => {
    setBusy(key);
    const outcome = await store.changeSchedule(action, args, success);
    setBusy(null);
    if (outcome.kind === "done") then?.();
    loadHistory();
  };
  if (!schedule) return schedules ? <Empty title="Schedule removed">It is no longer in the scheduler.</Empty> : <div className="center"><Spinner label="Loading the schedule" /></div>;
  const next = schedule.nextRun;
  const recovery = () => {
    const outcome = schedule.lastOutcome;
    if (!outcome) return "The last run did not finish cleanly. Check whether its prompt reached the agent.";
    return outcome.status === "failed"
      ? `The last run (${when(outcome.at)}) failed. Check the agent before acknowledging.`
      : `The last run (${when(outcome.at)}) may or may not have reached the agent. Check the agent’s conversation before acknowledging.`;
  };
  return (
    <div className="schedule-detail">
      <header className="schedule-detail__head">
        <h2>{scheduleName(schedule)}</h2>
        {schedule.file ? (
          <FileTag />
        ) : (
          <Button size="sm" icon={<Pencil size={14} />} onClick={() => setEditing(true)} disabled={!!busy}>
            Edit
          </Button>
        )}
      </header>
      {schedule.file && (
        <p className="muted small schedule-detail__file">
          Declared in <span className="mono">{shortPath(schedule.file.folder)}/vendetta.toml</span>. Edit the file to change or remove it; here you can pause it and run it now.
        </p>
      )}
      {schedule.recoveryNeeded && (
        <div className="notice notice--warning">
          <strong>
            <AlertTriangle size={15} aria-hidden /> Paused for your check
          </strong>
          <p>{recovery()}</p>
          <Button
            size="sm"
            variant="primary"
            disabled={!!busy}
            busy={busy === "acknowledge"}
            onClick={() =>
              setConfirm({
                title: "Did you check the last run?",
                message: "Only do this after checking the agent: did the last prompt arrive? Acknowledging never sends the old prompt again, and the current minute is skipped. A one-time schedule that already ran stays off.",
                confirm: "Acknowledge and enable",
                onConfirm: () => perform("enable", { id, acknowledge_uncertain: true }, "Acknowledged", undefined, "acknowledge"),
              })
            }
          >
            I checked. Acknowledge
          </Button>
        </div>
      )}
      <section className="panel panel--half">
        <SectionLabel title="When" as="h3" />
        <RuledTable>
          <RuledRow label="Timing">{timing(schedule)}</RuledRow>
          {schedule.cron && (
            <RuledRow label="Cron" mono>
              {schedule.cron}
            </RuledRow>
          )}
          {(next || schedule.consumed || schedule.onDemand) && <RuledRow label="Next run">{next ? when(next) : schedule.consumed ? "Already ran" : "When run by hand or a webhook"}</RuledRow>}
          <RuledRow label="Enabled">
            <span className="switch-field">
              {(busy === "enable" || busy === "disable") && <Spinner size={14} label="Saving" />}
              <Switch
                checked={schedule.enabled}
                label="Enabled"
                disabled={!!busy || schedule.recoveryNeeded || schedule.consumed}
                onChange={(on) => perform(on ? "enable" : "disable", { id }, on ? "Enabled" : "Disabled")}
              />
            </span>
          </RuledRow>
        </RuledTable>
      </section>
      <section className="panel panel--half">
        <SectionLabel title="Agent" as="h3" />
        <RuledTable>
          {schedule.file?.agent ? (
            <RuledRow label="Prompts">
              Declared agent <span className="mono">{schedule.file.agent}</span>, while it runs
            </RuledRow>
          ) : (
            <RuledRow label="Conversation">{TARGETS[target(schedule)]}</RuledRow>
          )}
          {schedule.reuse && (
            <RuledRow label="Current agent">
              <RememberedAgent conversation={schedule.conversation} />
            </RuledRow>
          )}
          <RuledRow label="Provider">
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
      <section className="panel">
        <SectionLabel title="Prompt" as="h3" />
        <p className="plain prompt-text q-inset">{schedule.prompt}</p>
      </section>
      <div className="row-actions">
        <Button
          icon={<Play size={15} />}
          busy={busy === "run"}
          disabled={!!busy || schedule.recoveryNeeded}
          onClick={() =>
            setConfirm({
              title: `Run ${scheduleName(schedule)} now?`,
              message: schedule.file?.agent ? "Sends the prompt once now to its declared agent, only while that agent runs, even if the schedule is off. A sent prompt means the agent received it, not that the work is done." : "Starts or resumes the agent and sends the prompt once now, even if the schedule is off. A sent prompt means the agent received it, not that the work is done.",
              confirm: "Run now",
              onConfirm: () => perform("run", { id }, "Prompt sent"),
            })
          }
        >
          Run now
        </Button>
        {!schedule.file && (
        <Button
          variant="danger"
          icon={<Trash2 size={15} />}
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
        >
          Delete
        </Button>
        )}
      </div>
      {schedule.recoveryNeeded && <p className="muted small">Runs are blocked until the last one is acknowledged.</p>}
      <section className="panel">
        <SectionLabel title="History" as="h3" />
        {runs ? runs.length ? <div className="runs">{runs.map((r) => <RunRow key={r.key} run={r} />)}</div> : <p className="muted">No runs yet.</p> : historyError ? <p className="muted small">{historyError}</p> : <Spinner label="Loading runs" />}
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
  // The computer's Agents window is the admin's own projects' word; machines and app-only people get plain ones.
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
        className="form form--columns"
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
              <span className="field__help">A unique ID.</span>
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
              <>
                <select value={repeat} onChange={(e) => setRepeat(e.target.value as Repeat)} aria-label="Repeat">
                  <option value="daily">Every day</option>
                  <option value="weekdays">Weekdays</option>
                  <option value="weekly">Weekly</option>
                  <option value="hourly">Hourly</option>
                  <option value="custom">Custom</option>
                </select>
                {repeat === "weekly" && (
                  <select value={weekday} onChange={(e) => setWeekday(Number(e.target.value))} aria-label="Day">
                    {WEEKDAYS.map((d, i) => (
                      <option key={d} value={i}>
                        {d}
                      </option>
                    ))}
                  </select>
                )}
                {repeat === "custom" ? (
                  <input className="mono" value={cron} onChange={(e) => setCron(e.target.value)} placeholder="Minute Hour Day Month Weekday" aria-label="Cron" spellCheck={false} />
                ) : repeat === "hourly" ? (
                  <label className="inline-field">
                    At minute
                    <input type="number" min={0} max={59} value={mi} onChange={(e) => setTime(`00:${String(Math.min(59, Math.max(0, Number(e.target.value)))).padStart(2, "0")}`)} />
                  </label>
                ) : (
                  <input type="time" value={time} onChange={(e) => setTime(e.target.value)} aria-label="Time" />
                )}
                <input value={timezone} onChange={(e) => setTimezone(e.target.value)} placeholder="Time zone, e.g. Europe/Athens" aria-label="Time zone" spellCheck={false} />
              </>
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
                { value: "new", label: "New each time" },
                { value: "reuse", label: "Same agent each time", title: "The first run starts an agent; later runs prompt that same one, resuming it if it exited" },
                { value: "resume", label: "Resume one" },
              ]}
            />
            <select value={provider} onChange={(e) => setProvider(e.target.value)} aria-label="Provider">
              {isNew ? <option value="">Default provider</option> : <option value="">Choose a provider</option>}
              {providers.map((p) => (
                <option key={p} value={p}>
                  {providerName(p)}
                </option>
              ))}
            </select>
            {!isNew && <input className="mono" value={sessionId} onChange={(e) => setSessionId(e.target.value)} placeholder="Session ID" aria-label="Session ID" spellCheck={false} />}
            <input list="schedule-projects" value={tmuxSession} onChange={(e) => setTmux(e.target.value)} placeholder="Project (tmux session)" aria-label="Project" spellCheck={false} />
            <datalist id="schedule-projects">
              {projects.map((p) => (
                <option key={p} value={p} />
              ))}
            </datalist>
            <input
              className="mono"
              value={cwd}
              onChange={(e) => {
                setCwd(e.target.value);
                setFilled(false);
              }}
              placeholder="Folder, e.g. /home/you/projects/app"
              aria-label="Folder"
              spellCheck={false}
            />
            <span className="field__help">
              {pinned
                ? "The agent is locked until the uncertain run is acknowledged, so it stays with the original conversation."
                : mode === "reuse"
                  ? `${terminal ? "The first run starts an agent in the project’s Agents window" : "The first run starts an agent"}; later runs prompt that same one, resuming it if it exited. ${original?.reuse && original.conversation ? "Changing the provider or folder starts a new one." : ""}`.trim()
                  : terminal
                    ? "New and resumed agents open in the project’s Agents window. Approvals still need you at the terminal."
                    : "Each run starts an agent in the project, or resumes one."}
            </span>
          </fieldset>
          <label className="field">
            <span className="field__label">Prompt</span>
            <textarea value={prompt} onChange={(e) => setPrompt(e.target.value)} rows={6} placeholder="What the agent should do" />
          </label>
        </div>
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
  const attention = schedules.filter((s) => s.recoveryNeeded);
  const active = schedules.filter((s) => !s.recoveryNeeded && s.enabled && !s.consumed);
  const off = schedules.filter((s) => !s.recoveryNeeded && (!s.enabled || s.consumed));
  return (
    <main className="screen screen--schedules" aria-label="Schedules">
      <header className="screen__head">
        <h1>{project ?? "Schedules"}</h1>
        {project !== undefined && (
          <Button variant="ghost" size="sm" onClick={() => store.show({ kind: "schedules" })}>
            All schedules
          </Button>
        )}
        <span className="screen__spacer" />
        <Button variant="ghost" label="Refresh" icon={loading ? <Spinner /> : <RotateCw size={16} />} onClick={() => store.refreshSchedules()} />
        <Button variant="primary" icon={<Plus size={16} />} onClick={() => setCreating(true)} disabled={!status}>
          New schedule
        </Button>
      </header>
      <div className="screen__body screen__body--split">
        <div className="schedules" ref={pull.ref}>
          {pull.indicator}
          {status ? (
            <>
              <div className={cx("worker", status.running ? "is-running" : "is-stopped")}>
                <span className="worker__dot" aria-hidden />
                <div>
                  <strong>{status.running ? "Scheduler running" : "Scheduler stopped"}</strong>
                  {!status.running && <p className="muted small">Nothing runs automatically until it starts.</p>}
                </div>
                {!status.running && (
                  <Button
                    size="sm"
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
                )}
              </div>
              {!schedules.length && (
                <Empty title="No schedules" action={<Button variant="primary" onClick={() => setCreating(true)}>New schedule</Button>}>
                  Schedules start or resume an agent with a prompt at set times.
                </Empty>
              )}
              {attention.length > 0 && (
                <section className="schedule-group schedule-group--attention">
                  <SectionLabel title="Needs attention" className="tone-ask-text" />
                  <p className="muted small schedule-group__note">A run failed or its outcome is unknown. These stay paused until you check the agent and acknowledge.</p>
                  {attention.map((s) => (
                    <ScheduleRow key={s.id} schedule={s} selected={s.id === selected} project={project} />
                  ))}
                </section>
              )}
              {agenda(active).map((group) => (
                <section key={group.key} className="schedule-group" aria-label={group.day ? formatDay(group.day) : group.label}>
                  {group.day ? <DayHeader day={group.day} /> : <SectionLabel title={group.label} />}
                  {group.schedules.map((s) => (
                    <ScheduleRow key={s.id} schedule={s} selected={s.id === selected} project={project} />
                  ))}
                </section>
              ))}
              {off.length > 0 && (
                <section className="schedule-group">
                  <SectionLabel title="Off" />
                  {off.map((s) => (
                    <ScheduleRow key={s.id} schedule={s} selected={s.id === selected} project={project} />
                  ))}
                </section>
              )}
            </>
          ) : error ? (
            <Empty title="Schedules unavailable" action={<Button variant="primary" onClick={() => store.refreshSchedules()}>Try again</Button>}>
              {error}
            </Empty>
          ) : (
            <div className="center">
              <Spinner size={20} label="Loading schedules" />
            </div>
          )}
        </div>
        <div className="schedules__detail">{selected ? <Detail id={selected} project={project} /> : schedules.length ? <Empty title="Choose a schedule">Its timing, agent, prompt, and runs show here.</Empty> : null}</div>
      </div>
      {creating && <ScheduleEditor project={project} onClose={() => setCreating(false)} />}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
