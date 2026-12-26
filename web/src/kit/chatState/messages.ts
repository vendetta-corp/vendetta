// Message lookup, outgoing placeholders, retries, and conversation references.
import type { Message } from "../models";
import type * as Wire from "../wire";
import { type ChatState, call, engineOf, key } from "./engine";

/** What is held, each with its chat's conversation (its `fleet_key`, else its id), the newest of
 *  each chat before the rest, newest first: the server sends only the transcript history missing
 *  here. A transcript's entry goes by its ID, `#ID`, a live message by its content keys and time, `KEY@MS`, a running turn's with a `+`. */
export function knownKeys(state: ChatState, limit = 8000): string[] {
  const all = Object.values(state.messages).flat().filter((m) => m.delivery !== "rejected").sort((a, b) => b.ts - a.ts);
  const chats = new Set<string | undefined>();
  const newest: Message[] = [];
  const rest: Message[] = [];
  for (const m of all) {
    if (chats.has(m.topic)) rest.push(m);
    else newest.push(m);
    chats.add(m.topic);
  }
  return [...newest, ...rest]
    .flatMap((m) => {
      const conversation = m.topic === undefined ? "" : (state.topics[m.topic]?.fleetKey ?? m.topic);
      const time = `@${m.ts}${m.format === "progress" ? "+" : ""}`;
      const held = m.history ? [`#${m.id}`] : (m.same ?? []).map((key) => key + time);
      return held.map((key) => `${conversation}/${key}`);
    })
    .slice(0, limit);
}

export function find(state: ChatState, topic: string | undefined, messageId: string): Message | undefined {
  return state.messages[key(topic)]?.find((m) => m.id === messageId);
}

/** A local placeholder for a message being sent. */
export function addOutgoing(
  state: ChatState,
  outgoing: { clientId: string; topic?: string; text: string; kind: Message["kind"]; blobs: Message["blobs"]; replyTo?: string; page?: string } & Pick<Message, "marks" | "marked" | "spoken" | "pageMarks" | "progressItem">,
): ChatState {
  const wire = {
    topic: outgoing.topic,
    ts: Date.now(),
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
export function wentTo(state: ChatState, clientId: string, server?: string): ChatState {
  return call(state, (e) => e.wentTo(clientId, server))[0];
}

/** Fails a send that did not leave this browser; one that went before, unanswered, stays not confirmed. */
export function failLocal(state: ChatState, clientId: string, why: string): ChatState {
  return call(state, (e) => e.failLocal(clientId, why))[0];
}

/** Whether Send again may run it twice: `server` serves now, not the one it went to, which never confirmed it. */
export function mayRunTwice(state: ChatState, clientId: string, server?: string): boolean {
  return engineOf(state).mayRunTwice(clientId, server);
}

/** The owner's message a send placed in the chat, until Vendetta confirms it. */
export function findLocal(state: ChatState, clientId: string): Message | undefined {
  for (const list of Object.values(state.messages)) {
    const found = list.find((m) => m.clientId === clientId && m.from === "owner");
    if (found) return found;
  }
  return undefined;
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
