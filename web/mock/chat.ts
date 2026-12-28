// Chats: sending, buttons, reading, attachments, queues, narration, and agent turns.

import { commandAnswer, commanding } from "./command";
import { type J, newId } from "./base";
import { pressSecret } from "./secrets";
import { change, emit, later, out, refuse, reply, setState, setTools } from "./engine";
import { agentChoices, picturesWithheld, unanswerable, unanswerableNotice, add, blob, blobs, delays, derive, drafts, failures, groups, imageType, keyOf, sandboxRefusal, sandboxes, marks, messages, pageNameOf, pageTitleOf, plan, providers, queues, sentPhotos, sha, sharing, tasks, tone, topics, voices } from "./world";
import { holdBehind, pressQuestion, replyKind, typedAnswer } from "./questions";
import { choiceChanged, historyEntries, keep, modelName, mute } from "./agents";
import { keptUpload, uploadRefusal } from "./uploads";
import { takePageMarks } from "./diff";
import { progressItemOf } from "./progress";
import { hold } from "./ledger";
import { custom } from "./custom";
import { readLine } from "./log";

/** Each chat's latest turn; an interrupted turn says nothing more. */
export const turns: Record<string, number> = {};

/** Runs a turn: running, a growing progress message with separate responses, then a final reply. */
/** Prompts sent mid-turn to a harness that holds them for the turn's end: waiting until it ends, or Send now. */
export const midTurn: Record<string, J[]> = {};
export function resetTurns() {
  for (const k of Object.keys(midTurn)) delete midTurn[k];
  turning.clear();
  turnHold.on = false;
  turnHold.parked.length = 0;
}
/** `/turn-hold`: a turn started while it is on takes each step after its first, and its final reply, only on `/turn-hold?go`, so a test reads each step when it says. */
export const turnHold = { on: false, parked: [] as (() => void)[] };
export function releaseTurns() {
  for (const go of turnHold.parked.splice(0)) go();
}
/** Chats whose agent runs a turn this mock plays, which can end. */
const turning = new Set<string>();

/** What waited for the turn goes now, read, as the next turn. */
function runWaiting(topic: string): boolean {
  const waiting = midTurn[topic] ?? [];
  delete midTurn[topic];
  if (!waiting.length) return false;
  for (const owner of waiting) receipt(owner, "read");
  turn(topic, waiting.map((owner) => owner.text).join("\n\n"));
  return true;
}

function turn(topic: string, prompt: string) {
  if (custom.turn?.(topic, prompt)) return;
  const run = (turns[topic] = (turns[topic] ?? 0) + 1);
  const current = (fn: () => void) => () => turns[topic] === run && fn();
  turning.add(topic);
  setState(topic, "running");
  const progress = add({ topic, from: "agent", ts: Date.now(), text: "", format: "progress", plan: plan([["Look at it", "active"], ["Answer", "pending"]]) });
  const steps = [
    { text: " Looking at that now.", plan: plan([["Look at it", "active"], ["Answer", "pending"]]) },
    { text: " Looking at that now. Found what I need.\n\n⏺ Read(src/ui.rs)", plan: plan([["Look at it", "done"], ["Answer", "active"]]) },
  ];
  let last = progress;
  const step = (s: (typeof steps)[number], i: number) =>
    current(() => {
      // A step that keeps the responses before it reaches clients as a `progress` event.
      last = change(derive({ ...progress, text: s.text, plan: s.plan, edited: Date.now() }));
      // The read starts with the first step and finishes with the second, then stays, done, until the turn ends.
      setTools(topic, [{ name: "Read", detail: "src/ui.rs", ...(i === 0 ? {} : { done: true }) }]);
    });
  const end = current(() => {
    change({ ...last, plan: plan([["Look at it", "done"], ["Answer", "done"]]), edited: Date.now() });
    emit({ type: "message", message: add({ topic, from: "agent", ts: Date.now(), text: `Here is my answer to **${prompt.split("\n")[0].slice(0, 60) || "your note"}**.\n\nIt is short, with a list:\n\n- first point\n- second point` }) });
    turning.delete(topic);
    setState(topic, "idle");
    if (!runWaiting(topic)) drainQueue(topic);
  });
  // Each stage after the one before: on its timer, or, held, once `/turn-hold?go` releases it.
  const stages = [...steps.map((s, i) => ({ run: step(s, i), after: i ? 900 : 700 })), { run: end, after: 1500 }];
  const held = turnHold.on;
  const next = (i: number) => {
    const stage = stages[i];
    if (!stage) return;
    const go = () => {
      stage.run();
      next(i + 1);
    };
    if (held && i) turnHold.parked.push(go);
    else later(go, stage.after);
  };
  next(0);
}

export function drainQueue(topic: string) {
  const q = queues[topic];
  if (!q) return;
  if (q.sending) q.sending = undefined;
  const item = q.items.shift();
  if (item) {
    q.sending = item.id;
    later(() => {
      emit({ type: "message", message: add({ topic, from: "owner", ts: Date.now(), text: item.text, format: "plain" }) });
      turn(topic, item.text);
    }, 1200);
  }
  if (!q.items.length && !q.sending) delete queues[topic];
  emit({ type: "queue", topic, items: q.items, sending: q.sending ?? null, paused: q.paused });
}

/**
 * What became of an accepted owner prompt, as the worker reports it: each change an `edit` with the whole message.
 * `cancellable` marks a waiting one Vendetta can still keep from the agent.
 */
export function receipt(owner: J, value: "waiting" | "read" | "dropped" | "cancelled" | undefined, cancellable = false) {
  owner.outcome = "accepted";
  if (value) owner.receipt = value;
  else delete owner.receipt;
  if (value === "waiting" && cancellable) owner.cancellable = true;
  else delete owner.cancellable;
  emit({ type: "edit", message: owner });
}

function command(topic: string | null, text: string) {
  if (text === "/status") return reply(topic, `Working on the web client.\nState: ${topic ? topics[topic].state : "idle"}\nLast activity: 2 minutes ago`, 400, { format: "plain" });
  if (text === "/read") return reply(topic, "Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ bun test\n bun test v1.4.2\n\n src/kit/kit.test.ts:\n ✓ chat state (16)\n ✓ parsing (11)\n\n 33 pass\n 0 fail\n❯ ", 500, { format: "plain" });
  if (text === "/stop" && topic) {
    setState(topic, "exited");
    return reply(topic, "Stopped the agent. Its conversation is saved and resumes with your next prompt.", 400, { format: "plain" });
  }
  if ((text === "/mute" || text === "/unmute") && topic) {
    mute(topic, text === "/mute");
    return reply(topic, text === "/mute" ? "Muted. This chat no longer notifies you, but for its alerts." : "Unmuted. This chat notifies you again.", 300, { format: "plain" });
  }
  if ((text === "/keep" || text === "/unkeep") && topic) {
    keep(keyOf(topic), text === "/keep");
    return reply(topic, text === "/keep" ? "Kept. Auto-delete never removes this conversation." : "No longer kept. Auto-delete removes this conversation once it has been stopped long enough.", 300, { format: "plain" });
  }
  // As the agent runs its own: no turn starts, and a moment after its answer the server says the choice changed.
  const [name, value] = text.split(" ");
  if ((name === "/model" || name === "/effort") && value && topic) {
    const moved = (agentChoices[topic] ??= {});
    setTimeout(() => {
      if (name === "/model") moved.id = value, moved.name = modelName(value);
      else moved.effort = value;
      choiceChanged(topic);
    }, 150);
    return reply(topic, name === "/model" ? `Set model to ${modelName(value)}` : `Set effort level to ${value}`, 50, { format: "plain" });
  }
  if (text === "/delete" && topic) {
    return reply(topic, "Delete this agent and its chat, including all messages?", 400, {
      format: "plain",
      buttons: [[{ text: "Yes, delete", data: `x:${topic}:yes` }, { text: "No", data: `x:${topic}:no` }]],
    });
  }
  return undefined;
}

/** Whether the text names `@Photo N` whole: `@Photo 1` is not in `@Photo 10`. */
const namesPhoto = (text: string, number: number) => new RegExp(`@Photo ${number}(?!\\d)`).test(text);

/** The server's references block for the mentions the text still names; `photo` names the message's own Nth attachment, a photo. */
function withReferences(text: string, mentions: J[], attachments: J[] = []): string {
  const lines = mentions.flatMap((m) => {
    if (m.kind === "photo") {
      const number = Number(m.id);
      if (attachments[number - 1]?.kind !== "photo" || !namesPhoto(text, number)) return [];
      return [`- @Photo ${number}: ${attachments.length > 1 ? `album member ${number}, a photo attached to this message` : "the photo attached to this message"}`];
    }
    const name = m.kind === "agent" ? topics[m.id]?.title : tasks.find((t) => t.id === m.id)?.title;
    if (!name || !text.includes(`@${name}`)) return [];
    if (m.kind === "task") {
      const projects: string[] = tasks.find((t) => t.id === m.id)?.project_ids ?? [];
      return [`- @${name}: personal hub task ${m.id}${projects.length ? ` in project ${projects.join(", ")}` : ""}`];
    }
    const entry = historyEntries().find((e) => e.topic === m.id);
    const project = groups.find((g) => g.id === topics[m.id].group)?.name;
    return [`- @${name}: Vendetta agent${project ? ` in project ${project}` : ""}${entry ? ` (${entry.provider}), conversation_key ${entry.conversation_key}` : ""}`];
  });
  return lines.length ? `${text}\n\nVendetta references:\n${lines.join("\n")}` : text;
}

export function handleGetMessage(ws: any, frame: J) {
  // The message as it is now, for a client a `progress` event did not apply to.
  const message = messages.find((m) => m.id === frame.id && (m.topic ?? null) === (frame.topic ?? null));
  return out(ws, JSON.stringify({ type: "message_copy", ...(frame.topic ? { topic: frame.topic } : {}), id: frame.id, ...(message ? { message } : {}) }));
}

/** As the server: up to `limit` of the chat's messages ordered before `before`, oldest first, to this connection alone. */
export function handleOlder(ws: any, frame: J) {
  olderRequests.push(frame);
  const before = frame.before === "" ? Infinity : Number(frame.before);
  const limit = Math.min(100, Math.max(1, Number(frame.limit ?? 50)));
  const held = messages.filter((m) => (m.topic ?? null) === (frame.topic ?? null) && Number(m.id) < before);
  held.sort((a, b) => Number(a.id) - Number(b.id));
  const answer = () =>
    out(ws, JSON.stringify({ type: "older_result", request: frame.request, ...(frame.topic ? { topic: frame.topic } : {}), before: frame.before, messages: held.slice(-limit), more: held.length > limit }));
  // `/window?delay=MS` answers late, as a slow link does; `/window?hold` not until `/older-release`.
  if (olderDelay.hold) olderDelay.held.push(answer);
  else if (olderDelay.ms) setTimeout(answer, olderDelay.ms);
  else answer();
}

/** How the next `retry_history` goes: read after `ms`, or `fails` again; `/history` sets it. */
export const historyRetry = { ms: 600, fails: false };

/** What Watering plan's transcript holds, read once Retry reads it. */
function wateringHistory(): J[] {
  const at = Date.now() - 8 * 60 * 60_000;
  return [
    { topic: "t10", from: "owner", ts: at, text: "Plan the garden's watering for the heat this week.", format: "plain", history: true },
    { topic: "t10", from: "agent", ts: at + 30_000, text: "Water the tomatoes and peppers at 6:00 each day, and the herbs every other day.", history: true },
  ];
}

/** As the server: `retrying` at once, then the chat's history read and `history` gone, or `failed` again. */
export function handleRetryHistory(frame: J) {
  const id = frame.topic as string;
  if (!topics[id]?.history) return;
  topics[id] = { ...topics[id], history: "retrying" };
  emit({ type: "topic", topic: topics[id] });
  later(() => {
    if (!topics[id]) return;
    if (historyRetry.fails) {
      topics[id] = { ...topics[id], history: "failed" };
      return emit({ type: "topic", topic: topics[id] });
    }
    if (id === "t10" && !messages.some((m) => m.topic === "t10")) for (const m of wateringHistory()) emit({ type: "message", message: add(m) });
    const { history: _, ...rest } = topics[id];
    topics[id] = rest;
    emit({ type: "topic", topic: topics[id] });
  }, historyRetry.ms);
}

/** The `older` requests the clients sent, for tests to read at `/older`. */
export const olderRequests: J[] = [];
export const olderDelay = { ms: 0, hold: false, held: [] as (() => void)[] };

export function handleSend(ws: any, frame: J) {
  const topic = frame.topic ?? null;
  if (topic && !topics[topic]) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: "Unknown topic" }));
  if (frame.page !== undefined && !pageNameOf(frame.page)) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: "That page is no longer available" }));
  // `/fail?request=send` refuses sends, as the server does an attachment it cannot take.
  if (failures.send) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: failures.send.message, ...(failures.send.reason && { reason: failures.send.reason }) }));
  // The worker refuses a prompt for a sandbox that takes no input, before anything reaches it.
  // A conversation that exited in a stopped sandbox resumes, which starts the sandbox, as the worker does.
  const resumesSandbox = !!topic && topics[topic]?.state === "exited" && sandboxes[topic]?.state === "stopped";
  // While a new agent starts, a send is refused: the app keeps it until the agent is ready. Reading its terminal still goes.
  if (topic && topics[topic]?.start && frame.text?.trim() !== "/read") return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: "This agent is still starting. Send it once that is ready.", reason: "starting" }));
  const refused = sharing.refusal(topic, "shared") ?? (resumesSandbox ? undefined : sandboxRefusal(topic ?? undefined));
  if (refused) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, ...refused }));
  if (marks.send(ws, frame)) return;
  if (takePageMarks(ws, frame)) return;
  const atts = frame.attachments ?? [];
  // An attachment naming an upload goes only once that upload is complete, of its kind.
  for (const a of atts) {
    const why = a.upload !== undefined ? uploadRefusal(a) : undefined;
    if (why) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: why }));
  }
  const replied = progressItemOf(frame);
  if (replied.failed) return out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: replied.failed }));
  const kind = atts.length === 0 ? "text" : atts.length > 1 ? "album" : atts[0].kind === "photo" ? "image" : atts[0].kind;
  const owner = add({
    topic,
    from: "owner",
    ts: Date.now(),
    kind,
    text: withReferences(frame.text ?? "", frame.mentions ?? [], frame.attachments ?? []),
    format: "plain",
    client_id: frame.client_id,
    reply_to: frame.reply_to,
    ...(replied.item ? { progress_item: replied.item } : {}),
    blobs: atts.map((a: J) => (a.upload !== undefined ? keptUpload(a) : blob(a.mime, a.data, { file_name: a.file_name, duration: a.duration }))),
    // The chat shows the page's title; the agent gets a line naming the page first.
    ...(frame.page ? { page: pageTitleOf(frame.page) } : {}),
  });
  for (const a of atts) {
    if (a.kind !== "photo") continue;
    const bytes = Buffer.from(a.data, "base64");
    sentPhotos.push({ topic, mime: a.mime, size: bytes.length, type: imageType(bytes), file_name: a.file_name, text: frame.text ?? "" });
  }
  out(ws, JSON.stringify({ type: "sent", client_id: frame.client_id, id: owner.id }));
  emit({ type: "message", message: owner });
  // `/lost?hold`: taken, it waits for a router that never takes it.
  if (hold(owner)) return;
  later(() => emit({ type: "delivered", id: owner.id }), 300);
  if (kind === "voice") {
    const audio: string = atts[0].data;
    voices.push({ mime: atts[0].mime, size: Math.floor((audio.length * 3) / 4), head: Buffer.from(audio.slice(0, 8), "base64").toString("hex").slice(0, 8), hash: sha(audio), duration: atts[0].duration });
    // `/fail?request=voice` fails its transcription: Vendetta rejects it, as the server does, and nothing reaches the agent.
    if (failures.voice) {
      refuse(topic, owner, `Transcription failed: ${failures.voice.message}.`, 900);
      return;
    }
    later(() => {
      Object.assign(owner, derive({ ...owner, transcript: custom.transcript?.(topic) ?? "This is what the voice note said, transcribed." }));
      emit({ type: "edit", message: owner });
    }, 900);
  }
  // `/fail?request=prompt` refuses a text prompt as the worker does, with `message` as why.
  if (failures.prompt && kind === "text" && !frame.text?.startsWith("/")) return refuse(topic, owner, failures.prompt.message, 400);
  if (typeof frame.text === "string" && frame.text.startsWith("/")) return command(topic, frame.text.trim());
  const draft = topic ? drafts[topic] : undefined;
  const answers = draft && kind === "text" && frame.text?.trim() ? replyKind(draft, frame.reply_to) : undefined;
  if (draft && answers) {
    later(() => emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" }), 400);
    return typedAnswer(draft, frame.text, answers);
  }
  // Sent while a question is open: it waits for the question, never refused.
  if (draft && kind !== "voice" && !frame.reply_to) return holdBehind(draft, owner);
  // Mid-turn, Claude and omp hold a prompt for the turn's end: waiting until then, or until Send now.
  // Claude's harness holds it, so it can be cancelled; omp takes it into its own queue.
  if (topic && kind === "text" && turning.has(topic) && topics[topic].state === "running" && ["claude", "omp"].includes(providers[topic] ?? "claude")) {
    (midTurn[topic] ??= []).push(owner);
    // Only while it still waits: a turn that ended meanwhile took it, read.
    later(() => midTurn[topic]?.includes(owner) && receipt(owner, "waiting", (providers[topic] ?? "claude") === "claude"), 400);
    return;
  }
  // A prompt to an agent whose provider reports reading it: accepted waiting, then read; a voice note once transcribed.
  if (topic && (kind === "text" || kind === "voice") && ["claude", "codex", "omp"].includes(providers[topic] ?? "claude")) {
    const after = kind === "voice" ? 1000 : 400;
    later(() => receipt(owner, "waiting"), after);
    later(() => owner.receipt === "waiting" && receipt(owner, "read"), after + 900);
  } else later(() => emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" }), 400);
  // A prompt to a conversation that is not running resumes it first, as messaging does: starting, then the turn.
  if (topic && topics[topic].state === "exited") {
    if (resumesSandbox) {
      const name = sandboxes[topic].name;
      for (const other of Object.keys(sandboxes).filter((t) => sandboxes[t].name === name)) {
        sandboxes[other] = { name, state: "running" };
        emit({ type: "topic", topic: topics[other] });
      }
    }
    later(() => setState(topic, "starting"), 1200);
    later(() => turn(topic, frame.text ?? ""), 2400);
    return;
  }
  // In command mode the Master answers to be heard, naming agents on lines of their own.
  if (topic === "master" && commanding(ws)) return commandAnswer();
  if (topic) turn(topic, frame.text ?? "");
  else reply(null, "The root chat takes Vendetta commands.", 500, { format: "plain" });
  return;
}

export function handlePress(ws: any, frame: J) {
  const message = messages.find((m) => m.id === frame.message);
  // Send now: the turn stops, and what waited for it goes next.
  if (frame.data === "n:now") {
    const topic = message?.topic;
    if (!message || message.from !== "owner" || message.receipt !== "waiting" || !midTurn[topic]?.includes(message)) {
      return out(ws, JSON.stringify({ type: "toast", text: "That message is no longer waiting." }));
    }
    out(ws, JSON.stringify({ type: "toast", text: "Stopping the turn: your message goes next." }));
    turns[topic] = (turns[topic] ?? 0) + 1;
    turning.delete(topic);
    setTools(topic, []);
    setState(topic, "idle");
    later(() => runWaiting(topic), 300);
    return;
  }
  // Cancel: a waiting prompt Vendetta still holds is taken back, never sent.
  if (frame.data === "n:cancel") {
    if (!message || message.from !== "owner" || message.receipt !== "waiting" || !message.cancellable) {
      return out(ws, JSON.stringify({ type: "toast", text: "It already went to the agent." }));
    }
    const topic = message.topic;
    if (midTurn[topic]) midTurn[topic] = midTurn[topic].filter((m) => m !== message);
    const draft = drafts[topic];
    if (draft) draft.held = draft.held.filter((m: J) => m !== message);
    out(ws, JSON.stringify({ type: "toast", text: "Cancelled. It will not be sent." }));
    later(() => receipt(message, "cancelled"), 200);
    return;
  }
  if (!message?.buttons?.flat().some((b: J) => b.data === frame.data)) {
    return out(ws, JSON.stringify({ type: "toast", text: "That choice is no longer available" }));
  }
  if (frame.data.startsWith("x:")) {
    message.buttons = [];
    emit({ type: "buttons_cleared", topic: message.topic, id: message.id });
    if (frame.data.endsWith(":yes")) {
      later(() => {
        delete topics[message.topic];
        emit({ type: "topic_deleted", topic: message.topic });
      }, 800);
    } else reply(message.topic, "Kept the agent.", 300, { format: "plain" });
    return;
  }
  if (unanswerable && (frame.data.startsWith("q:") || frame.data.startsWith("a:"))) {
    // It can no longer be answered: its card loses its buttons saying why, and a toast says so.
    const answerable = { by: unanswerable === "exited" ? "message" : "no_longer", reason: unanswerable };
    message.buttons = [];
    if (message.question) message.question = { ...message.question, resolved: true, answerable } as typeof message.question;
    if (message.approval) message.approval = { ...message.approval, decision: message.approval.decision ?? "closed", answerable } as typeof message.approval;
    emit({ type: "buttons_cleared", topic: message.topic, id: message.id, answerable });
    return out(ws, JSON.stringify({ type: "toast", text: unanswerableNotice(unanswerable), warning: true }));
  }
  if (frame.data.startsWith("q:")) return pressQuestion(ws, message, frame.data);
  if (frame.data.startsWith("s:")) return pressSecret(ws, message, frame.data, frame.vault, frame.value);
  if (frame.data.startsWith("a:")) {
    // A permission dialog's Allow once or Deny, answered once: its card says how it ended, in place of its buttons.
    const allowed = /:(allow|approve)$/.test(frame.data);
    if (message.approval) change({ ...message, buttons: [], approval: { ...message.approval, decision: allowed ? "allowed" : "denied" } });
    else {
      message.buttons = [];
      emit({ type: "buttons_cleared", topic: message.topic, id: message.id });
    }
    // Another still open keeps the agent waiting on one.
    if (messages.some((m) => m.topic === message.topic && m.approval && !m.approval.decision && (m.buttons?.length || m.approval.terminal))) return;
    setState(message.topic, "running");
    later(() => setState(message.topic, "idle"), 1500);
    return;
  }
  return out(ws, JSON.stringify({ type: "toast", text: "Reply with your answer" }));
}

/** One chat's marker, or `reads`: many at once, each its own `read` event, as the server does. */
export function handleRead(frame: J) {
  const reads: J[] = Array.isArray(frame.reads) ? frame.reads : [frame];
  for (const read of reads) {
    if (read.topic && topics[read.topic] && read.upto) topics[read.topic].read = read.upto;
    emit({ type: "read", topic: read.topic ?? null, upto: read.upto, n: read.n, log_chat: read.log_chat });
    readLine(read);
  }
  return;
}

export function handleFetch(ws: any, frame: J) {
  const b = blobs[frame.blob];
  // Refused by its own request ID, as the app plugin refuses a fetch.
  if (picturesWithheld && String(frame.blob).startsWith("gen-")) return out(ws, JSON.stringify({ type: "error", code: "request", request: "fetch", id: frame.request, message: "The attachment is no longer available" }));
  if (!b) return out(ws, JSON.stringify({ type: "error", code: "request", request: "fetch", message: "The attachment is no longer available" }));
  return setTimeout(() => out(ws, JSON.stringify({ type: "blob", blob: frame.blob, ...b })), 250);
}

export function handleQueue(ws: any, frame: J) {
  const topic = frame.topic;
  if (frame.action === "add" && topics[topic]?.start) return out(ws, JSON.stringify({ type: "queue_result", request: frame.request, ok: false, message: "The chat is still starting. Queue the message once its agent works." }));
  const q = (queues[topic] ??= { items: [], paused: false });
  let added: string | null = null;
  switch (frame.action) {
    case "add":
      added = newId();
      q.items.push({ id: added, text: withReferences(frame.text, frame.mentions ?? []) });
      break;
    case "edit":
      q.items = q.items.map((i) => (i.id === frame.id ? { ...i, text: frame.text } : i));
      break;
    case "remove":
      q.items = q.items.filter((i) => i.id !== frame.id);
      break;
    case "move": {
      const item = q.items.find((i) => i.id === frame.id)!;
      q.items = q.items.filter((i) => i.id !== frame.id);
      q.items.splice(frame.index, 0, item);
      break;
    }
    case "again":
      q.items = q.items.map((i) => (i.id === frame.id ? { id: newId(), text: i.text } : i));
      break;
    case "resume":
      q.paused = false;
      break;
    case "clear":
      q.items = [];
      break;
  }
  out(ws, JSON.stringify({ type: "queue_result", request: frame.request, ok: true, id: added }));
  emit({ type: "queue", topic, items: q.items, sending: q.sending ?? null, paused: q.paused });
  if (!q.items.length && !q.sending && !q.paused) delete queues[topic];
  if (topics[topic]?.state !== "running" && !q.sending) later(() => drainQueue(topic), 2500);
  return;
}

export function handleNarrate(ws: any, frame: J) {
  // Pieces as the server streams them: a short one first, longer ones while it plays. Each
  // carries the server's estimate of the whole reading's seconds, rough at first and exact with
  // the last (the pieces last 6 seconds).
  const gap = delays.narration ?? 800;
  const pieces = [
    { at: 400, seconds: 1.5, freq: 180, length: 9 },
    { at: 400 + gap, seconds: 2, freq: 200, length: 7.5 },
    { at: 400 + 2 * gap, seconds: 2.5, freq: 220, length: 6 },
  ];
  const failure = failures.narrate;
  const sent = pieces.slice(0, failure ? failure.after : pieces.length);
  sent.forEach(({ at, seconds, freq, length }, index) =>
    later(() => out(ws, JSON.stringify({ type: "narration_part", request: frame.request, index, mime: "audio/wav", data: tone(seconds, freq), length })), at),
  );
  const result = failure ? { ok: false, message: failure.message } : { ok: true, parts: pieces.length };
  return later(() => out(ws, JSON.stringify({ type: "narration_result", request: frame.request, ...result })), (sent.at(-1)?.at ?? 300) + 100);
}
