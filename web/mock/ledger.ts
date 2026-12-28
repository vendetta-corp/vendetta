// The server's command ledger (docs/app-protocol.md "Requests"): a send's
// `client_id`, and the `request` of a press, a queue edit, and each `schedule`,
// `task`, and `agents` request that changes something, run once. The same one
// again is answered with its first reply, or that once it comes; a press with
// nothing. One refused before it ran may go again.
// And sends lost in a restart before the router took them:
//   /lost?hold    sends from now on are taken (`sent`) and held, as the router has yet to take them
//   /lost         the held sends are lost, as in a restart: the connections close, and each
//                 connection after hears `lost` until each is sent again, which runs
//   /lost?forget  the ledger forgets every send, as one past its day: one that comes again may have arrived

type Socket = { data: Record<string, unknown>; close(): void };
type J = Record<string, any>;

/** Reads that run again; every other `agents` and `schedule` action is kept. */
const READS: Record<string, string[]> = {
  agents: ["projects", "options", "history", "conversation", "project_colors", "project_files", "info", "commands", "team_choices"],
  schedule: ["list", "history", "preview"],
};

/** Each command by its key, with its first reply once it came and the sockets waiting for it. */
const first = new Map<string, { reply?: string; waiting: Socket[] }>();
/** Sends lost in a restart, by client ID, until they come again. */
const lostSends = new Map<string, { client_id: string; id: string; topic: string | null }>();
/** Sends taken and held while `/lost?hold` is on, as the router has yet to take them. */
const held: J[] = [];
let holding = false;
/** Its sends were forgotten: one of before that is not known. */
let forgot = false;

/** The ledger's key for a frame, or none for one that runs every time. */
function keyOf(frame: J): string | undefined {
  if (frame.type === "send" && typeof frame.client_id === "string") return `s:${frame.client_id}`;
  if (typeof frame.request !== "string") return undefined;
  if (frame.type === "press" || frame.type === "queue") return `r:${frame.request}`;
  if (frame.type === "task" && frame.action === "mutate") return `r:${frame.request}`;
  if ((frame.type === "agents" || frame.type === "schedule") && !READS[frame.type].includes(frame.action)) return `r:${frame.request}`;
  return undefined;
}

/**
 * Whether `frame` was seen before from this device: answered then with its
 * first reply, or that once it comes, and run no more. A send lost in a restart runs again.
 */
export function repeated(ws: Socket, frame: J, out: (ws: Socket, text: string) => void): boolean {
  const key = keyOf(frame);
  if (!key) return false;
  if (frame.type === "send" && lostSends.delete(frame.client_id)) first.delete(key);
  const seen = first.get(key);
  if (!seen && forgot && frame.type === "send" && frame.ago_ms !== undefined) {
    out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, unsure: true, message: "It may have arrived. Check the chat before you send it again." }));
    return true;
  }
  if (!seen) {
    // A press answers nothing of its own.
    first.set(key, frame.type === "press" ? { reply: "", waiting: [] } : { waiting: [] });
    return false;
  }
  if (seen.reply === undefined) seen.waiting.push(ws);
  else if (seen.reply) out(ws, seen.reply);
  return true;
}

/** Notes a reply the mock sends: the first one for a command is its answer from now on; a refusal forgets it. */
export function replied(text: string, out: (ws: Socket, text: string) => void) {
  if (!/^\{"type":"(sent|send_failed|error|[a-z_]+_result)"/.test(text)) return;
  let frame: J;
  try {
    frame = JSON.parse(text);
  } catch {
    return;
  }
  const key =
    frame.type === "sent" || frame.type === "send_failed"
      ? `s:${frame.client_id}`
      : frame.type === "error" && typeof frame.id === "string"
        ? `r:${frame.id}`
        : typeof frame.request === "string" && frame.type?.endsWith("_result")
          ? `r:${frame.request}`
          : undefined;
  const seen = key ? first.get(key) : undefined;
  if (!key || !seen || seen.reply !== undefined) return;
  const waiting = seen.waiting;
  // Refused before it ran: not kept, so it may go again.
  if (frame.type === "send_failed" || frame.type === "error") first.delete(key);
  else first.set(key, { reply: text, waiting: [] });
  for (const ws of waiting) out(ws, text);
}

/** Whether a send just taken waits for the router, held: true when `/lost?hold` is on. */
export function hold(owner: J): boolean {
  if (!holding) return false;
  held.push(owner);
  return true;
}

/** Tells a connection the sends lost in a restart, as the server does after its welcome or snapshot. */
export function tellLost(ws: Socket, out: (ws: Socket, text: string) => void) {
  if (lostSends.size) out(ws, JSON.stringify({ type: "lost", sends: [...lostSends.values()] }));
}

export function resetLedger() {
  first.clear();
  lostSends.clear();
  held.length = 0;
  holding = false;
  forgot = false;
}

/** Answers `/lost`; undefined for any other path. `forget` drops the lost messages from the mock's chats. */
export function lostRequest(url: URL, sockets: Set<Socket>, forget: (owner: J) => void): Response | undefined {
  if (url.pathname !== "/lost") return undefined;
  if (url.searchParams.has("hold")) {
    holding = true;
    return Response.json({ holding });
  }
  if (url.searchParams.has("forget")) {
    first.clear();
    forgot = true;
    return Response.json({ forgotten: true });
  }
  holding = false;
  for (const owner of held.splice(0)) {
    lostSends.set(owner.client_id, { client_id: owner.client_id, id: owner.id, topic: owner.topic ?? null });
    forget(owner);
  }
  for (const ws of [...sockets]) ws.close();
  return Response.json({ lost: [...lostSends.keys()] });
}
