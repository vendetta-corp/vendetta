// What a chat draws from: its messages, or for one with a `log` its rows in the message log and what came live
// (crates/kit/src/chat/log.rs), as last drawn.
import type { LogBook } from "../log";
import type { Message } from "../models";
import type { Fault } from "../faults";
import { type ChatState, engineReading, take } from "./engine";

/** Draws a chat of the message log anew from `book` and what is live: `rows` and all below are of the last drawing. After how long it is to be drawn again though nothing changed. */
export function drawLogged(state: ChatState, topic: string, book: LogBook): number | undefined {
  return engineReading(state)?.drawLogged(topic, book, Date.now()) ?? undefined;
}

/** The `live_text` frame to send as this browser begins to show `topic`, or none any more; undefined when the server does not take it. */
export function liveTextFrame(state: ChatState, topic?: string): Record<string, unknown> | undefined {
  const json = engineReading(state)?.liveTextFrame(topic);
  return json ? (JSON.parse(json) as Record<string, unknown>) : undefined;
}

/** The link is gone: what was being written is not followed any more. */
export function unlinked(state: ChatState): void {
  engineReading(state)?.unlinked();
}

/** Applies a `reply_text` frame: the state, the same one unless a drawing had left changes to report, and the topic IDs whose written text changed. */
export function applyLiveText(state: ChatState, frame: Record<string, unknown>, text?: string): [ChatState, string[], Fault[]] {
  const [next, report] = take(state, (e) => e.apply(text ?? JSON.stringify(frame)), true);
  return [next, report.chats.map((c) => c.key), report.lost ? [report.lost] : []];
}

/** Whether a chat is drawn from its messages: one without a `log`, or that showed them as it got it, until its rows are read. */
export function drawsMessages(state: ChatState, topic: string): boolean {
  return engineReading(state)?.drawsMessages(topic) ?? false;
}

/** How much text each message a chat draws has, oldest first. */
export function drawnSizes(state: ChatState, topic: string | undefined): ArrayLike<number> {
  return engineReading(state)?.drawnSizes(topic) ?? [];
}

/** When the oldest and the newest message a chat draws were said. */
export function drawnSpan(state: ChatState, topic: string | undefined): { ts: number }[] {
  return [...(engineReading(state)?.drawnSpan(topic) ?? [])].map((ts) => ({ ts }));
}

/** Where a message a chat draws stands among them; -1 when it draws none by that ID. */
export function drawnAt(state: ChatState, topic: string | undefined, id: string): number {
  return engineReading(state)?.drawnAt(topic, id) ?? -1;
}

/** The messages a chat draws that have attachments. */
export function drawnMedia(state: ChatState, topic: string | undefined): Message[] {
  return JSON.parse(engineReading(state)?.drawnMedia(topic) ?? "[]") as Message[];
}
