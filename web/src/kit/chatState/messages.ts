// Message lookup, outgoing placeholders, retries, and conversation references.
import type { Message } from "../models";
import type * as Wire from "../wire";
import { type ChatState, call, engineOf, key } from "./engine";

export function find(state: ChatState, topic: string | undefined, messageId: string): Message | undefined {
  return state.messages[key(topic)]?.find((m) => m.id === messageId);
}

/** A local placeholder for a message being sent. */
export function addOutgoing(
  state: ChatState,
  outgoing: { clientId: string; topic?: string; text: string; kind: Message["kind"]; blobs: Message["blobs"]; replyTo?: string; page?: string } & Pick<Message, "marks" | "marked" | "spoken" | "pageMarks" | "progressItem"> & { ts?: number },
): ChatState {
  const wire = {
    topic: outgoing.topic,
    ts: outgoing.ts ?? Date.now(),
    kind: outgoing.kind,
    text: outgoing.text,
    blobs: outgoing.blobs.map((b) => ({
      id: b.id,
      mime: b.mime,
      size: b.size,
      width: b.width,
      height: b.height,
      file_name: b.fileName,
      duration: b.duration,
      duration_ms: b.durationMs,
      frame_rate: b.frameRate,
      subtitles: b.subtitles,
    })),
    reply_to: outgoing.replyTo,
    ...(outgoing.progressItem ? { progress_item: outgoing.progressItem } : {}),
    page: outgoing.page || undefined,
    ...(outgoing.marks?.length ? { marks: outgoing.marks, marked: outgoing.marked ?? [] } : {}),
    ...(outgoing.spoken?.length ? { spoken: outgoing.spoken } : {}),
    ...(outgoing.pageMarks?.length ? { page_marks: outgoing.pageMarks } : {}),
  };
  return call(state, (e) => e.addOutgoing(outgoing.clientId, JSON.stringify(wire)))[0];
}

/** Removes messages the app presents elsewhere, such as a terminal snapshot shown in a sheet. */
export function removeWhere(state: ChatState, topic: string | undefined, matches: (m: Message) => boolean): ChatState {
  const ids = (state.messages[key(topic)] ?? []).filter(matches).map((m) => m.id);
  return ids.length ? call(state, (e) => e.remove(topic, ids))[0] : state;
}

/**
 * The owner's sends still waiting for Vendetta read as failed, "Not
 * confirmed": a dropped connection hears nothing more of them. Vendetta's
 * echo of one it had after all clears the failure. Sends still uploading
 * go on: their upload resumes on the next connection. With their client IDs.
 */
export function failUnconfirmed(state: ChatState, uploading: string[] = []): [ChatState, string[]] {
  const [next, report] = call(state, (e) => e.failUnconfirmed(uploading));
  return [next, report.failed ?? []];
}

/** Notes the server a send is written to, the only one that knows its ID: the worker serving directly, or the paired one. */
export function wentTo(state: ChatState, clientId: string, at = Date.now()): ChatState {
  return call(state, (e) => e.wentTo(clientId, at))[0];
}

/** Whether a message arrived or was refused, so nothing of it is kept; one found nowhere may be in chats not loaded. */
export const isSettled = (state: ChatState, clientId: string): boolean => engineOf(state).isSettled(clientId);

/** Whether this browser keeps a message still, to send again at each connection: it is not seen to have arrived. */
export const keeps = (state: ChatState, clientId: string): boolean => engineOf(state).keeps(clientId);

/** Whether Send again may run a message twice. */
export const mayRunTwice = (state: ChatState, clientId: string): boolean => engineOf(state).mayRunTwice(clientId);

/** How long ago a message was first written, for its `send`'s `ago_ms`; undefined for one that goes for the first time. */
export const ago = (state: ChatState, clientId: string): number | undefined => engineOf(state).ago(clientId, Date.now());

/** Whether Send again sends a message as a new one: its row says that it may have arrived, so under its own ID it runs no more. */
export const goesAnew = (state: ChatState, clientId: string): boolean => engineOf(state).goesAnew(clientId);

/** The owner sends a failed message again, as `newId` where it `goesAnew`; it stays failed when too little of it is kept. */
export function again(state: ChatState, clientId: string, newId = clientId): ChatState {
  return call(state, (e) => e.again(clientId, newId, Date.now()))[0];
}

/** One of the owner's messages, to keep apart from its chat (`loadSend`). */
export const saveSend = (state: ChatState, clientId: string): string | undefined => engineOf(state).saveSend(clientId);

/** Takes what `saveSend` gave into the chats loaded. */
export function loadSend(state: ChatState, clientId: string, saved: string): ChatState {
  return call(state, (e) => e.loadSend(clientId, saved))[0];
}

/** A message that waits in this browser, to write now: its `send` but for its attachments. */
export interface Held {
  clientId: string;
  topic?: string | null;
  frame: Record<string, unknown>;
}

/** Whether a message waits in this browser for its server, which never had it: Cancel discards it here. */
export const isHeld = (message: Message): boolean => !!message.unsent && message.delivery === "sending" && message.receipt === "waiting";

/** Keeps the `send` of a message in its chat, until it is seen to have arrived. */
export function keepSend(state: ChatState, clientId: string, frame: Record<string, unknown>): ChatState {
  return call(state, (e) => e.keepSend(clientId, JSON.stringify(frame)))[0];
}

/** Has a message wait for its server, unless it was written or is not kept (`keepSend`). */
export function hold(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.hold(clientId))[0];
}

/** Has a message just written wait behind earlier ones of its chat that wait. */
export function holdBehind(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.holdBehind(clientId))[0];
}

/** Has a waiting message say it waits for an earlier one, as the server answers. */
export function holdNext(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.holdNext(clientId))[0];
}

/** A message that waited goes now; one its server would run twice fails instead. */
export function go(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.go(clientId, Date.now()))[0];
}

/** The messages to write at this connection, in the order written; one whose chat the server doesn't list is not among them. */
export function held(state: ChatState): Held[] {
  return JSON.parse(engineOf(state).held()) as Held[];
}

/** Fails a send that did not leave this browser; one that went before, unanswered, stays not confirmed. */
export function failLocal(state: ChatState, clientId: string, why: string): ChatState {
  return call(state, (e) => e.failLocal(clientId, why))[0];
}

/** The owner's message a send placed in the chat, until Vendetta confirms it. */
export function findLocal(state: ChatState, clientId: string): Message | undefined {
  for (const list of Object.values(state.messages)) {
    const found = list.find((m) => m.clientId === clientId && m.from === "owner");
    if (found) return found;
  }
  return undefined;
}

/** What a reply to a message names: the row of the message log it became, else its ID, which is only its own server's. */
export function replied(state: ChatState, topic: string | undefined, id: string): string {
  return engineOf(state).replied(topic, id);
}

/** Whether a send in a chat a snapshot set aside, which no chat shows, still waits for Vendetta; undefined when it is in none. */
export function asideSending(state: ChatState, clientId: string): boolean | undefined {
  return engineOf(state).asideSending(clientId);
}

/** Whether a send in a chat set aside waits in this browser: it goes once its chat is back. */
export function asideHeld(state: ChatState, clientId: string): boolean {
  return engineOf(state).asideHeld(clientId);
}

/** A failed message is only ever resent by the owner, never automatically. */
export function discard(state: ChatState, clientId: string): ChatState {
  return call(state, (e) => e.discard(clientId))[0];
}

/** Forgets the queued messages a server restart dropped from a chat. */
export function forgetDropped(state: ChatState, topic: string): ChatState {
  return call(state, (e) => e.forgetDropped(topic))[0];
}

export function displayName(state: ChatState, topic?: string): string {
  return (topic && state.topics[topic]?.title) || "Vendetta";
}

/** The chat held here a conversation hash names: the one `refs` (the tapped message's) give, else that conversation's, else one another message's refs give (crates/kit/src/references.rs). */
export function referenceTopic(state: ChatState, hash: string, refs?: Wire.Ref[]): string | undefined {
  return engineOf(state).referenceTopic(hash, refs ? JSON.stringify(refs) : undefined) ?? undefined;
}

/** The message a reply's anchor names in a chat: the newest carrying it, else a final reply from before anchors whose text gives it. */
export function referenceReply(state: ChatState, topic: string, anchor: string): string | undefined {
  return engineOf(state).referenceReply(topic, anchor) ?? undefined;
}
