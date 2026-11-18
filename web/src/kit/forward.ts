// A plugin page's drafts (docs/dev/plugin-ui.md, `draft`): New agent's first
// message, and Send to agent's chats to pick from and the composer it lands in.
import * as chat from "./chatState";
import { type Topic } from "./models";

/** The first message a draft opens New agent with: the draft, then what was left typed, unless that already starts with it. */
export function withDraft(kept: string, draft?: string): string {
  if (!draft) return kept;
  if (kept.startsWith(draft.trimEnd())) return kept;
  return kept.trim() ? `${draft}${kept}` : draft;
}

/** A chat's draft with `draft` after what is there, a blank line between. */
export function draftAfter(existing: string, draft: string): string {
  const kept = existing.trimEnd();
  if (!kept) return draft;
  if (kept.includes(draft.trim())) return existing;
  return `${kept}\n\n${draft}`;
}

/** The live chats, as the chat list orders them, narrowed by its search: the Master first, then each project's. */
export function forwardChoices(state: chat.ChatState, query: string): { topic: Topic; project?: string }[] {
  const tree = chat.tree(state, query.trim(), false);
  const seen = new Set<string>();
  const out: { topic: Topic; project?: string }[] = [];
  if (tree.master) {
    seen.add(tree.master.id);
    out.push({ topic: tree.master });
  }
  for (const section of tree.sections) {
    for (const topic of section.topics) {
      if (seen.has(topic.id) || topic.state === "exited") continue;
      seen.add(topic.id);
      out.push({ topic, project: section.title });
    }
  }
  return out;
}
