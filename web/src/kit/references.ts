// Reference links: `muxscope://conversation/HASH` names an agent's chat, and
// `…/reply/ANCHOR` one final reply in it. The web client's own form is
// `?conversation=HASH&reply=ANCHOR`.
import type { Message } from "./models";
import type * as Wire from "./wire";

export type Ref = Wire.Ref;

/** A chat, by its conversation's hash, and one reply in it by its anchor. */
export interface Reference {
  hash: string;
  anchor?: string;
}

const LINK = /^muxscope:\/\/conversation\/([0-9a-f]{32})(?:\/reply\/([0-9a-f]{16}))?$/i;
const HASH = /^[0-9a-f]{32}$/i;
const ANCHOR = /^[0-9a-f]{16}$/i;

/** Reference links as text may hold them bare, for plain text to link. */
export const BARE_REFERENCE = /muxscope:\/\/conversation\/[0-9a-f]{32}(?:\/reply\/[0-9a-f]{16})?/gi;

/** What a `muxscope://conversation/…` link names; nothing for any other link. */
export function parseReference(link: string): Reference | undefined {
  const match = LINK.exec(link.trim());
  if (!match) return undefined;
  const hash = match[1].toLowerCase();
  return match[2] ? { hash, anchor: match[2].toLowerCase() } : { hash };
}

export function isReference(link: string): boolean {
  return LINK.test(link.trim());
}

/** The reference a web client address names with `?conversation=HASH&reply=ANCHOR`, if any. */
export function linkedReference(search: string): Reference | undefined {
  const params = new URLSearchParams(search);
  const hash = params.get("conversation")?.trim();
  if (!hash || !HASH.test(hash)) return undefined;
  const anchor = params.get("reply")?.trim();
  return anchor && ANCHOR.test(anchor) ? { hash: hash.toLowerCase(), anchor: anchor.toLowerCase() } : { hash: hash.toLowerCase() };
}

/** The address without its reference, once it is open. */
export function withoutReferenceLink(href: string): string {
  const url = new URL(href);
  url.searchParams.delete("conversation");
  url.searchParams.delete("reply");
  return url.pathname + url.search + url.hash;
}

/** This web client's address for a reference, from the page at `href`: what opening it in a new tab loads. */
export function webLink(reference: Reference, href: string): string {
  const url = new URL(href);
  url.search = "";
  url.hash = "";
  url.searchParams.set("conversation", reference.hash);
  if (reference.anchor) url.searchParams.set("reply", reference.anchor);
  return url.toString();
}

/** The app chat a message's `refs` give for this link, when the server knew one. */
export function refTopic(refs: Ref[] | undefined, link: string): string | undefined {
  const wanted = parseReference(link);
  if (!wanted) return undefined;
  const ref = refs?.find((r) => {
    const named = parseReference(r.link);
    return named?.hash === wanted.hash;
  });
  return ref?.topic || undefined;
}

/** The newest message in a chat with this anchor: the first message of the reply it names. */
export function anchored(messages: readonly Message[] | undefined, anchor: string): Message | undefined {
  if (!messages) return undefined;
  for (let i = messages.length - 1; i >= 0; i--) if (messages[i].anchor === anchor) return messages[i];
  return undefined;
}

/** A final reply's anchor, from its text: for replies kept from before messages carried theirs. */
export async function replyAnchor(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`agent\n${text.trim()}`));
  return Array.from(new Uint8Array(digest).slice(0, 8), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** The `refs` of a message, without malformed entries. */
export function parseRefs(value: unknown): Ref[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const refs = value.flatMap((entry): Ref[] => {
    if (!entry || typeof entry !== "object") return [];
    const { link, topic, anchor } = entry as Record<string, unknown>;
    if (typeof link !== "string" || !isReference(link)) return [];
    const ref: Ref = { link };
    if (typeof topic === "string" && topic) ref.topic = topic;
    if (typeof anchor === "string" && ANCHOR.test(anchor)) ref.anchor = anchor.toLowerCase();
    return [ref];
  });
  return refs.length ? refs : undefined;
}
