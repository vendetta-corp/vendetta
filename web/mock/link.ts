// The link going bad, for the connection tests: open sockets that go silent,
// as a dead network leaves them, and new connections refused.
//   /link?silent       every open socket hears nothing and says nothing more
//   /link?refuse       new connections are refused until cleared
//   /link?deaf         `send` frames reach the mock and go unread, unanswered, until cleared
//   /link?drop         every open socket closes
//   /link?clear        all of it ends; silenced sockets stay silent
//   /link              what the mock heard: `send` frames by client ID, and those unread while deaf

type Socket = { data: Record<string, unknown>; close(): void };

const silenced = new WeakSet<object>();
let refusing = false;
let deafened = false;
/** Client IDs of the `send` frames that went unread while deaf. */
const unread: string[] = [];
/** Client IDs of the `send` frames that reached the mock, in order. */
const heard: string[] = [];

/** Whether this socket is silent: nothing it sends is read, nothing reaches it. */
export function silent(ws: object): boolean {
  return silenced.has(ws);
}

/** Whether a new connection is refused before it opens. */
export function refused(): boolean {
  return refusing;
}

/** Whether a frame goes unread: a `send` while deaf. */
export function deaf(frame: Record<string, unknown>): boolean {
  if (!deafened || frame.type !== "send") return false;
  if (typeof frame.client_id === "string") unread.push(frame.client_id);
  return true;
}

/** Notes a frame that reached the mock. */
export function hear(frame: Record<string, unknown>) {
  if (frame.type === "send" && typeof frame.client_id === "string") heard.push(frame.client_id);
}

export function resetLink() {
  refusing = false;
  deafened = false;
  heard.length = 0;
  unread.length = 0;
}

/** Answers `/link`; undefined for any other path. */
export function linkRequest(url: URL, sockets: Set<Socket>): Response | undefined {
  if (url.pathname !== "/link") return undefined;
  const has = (name: string) => url.searchParams.has(name);
  if (has("silent")) for (const ws of sockets) silenced.add(ws);
  if (has("refuse")) refusing = true;
  if (has("deaf")) deafened = true;
  if (has("drop")) for (const ws of [...sockets]) ws.close();
  if (has("clear")) refusing = deafened = false;
  return Response.json({ refusing, heard, unread, open: [...sockets].filter((ws) => !silenced.has(ws)).length });
}
