// The message log's mock (docs/app-protocol.md, "The message log"): two computers' chats, one of which can't be
// reached, with changes, pages and a stored picture, and what a person shares. `/log/…` moves it as a test asks.
import type { J } from "./base";
import { now, sockets } from "./base";
import { emit, out } from "./engine";
import { add, derive, messages, topics } from "./world";

const minute = 60_000;
const day = 24 * 60 * minute;
const DESK = "w-desk";
const ATTIC = "w-attic";
const ANA = "person:ana";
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
  /** Only its older rows can't. */
  olderFailed?: boolean;
  chats: Map<string, J>;
  rows: J[];
  gone: { rev: number; chat: string }[];
}

let computers: Computer[] = [];
/** Connections that asked since they were last told. */
const asked = new Set<unknown>();
/** What the list says of each app chat drawn from the log (`/log/live`), whole. */
const lines = new Map<string, J>();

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
  lines.clear();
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

/** Ana shares a chat with a picture, or shares nothing. */
function share(on: boolean) {
  computers = computers.filter((c) => c.worker !== ANA);
  if (!on) return;
  const ana: Computer = { worker: ANA, name: "Ana", epoch: "ana-1", rev: 0, chats: new Map(), rows: [], gone: [] };
  computers.push(ana);
  chat(ana, "c-ana", { title: "Garden plan", project: "garden" });
  row(ana, "c-ana", "message", now - 9 * minute, { text: "This is the garden", from: "owner", files: [{ hash: "ab12", size: PICTURE.length, mime: "image/png" }] });
  row(ana, "c-ana", "reply", now - 8 * minute, { text: "Plant the beans in May." });
}

const place = (computer: Computer) => ({ epoch: computer.epoch, rev: computer.rev, seen: computer.rev });
const wireChat = ({ rev: _, ...listed }: J) => listed;

export function handleLog(ws: unknown, frame: J) {
  asked.add(ws);
  const answer = (value: J) => out(ws, JSON.stringify({ type: "log_result", request: frame.request, action: frame.action, ok: true, value }));
  const refuse = (message: string) => out(ws, JSON.stringify({ type: "log_result", request: frame.request, action: frame.action, ok: false, message }));
  const args: J = frame.args ?? {};
  if (frame.action === "computers") return answer({ computers: computers.filter((c) => args.people || c.worker !== ANA).map((c) => ({ worker: c.worker, name: c.name, ...(c.failed ? { failed: true } : { at: place(c) }), ...(c.as_of ? { as_of: c.as_of } : {}) })) });
  const computer = computers.find((c) => c.worker === args.worker);
  if (!computer) return refuse("No such computer");
  if (computer.failed) return refuse("The log can't be read");
  switch (frame.action) {
    case "chats":
      return answer({ chats: [...computer.chats.values()].sort((a, b) => b.ts - a.ts).map(wireChat) });
    case "page": {
      if (!computer.chats.has(args.chat)) return refuse("No such chat");
      if (computer.olderFailed && args.before !== undefined) return refuse("The log can't be read");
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
      if (computer.worker === ANA && args.chat !== "c-ana") return refuse("No such chat");
      const offset = args.offset ?? 0;
      return answer({ data: PICTURE.subarray(offset, offset ? undefined : 40).toString("base64") });
    }
    default:
      return refuse("Unknown log action");
  }
}

/** A group's chat (mock/groups.ts): its messages come from the first computer's log. */
export function logGroup(topic: string, id: string) {
  if (!computers[0].chats.has(id)) chat(computers[0], id, { title: topics[topic].title });
  topics[topic].log = { worker: computers[0].worker, chat: id };
}

/** One another keeps, which has a log to itself. */
export function logHostGroup(topic: string, id: string) {
  const worker = `group:${id}`;
  computers = [...computers.filter((c) => c.worker !== worker), { worker, name: topics[topic].title, epoch: `${id}-1`, rev: 0, chats: new Map(), rows: [], gone: [] }];
  chat(computers.at(-1)!, id, { title: topics[topic].title });
  topics[topic].log = { worker, chat: id };
}

/** It is over for this reader: its log goes. */
export function endGroupLog(topic: string) {
  const { worker } = topics[topic].log;
  computers = computers.filter((c) => c.worker !== worker);
  lines.delete(topic);
  tell(worker);
}

/** Writes a row of a group's chat; it is told as any change is, and the list's line follows. */
export function logGroupRow(topic: string, kind: string, ts: number, fields: J): J {
  const { worker, chat: id } = topics[topic].log;
  const made = row(computers.find((c) => c.worker === worker)!, id, kind, ts, fields);
  const { unread } = lines.get(topic) ?? { unread: 0 };
  const said = kind === "reply" ? { preview: fields.text, unread: unread + 1 } : {};
  emit({ type: "chat_line", ...line(topic, said) });
  tell(worker);
  return made;
}

/** Every chat's line, for a snapshot. */
export const chatLines = () => [...lines.values()];

function line(topic: string, fields: J = {}): J {
  const { chat: id } = topics[topic].log ?? topics[topic].shared_log;
  const held = computers.flatMap((c) => [...c.chats.values()]).find((c) => c.id === id)!;
  const made: J = { topic, active_ms: held.ts, unread: 0, read_n: 0, preview: "", ...lines.get(topic), newest_n: held.n, log_chat: id, ...fields };
  lines.set(topic, made);
  return made;
}

/** `read` of a chat drawn from the log: both marks move. */
export function readLine(read: J) {
  if (!read.topic || !lines.has(read.topic) || read.log_chat !== (topics[read.topic]?.log ?? topics[read.topic]?.shared_log)?.chat) return;
  // One read further down stays unread.
  const all = Number(read.n) >= Number(line(read.topic).newest_n);
  emit({ type: "chat_line", ...line(read.topic, { read_n: read.n, ...(all ? { unread: 0 } : {}) }) });
}

/** Tells each connection that asked, once until it asks again. */
function tell(worker: string) {
  for (const ws of sockets) if (asked.delete(ws)) out(ws, JSON.stringify({ type: "log", worker }));
}

/**
 * `/log/say?chat=&text=&times=&anew=` a reply is written, or so many, with `anew` in a log read anew; `/log/calls?chat=&n=` rows are tool calls instead, by their places;
 * `/log/delete?chat=&anew=` a chat goes, with `anew` in a log read anew, which tells of none; `/log/behind?worker=&on=` a server
 * without the newest; `/log/live?topic=&chat=` the app's chat is drawn from this one, without `chat` from its messages; `/log/row?chat=&row=` a row is
 * written, or with its `key` changed, `{kind, text, from, source, line, waits, …}`; `/log/message?message=` a live message, or with its `id` an edit;
 * `/log/share?on=` Ana shares a chat, or nothing; `/log/line?topic=&unread=&preview=` what the list says of it; `/log/fail?worker=&on=&older=` a log, or its older rows, that can't be read; `/log/reach?worker=&as_of=` a computer that can (no `as_of`) or can't be reached.
 */
export function logRoute(url: URL): Response | undefined {
  if (!url.pathname.startsWith("/log/")) return undefined;
  const of = url.searchParams.get("chat") ?? "";
  const topic = url.searchParams.get("topic") ?? "";
  if (url.pathname === "/log/message") {
    const { id, ...fields } = JSON.parse(url.searchParams.get("message")!) as J;
    const held = messages.findIndex((m) => m.id === id);
    if (held < 0) {
      const message = add({ from: "agent", ts: Date.now(), ...fields, ...(id ? { id } : {}) });
      emit({ type: "message", message });
      return new Response(String(message.id));
    }
    messages[held] = derive({ ...messages[held], ...fields });
    emit({ type: "edit", message: messages[held] });
    return new Response(String(id));
  }
  if (url.pathname === "/log/line") {
    emit({ type: "chat_line", ...line(topic, { unread: Number(url.searchParams.get("unread") ?? 0), ...(url.searchParams.has("preview") ? { preview: url.searchParams.get("preview") } : {}) }) });
    return new Response("ok");
  }
  if (url.pathname === "/log/live" && !of) {
    delete topics[topic].log;
    delete topics[topic].shared_log;
    lines.delete(topic);
    emit({ type: "topic", topic: topics[topic] });
    return new Response("ok");
  }
  if (url.pathname === "/log/share") {
    share(url.searchParams.get("on") === "1");
    tell(ANA);
    return new Response("ok");
  }
  if (url.pathname === "/log/text") {
    const frame = url.searchParams.get("frame")!;
    for (const ws of sockets) out(ws, frame);
    return new Response("ok");
  }
  const computer = computers.find((c) => c.worker === url.searchParams.get("worker") || c.chats.has(of));
  if (!computer) return new Response("no such computer or chat", { status: 404 });
  switch (url.pathname) {
    case "/log/say":
      for (let n = Number(url.searchParams.get("times") ?? 1); n > 0; n--) row(computer, of, "reply", Date.now(), { text: url.searchParams.get("text") ?? "" });
      if (url.searchParams.has("anew")) computer.epoch += "+";
      break;
    case "/log/live":
      topics[topic][computer.worker === ANA ? "shared_log" : "log"] = { worker: computer.worker, chat: of };
      if (url.searchParams.has("clear")) {
        for (let i = messages.length - 1; i >= 0; i--) if (messages[i].topic === topic) messages.splice(i, 1);
      } else {
        // What was sent before a server names rows comes as history.
        for (const m of messages) if (m.topic === topic) m.history = true;
      }
      emit({ type: "topic", topic: topics[topic] });
      emit({ type: "chat_line", ...line(topic) });
      return new Response("ok");
    case "/log/row": {
      const { key, waits, ...fields } = JSON.parse(url.searchParams.get("row")!) as J;
      const held = computer.rows.find((r) => r.chat === of && r.key === key);
      if (held) Object.assign(held, fields, { rev: ++computer.rev, n: held.n ?? held.key });
      else {
        const { kind, ...rest } = fields;
        const made = row(computer, of, kind, Date.now(), rest);
        if (waits) delete made.n;
      }
      break;
    }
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
      if (url.searchParams.has("older")) computer.olderFailed = url.searchParams.get("on") === "1";
      else computer.failed = url.searchParams.get("on") === "1";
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
