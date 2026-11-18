// A secret request's card (docs/app-protocol.md, "Secret requests"), in the
// iOS app's words (SecretCardView's SecretWords): who asks for what, how long a
// yes lasts, how the request ended, and how long it stays open. Never a value:
// the request holds none. The agent's reason and command are its own words.
import { providerName } from "./usage";
import type * as Wire from "./wire";

const SCOPES: Record<Wire.SecretScope, string> = { session: "this session", once: "once", project: "project, 8 h", always: "always" };

/** How long a yes lasts, as the folded line says it. */
export const scopeWords = (scope: Wire.SecretScope) => SCOPES[scope];

/** What the card names: a save's new item, a read's one item, or how many. */
export function secretWhat(card: Wire.SecretCard): string {
  if (card.save) return card.save.title;
  const titles = (card.items ?? []).map((i) => i.title);
  if (titles.length && new Set(titles).size === 1) return titles[0];
  return titles.length ? `${titles.length} secrets` : "a secret";
}

/** Between who asks and what: a plugin reads its own config's reference. */
export function secretVerb(card: Wire.SecretCard): string {
  if (card.access === "save") return "asks to save";
  return card.requester.kind === "plugin" ? "reads" : "asks for";
}

/** The password manager the card is about. */
export const secretProvider = (card: Wire.SecretCard) => card.save?.provider ?? card.items?.[0]?.provider ?? "Secret";

/** Who asks, beyond their name: the agent's provider, project, machine, and person; a plugin's config key. */
export function requesterWords(requester: Wire.SecretRequester): string {
  const parts: string[] = [];
  if (requester.kind === "agent") {
    if (requester.provider) parts.push(providerName(requester.provider));
    if (requester.project) parts.push(requester.project);
    if (requester.machine) parts.push(`in ${requester.machine}`);
    if (requester.person) parts.push(`${requester.person}'s agent`);
  } else {
    parts.push("Plugin");
    if (requester.path?.length) parts.push(`config ${requester.path.join(".")}`);
  }
  return parts.join(" · ");
}

/** An item's field, vault, and password manager. */
export const itemWords = (item: Wire.SecretItem) => [item.field, item.vault, item.provider].filter(Boolean).join(" · ");

/** A save's fields and password manager. */
export const saveWords = (save: Wire.SecretSave) => [save.fields.join(", "), save.provider].filter(Boolean).join(" · ");

/** How it ended, as the folded line says: "Allowed · this session", "Allowed · once · to Agents", "Denied". */
export function outcomeWords(decision: Wire.SecretDecision): string {
  switch (decision.state) {
    case "allowed":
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
