// A coordinator and one of its workers, for the fallback tests: one world
// served at two endpoints, `/v1` (the coordinator) and `/v1?worker=desk`.
//   /fleet?on&url=WS   the coordinator names worker desk at WS in welcome and snapshot
//   /fleet?down        the coordinator stops answering: its sockets close, new ones are refused
//   /fleet?up          it answers again
//   /fleet             how many sockets each endpoint has open

type Socket = { data: Record<string, unknown>; close(): void };

const fleet = { on: false, url: "", down: false };

export const WORKER = { id: "00112233aabbccdd", name: "desk" };

export function resetFleet() {
  fleet.on = false;
  fleet.url = "";
  fleet.down = false;
}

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
  return { workers: [{ ...WORKER, url: fleet.url }] };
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
  const open = [...sockets];
  return Response.json({
    coordinator: open.filter((ws) => !ws.data.worker).length,
    worker: open.filter((ws) => ws.data.worker).length,
  });
}
