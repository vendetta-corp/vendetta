// Reference links: `vendetta://conversation/HASH` names an agent's chat, and
// `…/reply/ANCHOR` one final reply in it, as the kit reads them
// (crates/kit/src/references.rs). The web client's own form is
// `?conversation=HASH&reply=ANCHOR`.
import { referenceOfParts, referenceParse } from "./rust";
import type * as Wire from "./wire";

export type Ref = Wire.Ref;

/** A chat, by its conversation's hash, and one reply in it by its anchor. */
export interface Reference {
  hash: string;
  anchor?: string;
}

/** What a `vendetta://conversation/…` link names; nothing for any other link. */
export function parseReference(link: string): Reference | undefined {
  const json = referenceParse(link);
  return json ? (JSON.parse(json) as Reference) : undefined;
}

export function isReference(link: string): boolean {
  return referenceParse(link) !== undefined;
}

/** The reference a web client address names with `?conversation=HASH&reply=ANCHOR`, if any. */
export function linkedReference(search: string): Reference | undefined {
  const params = new URLSearchParams(search);
  const hash = params.get("conversation");
  const json = hash ? referenceOfParts(hash, params.get("reply") ?? undefined) : undefined;
  return json ? (JSON.parse(json) as Reference) : undefined;
}

/** The address without its reference, once it is open. */
export function withoutReferenceLink(href: string): string {
  const url = new URL(href);
  url.searchParams.delete("conversation");
  url.searchParams.delete("reply");
  return url.pathname + url.search + url.hash;
}

/**
 * This web client's address for a reference, from the page at `href`: what opening it in a new tab loads.
 * With `server`, a page of several servers names the one it is about (./serverLink.ts).
 */
export function webLink(reference: Reference, href: string, server?: string): string {
  const url = new URL(href);
  url.search = "";
  url.hash = server ? `#/at/${server}/conversation/${reference.hash}${reference.anchor ? `/reply/${reference.anchor}` : ""}` : "";
  if (server) return url.toString();
  url.searchParams.set("conversation", reference.hash);
  if (reference.anchor) url.searchParams.set("reply", reference.anchor);
  return url.toString();
}
