// A coordinator and one of its workers, for the fallback tests: one world
// served at two endpoints, `/v1` (the coordinator) and `/v1?worker=desk`.
//   /fleet?on&url=WS   the coordinator names worker desk at WS in welcome and snapshot
//   /fleet?down        the coordinator stops answering: its sockets close, new ones are refused
//   /fleet?up          it answers again
//   /fleet?renumber    each endpoint numbers its chats itself, as the real ones do: the
//                      worker's snapshot gives each chat another id, `w` and the
//                      coordinator's, and both give it the same `fleet_key`
//   /fleet?vm=STATE    worker vm, with no app endpoint, reads `linked` or `unreachable`: a `workers` event says so
//   /fleet             how many sockets each endpoint has open
import { emit } from "./engine";

type Socket = { data: Record<string, unknown>; close(): void };

const fleet = { on: false, url: "", down: false, renumber: false, vm: "linked" };

export const WORKER = { id: "00112233aabbccdd", name: "desk" };
/** A worker with no app endpoint, never fallen back to: `/on-workers` runs a chat there. */
export const VM = { id: "8899aabbccddeeff", name: "vm" };

export function resetFleet() {
  fleet.on = false;
  fleet.url = "";
  fleet.down = false;
  fleet.renumber = false;
  fleet.vm = "linked";
}

type Snapshot = { topics?: { id: string; managers?: string[] }[]; messages?: { topic?: string | null }[]; queues?: { topic: string }[]; progress?: { topic: string }[] };

/** A snapshot as endpoint `ws` names its chats, with `/fleet?renumber`. */
export function renumbered<T extends Snapshot>(ws: Socket, snapshot: T): T {
  if (!fleet.renumber) return snapshot;
  const id = (topic: string) => (ws.data.worker ? `w${topic}` : topic);
  return {
    ...snapshot,
    topics: snapshot.topics?.map((topic) => ({ ...topic, id: id(topic.id), fleet_key: `fleet-${topic.id}`, managers: topic.managers?.map(id) })),
    messages: snapshot.messages?.map((message) => (message.topic ? { ...message, topic: id(message.topic) } : message)),
    queues: snapshot.queues?.map((queue) => ({ ...queue, topic: id(queue.topic) })),
    progress: snapshot.progress?.map((entry) => ({ ...entry, topic: id(entry.topic) })),
  };
}

const workers = () => [
  { ...WORKER, url: fleet.url, state: "linked" },
  { ...VM, state: fleet.vm },
];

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
  if (!fleet.on || ws.data.worker) return {};
  return { workers: workers() };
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
  const vm = url.searchParams.get("vm");
  if (vm && vm !== fleet.vm) {
    fleet.vm = vm;
    emit({ type: "workers", workers: workers() });
  }
  const open = [...sockets];
  return Response.json({
    coordinator: open.filter((ws) => !ws.data.worker).length,
    worker: open.filter((ws) => ws.data.worker).length,
  });
}
