// An agent or task the owner can name with @ in a message. The message keeps
// the readable `@Name`; the server adds a references block telling the agent
// how to find each one the text still names.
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
  const t = term.toLocaleLowerCase();
  return !t || [mention.name, ...mention.details].some((s) => s.toLocaleLowerCase().includes(t));
}

/** The @ word being typed at the end of the text: after a space or at the start, with no space in it yet. */
export function typingMention(text: string): string | undefined {
  const at = text.lastIndexOf("@");
  if (at < 0) return undefined;
  if (at > 0 && !/\s/.test(text[at - 1])) return undefined;
  const term = text.slice(at + 1);
  if ([...term].length > 40 || /\s/.test(term)) return undefined;
  return term;
}

/** Replaces the @ word being typed with this mention. */
export function insertMention(mention: Mention, text: string): string {
  if (typingMention(text) === undefined) return `${text}@${mention.name} `;
  return `${text.slice(0, text.lastIndexOf("@"))}@${mention.name} `;
}

/** The mentions the text still names, once each. */
export function mentionRefs(text: string, mentions: Mention[]): MentionRef[] {
  const named = new Map<string, MentionRef>();
  for (const m of mentions) if (text.includes(`@${m.name}`)) named.set(`${m.kind}:${m.id}`, { kind: m.kind, id: m.id });
  return [...named.values()];
}
