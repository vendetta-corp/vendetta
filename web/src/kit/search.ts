// The chat list's search: chat and project names as the owner types, and
// messages only when the owner picks them, once typing pauses.
import { type ChatState, type SearchHit, search } from "./chatState";

/** What a search looks through. */
export type SearchScope = "titles" | "messages" | "all";

/** Where every new search starts: chat and project names. */
export const INITIAL_SCOPE: SearchScope = "titles";

export const SCOPES: { value: SearchScope; label: string }[] = [
  { value: "titles", label: "Titles" },
  { value: "messages", label: "Messages" },
  { value: "all", label: "All" },
];

export const findsTitles = (scope: SearchScope) => scope !== "messages";
export const findsMessages = (scope: SearchScope) => scope !== "titles";

/** The search field's placeholder. */
export function searchPrompt(scope: SearchScope): string {
  return scope === "titles" ? "Chats and projects" : scope === "messages" ? "Messages" : "Chats and messages";
}

/** Whether a query is long enough to search with. */
export const searchable = (query: string) => query.trim().length >= 2;

/** How long typing pauses before messages are searched, in milliseconds. */
export const MESSAGE_SEARCH_DELAY = 250;

/** Messages a search found, and the query they match. */
export interface MessageResults {
  query: string;
  hits: SearchHit[];
}

export const NO_MESSAGES: MessageResults = { query: "", hits: [] };

/**
 * Searches messages for a query in `scope`, handing `done` what it finds: at once
 * and without reading the state when the scope leaves messages out or the query is
 * too short; otherwise once typing has paused for `delay`, in the state as it is
 * then. The returned function cancels a search a newer query replaces.
 */
export function searchMessages(read: () => ChatState, query: string, scope: SearchScope, done: (results: MessageResults) => void, delay = MESSAGE_SEARCH_DELAY): () => void {
  if (!findsMessages(scope) || !searchable(query)) {
    done(NO_MESSAGES);
    return () => {};
  }
  const timer = setTimeout(() => done({ query, hits: search(read(), query) }), delay);
  return () => clearTimeout(timer);
}

/** A found message's text around the query, plain, as the chat list previews a message. */
export function snippet(text: string, query: string): string {
  const flat = text.replaceAll("**", "").replaceAll("`", "").replace(/^#+\s*/gm, "").replace(/\s+/g, " ");
  const at = flat.toLowerCase().indexOf(query.trim().toLowerCase());
  if (at < 40) return flat.slice(0, 140);
  return "…" + flat.slice(at - 30, at + 110);
}
