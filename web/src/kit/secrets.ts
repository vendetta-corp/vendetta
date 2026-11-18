// A secret request's card (docs/app-protocol.md, "Secret requests"): an agent
// asks to read a password manager's items or to save a new one, or a plugin to
// read one its config names. What the card says, from the message's `secret`;
// never a value. The agent's reason and command are its own words.
import type * as Wire from "./wire";

/** The card's state: the owner can still answer it, or how it ended. */
export type SecretStatus = "open" | Wire.SecretState;

/** Open until it has a decision, or its time is up (the server's `edit` follows). */
export function secretStatus(card: Wire.SecretCard, now = Date.now()): SecretStatus {
  if (card.decision) return card.decision.state;
  return card.expires_ms <= now ? "expired" : "open";
}

/** Who asks, as the card names them: an agent's title, or "NAME plugin". */
export function requesterName(requester: Wire.SecretRequester): string {
  if (requester.kind === "plugin") return `${requester.name} plugin`;
  return requester.name.trim() || "An agent";
}

/** What else names the requester: an agent's provider, project, machine, and person; where a plugin's config names it. */
export function requesterDetail(requester: Wire.SecretRequester): string {
  if (requester.kind === "plugin") return requester.path?.length ? `${requester.path.join(".")} in its config` : "its config";
  return [requester.provider, requester.project, requester.machine, requester.person].filter(Boolean).join(", ");
}

/** The card's verb. */
export const askWords = (card: Wire.SecretCard) => (card.access === "save" ? "asks to save" : "asks for");

/** The card's title: the items' or the save's. */
export function secretTitle(card: Wire.SecretCard): string {
  if (card.save) return card.save.title;
  const titles = (card.items ?? []).map((i) => i.title);
  return titles.length ? titles.join(", ") : "A secret";
}

/** An item's line: field, vault, password manager. */
export const itemDetail = (item: Wire.SecretItem) => [item.field, item.vault, item.provider].filter(Boolean).join(" · ");

/** A save's line: the fields it writes, and its password manager. */
export const saveDetail = (save: Wire.SecretSave) => [save.fields.join(", "), save.provider].filter(Boolean).join(" · ");

/** The vault a save goes to now, by name. */
export function saveVault(save: Wire.SecretSave): Wire.SecretVault | undefined {
  return save.vaults.find((v) => v.id === save.vault);
}

const SCOPE_OUTCOME: Record<Wire.SecretScope, string> = {
  session: "Allowed for this session",
  once: "Allowed once",
  project: "Allowed for the project",
  always: "Always allowed",
};

/** How the folded line says it ended. */
export function outcomeWords(card: Wire.SecretCard, status: Exclude<SecretStatus, "open">): string {
  switch (status) {
    case "allowed":
      if (card.access === "save") return card.decision?.vault ? `Saved to ${card.decision.vault}` : "Saved";
      return card.decision?.scope ? SCOPE_OUTCOME[card.decision.scope] : "Allowed";
    case "denied":
      return "Denied";
    case "expired":
      return "Expired";
    case "closed":
      return "Closed";
  }
}

/** How long it waits for the owner: "9 min left", "Under a minute left". */
export function timeLeft(expiresMs: number, now = Date.now()): string {
  const left = expiresMs - now;
  if (left <= 0) return "Expired";
  const minutes = Math.floor(left / 60_000);
  return minutes < 1 ? "Under a minute left" : `${minutes} min left`;
}

/** The card's words for a screen reader and a notification: who asks for what. */
export function secretSummary(card: Wire.SecretCard): string {
  return `${requesterName(card.requester)} ${askWords(card)} ${secretTitle(card)}`;
}
