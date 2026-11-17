// The connection side of the mock: frames out, the event log, timers that a reset cancels, and the
// state every client gets.

import { deflateRawSync } from "node:zlib";
import { silent } from "./link";
import { type J, now, sockets } from "./base";
import { add, deletesAt, ephemeral, features, groups, kept, keyOf, machineOf, messages, progress, queues, sharing, stoppedMs, topics } from "./world";

/** Long frames go deflated, as the server sends them. */
export function out(ws: any, text: string | Uint8Array) {
  if (silent(ws)) return;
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
/** Bumped by every reset, so timers of an earlier test do nothing. */
let generation = 0;
/** A reset's fresh start: timers of an earlier test do nothing, and the event log begins again. */
export function restartLog() {
  generation += 1;
  epoch = "mock-" + Date.now().toString(36);
  log.length = 0;
  seq = 0;
}
export function later(fn: () => void, ms: number) {
  const started = generation;
  setTimeout(() => started === generation && fn(), ms);
}

/** A chat as the server sends it: `manager`, `muted`, `kept`, and `reload_pending` always, `managers` with those that have a chat, while any does, `deletes_ms` while auto-delete would remove it. */
function wireTopic(t: J): J {
  const { managers, peerMachine: _peerMachine, ...rest } = t;
  const key = t.master ? "k-master" : keyOf(t.id);
  const project = groups.find((g) => g.id === t.group)?.name ?? "";
  return {
    ...rest,
    manager: t.manager === true,
    muted: t.muted === true,
    kept: kept.has(key),
    ephemeral: ephemeral.has(key),
    reload_pending: t.reload_pending === true,
    ...deletesAt(key, t.state, project, stoppedMs[t.id]),
    ...((managers ?? []).some((m: string) => topics[m]) ? { managers: (managers as string[]).filter((m) => topics[m]) } : {}),
    ...machineOf(t.id),
    ...sharing.topicFields(t),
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
  const after = { ...next, rev: (before?.rev ?? 0) + 1 };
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
  const unchanged = JSON.stringify([before.plan, before.footer]) === JSON.stringify([after.plan, after.footer]);
  emit({
    type: "progress",
    ...(after.topic ? { topic: after.topic } : {}),
    id: after.id,
    base: before.rev ?? 0,
    rev: after.rev,
    from,
    responses: now.slice(from),
    same: (after.same ?? []).slice(from),
    ...(after.thinking?.length ? { thinking: after.thinking } : {}),
    ...(unchanged ? { plan_unchanged: true } : { plan: after.plan, footer: after.footer }),
    ...(after.links?.length ? { links: after.links } : {}),
    ...(after.refs?.length ? { refs: after.refs } : {}),
    edited: after.edited ?? Date.now(),
  });
  return after;
}

/** Called after every event, as plugins that watch the world see it change. */
export const emitted = new Set<() => void>();

export function emit(frame: J) {
  for (const watch of emitted) watch();
  seq += 1;
  const text = JSON.stringify({ ...(frame.type === "topic" ? { ...frame, topic: wireTopic(frame.topic) } : frame), seq });
  log.push({ seq, frame: text });
  if (log.length > 500) log.shift();
  for (const ws of sockets) if (ws.data.authed) out(ws, text);
}

/** The full state, without transcript history the client already holds by content key. */
export function snapshot(known: Set<string> = new Set()): J {
  return {
    type: "snapshot",
    epoch,
    seq,
    groups,
    topics: Object.values(topics).map(wireTopic),
    messages: messages.filter((m) => !(m.history && m.same?.length && m.same.every((key: string) => known.has(key)))),
    root_read: "0",
    queues: Object.entries(queues).map(([topic, q]) => ({ topic, ...q })),
    progress: Object.entries(progress).map(([topic, p]) => ({ topic, progress: p })),
    device: "mock-web",
    features,
  };
}

export function setState(topic: string, state: string) {
  if (state === "exited") stoppedMs[topic] ??= Date.now();
  else delete stoppedMs[topic];
  // Tool calls are in flight only while the agent runs.
  const { tools, ...rest } = topics[topic];
  topics[topic] = state === "running" && tools?.length ? { ...rest, state, tools } : { ...rest, state };
  emit({ type: "topic", topic: topics[topic] });
}

/** The running agent's tool calls in flight, oldest first, or with none open its newest, done; a topic event follows each change. */
export function setTools(topic: string, tools: J[]) {
  if (topics[topic]?.state !== "running") return;
  const { tools: _, ...rest } = topics[topic];
  topics[topic] = tools.length ? { ...rest, tools } : rest;
  emit({ type: "topic", topic: topics[topic] });
}

export function reply(topic: string | null, text: string, delay = 600, extra: J = {}) {
  later(() => emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), text, ...extra }) }), delay);
}
