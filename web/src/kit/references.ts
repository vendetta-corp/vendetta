// Reference links: `vendetta://conversation/HASH` names an agent's chat, and
// `…/reply/ANCHOR` one final reply in it, as the kit reads them
// (crates/kit/src/references.rs). A server's own address names one with
// `?conversation=HASH&reply=ANCHOR`, the web app's with `#/at/HOST/conversation/…`.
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

/** The reference a server's own address names with `?conversation=HASH&reply=ANCHOR`, if any. */
export function linkedReference(search: string): Reference | undefined {
  const params = new URLSearchParams(search);
  const hash = params.get("conversation");
  const json = hash ? referenceOfParts(hash, params.get("reply") ?? undefined) : undefined;
  return json ? (JSON.parse(json) as Reference) : undefined;
}

/**
 * The web app's address for a reference, from the page at `href`: what opening it in a new tab loads.
 * It names the `server` it is about (./serverLink.ts).
 */
export function webLink(reference: Reference, href: string, server: string): string {
  const url = new URL(href);
  url.search = "";
  url.hash = `#/at/${server}/conversation/${reference.hash}${reference.anchor ? `/reply/${reference.anchor}` : ""}`;
  return url.toString();
}
