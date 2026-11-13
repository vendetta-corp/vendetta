// An agent or task the owner can name with @ in a message. The message keeps
// the readable `@Name`; the server adds a references block telling the agent
// how to find each one the text still names.
import * as kit from "./rust";
import type { PersonalTask } from "./tasks";

export interface Mention {
  kind: "agent" | "task";
  /** The chat topic or task ID. */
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
