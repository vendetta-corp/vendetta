// An agent or task the owner can name with @ in a message, and the menu that lists them. The message keeps
// the readable `@Name`; the server adds a references block telling the agent
// how to find each one the text still names.
import * as kit from "./rust";
import type { MemberRow } from "./group";
import type { AgentState } from "./models";
import type { PersonalTask } from "./tasks";
import type { Note, NotePerson } from "./wire";

export interface Mention {
  kind: "agent" | "task" | "photo" | "person" | "member";
  /** The chat topic, also of a group's member, the task ID, a photo's place among the message's attachments, from 1, or a person's name. */
  id: string;
  name: string;
}

/** What a sent message names, for the server's references block. */
export type MentionRef = Pick<Mention, "kind" | "id">;

/** A chat the menu can list. */
export interface MentionChat {
  topic: string;
  title: string;
  /** Its project's group; none for a chat in no project. */
  project?: string;
  projectTitle: string;
  /** Where it runs, empty when unnamed. */
  computer: string;
  /** Its manager's name, empty without one. */
  manager: string;
  /** Its harness as it is called. */
  harness: string;
  state: AgentState;
  activeMs: number;
}

/** What the menu lists: every chat, and the owner's open tasks. */
export interface Mentionable {
  /** The chat list's section IDs, for the bar's order. */
  sections: string[];
  chats: MentionChat[];
  tasks: { id: string; title: string; project: string }[];
}

/** The bar's chip for every project. */
export const ALL_PROJECTS = "";

/** A row by its place in what the menu was made from, or a count of what it opens. */
export type MentionRow = { kind: "first" | "chat" | "task"; index: number } | { kind: "older" | "elsewhere"; count: number };

export interface MentionMenu {
  /** The bar of projects: All, the open chat's, then the rest. */
  projects: { id: string; title: string }[];
  chosen: string;
  rows: MentionRow[];
  /** A sentence that names nothing follows the @: no menu shows. */
  over: boolean;
}

/** The menu as the kit orders and narrows it (crates/kit/src/mention_menu.rs). */
export function mentionMenu(input: Partial<Mentionable> & { first: string[]; open?: string; chosen?: string; term: string; older: boolean; nowMs: number }): MentionMenu {
  return JSON.parse(kit.mentionMenu(JSON.stringify(input))) as MentionMenu;
}

export function agentMention(topic: string, name: string): Mention {
  return { kind: "agent", id: topic, name };
}

export function taskMention(task: Pick<PersonalTask, "id" | "title">): Mention {
  return { kind: "task", id: task.id, name: task.title };
}

/** What is typed after an @ at the end of the text, itself at the start or after a space; none past a name in `finished`. */
export function typingMention(text: string, finished: string[] = []): string | undefined {
  return kit.mentionTyping(text, finished);
}

/** Replaces what is typed after the @ with this mention. */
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
  return { kind: "photo", id: String(number), name: photoName(number) };
}

/** The message's own photos its text names with `@Photo N`, for the server's references block. */
export function photoRefs(text: string, attachments: readonly { kind: string }[]): MentionRef[] {
  const photos = photoNumbers(attachments);
  if (!photos.length) return [];
  return [...kit.photoReferences(text, Uint32Array.from(photos))].map((n) => ({ kind: "photo", id: String(n) }));
}

/** A message on its way as Vendetta will have it: its text, then the references lines for the photos it names, so they show as chips before the server's copy arrives. */
export function photoOutgoing(text: string, mentions: readonly MentionRef[], attachments: number): string {
  const named = mentions.filter((m) => m.kind === "photo").map((m) => Number(m.id)).filter((n) => Number.isInteger(n) && n > 0);
  return named.length ? kit.photoOutgoing(text, Uint32Array.from(named), attachments) : text;
}

/** The text once the attachment at `removed` (from 1) is gone: its `@Photo` references dropped, later ones renumbered. */
export function photoRemoved(text: string, removed: number): string {
  return kit.photoRemoved(text, removed);
}

/** The photo number a `vendetta://photo/N` link names. */
export function photoLink(href: string): number | undefined {
  const match = /^vendetta:\/\/photo\/([1-9]\d*)$/.exec(href);
  return match ? Number(match[1]) : undefined;
}

// MARK: Notes between people

/** Another person of a shared chat, for the @ picker: named by their display name. */
export function personMention(person: NotePerson): Mention {
  return { kind: "person", id: person.name, name: person.display_name };
}

/** An agent of the open group, called as the group calls it: its name in the text asks it. */
export function memberMention(member: Pick<MemberRow, "no" | "name" | "topic">): Mention {
  return { kind: "member", id: member.topic ?? String(member.no), name: member.name };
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
