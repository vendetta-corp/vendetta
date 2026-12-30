// The connection side of the mock: frames out, the event log, timers that a reset cancels, and the
// state every client gets.

import { deflateRawSync } from "node:zlib";
import { replied } from "./ledger";
import { silent } from "./link";
import { custom } from "./custom";
import { type J, WEB_BASE, now, sockets } from "./base";
import { checkoutOf, withProjectId } from "./projects";
import { pinnedField } from "./pins";
import { listAfter, listField } from "./list";
import { chatLines } from "./log";
import { addLive, conversationHash, deletesAt, ephemeral, features, groups, HARNESSES, kept, keyOf, sandboxOf, managersAbove, messages, progress, queues, sharing, shownState, stoppedMs, activeMs, teamMember, topics } from "./world";

/** Long frames go deflated, as the server sends them. */
export function out(ws: any, text: string | Uint8Array) {
  if (silent(ws)) return;
  // A command's first reply is its answer from now on.
  if (typeof text === "string" && text.length < 4096) replied(text, out);
  if (typeof text === "string" && text.length >= 2048) return ws.send(deflateRawSync(text));
  return ws.send(text);
}
export let epoch = "mock-" + now.toString(36);
export let seq = 0;
export const log: { seq: number; frame: string }[] = [];

/** Refuses an owner message as the worker does: `rejected`, then why in a second `outcome`. */
export function refuse(topic: string | undefined, owner: J, reason: string, after: number) {
  later(() => {
    owner.outcome = "rejected";
    emit({ type: "outcome", topic, id: owner.id, outcome: "rejected" });
  }, after);
  later(() => {
    owner.reason = reason;
    emit({ type: "outcome", topic, id: owner.id, outcome: "rejected", reason });
  }, after + 150);
}
/** Waiting owner prompts a restart took from `messages`, which the router still follows by ID. */
export const followed: J[] = [];
/** Bumped by every reset, so timers of an earlier test do nothing. */
let generation = 0;
/** A reset's fresh start: timers of an earlier test do nothing, and the event log begins again. */
export function restartLog() {
  generation += 1;
  epoch = "mock-" + Date.now().toString(36);
  log.length = 0;
  followed.length = 0;
  seq = 0;
  sentState.clear();
}
export function later(fn: () => void, ms: number) {
  const started = generation;
  setTimeout(() => started === generation && fn(), ms);
}

/** A chat as the server sends it: `manager`, `muted`, `kept`, and `reload_pending` always, `managers` with those that have a chat, while any does, `deletes_ms` while auto-delete would remove it. */
function wireTopic(t: J): J {
  const { managers, peerSandbox: _peerSandbox, ignoresStop: _ignoresStop, stopping_ms, stale_build, ...rest } = t;
  const key = t.master ? "k-master" : keyOf(t.id);
  const group = groups.find((g) => g.id === t.group);
  const project = group?.name ?? "";
  const state = shownState(t);
  sentState.set(t.id, teamOf(t));
  return {
    ...rest,
    // `null`: none, as the server sends a chat whose harness it has not heard of.
    provider: t.provider === null ? undefined : (t.provider ?? "claude"),
    state,
    ...teamMember(t),
    manager: t.manager === true,
    muted: t.muted === true,
    kept: kept.has(key),
    ephemeral: ephemeral.has(key),
    reload_pending: t.reload_pending === true,
    // A Stop it outlived, while its process runs on.
    ...(stopping_ms !== undefined && t.state !== "exited" ? { stopping_ms } : {}),
    // An older build of its harness, while its agent runs.
    ...(stale_build && t.state !== "exited" ? { stale_build } : {}),
    ...deletesAt(key, t.state, project, stoppedMs[t.id]),
    ...((managers ?? []).some((m: string) => topics[m]) ? { managers: (managers as string[]).filter((m) => topics[m]) } : {}),
    ...sandboxOf(t.id),
    ...checkoutOf(t, group),
    ...sharing.topicFields(t),
    // Bound once the agent has a conversation: a new one still starting has none.
    ...(t.start ? {} : { conversation: conversationHash(key) }),
  };
}

/**
 * Stores a message's new content at its next revision and announces it, as the
 * server does: a running turn whose earlier responses stay as a `progress`
 * event with what changed at its end, anything else as an `edit`.
 */
export function change(next: J): J {
  const index = messages.findIndex((m) => m.id === next.id && (m.topic ?? null) === (next.topic ?? null));
  const before = index >= 0 ? messages[index] : undefined;
  const after: J = { ...next, rev: (before?.rev ?? 0) + 1 };
  if (index >= 0) messages[index] = after;
  const old: string[] = before?.responses ?? [];
  const now: string[] = after.responses ?? [];
  let from = 0;
  while (from < old.length && from < now.length && old[from] === now[from]) from++;
  const progress = before?.format === "progress" && after.format === "progress" && now.length > 0 && (from > 0 || old.length === 0);
  if (!progress) {
    emit({ type: "edit", message: after });
    return after;
  }
  emit({
    type: "progress",
    ...(after.topic ? { topic: after.topic } : {}),
    id: after.id,
    base: before?.rev ?? 0,
    rev: after.rev,
    from,
    responses: now.slice(from),
    same: (after.same ?? []).slice(from),
    ...(after.thinking?.length ? { thinking: after.thinking } : {}),
    ...(after.links?.length ? { links: after.links } : {}),
    ...(after.refs?.length ? { refs: after.refs } : {}),
    edited: after.edited ?? Date.now(),
  });
  return after;
}

/** Called after every event, as plugins that watch the world see it change. */
export const emitted = new Set<() => void>();

/** Each chat's state and named member as last sent: a member's change sends its managers' whose own changed with it. */
const sentState = new Map<string, string>();
const teamOf = (t: J) => JSON.stringify([shownState(t), teamMember(t)]);

export function emit(frame: J) {
  for (const watch of emitted) watch();
  seq += 1;
  const text = JSON.stringify({ ...(frame.type === "topic" ? { ...frame, topic: wireTopic(frame.topic) } : frame), seq });
  log.push({ seq, frame: text });
  if (log.length > 500) log.shift();
  for (const ws of sockets) if (ws.data.authed) out(ws, text);
  listAfter(frame.type);
  if (frame.type !== "topic" || !frame.topic?.id) return;
  for (const m of managersAbove(frame.topic.id)) if (sentState.get(m) !== teamOf(topics[m])) emit({ type: "topic", topic: topics[m] });
}

/** As the server: each chat's newest `size` messages in a snapshot, the rest read by `older`; 0 sends every one. `/window?n=20` sets it; `/unsent?topic=ID` leaves out all of that chat's. */
export const windowing = { size: 0, unsent: "" };

/** The messages a snapshot sends, and the chats (`""` the root) whose older ones it leaves for `older`. */
function windowed(): { sent: J[]; older: string[] } {
  if (!windowing.size && !windowing.unsent) return { sent: messages, older: [] };
  const size = windowing.size || Infinity;
  const unsent = (k: string) => k !== "" && k === windowing.unsent;
  const counts = new Map<string, number>();
  for (const m of messages) counts.set(m.topic ?? "", (counts.get(m.topic ?? "") ?? 0) + 1);
  const seen = new Map<string, number>();
  const sent = messages.filter((m) => {
    const k = m.topic ?? "";
    const n = (seen.get(k) ?? 0) + 1;
    seen.set(k, n);
    return n > counts.get(k)! - size && !unsent(k);
  });
  return { sent, older: [...counts].filter(([k, n]) => n > size || unsent(k)).map(([k]) => k) };
}

/** The full state. */
export function snapshot(): J {
  const { sent, older } = windowed();
  return {
    type: "snapshot",
    epoch,
    seq,
    groups: groups.map(withProjectId),
    topics: Object.values(topics).map(wireTopic),
    messages: sent,
    ...(older.length ? { older } : {}),
    waiting: [...messages.filter((m) => m.from === "owner" && m.receipt === "waiting"), ...followed].map(({ topic, id, receipt, cancellable }) => ({ topic, id, receipt, cancellable })),
    lines: chatLines(),
    root_read: "0",
    queues: Object.entries(queues).map(([topic, q]) => ({ topic, ...q })),
    progress: Object.entries(progress).map(([topic, p]) => ({ topic, progress: p })),
    device: custom.device ?? "mock-web",
    features,
    harnesses: HARNESSES,
    web_base: WEB_BASE,
    ...pinnedField(),
    ...listField(),
  };
}

export function setState(topic: string, state: string, limitResetsMs?: number, background?: { jobs: number; since_ms: number }, turnStartedMs?: number, compactingMs?: number) {
  if (state === "exited") stoppedMs[topic] ??= Date.now();
  else delete stoppedMs[topic];
  activeMs[topic] = Date.now();
  // Tool calls are in flight only while the agent runs; a reset time only while it is limited; background work only while it runs.
  const { tools, stopping_ms, limit_resets_ms: _, background: __, turn_started_ms: ___, compacting_ms: ____, ...rest } = topics[topic];
  // An exit ends a Stop it outlived.
  const kept = { ...rest, ...(state !== "exited" && stopping_ms !== undefined ? { stopping_ms } : {}) };
  const resets = state === "limited" && limitResetsMs !== undefined ? { limit_resets_ms: limitResetsMs } : state === "running" && background ? { background } : {};
  // A running turn's start, as the worker says it, only while it runs one.
  const turn = state === "running" && !background && turnStartedMs !== undefined ? { turn_started_ms: turnStartedMs } : {};
  const compacting = state !== "exited" && compactingMs !== undefined ? { compacting_ms: compactingMs } : {};
  topics[topic] = state === "running" && tools?.length ? { ...kept, state, tools, ...turn, ...compacting } : { ...kept, state, ...resets, ...turn, ...compacting };
  emit({ type: "topic", topic: topics[topic] });
}

/** The running agent's tool calls in flight, oldest first, or with none open its newest, done; a topic event follows each change. */
export function setTools(topic: string, tools: J[]) {
  if (topics[topic]?.state !== "running") return;
  const { tools: _, ...rest } = topics[topic];
  topics[topic] = tools.length ? { ...rest, tools } : rest;
  emit({ type: "topic", topic: topics[topic] });
}

/** A chat's working subagents, oldest started first, whatever its state; a topic event follows each change. */
export function setSubagents(topic: string, subagents: J[]) {
  if (!topics[topic]) return;
  const { subagents: _, ...rest } = topics[topic];
  topics[topic] = subagents.length ? { ...rest, subagents } : rest;
  emit({ type: "topic", topic: topics[topic] });
}

/** How many jobs a chat's agent has in the background, servers among them, whatever its state; a topic event follows. */
export function setRunningJobs(topic: string, count: number) {
  if (!topics[topic]) return;
  const { running_jobs: _, ...rest } = topics[topic];
  topics[topic] = count ? { ...rest, running_jobs: count } : rest;
  emit({ type: "topic", topic: topics[topic] });
}

export function reply(topic: string | null, text: string, delay = 600, extra: J = {}) {
  later(() => emit({ type: "message", message: addLive({ topic, from: "agent", ts: Date.now(), text, ...extra }) }), delay);
}
