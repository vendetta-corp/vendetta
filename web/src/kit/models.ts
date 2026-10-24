// Wire types for the app protocol (docs/app-protocol.md) and their local views.

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

export function obj(value: unknown): JsonObject {
  return value && typeof value === "object" && !Array.isArray(value) ? (value as JsonObject) : {};
}
export function str(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}
export function num(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}
export function bool(value: unknown): boolean | undefined {
  return typeof value === "boolean" ? value : undefined;
}
export function arr(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}
/** A decimal ID that the server may send as a string or a number. */
export function id(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(Math.trunc(value));
  return undefined;
}

export type AgentState = "running" | "idle" | "question" | "approval" | "unknown" | "exited";
const STATES: AgentState[] = ["running", "idle", "question", "approval", "unknown", "exited"];

export function agentState(value: unknown): AgentState {
  return STATES.includes(value as AgentState) ? (value as AgentState) : "unknown";
}

/** Approval and questions need the owner; they sort and badge first. */
export function needsAttention(state: AgentState): boolean {
  return state === "approval" || state === "question";
}

export const stateLabel: Record<AgentState, string> = {
  running: "Running",
  idle: "Ready",
  question: "Question waiting",
  approval: "Approval required",
  unknown: "Unknown",
  exited: "Exited",
};

export interface ProjectGroup {
  id: string;
  name: string;
}

export interface Topic {
  id: string;
  name: string;
  state: AgentState;
  group?: string;
  master: boolean;
  /** The newest message read on any device. */
  read: number;
  createdMs: number;
}

export function parseTopic(value: unknown): Topic | undefined {
  const json = obj(value);
  const topicId = str(json.id);
  const name = str(json.name);
  if (!topicId || name === undefined) return undefined;
  return {
    id: topicId,
    name,
    state: agentState(json.state),
    group: str(json.group),
    master: bool(json.master) ?? name === "Master",
    read: Number(id(json.read) ?? "0") || 0,
    createdMs: num(json.created_ms) ?? 0,
  };
}

function isPrivateUse(code: number): boolean {
  return (code >= 0xe000 && code <= 0xf8ff) || code >= 0xf0000;
}

function isTitleMarker(char: string): boolean {
  const code = char.codePointAt(0) ?? 0;
  return (code >= 0x2800 && code <= 0x28ff) || "✳✱✶✻✽*·•".includes(char);
}

/** The title without the project prefix, terminal icons, and provider spinner markers. */
export function topicTitle(topic: Topic, project?: string): string {
  let title = Array.from(topic.name)
    .filter((char) => !isPrivateUse(char.codePointAt(0) ?? 0))
    .join("")
    .trim();
  if (project && title.startsWith(project + " / ")) title = title.slice(project.length + 3);
  for (;;) {
    const chars = Array.from(title);
    if (chars.length >= 2 && isTitleMarker(chars[0]) && chars[1] === " ") {
      title = chars.slice(2).join("");
    } else break;
  }
  title = title.replace(/^ +/, "");
  return title || topic.name;
}

export type MessageKind = "text" | "image" | "audio" | "voice" | "document" | "album";
export type MessageFormat = "plain" | "markdown" | "question" | "progress" | "styled";
export type Sender = "agent" | "owner";
/** Local delivery progress for the owner's own messages. */
export type Delivery = "sending" | "queued" | "delivered" | "accepted" | "rejected" | "failed";

export interface Blob {
  id: string;
  mime: string;
  size: number;
  width?: number;
  height?: number;
  fileName?: string;
  duration?: number;
}

export function parseBlob(value: unknown): Blob | undefined {
  const json = obj(value);
  const blobId = str(json.id);
  if (!blobId) return undefined;
  const width = num(json.width);
  const height = num(json.height);
  return {
    id: blobId,
    mime: str(json.mime) ?? "application/octet-stream",
    size: num(json.size) ?? 0,
    width: width && width > 0 ? width : undefined,
    height: height && height > 0 ? height : undefined,
    fileName: str(json.file_name),
    duration: num(json.duration),
  };
}

export function aspectRatio(blob: Blob): number | undefined {
  return blob.width && blob.height ? blob.width / blob.height : undefined;
}

export interface Choice {
  text: string;
  data: string;
}

/** Literal text with bold UTF-16 ranges. */
export interface Styled {
  text: string;
  bold: [number, number][];
}

export interface Message {
  id: string;
  topic?: string;
  from: Sender;
  ts: number;
  kind: MessageKind;
  text: string;
  format: MessageFormat;
  bold: [number, number][];
  footer?: Styled;
  buttons: Choice[][];
  replyPrompt: boolean;
  replyTo?: string;
  blobs: Blob[];
  clientId?: string;
  edited?: number;
  delivery?: Delivery;
  error?: string;
  /** Read back from the agent's transcript: never unread, and a live copy wins. */
  history?: boolean;
  /** What an owner voice note said, once transcribed and submitted. */
  transcript?: string;
}

function ranges(value: unknown): [number, number][] {
  return arr(value).flatMap((pair) => {
    const [start, end] = arr(pair).map(num);
    return start !== undefined && end !== undefined && end > start ? [[start, end] as [number, number]] : [];
  });
}

const KINDS: MessageKind[] = ["text", "image", "audio", "voice", "document", "album"];
const FORMATS: MessageFormat[] = ["plain", "markdown", "question", "progress", "styled"];

export function parseMessage(value: unknown): Message | undefined {
  const json = obj(value);
  const messageId = id(json.id);
  const from = str(json.from);
  if (!messageId || (from !== "agent" && from !== "owner")) return undefined;
  const blobs = arr(json.blobs).map(parseBlob).filter((b): b is Blob => !!b);
  const single = parseBlob(json.blob);
  if (single) blobs.unshift(single);
  const buttons = arr(json.buttons)
    .map((row) =>
      arr(row).flatMap((button) => {
        const b = obj(button);
        const text = str(b.text);
        const data = str(b.data);
        return text !== undefined && data !== undefined ? [{ text, data }] : [];
      }),
    )
    .filter((row) => row.length > 0);
  const history = bool(json.history) === true;
  let delivery: Delivery | undefined;
  const outcome = str(json.outcome);
  if (outcome === "accepted") delivery = "accepted";
  else if (outcome === "rejected") delivery = "rejected";
  else delivery = from === "owner" && !history ? "queued" : undefined;
  const footerJson = obj(json.footer);
  const footerText = str(footerJson.text);
  const kind = str(json.kind) as MessageKind;
  const format = str(json.format) as MessageFormat;
  return {
    id: messageId,
    topic: str(json.topic),
    from,
    ts: num(json.ts) ?? 0,
    kind: KINDS.includes(kind) ? kind : "text",
    text: str(json.text) ?? "",
    format: FORMATS.includes(format) ? format : "plain",
    bold: ranges(json.bold),
    footer: footerText !== undefined ? { text: footerText, bold: ranges(footerJson.bold) } : undefined,
    buttons,
    replyPrompt: bool(json.reply_prompt) ?? false,
    replyTo: id(json.reply_to),
    blobs,
    clientId: str(json.client_id),
    edited: num(json.edited),
    delivery,
    history: history ? true : undefined,
    transcript: str(json.transcript),
  };
}

export function numericId(message: Message): number {
  return /^\d+$/.test(message.id) ? Number(message.id) : 0;
}

export function images(message: Message): Blob[] {
  return message.blobs.filter((blob) => blob.mime.startsWith("image/"));
}

/** Images alone, with nothing else to show. */
export function isImagesOnly(message: Message): boolean {
  const pictures = images(message);
  return (
    (message.kind === "image" || message.kind === "album") &&
    !message.text &&
    message.buttons.length === 0 &&
    !message.replyTo &&
    pictures.length > 0 &&
    pictures.length === message.blobs.length
  );
}

/** The status and plan that remain of progress once its responses are shown. */
export function isStatus(message: Message): boolean {
  return message.format === "progress" && !message.text;
}

/**
 * How the chat shows a message. Progress whose text marks separate responses
 * (U+2029) becomes one agent message per response, followed by the status and plan.
 */
export function displayed(message: Message): Message[] {
  if (message.format !== "progress" || !message.text.includes(" ")) return [message];
  const shown: Message[] = [];
  message.text.split(" ").forEach((part, index) => {
    const text = part.trim();
    if (!text) return;
    shown.push({ ...message, id: `${message.id}~${index}`, text, format: "markdown", footer: undefined, buttons: [] });
  });
  shown.push({ ...message, text: "" });
  return shown;
}

/**
 * Runs of image-only messages from one sender become one album, so photos sent
 * one after another share a single block. Anything else in between starts a new one.
 */
export function groupingImages(messages: Message[]): Message[] {
  const grouped: Message[] = [];
  for (const message of messages) {
    const last = grouped[grouped.length - 1];
    if (
      last &&
      isImagesOnly(message) &&
      isImagesOnly(last) &&
      last.from === message.from &&
      !last.delivery &&
      !message.delivery
    ) {
      grouped[grouped.length - 1] = { ...last, kind: "album", blobs: [...last.blobs, ...message.blobs], ts: message.ts };
    } else {
      grouped.push(message);
    }
  }
  return grouped;
}

/** A one-line preview for lists and notifications. */
export function preview(message: Message): string {
  switch (message.kind) {
    case "image":
      return message.text ? `Photo: ${message.text}` : "Photo";
    case "album":
      return message.text || `${message.blobs.length} attachments`;
    case "audio":
      return "Spoken reply";
    case "voice":
      return message.transcript ? `Voice: ${message.transcript}` : "Voice message";
    case "document":
      return message.blobs[0]?.fileName ?? "Document";
    case "text": {
      const line = message.text.split(/\r?\n/).find((l) => l.trim()) ?? "";
      return line.replaceAll("**", "").replaceAll("`", "").replace(/^#+\s*/, "").trim();
    }
  }
}

/** A text message without text, media, or buttons. */
export function isBlank(message: Message): boolean {
  return (
    message.kind === "text" && !message.text.trim() && message.blobs.length === 0 && message.buttons.length === 0 && !message.footer
  );
}

/** Consecutive messages from one sender, a few minutes apart, on one day. */
export function sameRun(a: Message, b: Message): boolean {
  return (
    a.from === b.from &&
    Math.abs(b.ts - a.ts) < 5 * 60 * 1000 &&
    new Date(a.ts).toDateString() === new Date(b.ts).toDateString() &&
    a.format !== "progress" &&
    b.format !== "progress"
  );
}

/** Web links in the text, Markdown or bare, in order and without repeats. */
export function links(message: Message): string[] {
  const found: string[] = [];
  for (const match of message.text.matchAll(/\]\((<?)([^)\s>]+)>?\)/g)) {
    if (/^https?:\/\//i.test(match[2])) found.push(match[2]);
  }
  for (const match of message.text.matchAll(/https?:\/\/[^\s<>()[\]"']+/gi)) {
    // Sentence punctuation after a link is not part of it.
    found.push(match[0].replace(/[.,;:!?]+$/, ""));
  }
  return [...new Set(found)];
}
