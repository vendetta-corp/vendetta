// A secret request's card (docs/app-protocol.md, "Secret requests") in the kit's words
// (`secret_card`): which agent asks for what, how long a yes lasts, how the request ended,
// and how long it stays open. Never a value: the request holds none. Agents' and password
// managers' text follows one text rule for secret cards (`secretIsolated`, `secretPlain`).
import { knownHarnesses } from "./harnesses";
import * as kit from "./rust";
import type * as Wire from "./wire";

export interface SecretCardWords {
  /** What `agent` is, before it: "Agent", or nothing for a computer's own card. */
  lead: string;
  agent: string;
  verb: string;
  what: string;
  provider: string;
  requester: string;
  items: { title: string; words: string }[];
  save: string | null;
  vaults: { id: string; name: string }[];
  decided_vault: string | null;
  origin: string | null;
  ask_label: string | null;
  words_label: string | null;
  reason: string | null;
  command: string | null;
  changes: { title: string; detail: string }[];
  always_title: string;
  always_message: string;
  outcome: string | null;
}

/** What the card says. */
export function secretWords(card: Wire.SecretCard): SecretCardWords {
  const words = kit.secretCardWords(JSON.stringify(card), knownHarnesses());
  if (words !== undefined) return JSON.parse(words) as SecretCardWords;
  // A card the kit cannot read still draws, naming its agent under the same text rule.
  return {
    lead: "Agent",
    agent: kit.secretQuoted(card.requester?.name ?? ""),
    verb: "",
    what: "a secret",
    provider: "Secret",
    requester: "",
    items: [],
    save: null,
    vaults: [],
    decided_vault: null,
    origin: null,
    ask_label: null,
    words_label: null,
    reason: null,
    command: null,
    changes: [],
    always_title: "",
    always_message: "",
    outcome: null,
  };
}

/** Text set in its own direction, without format characters. */
export const isolated = (text: string) => kit.secretIsolated(text);

/** How long an open card waits for the owner; nothing for one that waits until it is decided. */
export const timeLeft = (expiresMs: number | undefined, now = Date.now()) => kit.secretTimeLeft(expiresMs, now);
