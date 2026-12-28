// A coordinator and one of its workers, for the fallback tests: one world
// served at two endpoints, `/v1` (the coordinator) and `/v1?worker=desk`.
//   /fleet?on&url=WS   the coordinator names worker desk at WS in welcome and snapshot
//   /fleet?down        the coordinator stops answering: its sockets close, new ones are refused
//   /fleet?up          it answers again
//   /fleet?renumber    each endpoint numbers its chats itself, as the real ones do: the
//                      worker's snapshot gives each chat another id, `w` and the
//                      coordinator's, and both give it the same `fleet_key`
//   /fleet?late        with renumber, the coordinator's snapshots give no `fleet_key`, as a just-started
//                      one's before it binds its chats' conversations, until /fleet?named: a `topic` event
//                      for each then gives it
//   /fleet?early       with renumber, the worker's snapshot leaves out every message the page holds, as
//                      the hello's `known` does, and holds one older than each chat's oldest, from its own
//                      transcript, numbered by the worker below them, which the coordinator never sent
//   /fleet?vm=STATE    worker vm, with no app endpoint, reads `linked` or `unreachable` (`old`: that, for want of the update): a `workers` event says so
//   /fleet?paired      the paired server is worker desk itself (`self_worker`): its list has no endpoints,
//                      and vm's chats take input through it while vm is linked
//   /fleet?icon-refuse=REASON  `workers set_icon` is refused (admin_only, coordinator_unreachable)
//   /fleet?silent=NAME worker NAME does not answer for its schedules' past runs: a `history` lacks them
//   /fleet?empty       a `workers` event lists none
//   /fleet?left        worker desk left its coordinator: no fleet, every socket closed, so the next snapshot
//                      names no `self_worker` and no workers
//   /fleet             how many sockets each endpoint has open
//   /runs              a coordinator whose workers make runs too: `RUN`, one going, with chat t2 on it; every project
//                      offers a new one, but peak-coach, whose reason `reason` gives (mock/projects.ts)
// A worker names every chat's worker, its own and another's, as a worker with a coordinator does.
import { readFileSync } from "node:fs";
import { type J } from "./base";
import { emit } from "./engine";

type Socket = { data: Record<string, unknown>; close(): void };

const fleet = { on: false, url: "", down: false, renumber: false, late: false, early: false, vm: "linked", paired: false, iconRefuse: "", silent: "", icons: {} as Record<string, string>, runs: [] as { id: string; name: string }[] };

export const WORKER = { id: "00112233aabbccdd", name: "desk" };
/** A worker with no app endpoint, never fallen back to: `/on-workers` runs a chat there. */
export const VM = { id: "8899aabbccddeeff", name: "vm" };
/** A kind of run a plugin of the worker's makes, by its own mark. */
export const RUN_KIND = { kind: "github", name: "GitHub run", glyph: "\uf09b", svg: readFileSync(new URL("../../plugins/provision-github/src/github.svg", import.meta.url), "utf8"), png: readFileSync(new URL("fixtures/github-mark.png", import.meta.url), "base64") };
/** The run going from the start. */
export const RUN = { id: "a1b2c3d4e5f60718", name: "github-login" };
/** Each worker's OS. */
const OS: Record<string, string> = { [WORKER.id]: "linux", [VM.id]: "macos" };

/** The coordinator's topics a late snapshot left without `fleet_key`. */
let unnamed: object[] = [];

/** The name a coordinator's app gives the worker it is relayed through, its places too; none elsewhere, where that worker is `host`. */
export const relayed = (): string | undefined => (fleet.on && !fleet.paired ? WORKER.name : undefined);

/** The demo world's hosts: desk, and a Mac the app reaches through it. */
export function demoHosts(mac: string) {
  fleet.on = true;
  VM.name = mac;
}

export function resetFleet() {
  VM.name = "vm";
  unnamed = [];
  fleet.on = false;
  fleet.url = "";
  fleet.down = false;
  fleet.renumber = false;
  fleet.late = false;
  fleet.early = false;
  fleet.vm = "linked";
  fleet.paired = false;
  fleet.iconRefuse = "";
  fleet.silent = "";
  fleet.icons = {};
  fleet.runs = [];
}

/** Whether workers make runs here. */
export const makesRuns = (): boolean => fleet.runs.length > 0;

/** The name of a new run of `project`: the first of `github-PROJECT`, `github-PROJECT-2` and on that none has. */
export function freeRun(project: string): string {
  const base = `${RUN_KIND.kind}-${project.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "")}`;
  for (let n = 1; ; n++) {
    const name = n === 1 ? base : `${base}-${n}`;
    if (!fleet.runs.some((run) => run.name === name)) return name;
  }
}

/** Whether the run `name` is a worker already. */
export const runGoing = (name: string): boolean => fleet.runs.some((run) => run.name === name);

/** The run `name` as a worker, made when there is none: every app hears of it. */
export function runNamed(name: string): { id: string; name: string } {
  const going = fleet.runs.find((run) => run.name === name);
  if (going) return going;
  const run = name === RUN.name ? RUN : { id: `run-${name}`, name };
  fleet.on = true;
  fleet.runs.push(run);
  emitWorkers();
  return run;
}

type Snapshot = { topics?: { id: string; managers?: string[] }[]; messages?: { id?: string; topic?: string | null; ts?: number }[]; queues?: { topic: string }[]; progress?: { topic: string }[] };

/** A snapshot as endpoint `ws` names its chats: with `/fleet?renumber`, a worker by its own ids. */
export function renumbered<T extends Snapshot>(ws: Socket, snapshot: T): T {
  // Each chat bound to a conversation names it alike on every endpoint.
  if (!fleet.renumber) return fleet.on ? { ...snapshot, topics: snapshot.topics?.map((topic) => ({ ...topic, fleet_key: `fleet-${topic.id}` })) } : snapshot;
  const id = (topic: string) => (ws.data.worker ? `w${topic}` : topic);
  const topics = snapshot.topics?.map((topic) => ({ ...topic, id: id(topic.id), fleet_key: `fleet-${topic.id}`, managers: topic.managers?.map(id) }));
  const late = fleet.late && !ws.data.worker;
  if (late) unnamed = topics ?? [];
  const early = fleet.early && ws.data.worker ? [...(snapshot.messages ?? []).reduce((oldest, m) => (m.topic && (m.ts ?? 0) < (oldest.get(m.topic)?.ts ?? Infinity) ? oldest.set(m.topic, m) : oldest), new Map<string, NonNullable<Snapshot["messages"]>[number]>()).values()].map((first) => {
    return { ...first, id: "1", ts: (first.ts ?? 0) - 1, from: "agent", kind: "text", format: "plain", text: "From desk's own transcript.", history: true, same: [`early-${first.topic}`] };
  }) : [];
  return {
    ...snapshot,
    topics: late ? topics?.map(({ fleet_key: _, ...topic }) => topic) : topics,
    messages: (fleet.early && ws.data.worker ? early : snapshot.messages ?? []).map((message) => (message.topic ? { ...message, topic: id(message.topic) } : message)),
    queues: snapshot.queues?.map((queue) => ({ ...queue, topic: id(queue.topic) })),
    progress: snapshot.progress?.map((entry) => ({ ...entry, topic: id(entry.topic) })),
  };
}

/** The coordinator's workers; `own`: as a worker's app names them, without endpoints, and none linked while the coordinator is down. */
const workers = (own = false) =>
  ([
    { ...WORKER, url: fleet.url, state: "linked" },
    { ...VM, ...(fleet.vm === "old" ? { state: "unreachable", needs_update: true } : { state: fleet.vm }) },
    ...fleet.runs.map((run) => ({ ...run, state: "linked", run: RUN_KIND })),
  ] as { id: string; name: string; url?: string; state: string; needs_update?: boolean }[]).map(({ url, ...worker }) => ({ ...worker, os: OS[worker.id] ?? "linux", ...(fleet.icons[worker.id] ? { icon: fleet.icons[worker.id] } : {}), ...(url && !own ? { url } : {}), ...(own && fleet.down ? { state: "unreachable" } : {}) }));

/** The computer chat `topic` runs on, while it is off. */
export const offWorker = (topic?: J): string | undefined => (topic?.worker?.id === VM.id && fleet.vm !== "linked" ? VM.name : undefined);
/** Whether the endpoint socket `ws` is on is worker desk's own app. */
const onWorker = (ws: Socket) => !!ws.data.worker || fleet.paired;

/** The worker a connection's URL names, if any. */
export function workerOf(url: URL): string | undefined {
  return url.searchParams.get("worker") ?? undefined;
}

/** Whether a new connection to the coordinator is refused. */
export function coordinatorDown(url: URL): boolean {
  return fleet.down && !workerOf(url);
}

/** What a coordinator's `welcome` and `snapshot` add for socket `ws`. */
export function fleetFields(ws: Socket): Record<string, unknown> {
  if (!fleet.on && !fleet.paired) return {};
  return onWorker(ws) ? { workers: workers(true), self_worker: WORKER.id } : { workers: workers() };
}

/** Answers `workers {action: "set_icon"}`: the coordinator keeps the icon, and every app hears the list again. */
export function handleWorkers(frame: Record<string, unknown>, reply: (value: object) => void, admin: boolean) {
  const request = frame.request;
  const args = (frame.args ?? {}) as { id?: string; icon?: string | null };
  const refuse = (message: string, reason?: string) => reply({ type: "workers_result", request, ok: false, message, ...(reason ? { reason } : {}) });
  if (frame.action !== "set_icon") return refuse("Unsupported workers action");
  if (!admin) return refuse("Only the admin's devices can do this.", "admin_only");
  if (fleet.iconRefuse) return refuse(fleet.iconRefuse === "admin_only" ? "Only the admin's devices can do this." : "the coordinator's link is down", fleet.iconRefuse);
  if (!workers().some((worker) => worker.id === args.id)) return refuse("No such worker");
  if (args.icon) fleet.icons[args.id!] = args.icon;
  else delete fleet.icons[args.id!];
  reply({ type: "workers_result", request, ok: true });
  emitWorkers();
}

/** The workers list again, as a `workers` event; each socket's app reads it as its own endpoint names it. */
function emitWorkers() {
  emit({ type: "workers", workers: workers(fleet.paired) });
}

/** Answers `/fleet`; undefined for any other path. */
export function fleetRequest(url: URL, sockets: Set<Socket>): Response | undefined {
  if (url.pathname !== "/fleet") return undefined;
  const has = (name: string) => url.searchParams.has(name);
  if (has("on")) {
    fleet.on = true;
    fleet.url = url.searchParams.get("url") ?? "";
  }
  if (has("down")) {
    fleet.down = true;
    for (const ws of [...sockets]) if (!ws.data.worker) ws.close();
  }
  if (has("up")) fleet.down = false;
  if (has("renumber")) fleet.renumber = true;
  if (has("late")) fleet.late = true;
  if (has("named")) {
    fleet.late = false;
    for (const topic of unnamed) emit({ type: "topic", topic });
    unnamed = [];
  }
  if (has("early")) fleet.early = true;
  if (has("paired")) fleet.paired = true;
  if (has("icon-refuse")) fleet.iconRefuse = url.searchParams.get("icon-refuse") ?? "";
  if (has("silent")) fleet.silent = url.searchParams.get("silent") ?? "";
  if (has("empty")) emit({ type: "workers", workers: [] });
  if (has("left")) {
    fleet.on = false;
    fleet.paired = false;
    for (const ws of [...sockets]) ws.close();
  }
  const vm = url.searchParams.get("vm");
  if (vm && vm !== fleet.vm) {
    fleet.vm = vm;
    emitWorkers();
  }
  const open = [...sockets];
  return Response.json({
    coordinator: open.filter((ws) => !ws.data.worker).length,
    worker: open.filter((ws) => ws.data.worker).length,
  });
}

/** A fleet worker's link by name, while the coordinator names its workers; undefined for none. */
export function fleetWorker(name: string): string | undefined {
  if (!fleet.on) return undefined;
  return workers().find((w) => w.name === name)?.state;
}

/** The worker whose runs a schedule's `history` lacks, as `/fleet?silent` names it. */
export const silentWorker = (): string => fleet.silent;

/** The worker the coordinator's app is relayed through, as `own_worker`; none without a fleet. */
export function relayWorker(): string | undefined {
  return fleet.on ? WORKER.name : undefined;
}
