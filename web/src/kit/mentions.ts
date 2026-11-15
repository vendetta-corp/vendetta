// An agent or task the owner can name with @ in a message. The message keeps
// the readable `@Name`; the server adds a references block telling the agent
// how to find each one the text still names.
import * as kit from "./rust";
import type { PersonalTask } from "./tasks";
import type { Note, NotePerson } from "./wire";

export interface Mention {
  kind: "agent" | "task" | "photo" | "person";
  /** The chat topic, the task ID, a photo's place among the message's attachments, from 1, or a person's name. */
  id: string;
  name: string;
  /** Short qualifiers for the picker: project and provider, or the project. */
  details: string[];
}

/** What a sent message names, for the server's references block. */
export type MentionRef = Pick<Mention, "kind" | "id">;

export function agentMention(topic: string, name: string, project?: string, provider?: string): Mention {
  const providerName = provider ? provider[0].toUpperCase() + provider.slice(1).toLowerCase() : undefined;
  return { kind: "agent", id: topic, name, details: [project, providerName].filter((d): d is string => !!d) };
}

export function taskMention(task: PersonalTask): Mention {
  return { kind: "task", id: task.id, name: task.title, details: [task.projectIds[0] ?? "Personal"] };
}

export function mentionMatches(mention: Mention, term: string): boolean {
  return kit.mentionMatches([mention.name, ...mention.details], term);
}

/** The @ word being typed at the end of the text: after a space or at the start, with no space in it yet. */
export function typingMention(text: string): string | undefined {
  return kit.mentionTyping(text);
}

/** Replaces the @ word being typed with this mention. */
export function insertMention(mention: Mention, text: string): string {
  return kit.mentionInserted(mention.name, text);
}

/** The mentions the text still names, once each. */
export function mentionRefs(text: string, mentions: Mention[]): MentionRef[] {
  const named = kit.mentionReferences(text, mentions.map((m) => m.kind), mentions.map((m) => m.id), mentions.map((m) => m.name));
  return [...named].map((index) => ({ kind: mentions[index].kind, id: mentions[index].id }));
}

/** A queued message as the queue shows it: without the references block. */
export function queuedShown(text: string): string {
  const shown = kit.mentionShown(text);
  return shown ? (JSON.parse(shown) as { text: string }).text : text;
}

/** The text to send for an edit of a queued message's shown text: the edit with the references block's lines for the names it still has. */
export function queuedEdited(queued: string, edited: string): string {
  return kit.mentionEdited(queued, edited);
}

// MARK: Photo references

/** What the message's Nth attachment, a photo, is named: `Photo N`. */
export function photoName(number: number): string {
  return kit.photoName(number);
}

/** The places, from 1, of the attachments that are photos. */
export function photoNumbers(attachments: readonly { kind: string }[]): number[] {
  return attachments.flatMap((a, i) => (a.kind === "photo" ? [i + 1] : []));
}

/** A photo of the message about to go, for the @ picker. */
export function photoMention(number: number): Mention {
  return { kind: "photo", id: String(number), name: photoName(number), details: [] };
}

/** The message's own photos its text names with `@Photo N`, for the server's references block. */
export function photoRefs(text: string, attachments: readonly { kind: string }[]): MentionRef[] {
  const photos = photoNumbers(attachments);
  if (!photos.length) return [];
  return [...kit.photoReferences(text, Uint32Array.from(photos))].map((n) => ({ kind: "photo", id: String(n) }));
}

/** A message on its way as Muxscope will have it: its text, then the references lines for the photos it names, so they show as chips before the server's copy arrives. */
export function photoOutgoing(text: string, mentions: readonly MentionRef[], attachments: number): string {
  const named = mentions.filter((m) => m.kind === "photo").map((m) => Number(m.id)).filter((n) => Number.isInteger(n) && n > 0);
  return named.length ? kit.photoOutgoing(text, Uint32Array.from(named), attachments) : text;
}

/** The text once the attachment at `removed` (from 1) is gone: its `@Photo` references dropped, later ones renumbered. */
export function photoRemoved(text: string, removed: number): string {
  return kit.photoRemoved(text, removed);
}

/** The photo number a `muxscope://photo/N` link names. */
export function photoLink(href: string): number | undefined {
  const match = /^muxscope:\/\/photo\/([1-9]\d*)$/.exec(href);
  return match ? Number(match[1]) : undefined;
}

// MARK: Notes between people

/** Another person of a shared chat, for the @ picker: named by their display name. */
export function personMention(person: NotePerson): Mention {
  return { kind: "person", id: person.name, name: person.display_name, details: [] };
}

/** What the composer says while the message names a person of the chat. */
export function noteWarning(): string {
  return kit.noteWarning();
}

/** The people of the chat the text names with `@DisplayName`, longest name first, each once. */
export function peopleNamed<P extends { display_name: string }>(text: string, people: readonly P[]): P[] {
  if (!people.length || !text.includes("@")) return [];
  return [...kit.notePeopleNamed(text, people.map((p) => p.display_name))].map((i) => people[i]);
}

/** A note's heading: "Ana to you", "You to Bob and Cara". */
export function noteHeading(note: Note): string {
  return kit.noteHeading(JSON.stringify(note));
}

/** The note names this person among its mentions. */
export const noteForMe = (note: Note): boolean => note.mentions.some((m) => m.me);
