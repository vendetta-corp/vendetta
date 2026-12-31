// Group chats (docs/app-protocol.md, "Group chats"): each a topic with `group_chat` whose messages come from the log's
// mock, members that answer what they are asked, and the groups the screens are looked at with (`/groups?show=NAME`).
import type { J } from "./base";
import { now } from "./base";
import { emit, later, out } from "./engine";
import { endGroupLog, logGroup, logGroupRow, logHostGroup } from "./log";
import { failures, features, topics } from "./world";

const minute = 60_000;
const MOST = 8;
/** Who else uses this Vendetta, as `group_people` lists them. */
const PEOPLE = [{ person: "ana", name: "Ana" }, { person: "bo", name: "Bo" }, { person: "chris", name: "Chris Long-Surname of the warehouse" }];
/** What was written, by message, for what answers it or is asked again. */
const rows = new Map<string, J>();

const isGroup = (topic: unknown) => typeof topic === "string" && !!topics[topic]?.group_chat;

export function resetGroups() {
  rows.clear();
}

/** The chat's state and its topic event, after its members or asks changed. */
function changed(topic: string) {
  const group: J = topics[topic].group_chat;
  const given = group.asks.filter((ask: J) => ask.state === "given").map((ask: J) => member(group, ask.member));
  for (const it of group.members) it.busy = group.asks.some((ask: J) => ask.member === it.no && (ask.state === "given" || ask.state === "waiting")) || undefined;
  const waits = (what: string) => given.some((it: J) => it.waits_for === what);
  topics[topic].state = waits("question") ? "question" : waits("approval") ? "approval" : given.length ? "running" : "idle";
  emit({ type: "topic", topic: topics[topic] });
}

/** A member or a person, who have one row of numbers. */
const member = (group: J, no: number): J => [...group.members, ...group.people].find((it: J) => it.no === no);
const nextNo = (group: J) => Math.max(0, ...[...group.members, ...group.people].map((it: J) => it.no)) + 1;

/** A person of the group. */
function invited(group: J, name: string, person?: string): J {
  const it = { no: nextNo(group), name, ...(person ? { person } : {}) };
  group.people.push(it);
  return it;
}

/** A chat as a member. */
function joins(group: J, chat: string, name?: string): J {
  const it = { no: nextNo(group), name: name || topics[chat].title, topic: chat, harness: topics[chat].provider ?? "claude" };
  group.members.push(it);
  return it;
}

function create(id: string, title: string, agents: J[], ts = Date.now()): string {
  const topic = `group-${id}`;
  topics[topic] = { id: topic, title, state: "idle", master: false, read: "0", created_ms: ts, provider: null, group_chat: { members: [], people: [], asks: [] } };
  logGroup(topic, `g-${id}`);
  for (const agent of agents) notice(topic, `${joins(topics[topic].group_chat, agent.topic, agent.name).name} joined`, ts);
  return topic;
}

const notice = (topic: string, line: string, ts = Date.now()) => logGroupRow(topic, "notice", ts, { name: "group", line });

/** Writes a message of member `by` (0: the owner), which asks those it names and, of the owner's, whose it answers. */
function write(topic: string, by: number, text: string, more: J = {}, ts = Date.now()): J {
  const group: J = topics[topic].group_chat;
  const said = text.toLowerCase();
  const { re, client_id, files, ...marks } = more;
  const person = by !== (group.you ?? 0) && (by === 0 || group.people.some((it: J) => it.no === by));
  const agent = group.members.some((it: J) => it.no === by);
  const to: number[] = group.members.filter((it: J) => !it.left && it.no !== by && (said.includes(`@${it.name.toLowerCase()}`) || (!agent && re?.message.in_group.by === it.no))).map((it: J) => it.no);
  const row = logGroupRow(topic, agent ? "reply" : "message", ts, { text, from: agent ? "agent" : "owner", files });
  Object.assign(row.message, { in_group: { n: row.n, by, ...(to.length ? { to } : {}), ...marks }, ...(person ? { origin: { kind: "person", name: by ? member(group, by).name : "The owner" } } : {}), ...(re ? { reply_to: re.message.id } : {}), ...(client_id ? { client_id } : {}) });
  return row;
}

const ask = (topic: string, row: J, no: number, state: string, more: J = {}) => topics[topic].group_chat.asks.push({ row: row.n, from: row.message.in_group.by, member: no, state, ...more });

/** Those a message asks take their turns: each is given it, then answers. */
function turns(topic: string, row: J) {
  rows.set(row.message.id, row);
  for (const no of row.message.in_group.to ?? []) {
    ask(topic, row, no, "waiting");
    answers(topic, row, no);
  }
  changed(topic);
}

function answers(topic: string, row: J, no: number) {
  const its = () => (topics[topic]?.group_chat.asks as J[] | undefined)?.find((it) => it.row === row.n && it.member === no);
  later(() => {
    if (its()?.state !== "waiting") return;
    its()!.state = "given";
    changed(topic);
  }, 200);
  later(() => {
    if (its()?.state !== "given" || member(topics[topic].group_chat, no).waits_for) return;
    its()!.state = "answered";
    const reply = write(topic, no, `Done: ${row.message.text.replace(/@/g, "")}`, { re: row });
    rows.set(reply.message.id, reply);
    changed(topic);
  }, 1200);
}

/** A send to a group; false for any other chat. */
export function groupSend(ws: unknown, frame: J): boolean {
  if (!isGroup(frame.topic) || failures.send) return false;
  const group: J = topics[frame.topic].group_chat;
  const failed = (message: string, reason?: string) => out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message, reason }));
  if (group.away) return failed("It is still starting", "starting"), true;
  if (group.out_of_use) return failed(group.out_of_use), true;
  const files = (frame.attachments ?? []).map(() => ({ hash: "ab12", size: 70, mime: "image/png" }));
  out(ws, JSON.stringify({ type: "sent", client_id: frame.client_id, id: `sent-${frame.client_id}`, outcome: "accepted" }));
  turns(frame.topic, write(frame.topic, group.you ?? 0, frame.text ?? "", { re: rows.get(frame.reply_to), client_id: frame.client_id, files }));
  return true;
}

/** An action of `agents` on a group; undefined for any other chat's. */
export function groupAction(action: string, args: J): { value: J } | { error: string } | undefined {
  if (action === "group_create") {
    if (!features.groups) return { error: "Group chats are off" };
    if (!/^[0-9a-f]{16}$/.test(args.group) || !args.agents?.length || args.agents.length > MOST) return { error: "Invalid group" };
    if (!topics[`group-${args.group}`]) changed(create(args.group, args.title, args.agents));
    return { value: { topic: `group-${args.group}` } };
  }
  const topic: string = args.topic;
  if (!isGroup(topic)) return undefined;
  const group: J = topics[topic].group_chat;
  if (group.away && action !== "mute") return { error: "This group can't be reached now" };
  if (group.you && !["group_leave", "group_cancel_ask", "group_ask_again", "interrupt", "mute"].includes(action)) return { error: "Only the owner can do that" };
  const its = (): J => group.asks.find((it: J) => it.row === args.row && it.member === args.no);
  switch (action) {
    case "group_add":
      notice(topic, `${joins(group, args.agent, args.name).name} joined`);
      break;
    case "group_people":
      return { value: { people: PEOPLE } };
    case "group_add_person": {
      const one = PEOPLE.find((it) => it.person === args.person);
      if (!one) return { error: "No such person" };
      notice(topic, `${invited(group, args.name || one.name, one.person).name} joined`);
      break;
    }
    case "group_leave":
      endGroupLog(topic);
      delete topics[topic];
      emit({ type: "topic_deleted", topic });
      return { value: {} };
    case "group_remove":
      member(group, args.no).left = true;
      group.asks = group.asks.filter((it: J) => it.member !== args.no || it.state === "answered");
      notice(topic, `${member(group, args.no).name} left`);
      break;
    case "group_rename_member": {
      const was = member(group, args.no).name;
      member(group, args.no).name = args.name;
      notice(topic, `${was} is now ${args.name}`);
      break;
    }
    case "group_ask_again": {
      const row = [...rows.values()].find((it) => it.n === args.row && it.chat === topics[topic].log.chat);
      Object.assign(its(), { state: "waiting", why: undefined, again: undefined });
      if (row) answers(topic, row, args.no);
      break;
    }
    case "group_cancel_ask":
      Object.assign(its(), { state: "cancelled", why: group.you ? "author" : "owner", again: true });
      break;
    case "interrupt":
      for (const it of group.asks) if (["given", "waiting", "held"].includes(it.state) && (args.no === undefined || it.member === args.no)) Object.assign(it, { state: "unanswered", why: "stopped", again: true });
      notice(topic, args.no === undefined ? "You stopped the group" : `You stopped ${member(group, args.no).name}`);
      break;
    case "rename":
      if (!args.name?.trim()) return { error: "A group needs a name" };
      topics[topic].title = args.name.trim();
      break;
    case "delete":
      delete topics[topic];
      emit({ type: "topic_deleted", topic });
      return { value: { deleted: true } };
    case "mute":
      return undefined;
    default:
      return { error: "That doesn't work in a group" };
  }
  changed(topic);
  return { value: {} };
}

const LONG = ["Shop front page with the new product pictures", "Checkout and payment provider migration agent", "Warehouse stock numbers and reorder levels", "Customer mails", "Translations into eleven languages for the spring launch", "Search", "Accessibility", "Release"];
const EIGHT = ["t2", "t3", "t4", "t5", "t6", "t7", "t9", "t14"];

/** The groups by name, each as one state of the screens. */
const SHOWN: Record<string, () => string> = {
  /** Two members that answered each other. */
  plain() {
    const topic = create("plain", "Checkout launch", [{ topic: "t4", name: "Copy" }, { topic: "t5", name: "Photos" }], now - 40 * minute);
    const first = write(topic, 0, "@Copy write the text for the new checkout page, then let Photos pick a picture that fits it.", {}, now - 38 * minute);
    ask(topic, first, 1, "answered");
    const second = write(topic, 1, "The text is in `checkout.md`:\n\n- one line over the button\n- the return policy, short\n\n@Photos which picture goes with it?", { re: first }, now - 36 * minute);
    ask(topic, second, 2, "answered");
    write(topic, 2, "The one with the open parcel. It leaves room for the line over the button.", { re: second }, now - 34 * minute);
    write(topic, 2, "I cropped it to 3:2 as well.", {}, now - 33 * minute);
    for (const it of [first, second]) rows.set(it.message.id, it);
    return topic;
  },
  /** Eight members with long names, much of it held or waiting. */
  full() {
    const topic = create("full", "Everything that has to be ready before the spring launch of the shop", EIGHT.map((it, i) => ({ topic: it, name: LONG[i] })), now - 90 * minute);
    const first = write(topic, 0, `${LONG.map((it) => `@${it}`).join(" ")} what is still open on your side?`, {}, now - 20 * minute);
    const states = ["held", "held", "given", "waiting", "held", "answered", "own_chat", "may_have_arrived"];
    states.forEach((state, i) => ask(topic, first, i + 1, state, state === "may_have_arrived" ? { again: true } : {}));
    const second = write(topic, 6, "Search is done. @Release @Customer mails can you both tell people when it goes out?", { re: first }, now - 15 * minute);
    ask(topic, second, 8, "held");
    ask(topic, second, 4, "held");
    Object.assign(member(topics[topic].group_chat, 4), { waits_for: "limit", resets_ms: Date.now() + 95 * minute });
    for (const it of [first, second]) rows.set(it.message.id, it);
    return topic;
  },
  /** All its agents left. */
  empty() {
    const topic = create("empty", "Old plans", [{ topic: "t7", name: "Coach" }], now - 300 * minute);
    write(topic, 1, "The plan is finished.", {}, now - 290 * minute);
    member(topics[topic].group_chat, 1).left = true;
    notice(topic, "Coach left", now - 280 * minute);
    return topic;
  },
  /** Two people write in it, and an ask of one is held. */
  people() {
    const topic = create("people", "Garden plan", [{ topic: "t4", name: "Planner" }, { topic: "t5", name: "Photos" }], now - 60 * minute);
    const group = topics[topic].group_chat;
    for (const { name, person } of PEOPLE.slice(0, 2)) notice(topic, `${invited(group, name, person).name} joined`, now - 58 * minute);
    const first = write(topic, 0, "@Planner make a plan for the beds by the wall. Ana knows what grew there last year.", {}, now - 50 * minute);
    ask(topic, first, 1, "answered");
    const second = write(topic, 1, "Beans go along the wall, with lettuce in front until June.", { re: first }, now - 48 * minute);
    write(topic, 3, "Last year the beans had too much shade there. The corner by the shed was better.", {}, now - 40 * minute);
    const third = write(topic, 3, "@Planner can you swap the two beds?", { re: second }, now - 39 * minute);
    ask(topic, third, 1, "held");
    write(topic, 4, "I can bring the poles on Saturday.", {}, now - 30 * minute);
    for (const it of [first, second, third]) rows.set(it.message.id, it);
    return topic;
  },
  /** One another keeps, which this reader is in as a person; the switch is off here. */
  guest() {
    features.groups = false;
    const topic = "group-guest";
    topics[topic] = { id: topic, title: "Garden plan", state: "idle", master: false, read: "0", created_ms: now - 60 * minute, provider: null, group_chat: { you: 3, members: [{ no: 1, name: "Planner" }, { no: 2, name: "Photos" }], people: [{ no: 3, name: "Ana" }, { no: 4, name: "Bo" }], asks: [] } };
    logHostGroup(topic, "guest");
    notice(topic, "You joined", now - 58 * minute);
    const first = write(topic, 0, "@Planner make a plan for the beds by the wall. Ana knows what grew there last year.", { re_earlier: true }, now - 50 * minute);
    ask(topic, first, 1, "answered");
    const second = write(topic, 1, "Beans go along the wall, with lettuce in front until June. The drawing has the distances.", { re: first, withheld: [{ mime: "image/png", size: 48_000 }], linked: 1 }, now - 48 * minute);
    const third = write(topic, 3, "The corner by the shed was better. @Planner can you swap the two beds?", { re: second }, now - 39 * minute);
    ask(topic, third, 1, "held");
    write(topic, 4, "I can bring the poles on Saturday.", {}, now - 30 * minute);
    for (const it of [first, second, third]) rows.set(it.message.id, it);
    return topic;
  },
  away() {
    const topic = SHOWN.plain();
    topics[topic].group_chat.away = true;
    return topic;
  },
  closed() {
    const topic = SHOWN.plain();
    topics[topic].group_chat.out_of_use = "Its sandbox was deleted. You can read it or delete it.";
    return topic;
  },
  stopped() {
    const topic = SHOWN.plain();
    const row = write(topic, 0, "@Copy @Photos make a short version of both", {}, now - 5 * minute);
    rows.set(row.message.id, row);
    for (const no of [1, 2]) ask(topic, row, no, "unanswered", { why: "stopped", again: true });
    notice(topic, "You stopped the group", now - 4 * minute);
    return topic;
  },
  question: () => asking("question", "t2", "HUD"),
  approval: () => asking("approval", "t3", "Notes"),
};

function asking(waits_for: string, chat: string, name: string): string {
  const topic = create(waits_for, waits_for === "question" ? "Panel work" : "Release day", [{ topic: chat, name }, { topic: "t4", name: "Copy" }], now - 30 * minute);
  const row = write(topic, 0, `@${name} go on with it, please`, {}, now - 9 * minute);
  rows.set(row.message.id, row);
  ask(topic, row, 1, "given");
  member(topics[topic].group_chat, 1).waits_for = waits_for;
  return topic;
}

/**
 * `/groups` turns the switch on for the next snapshot; `?show=NAME` adds that group (above) and answers its chat; `?topic=&change=JSON` changes
 * what a group is, `away` or a member's `{no, …}` in `member`; `?topic=&by=&text=` member `by` writes.
 */
export function groupsRoute(url: URL): Response | undefined {
  if (url.pathname !== "/groups") return undefined;
  const { show, topic, change, member: one, by, text } = Object.fromEntries(url.searchParams);
  features.groups = true;
  if (show) {
    const shown = SHOWN[show]();
    changed(shown);
    return new Response(shown);
  }
  if (!topic) return new Response("on");
  const group = topics[topic].group_chat;
  if (change) Object.assign(group, JSON.parse(change));
  if (one) Object.assign(member(group, JSON.parse(one).no), JSON.parse(one));
  if (by) turns(topic, write(topic, Number(by), text));
  changed(topic);
  return new Response("ok");
}
