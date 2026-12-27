// The message log's mock (docs/app-protocol.md, "The message log"): two computers' chats, one of which can't be
// reached, with changes, pages and a stored picture. `/log/…` moves it as a test asks.
import type { J } from "./base";
import { now, sockets } from "./base";
import { out } from "./engine";

const minute = 60_000;
const day = 24 * 60 * minute;
const DESK = "w-desk";
const ATTIC = "w-attic";
/** Rows a page brings at most. */
const PAGE = 50;
/** A 1 × 1 PNG, sent in two parts. */
const PICTURE = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");

interface Computer {
  worker: string;
  name: string;
  epoch: string;
  rev: number;
  as_of?: number;
  behind?: boolean;
  /** Its log can't be read. */
  failed?: boolean;
  chats: Map<string, J>;
  rows: J[];
  gone: { rev: number; chat: string }[];
}

let computers: Computer[] = [];
/** Connections that asked since they were last told. */
const asked = new Set<unknown>();

function chat(computer: Computer, id: string, fields: J) {
  computer.chats.set(id, { id, harness: "claude", created: now - 90 * day, n: 0, ts: 0, read_n: 0, ...fields, rev: ++computer.rev });
}

function row(computer: Computer, id: string, kind: string, ts: number, fields: J = {}) {
  const { text, from, ...rest } = fields;
  const key = computer.rows.filter((r) => r.chat === id).length + 1;
  const made: J = { chat: id, key, n: key, rev: ++computer.rev, kind, ts, ...rest };
  if (text !== undefined) made.message = { id: `${id}.${key}`, topic: id, from: from ?? "agent", ts, kind: "text", text, format: from === "owner" ? "plain" : "markdown", history: true };
  computer.rows.push(made);
  Object.assign(computer.chats.get(id)!, { n: key, ts, rev: computer.rev });
  return made;
}

export function resetLog() {
  asked.clear();
  const desk: Computer = { worker: DESK, name: "desk", epoch: "desk-1", rev: 0, chats: new Map(), rows: [], gone: [] };
  const attic: Computer = { worker: ATTIC, name: "attic", epoch: "attic-1", rev: 0, as_of: now - 3 * 60 * minute, chats: new Map(), rows: [], gone: [] };
  computers = [desk, attic];
  chat(desk, "c-parity", { title: "Web client parity", project: "vendetta", fleet_key: "fleet-t1" });
  row(desk, "c-parity", "message", now - 5 * minute, { text: "Bring the web client level", from: "owner" });
  row(desk, "c-parity", "tool", now - 4 * minute, { name: "Bash", failed: false });
  row(desk, "c-parity", "tool", now - 4 * minute, { name: "Bash", failed: true });
  row(desk, "c-parity", "tool", now - 4 * minute, { name: "Read", failed: false });
  row(desk, "c-parity", "reply", now - 3 * minute, { text: "It is **level** now." });
  chat(desk, "c-long", { title: "Spring migration", project: "billing" });
  for (let i = 1; i <= 120; i++) row(desk, "c-long", i % 2 ? "message" : "reply", now - 60 * day + i * minute, { text: `Migration step ${i}`, ...(i % 2 ? { from: "owner" } : {}) });
  chat(attic, "c-attic", { title: "Boiler schedule", project: "house", harness: "codex" });
  row(attic, "c-attic", "message", now - 40 * day, { text: "This is the dial", from: "owner", files: [{ hash: "ab12", size: PICTURE.length, mime: "image/png" }] });
  row(attic, "c-attic", "reply", now - 40 * day + minute, { text: "Set it to 19 degrees." });
}
resetLog();

const place = (computer: Computer) => ({ epoch: computer.epoch, rev: computer.rev, seen: computer.rev });
const wireChat = ({ rev: _, ...listed }: J) => listed;

export function handleLog(ws: unknown, frame: J) {
  asked.add(ws);
  const answer = (value: J) => out(ws, JSON.stringify({ type: "log_result", request: frame.request, action: frame.action, ok: true, value }));
  const refuse = (message: string) => out(ws, JSON.stringify({ type: "log_result", request: frame.request, action: frame.action, ok: false, message }));
  const args: J = frame.args ?? {};
  if (frame.action === "computers") return answer({ computers: computers.map((c) => ({ worker: c.worker, name: c.name, ...(c.failed ? { failed: true } : { at: place(c) }), ...(c.as_of ? { as_of: c.as_of } : {}) })) });
  const computer = computers.find((c) => c.worker === args.worker);
  if (!computer) return refuse("No such computer");
  if (computer.failed) return refuse("The log can't be read");
  switch (frame.action) {
    case "chats":
      return answer({ chats: [...computer.chats.values()].sort((a, b) => b.ts - a.ts).map(wireChat) });
    case "page": {
      if (!computer.chats.has(args.chat)) return refuse("No such chat");
      const rows = computer.rows.filter((r) => r.chat === args.chat && (args.before === undefined || (r.n !== undefined && r.n < args.before)));
      const from = Math.max(0, rows.length - Math.min(args.limit ?? PAGE, PAGE));
      return answer({ rows: rows.slice(from), more: from > 0, at: place(computer) });
    }
    case "changes": {
      if (computer.behind) return answer({ behind: true });
      if (args.at.epoch !== computer.epoch) return answer({ anew: true });
      const since = (rev: number) => rev > args.at.rev;
      return answer({
        rows: computer.rows.filter((r) => since(r.rev) && args.open.includes(r.chat)),
        chats: [...computer.chats.values()].filter((c) => since(c.rev)).map(wireChat),
        gone: computer.gone.filter((g) => since(g.rev)).map((g) => g.chat),
        at: place(computer),
      });
    }
    case "file": {
      if (args.hash !== "ab12") return answer({});
      const offset = args.offset ?? 0;
      return answer({ data: PICTURE.subarray(offset, offset ? undefined : 40).toString("base64") });
    }
    default:
      return refuse("Unknown log action");
  }
}

/** Tells each connection that asked, once until it asks again. */
function tell(worker: string) {
  for (const ws of sockets) if (asked.delete(ws)) out(ws, JSON.stringify({ type: "log", worker }));
}

/**
 * `/log/say?chat=&text=&times=&anew=` a reply is written, or so many, with `anew` in a log read anew; `/log/calls?chat=&n=` rows are tool calls instead, by their places;
 * `/log/delete?chat=&anew=` a chat goes, with `anew` in a log read anew, which tells of none; `/log/behind?worker=&on=` a server
 * without the newest; `/log/fail?worker=&on=` a log that can't be read; `/log/reach?worker=&as_of=` a computer that can (no `as_of`) or can't be reached.
 */
export function logRoute(url: URL): Response | undefined {
  if (!url.pathname.startsWith("/log/")) return undefined;
  const of = url.searchParams.get("chat") ?? "";
  const computer = computers.find((c) => c.worker === url.searchParams.get("worker") || c.chats.has(of));
  if (!computer) return new Response("no such computer or chat", { status: 404 });
  switch (url.pathname) {
    case "/log/say":
      for (let n = Number(url.searchParams.get("times") ?? 1); n > 0; n--) row(computer, of, "reply", Date.now(), { text: url.searchParams.get("text") ?? "" });
      if (url.searchParams.has("anew")) computer.epoch += "+";
      break;
    case "/log/delete":
      computer.chats.delete(of);
      computer.rows = computer.rows.filter((r) => r.chat !== of);
      if (url.searchParams.has("anew")) computer.epoch += "+";
      else computer.gone.push({ rev: ++computer.rev, chat: of });
      break;
    case "/log/calls":
      for (const r of computer.rows) {
        if (r.chat !== of || !url.searchParams.get("n")?.split(",").includes(String(r.n))) continue;
        Object.assign(r, { kind: "tool", name: "Bash", failed: false, message: undefined });
      }
      break;
    case "/log/behind":
      computer.behind = url.searchParams.get("on") === "1";
      break;
    case "/log/fail":
      computer.failed = url.searchParams.get("on") === "1";
      break;
    case "/log/reach":
      computer.as_of = Number(url.searchParams.get("as_of")) || undefined;
      for (const ws of sockets) if (asked.delete(ws)) out(ws, JSON.stringify({ type: "log" }));
      return new Response("ok");
    default:
      return new Response("unknown", { status: 404 });
  }
  tell(computer.worker);
  return new Response("ok");
}
