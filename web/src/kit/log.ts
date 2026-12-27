// Chats read from the message log, as the kit holds and draws them (crates/kit/src/log.rs, log_view.rs).
import { type ChatRows, chatRows, dayStarts } from "./chatState/rows";
import { type PlacePart, placeLine } from "./lists";
import type { Message } from "./models";
import * as kit from "./rust";
import type * as Wire from "./wire";

export type LogBook = kit.KitLogBook;

/** One `log` request to send. */
export interface LogAsk {
  id: string;
  action: "computers" | "chats" | "changes" | "page";
  /** As they go in the request; a `page` of older rows names the place `before`. */
  args: { before?: number };
}

/** A chat of any computer, whatever its age. */
export interface LoggedChat extends Wire.LogChat {
  worker: string;
  /** Its computer's name. */
  computer?: string;
  /** Its computer can't be reached: the chat is as it was then. */
  as_of?: number;
}

/** How a chat stands here (`log::Stand`). */
export interface LogStand {
  read: boolean;
  more: boolean;
  catching_up: boolean;
  as_of?: number;
  failed: boolean;
  gone: boolean;
  /** So much was new that what was shown is let go: these are its newest rows. Another number each time, 0 while it is not so. */
  jumped: number;
}

/** A computer whose log the server can't read now (`log::Unreadable`). */
export interface LogUnreadable {
  worker: string;
  name?: string;
}

/** A quiet line between a chat's rows (`log_view::Line`). */
export interface LogLine {
  id: string;
  after: string | null;
  kind: "tools" | "question" | "approval" | "note";
  lead: string;
  what: string;
}

export interface LogDrawn extends ChatRows {
  lines: LogLine[];
}

export const newBook = (saved: string): LogBook => new kit.KitLogBook(saved);

export const logKey = (worker: string, chat: string): string => `${worker}/${chat}`;

/** What a chat draws of all its rows here, thinking and tool calls as this device shows them. */
export function drawLog(book: LogBook, worker: string, chat: string, options: { showThinking: boolean; showToolCalls: boolean; mode: string }): LogDrawn {
  const days = new Float64Array(dayStarts([...book.span(worker, chat)].map((ts) => ({ ts }))));
  const { drawn, lines } = JSON.parse(book.draw(worker, chat, options.showThinking, options.showToolCalls, options.mode, days)) as { drawn: Parameters<typeof chatRows>[0]; lines: LogLine[] };
  const rows = chatRows(drawn);
  // Listen reads a chat the app follows, which this is not; and all of it is from the log, so no message says so.
  const own = (message: Message): Message => ({ ...message, mayBeSpoken: false, history: false });
  return { ...rows, shown: rows.shown.map(own), rows: rows.rows.map((row) => ({ ...row, message: own(row.message) })), lines };
}

/** The computer and the stored file an attachment names; none for one of a followed chat. */
export function logFile(blob: string): { worker: string; hash: string; mime: string } | undefined {
  const [worker, hash, mime] = kit.logFileOf(blob);
  return hash ? { worker, hash, mime } : undefined;
}

/** What the IDs of a chat's attachments start with. */
export const logBlobs = (worker: string, chat: string): string => kit.logBlobsOf(worker, chat);

export const logTitle = (chat: LoggedChat | undefined): string => chat?.title || "Untitled chat";

/** Where it ran, in words. */
export const logPlace = (chat: LoggedChat): PlacePart[] => placeLine({ host: chat.computer, away: chat.as_of !== undefined, project: chat.project });

export function logMatches(chat: LoggedChat, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || [chat.title, chat.project, chat.computer].some((words) => words?.toLowerCase().includes(q));
}
