// A secret request's card (docs/app-protocol.md, "Secret requests"), in the
// iOS app's words (SecretCardView's SecretWords): which agent asks for what, how long a
// yes lasts, how the request ended, and how long it stays open. Never a value:
// the request holds none. The agent's reason and command are its own words.
import { providerName } from "./usage";
import type * as Wire from "./wire";

// The folded line names the scope alone: how long a project grant lasts is the worker's to say.
const SCOPES: Record<Wire.SecretScope, string> = { session: "this session", once: "once", project: "project", always: "always" };

/**
 * Bidi controls (embeddings, overrides, isolates, marks) and invisible
 * zero-width characters with no part in a title or command: an agent could use
 * them to make its words read as something else, such as a reordered command or
 * a title that looks like another. Joiners stay, since emoji and some scripts
 * need them. What is left is drawn isolated (`dir="auto"`, `unicode-bidi: isolate`).
 */
const HIDDEN = /[\u061C\u180E\u200B\u200E\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/g;

/** An agent's words as the card shows them: without bidi controls or invisible characters. */
export const agentText = (text: string) => text.replace(HIDDEN, "");

/** The agent's title as its words, quoted, so one titled "You" never reads as the owner. */
export function agentName(name: string): string {
  const clean = agentText(name).trim();
  return clean ? `“${clean}”` : "An agent";
}

/** How long a yes lasts, as the folded line says it. */
export const scopeWords = (scope: Wire.SecretScope) => SCOPES[scope];

/** What the card names: an ask's label, config's secrets, a save's new item, a read's one item, or how many. */
export function secretWhat(card: Wire.SecretCard): string {
  if (card.ask) return `“${agentText(card.ask.label).trim()}”`;
  if (card.access === "confirm") return "config's secrets";
  if (card.save) return agentText(card.save.title);
  const titles = (card.items ?? []).map((i) => i.title);
  if (titles.length && new Set(titles).size === 1) return titles[0];
  return titles.length ? `${titles.length} secrets` : "a secret";
}

/** Between who asks and what. */
export function secretVerb(card: Wire.SecretCard): string {
  if (card.access === "ask") return "asks you for";
  if (card.access === "confirm") return "asks you to confirm";
  return card.access === "save" ? "asks to save" : "asks for";
}

/** The password manager the card is about. */
export function secretProvider(card: Wire.SecretCard): string {
  if (card.access === "ask") return "A value from you";
  if (card.access === "confirm") return "config.toml";
  return card.save?.provider ?? card.items?.[0]?.provider ?? "Secret";
}

/** Who asks, beyond their name: the agent's provider, project, sandbox, and person. */
export function requesterWords(requester: Wire.SecretRequester): string {
  const parts: string[] = [];
  if (requester.provider) parts.push(providerName(requester.provider));
  if (requester.project) parts.push(requester.project);
  if (requester.sandbox) parts.push(`in ${requester.sandbox}`);
  if (requester.person) parts.push(`${requester.person}'s agent`);
  return parts.join(" · ");
}

/** An item's field, vault, and password manager. */
export const itemWords = (item: Wire.SecretItem) => [item.field, item.vault, item.provider].filter(Boolean).join(" · ");

/** A save's fields and password manager. */
export const saveWords = (save: Wire.SecretSave) => [save.fields.map(agentText).join(", "), save.provider].filter(Boolean).join(" · ");

/** How it ended, as the folded line says: "Allowed · this session", "Allowed · once · to Agents", "Sent", "Confirmed", "Denied". */
export function outcomeWords(decision: Wire.SecretDecision, access?: Wire.SecretAccess): string {
  switch (decision.state) {
    case "allowed":
      if (access === "ask") return "Sent";
      if (access === "confirm") return "Confirmed";
      return ["Allowed", decision.scope && scopeWords(decision.scope), decision.vault && `to ${decision.vault}`].filter(Boolean).join(" · ");
    case "denied":
      return "Denied";
    case "expired":
      return "Expired";
    case "closed":
      return "Closed";
  }
}

/** How long an open card waits for the owner: whole minutes, rounded up; "expiring" once due, until the server ends it. */
export function timeLeft(expiresMs: number, now = Date.now()): string {
  const ms = expiresMs - now;
  return ms > 0 ? `${Math.ceil(ms / 60_000)} min left` : "expiring";
}
