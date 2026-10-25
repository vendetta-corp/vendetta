// An agent or task the owner can name with @ in a message. The message keeps
// the readable `@Name`; sending adds a references block with what an agent
// needs to find the resource through Muxscope's tools.
import type { PersonalTask } from "./tasks";

export interface Mention {
  kind: "agent" | "task";
  /** The chat topic or task ID. */
  id: string;
  name: string;
  /** Short qualifiers for the picker: project and provider, or the project. */
  details: string[];
  /** What the references block says about it. */
  reference: string;
}

/** An agent's chat; its conversation key lets agents find it with Muxscope's `list_agents`. */
export function agentMention(topic: string, name: string, project?: string, provider?: string, conversationKey?: string): Mention {
  let reference = "Muxscope agent";
  if (project) reference += ` in project ${project}`;
  if (provider) reference += ` (${provider})`;
  if (conversationKey) reference += `, conversation_key ${conversationKey}`;
  const providerName = provider ? provider[0].toUpperCase() + provider.slice(1).toLowerCase() : undefined;
  return { kind: "agent", id: topic, name, details: [project, providerName].filter((d): d is string => !!d), reference };
}

export function taskMention(task: PersonalTask): Mention {
  let reference = `personal hub task ${task.id}`;
  if (task.projectIds.length) reference += ` in project ${task.projectIds.join(", ")}`;
  return { kind: "task", id: task.id, name: task.title, details: [task.projectIds[0] ?? "Personal"], reference };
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

/** The message as sent: the text, then a references block for the mentions it still names. */
export function expandMentions(text: string, mentions: Mention[]): string {
  const seen = new Set<string>();
  const named = mentions.filter((m) => {
    const key = `${m.kind}:${m.id}`;
    if (!text.includes(`@${m.name}`) || seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  if (!named.length) return text;
  return `${text}\n\nMuxscope references:\n${named.map((m) => `- @${m.name}: ${m.reference}`).join("\n")}`;
}
