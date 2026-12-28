// Chats read from the message log, as the kit holds and draws them (crates/kit/src/log.rs, log_view.rs).
import { type ChatRows, chatRows, dayStarts } from "./chatState/rows";
import type { PlacePart } from "./lists";
import type { Message } from "./models";
import * as kit from "./rust";

export type LogBook = kit.KitLogBook;

/** One `log` request to send. */
export interface LogAsk {
  id: string;
  action: "computers" | "chats" | "changes" | "page";
  /** As they go in the request. */
  args: { worker?: string; chat?: string; before?: number };
}

/** A chat of any computer, whatever its age (`log_says::Listed`). */
export interface LoggedChat {
  worker: string;
  id: string;
  title: string;
  /** Where it ran. */
  place: PlacePart[];
  harness: string;
  ts: number;
  /** Its computer can't be reached: the chat is as it was then. */
  as_of?: number;
  /** Its conversation's name, which its app chat has too while there is one. */
  fleet_key?: string;
}

/** Something said to the reader (`log_says::LogNotice`). */
export interface LogNotice {
  title: string;
  hint?: string;
  loading: boolean;
  again: boolean;
}

/** The chats, or those a search finds, with what is said in their place and above them. */
export interface LogList {
  chats: LoggedChat[];
  instead?: LogNotice;
  above?: LogNotice;
}

/** What stands above a chat's messages, and in their place. */
export interface LogSays {
  title: string;
  /** The chat as the list has it, once it is there. */
  chat?: LoggedChat;
  above: LogNotice[];
  instead?: LogNotice;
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
  // Listen reads a chat the app follows, which this is not.
  const own = (message: Message): Message => ({ ...message, mayBeSpoken: false });
  return { ...rows, shown: rows.shown.map(own), rows: rows.rows.map((row) => ({ ...row, message: own(row.message) })), lines };
}

/** A stored file, and the chat it is of. */
export interface LogFile {
  worker: string;
  chat: string;
  hash: string;
  mime: string;
}

/** The stored file an attachment names; none for one of a followed chat. */
export function logFile(blob: string): LogFile | undefined {
  const [worker, chat, hash, mime] = kit.logFileOf(blob);
  return hash ? { worker, chat, hash, mime } : undefined;
}

/** Whether a person shares what `worker` names: nothing of it is kept on this device. */
export const isShared = (worker: string): boolean => kit.logIsShared(worker);

export const logList = (book: LogBook, query: string, online: boolean): LogList => JSON.parse(book.list(query, online)) as LogList;

/** What the IDs of a chat's attachments start with. */
export const logBlobs = (worker: string, chat: string): string => kit.logBlobsOf(worker, chat);

/** `empty`: the chat draws no message; `moment`: its `as_of` in words. */
export const logSays = (book: LogBook, worker: string, chat: string, online: boolean, empty: boolean, moment: string): LogSays =>
  JSON.parse(book.says(worker, chat, online, empty, moment)) as LogSays;
