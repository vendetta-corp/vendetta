// The Master's personal tasks: a list, a week calendar, and the editor. Every
// change goes through the hub's own mutation, so Telegram shows the same thing.
import { CalendarDays, Check, ChevronLeft, ChevronRight, Circle, Flag, Folder, User, Inbox, List, Moon, MoreHorizontal, Plus, RotateCw } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  type AgendaEntry,
  type HubTime,
  type PersonalTask,
  MAX_NOTES,
  PRIORITIES,
  SNOOZES,
  type TaskChange,
  type TaskList,
  type TaskPriority,
  type TaskStatus,
  agenda,
  changeDetails,
  changePriority,
  changeSnooze,
  changeStatus,
  grouped,
  hubStart,
  load,
  ordered,
  overdue,
  priorityRank,
  sameHubTime,
  snoozeDate,
  snoozed,
  statusLabel,
} from "../kit/tasks";
import { addDays, dayString, formatDay, formatMoment, formatTime, localZone, sameDay, startOfDay, startOfWeek, validZone, zonedInstant, zonedParts } from "../kit/time";
import { readLocal, writeLocal } from "../model/storage";
import * as chat from "../kit/chatState";
import { routePath, store, useApp } from "../model/store";
import { Button, Dialog, Empty, Menu, type MenuItem, Segmented, Spinner, Switch, cx, separator, useMenu } from "./common";
import { useDaySwipe, usePullToRefresh, useSwipeActions } from "./touch";

function describe(time: HubTime): string {
  return time.kind === "day" ? formatDay(hubStart(time) ?? new Date(), time.zone) : formatMoment(time.at, time.zone);
}

const capital = (p: TaskPriority) => p[0].toUpperCase() + p.slice(1);

function taskMenu(task: PersonalTask, zone: string, apply: (c: TaskChange) => void, edit: () => void): MenuItem[] {
  return [
    { label: "Done", icon: <Check size={15} />, onSelect: () => apply(changeStatus(task, "done")) },
    { label: "Edit", icon: <List size={15} />, onSelect: edit },
    {
      label: "Snooze",
      icon: <Moon size={15} />,
      items: [
        ...SNOOZES.map((s) => ({ label: s.title, onSelect: () => apply(changeSnooze(task, snoozeDate(s.id, zone))) })),
        ...(task.snoozedUntil ? [{ label: "Stop snoozing", onSelect: () => apply(changeSnooze(task)) }] : []),
      ],
    },
    { label: "Priority", icon: <Flag size={15} />, items: [...PRIORITIES].reverse().map((p) => ({ label: capital(p), checked: p === task.priority, onSelect: () => apply(changePriority(task, p)) })) },
    { label: "Status", icon: <Circle size={15} />, items: (["open", "in_progress", "blocked"] as TaskStatus[]).map((s) => ({ label: statusLabel[s], checked: s === task.status, onSelect: () => apply(changeStatus(task, s)) })) },
    separator,
    { label: "Cancel task", danger: true, onSelect: () => apply(changeStatus(task, "canceled")) },
  ];
}

function TaskRow({ task, zone, busy, complete, edit, apply }: { task: PersonalTask; zone: string; busy: boolean; complete: () => void; edit: () => void; apply: (c: TaskChange) => void }) {
  const menu = useMenu();
  const now = new Date();
  const late = overdue(task, now);
  // A finger's swipe, as the iOS task list: right marks it done, left snoozes it to tomorrow morning.
  const swipe = useSwipeActions(
    busy
      ? {}
      : {
          leading: [{ label: "Done", icon: <Check size={18} />, tone: "live", onSelect: complete }],
          trailing: [{ label: "Tomorrow", icon: <Moon size={18} />, onSelect: () => apply(changeSnooze(task, snoozeDate("tomorrow", zone))) }],
        },
  );
  const resting = !!task.snoozedUntil && task.snoozedUntil > now;
  return (
    <li className={cx("task", resting && "is-snoozed", swipe.className)} ref={swipe.ref} style={swipe.style} onPointerDown={swipe.onPointerDown} onContextMenu={menu.fromContext}>
      {swipe.layer}
      <button type="button" className={cx("task__check", priorityRank(task.priority) >= 2 && "is-high")} onClick={complete} disabled={busy} aria-label={`Mark ${task.title} done`}>
        {busy ? <Spinner size={14} /> : <Check size={13} className="task__tick" aria-hidden />}
      </button>
      <button type="button" className="task__body" onClick={edit}>
        <span className="task__line">
          <span className="task__title">{task.title}</span>
          {/* Due, priority, and status as tinted words after the title, as Things writes them. */}
          <span className="task__details">
            {task.deadline && <span className={cx("detail", late && "is-late")}>Due {describe(task.deadline)}</span>}
            {priorityRank(task.priority) >= 2 && <span className="detail is-high">{capital(task.priority)}</span>}
            {(task.status === "in_progress" || task.status === "blocked") && (
              <span className={cx("detail", task.status === "blocked" ? "is-blocked" : "is-active")}>{statusLabel[task.status]}</span>
            )}
            {task.scheduled && (
              <span className="detail">
                <CalendarDays size={12} aria-hidden /> {describe(task.scheduled)}
              </span>
            )}
            {resting && (
              <span className="detail is-snoozed">
                <Moon size={12} aria-hidden /> Until {formatMoment(task.snoozedUntil!, task.deadline?.zone ?? task.scheduled?.zone ?? zone)}
              </span>
            )}
          </span>
        </span>
        {task.details && <span className="task__notes">{task.details}</span>}
      </button>
      <Button variant="ghost" size="sm" label={`Actions for ${task.title}`} icon={<MoreHorizontal size={16} />} onClick={menu.fromButton} className="task__more" />
      {menu.at && <Menu at={menu.at} onClose={menu.close} items={taskMenu(task, zone, apply, edit)} />}
    </li>
  );
}

/** An optional day, with or without a time, edited in the hub's zone. */
interface DateChoice {
  on: boolean;
  timed: boolean;
  day: string;
  time: string;
}

function choice(time: HubTime | undefined, defaultHour: number, zone: string): DateChoice {
  if (!time) return { on: false, timed: false, day: dayString(new Date(), zone), time: `${String(defaultHour).padStart(2, "0")}:00` };
  if (time.kind === "day") return { on: true, timed: false, day: time.date, time: `${String(defaultHour).padStart(2, "0")}:00` };
  const p = zonedParts(time.at, time.zone);
  return { on: true, timed: true, day: dayString(time.at, time.zone), time: `${String(p.hour).padStart(2, "0")}:${String(p.minute).padStart(2, "0")}` };
}

function value(c: DateChoice, zone: string): HubTime | undefined {
  if (!c.on || !c.day) return undefined;
  if (!c.timed) return { kind: "day", date: c.day, zone };
  const [y, m, d] = c.day.split("-").map(Number);
  const [h, mi] = c.time.split(":").map(Number);
  return { kind: "moment", at: zonedInstant(y, m, d, h || 0, mi || 0, zone), zone };
}

function DateField({ label, c, set, footer }: { label: string; c: DateChoice; set: (c: DateChoice) => void; footer?: string }) {
  return (
    <fieldset className="date-field">
      <div className="date-field__row">
        <legend>{label}</legend>
        <Switch checked={c.on} onChange={(on) => set({ ...c, on })} label={label} />
      </div>
      {c.on && (
        <div className="date-field__inputs">
          <input type="date" value={c.day} onChange={(e) => set({ ...c, day: e.target.value })} aria-label={`${label} day`} />
          <label className="inline-check">
            <input type="checkbox" checked={c.timed} onChange={(e) => set({ ...c, timed: e.target.checked })} /> At a time
          </label>
          {c.timed && <input type="time" value={c.time} onChange={(e) => set({ ...c, time: e.target.value })} aria-label={`${label} time`} />}
        </div>
      )}
      {footer && c.on && !c.timed && <p className="muted small">{footer}</p>}
    </fieldset>
  );
}

/** Creates a task or edits one's title, dates, priority, and status. */
/** Projects with agents or sessions, and any a task already names. */
function projectChoices(current: string): string[] {
  const names = [...chat.tree(store.state).sections.map((s) => s.title), ...(store.projects ?? []).map((p) => p.name), ...(store.tasks?.tasks ?? []).flatMap((t) => t.projectIds), current];
  return [...new Set(names.filter((n) => n && n !== "Master"))].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" }));
}

/** Creates a task, filed under `project` when given, or edits one. */
export function TaskEditor({ task, project: filed, zone, onClose }: { task?: PersonalTask; project?: string; zone: string; onClose: () => void }) {
  const [title, setTitle] = useState(task?.title ?? "");
  const [notes, setNotes] = useState(task?.details ?? "");
  const notesTooLong = new TextEncoder().encode(notes.trim()).length > MAX_NOTES;
  // The project it's filed under; empty is personal.
  const [project, setProject] = useState(task ? (task.projectIds[0] ?? "") : (filed ?? ""));
  useApp((s) => s.projects);
  useEffect(() => {
    if (!store.projects) store.refreshProjects();
  }, []);
  // Changing the project keeps any further ones the task names.
  const rest = task ? task.projectIds.slice(1).filter((p) => p !== project) : [];
  const projects = project ? [project, ...rest] : rest;
  const [priority, setPriority] = useState<TaskPriority>(task?.priority ?? "normal");
  const [status, setStatus] = useState<TaskStatus>(task?.status ?? "open");
  const [start, setStart] = useState(() => choice(task?.scheduled, 9, zone));
  const [deadline, setDeadline] = useState(() => choice(task?.deadline, 17, zone));
  const [saving, setSaving] = useState(false);
  const [waking, setWaking] = useState(false);
  const trimmed = title.trim();
  const changed = !task || trimmed !== task.title || notes.trim() !== task.details || priority !== task.priority || status !== task.status || projects.join("\n") !== task.projectIds.join("\n") || !sameHubTime(value(start, zone), task.scheduled) || !sameHubTime(value(deadline, zone), task.deadline);
  const canSave = !!trimmed && !saving && changed && !notesTooLong;
  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    const applied = await store.changeTask(
      changeDetails(task, { title: trimmed, notes, scheduled: value(start, zone), deadline: value(deadline, zone), priority, status: task ? status : undefined, projects }),
      task ? undefined : "Task added",
    );
    setSaving(false);
    if (applied) onClose();
  };
  return (
    <Dialog
      title={task ? "Edit task" : "New task"}
      onClose={onClose}
      dismissable={!saving}
      footer={
        <>
          <Button onClick={onClose} disabled={saving}>
            Cancel
          </Button>
          <Button variant="primary" onClick={save} disabled={!canSave} busy={saving}>
            {task ? "Save" : "Add"}
          </Button>
        </>
      }
    >
      <form
        className="form"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <label className="field">
          <span className="field__label">Title</span>
          <textarea value={title} onChange={(e) => setTitle(e.target.value)} rows={2} autoFocus={!task} name="title" />
        </label>
        <label className="field">
          <span className="field__label">Notes</span>
          <textarea className="field__notes" value={notes} onChange={(e) => setNotes(e.target.value)} rows={4} name="notes" />
          {notesTooLong && <span className="field__help is-error">Notes can be at most 16 KB.</span>}
        </label>
        <div className="field-row">
          <label className="field">
            <span className="field__label">Priority</span>
            <select value={priority} onChange={(e) => setPriority(e.target.value as TaskPriority)}>
              {PRIORITIES.map((p) => (
                <option key={p} value={p}>
                  {capital(p)}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            <span className="field__label">Project</span>
            <select value={project} onChange={(e) => setProject(e.target.value)}>
              <option value="">Personal</option>
              {projectChoices(project).map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </select>
          </label>
          {task && (
            <label className="field">
              <span className="field__label">Status</span>
              <select value={status} onChange={(e) => setStatus(e.target.value as TaskStatus)}>
                {(["open", "in_progress", "blocked"] as TaskStatus[]).map((s) => (
                  <option key={s} value={s}>
                    {statusLabel[s]}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        <DateField label="Start" c={start} set={setStart} />
        <DateField label="Deadline" c={deadline} set={setDeadline} footer="Due by the end of the day." />
        {task?.snoozedUntil && task.snoozedUntil > new Date() && (
          <div className="notice">
            <p>Snoozed until {formatMoment(task.snoozedUntil, zone)}. Snoozing only pauses reminders; it never moves the deadline.</p>
            <Button
              size="sm"
              busy={waking}
              disabled={saving}
              onClick={async () => {
                setWaking(true);
                await store.changeTask(changeSnooze(task));
                setWaking(false);
                onClose();
              }}
            >
              Stop snoozing
            </Button>
          </div>
        )}
        <p className="muted small">Times are in {zone}.</p>
      </form>
    </Dialog>
  );
}

function EntryChip({ entry, zone, compact, onOpen, style }: { entry: AgendaEntry; zone: string; compact?: boolean; onOpen: () => void; style?: React.CSSProperties }) {
  return (
    <button type="button" className={cx("entry", `entry--${entry.kind}`, compact && "is-compact")} onClick={onOpen} style={style}>
      <span className="entry__title">{entry.task.title}</span>
      <span className="entry__meta">
        {entry.kind === "deadline" ? <Flag size={11} aria-hidden /> : <CalendarDays size={11} aria-hidden />}
        {entry.time && <span className="num">{formatTime(entry.time, zone)}</span>}
        {entry.carriedFrom ? <span>Planned {describe(entry.carriedFrom)}</span> : <span>{entry.kind === "deadline" ? "Due" : "Start"}</span>}
      </span>
    </button>
  );
}

const HOUR = 52;

/** Side-by-side columns for entries less than an hour apart. */
function columns(entries: AgendaEntry[]): Map<string, [number, number]> {
  const groups: AgendaEntry[][] = [];
  for (const entry of entries) {
    const last = groups[groups.length - 1]?.at(-1);
    if (last?.time && entry.time && entry.time.getTime() - last.time.getTime() < 3_600_000) groups[groups.length - 1].push(entry);
    else groups.push([entry]);
  }
  const result = new Map<string, [number, number]>();
  for (const group of groups) group.forEach((e, i) => result.set(e.id, [i, group.length]));
  return result;
}

function offset(time: Date, zone: string): number {
  const p = zonedParts(time, zone);
  return (p.hour + p.minute / 60) * HOUR;
}

/** To-dos across the week and through each day's hours, in the hub's zone. Starts in brass, deadlines in rose. */
function TaskCalendar({ tasks, edit }: { tasks: TaskList; edit: (t: PersonalTask) => void }) {
  const zone = validZone(tasks.timezone) ? tasks.timezone : localZone();
  const [day, setDay] = useState(() => new Date());
  const [wide, setWide] = useState(true);
  const host = useRef<HTMLDivElement>(null);
  const timeline = useRef<HTMLDivElement>(null);
  const now = new Date();
  const week = startOfWeek(day, zone);
  const days = wide ? Array.from({ length: 7 }, (_, i) => addDays(week, i, zone)) : [startOfDay(day, zone)];
  const weekLoad = load(tasks, week, 7, now);
  const today = startOfDay(now, zone);
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const observer = new ResizeObserver(() => setWide(el.clientWidth >= 820));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const timed = days.flatMap((d) => agenda(tasks, d, now).filter((e) => e.time));
    const first = timed.map((e) => zonedParts(e.time!, zone).hour).sort((a, b) => a - b)[0];
    const hour = first ?? (days.some((d) => sameDay(d, now, zone)) ? zonedParts(now, zone).hour : 8);
    timeline.current?.scrollTo({ top: Math.max(0, hour - 1) * HOUR });
    // Only when the shown days change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dayString(days[0], zone), wide]);
  const lateList = ordered(tasks, now).filter((t) => overdue(t, now));
  const showsToday = days.some((d) => sameDay(d, today, zone));
  const step = (n: number) => setDay((d) => addDays(d, n, zone));
  // A finger's swipe left shows the next day, right the one before, as on iOS; the week on a wide screen.
  useDaySwipe(host, (by) => step(wide ? 7 * by : by));
  return (
    <div
      className="calendar"
      ref={host}
      onKeyDown={(e) => {
        if ((e.target as HTMLElement).closest("input, textarea, select")) return;
        if (e.key === "ArrowLeft") step(wide ? -7 : -1);
        if (e.key === "ArrowRight") step(wide ? 7 : 1);
      }}
    >
      <div className="calendar__bar">
        <Button variant="ghost" size="sm" label={wide ? "Previous week" : "Previous day"} icon={<ChevronLeft size={16} />} onClick={() => step(wide ? -7 : -1)} />
        <h2 className="calendar__month">{new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric", timeZone: zone }).format(day)}</h2>
        <Button variant="ghost" size="sm" label={wide ? "Next week" : "Next day"} icon={<ChevronRight size={16} />} onClick={() => step(wide ? 7 : 1)} />
        {!sameDay(day, now, zone) && (
          <Button size="sm" onClick={() => setDay(new Date())}>
            Today
          </Button>
        )}
        <span className="muted small calendar__zone">{zone}</span>
      </div>
      {!wide && (
        <div className="week-strip" role="tablist" aria-label="Week">
          {Array.from({ length: 7 }, (_, i) => addDays(week, i, zone)).map((d, i) => (
            <button
              type="button"
              key={i}
              role="tab"
              aria-selected={sameDay(d, day, zone)}
              className={cx("week-strip__day", sameDay(d, day, zone) && "is-on", sameDay(d, now, zone) && "is-today")}
              onClick={() => setDay(d)}
              aria-label={`${formatDay(d, zone)}, ${weekLoad[i]} items`}
            >
              <span className="week-strip__name">{new Intl.DateTimeFormat(undefined, { weekday: "narrow", timeZone: zone }).format(d)}</span>
              <span className="week-strip__num num">{zonedParts(d, zone).day}</span>
              <span className="week-strip__load" aria-hidden>
                {Array.from({ length: Math.min(weekLoad[i], 3) }, (_, j) => (
                  <span key={j} />
                ))}
              </span>
            </button>
          ))}
        </div>
      )}
      <div className="calendar__grid" style={{ "--days": days.length } as React.CSSProperties}>
        <div className="calendar__heads">
          <span className="calendar__corner" />
          {days.map((d, i) => (
            <button type="button" key={i} className={cx("calendar__head", sameDay(d, now, zone) && "is-today")} onClick={() => setDay(d)}>
              <span>{new Intl.DateTimeFormat(undefined, { weekday: "short", timeZone: zone }).format(d)}</span>
              <span className="num calendar__date">{zonedParts(d, zone).day}</span>
              {/* The week strip's dots: how full each day is, up to three. */}
              {wide && (
                <span className="week-strip__load calendar__load" aria-hidden>
                  {Array.from({ length: Math.min(weekLoad[i], 3) }, (_, j) => (
                    <span key={j} />
                  ))}
                </span>
              )}
            </button>
          ))}
        </div>
        <div className="calendar__allday">
          <span className="calendar__corner muted small">all day</span>
          {days.map((d, i) => {
            const entries = agenda(tasks, d, now).filter((e) => !e.time);
            const late = sameDay(d, now, zone) ? lateList : [];
            return (
              <div key={i} className="calendar__cell">
                {late.length > 0 && <span className="late-label">{late.length} overdue</span>}
                {late.map((t) => (
                  <EntryChip key={`late-${t.id}`} entry={{ id: `late-${t.id}`, task: t, kind: "deadline" }} zone={zone} onOpen={() => edit(t)} />
                ))}
                {entries.map((e) => (
                  <EntryChip key={e.id} entry={e} zone={zone} onOpen={() => edit(e.task)} />
                ))}
              </div>
            );
          })}
        </div>
        <div className="calendar__timeline" ref={timeline}>
          <div className="calendar__hours" style={{ height: HOUR * 24 }}>
            {Array.from({ length: 24 }, (_, h) => (
              <div key={h} className="calendar__hour" style={{ top: h * HOUR }}>
                <span className="num">{String(h).padStart(2, "0")}:00</span>
              </div>
            ))}
            <div className="calendar__days">
              {days.map((d, i) => {
                const timed = agenda(tasks, d, now).filter((e) => e.time);
                const cols = columns(timed);
                return (
                  <div key={i} className={cx("calendar__day", sameDay(d, now, zone) && "is-today")}>
                    {sameDay(d, now, zone) && <span className="now-line" style={{ top: offset(now, zone) }} aria-hidden />}
                    {timed.map((e) => {
                      const [col, count] = cols.get(e.id) ?? [0, 1];
                      return (
                        <EntryChip
                          key={e.id}
                          entry={e}
                          zone={zone}
                          compact
                          onOpen={() => edit(e.task)}
                          style={{ top: offset(e.time!, zone), height: HOUR * 0.85, left: `calc(${(100 / count) * col}% + 2px)`, width: `calc(${100 / count}% - 4px)` }}
                        />
                      );
                    })}
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      </div>
      {!showsToday && lateList.length > 0 && <p className="muted small calendar__late">{lateList.length} overdue on today.</p>}
    </div>
  );
}

/** The hub's tasks by project, or with `project` only the tasks filed under it. */
export function Tasks({ project, open }: { project?: string; open?: string }) {
  const all = useApp((s) => s.tasks);
  const tasks = useMemo(() => (all && project !== undefined ? { ...all, tasks: all.tasks.filter((t) => t.projectIds.includes(project)) } : all), [all, project]);
  const loading = useApp((s) => s.tasksLoading);
  const online = useApp((s) => s.link.kind === "online");
  const [calendar, setCalendar] = useState<boolean>(() => readLocal("tasksCalendar", false));
  const [editing, setEditing] = useState<{ task?: PersonalTask } | null>(null);
  // A task named in the address opens once the list has it.
  const [opened, setOpened] = useState<string>();
  useEffect(() => {
    const task = open && open !== opened ? tasks?.tasks.find((t) => t.id === open) : undefined;
    if (task) {
      setOpened(open);
      setEditing({ task });
    }
  }, [open, opened, tasks]);
  const [working, setWorking] = useState<Set<string>>(new Set());
  const pull = usePullToRefresh(() => store.refreshTasks());
  // Completed here this session, kept visible so they can be reopened.
  const [finished, setFinished] = useState<PersonalTask[]>([]);
  useEffect(() => {
    // Reconnects already reread the list.
    if (online && !store.tasksLoading) store.refreshTasks();
  }, [online]);
  useEffect(() => {
    const sync = () => setCalendar(readLocal("tasksCalendar", false));
    window.addEventListener("hashchange", sync);
    return () => window.removeEventListener("hashchange", sync);
  }, []);
  const zone = tasks?.timezone ?? localZone();
  const busy = (id: string, on: boolean) =>
    setWorking((w) => {
      const next = new Set(w);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  const apply = async (change: TaskChange) => {
    if (!change.id || working.has(change.id)) return;
    busy(change.id, true);
    await store.changeTask(change);
    busy(change.id, false);
  };
  const complete = async (task: PersonalTask) => {
    if (working.has(task.id)) return;
    busy(task.id, true);
    const result = await store.changeTask(changeStatus(task, "done"));
    if (result) setFinished((f) => [...f, { ...task, status: "done", hash: typeof result.hash === "string" ? result.hash : task.hash }]);
    busy(task.id, false);
  };
  const reopen = async (task: PersonalTask) => {
    busy(task.id, true);
    if (await store.changeTask(changeStatus(task, "open"))) setFinished((f) => f.filter((t) => t.id !== task.id));
    busy(task.id, false);
  };
  const sections = useMemo((): { title: string; project?: string; personal?: boolean; tasks: PersonalTask[] }[] => {
    if (!tasks?.available) return [];
    const now = new Date();
    const list = ordered(tasks, now).filter((t) => !finished.some((f) => f.id === t.id));
    const late = list.filter((t) => overdue(t, now));
    const resting = list.filter((t) => snoozed(t, now) && !overdue(t, now));
    const dated = list.filter((t) => !overdue(t, now) && !snoozed(t, now) && (t.deadline ?? t.scheduled));
    const anytime = list.filter((t) => !snoozed(t, now) && !t.deadline && !t.scheduled);
    if (project === undefined) {
      // Every task, by project: personal first, snoozed ones apart.
      const awake = list.filter((t) => !resting.includes(t));
      return [
        ...grouped({ ...tasks, tasks: awake }, now).map((g) => ({ title: g.project ?? "Personal", project: g.project, personal: !g.project, tasks: g.tasks })),
        ...(resting.length ? [{ title: "Snoozed", tasks: resting }] : []),
      ];
    }
    return [
      { title: "Overdue", tasks: late },
      { title: late.length ? "Later" : "Upcoming", tasks: dated },
      { title: "Anytime", tasks: anytime },
      { title: "Snoozed", tasks: resting },
    ].filter((s) => s.tasks.length);
  }, [tasks, finished, project]);

  return (
    <main className="screen screen--tasks" aria-label="Tasks">
      <header className="screen__head">
        <h1>{project ?? "Tasks"}</h1>
        {project !== undefined && (
          <Button variant="ghost" size="sm" onClick={() => store.show({ kind: "tasks" })}>
            All tasks
          </Button>
        )}
        {tasks?.available && (
          <Segmented
            label="View"
            value={calendar ? "calendar" : "list"}
            onChange={(v) => {
              setCalendar(v === "calendar");
              writeLocal("tasksCalendar", v === "calendar");
            }}
            options={[
              { value: "list", label: <List size={15} aria-label="List" />, title: "List" },
              { value: "calendar", label: <CalendarDays size={15} aria-label="Calendar" />, title: "Calendar" },
            ]}
          />
        )}
        <span className="screen__spacer" />
        <Button variant="ghost" label="Refresh" icon={loading ? <Spinner /> : <RotateCw size={16} />} onClick={() => store.refreshTasks()} />
        {tasks?.available && (
          <Button variant="primary" icon={<Plus size={16} />} onClick={() => setEditing({})}>
            New task
          </Button>
        )}
      </header>
      {!tasks ? (
        <div className="screen__body center">
          <Spinner size={20} label="Loading tasks" />
        </div>
      ) : !tasks.available ? (
        <div className="screen__body">
          <Empty title="Tasks unavailable" action={<Button variant="primary" onClick={() => store.refreshTasks()}>Try again</Button>}>
            {tasks.message ?? "Try again later."}
          </Empty>
        </div>
      ) : calendar ? (
        <div className="screen__body screen__body--flush">
          <TaskCalendar tasks={tasks} edit={(t) => setEditing({ task: t })} />
        </div>
      ) : (
        <div className="screen__body" ref={pull.ref}>
          {pull.indicator}
          <div className="tasks">
            {!sections.length && !finished.length && (
              <Empty title="All clear" action={<Button variant="primary" onClick={() => setEditing({})}>New task</Button>}>
                {project !== undefined ? `No active tasks in ${project}.` : "No active tasks."}
              </Empty>
            )}
            {sections.map((section) => (
              <section key={section.title} className="task-section">
                {section.project ? (
                  <h2 className="task-section__project">
                    <a href={`#/${routePath({ kind: "tasks", project: section.project })}`} title="Show only this project's tasks">
                      <Folder size={15} aria-hidden /> {section.project}
                      <ChevronRight size={14} aria-hidden />
                    </a>
                  </h2>
                ) : section.personal ? (
                  <h2 className="task-section__project">
                    <span>
                      <User size={15} aria-hidden /> Personal
                    </span>
                  </h2>
                ) : (
                  <h2 className={cx(section.title === "Overdue" && "is-late")}>{section.title}</h2>
                )}
                <ul>
                  {section.tasks.map((task) => (
                    <TaskRow key={task.id} task={task} zone={zone} busy={working.has(task.id)} complete={() => complete(task)} edit={() => setEditing({ task })} apply={apply} />
                  ))}
                </ul>
              </section>
            ))}
            {finished.length > 0 && (
              <section className="task-section">
                <h2>Done</h2>
                <ul>
                  {finished.map((task) => (
                    <li key={task.id} className="task is-done">
                      <span className="task__check is-done" aria-hidden>
                        <Check size={13} />
                      </span>
                      <span className="task__body">
                        <span className="task__title">{task.title}</span>
                      </span>
                      <Button size="sm" onClick={() => reopen(task)} busy={working.has(task.id)}>
                        Reopen
                      </Button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            {tasks.pending > 0 && (
              <p className="muted small pending">
                <Inbox size={14} aria-hidden /> {tasks.pending === 1 ? "1 capture is waiting for Master." : `${tasks.pending} captures are waiting for Master.`}
              </p>
            )}
          </div>
        </div>
      )}
      {editing && <TaskEditor task={editing.task} project={project} zone={zone} onClose={() => setEditing(null)} />}
    </main>
  );
}

export { dayString };
