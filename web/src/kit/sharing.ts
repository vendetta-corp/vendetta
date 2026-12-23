// What the app wire says of shared chats and projects, parsed so a value this client cannot read is
// left out rather than guessed (docs/app-protocol.md, Shares), and what a share allows.
import * as kit from "./rust";
import { obj, str } from "./models";
import type * as Wire from "./wire";

export type PeerState = Wire.PeerState;

/** Only whole sandbox projects are shared, in full: shares carry no role or kind. */
export type SharedFrom = Wire.SharedFrom;
export type ShareTo = Wire.ShareTo;

const PEER_STATES: PeerState[] = ["linked", "unreachable"];

/** A link state this client does not know reads unreachable: never taken for one that takes input. */
const peerState = (value: unknown): PeerState => (PEER_STATES.includes(value as PeerState) ? (value as PeerState) : "unreachable");

/** A chat's or entry's `shared`: another person's, or none. */
export function parseShared(value: unknown): SharedFrom | undefined {
  if (value === undefined || value === null) return undefined;
  const f = obj(value);
  const by = str(f.by);
  if (!by) return undefined;
  return { by, state: peerState(f.state) };
}

/**
 * A project's key in the list, its route and its colour: a shared one is keyed with its sharer, so it
 * never merges with one of this person's of the same name. It is drawn by its own name with its
 * sharer's mark (`GroupMark`), as on iOS.
 */
export function groupTitle(group: { name: string; sharedBy?: string }): string {
  return group.sharedBy ? `${group.name} · ${group.sharedBy}` : group.name;
}

// MARK: What a share allows

/** Something done to a chat that a share may or may not allow (docs/protocol.md). */
export type ChatAction = "send" | "answer" | "interrupt" | "commands" | "photo" | "resume" | "create" | "stop" | "delete" | "rename" | "keep" | "ephemeral" | "team" | "approve" | "mute" | "share";

/**
 * Whether this person may do it in a chat: everything in their own; in a shared
 * project what a share gives, never the sharer's stop, delete, keep, or sandbox, and
 * nothing that writes while the sharer is out of reach. Their mute is theirs.
 */
export function allows(shared: SharedFrom | undefined, action: ChatAction): boolean {
  return kit.sharingAllows(shared ? shared.state === "linked" : undefined, action);
}

/** Why a shared chat takes no input, as the composer's place says it; none when it does. */
export function inputBlocked(shared: SharedFrom | undefined): string | undefined {
  return shared && kit.sharingComposerNote(shared.by, shared.state === "linked");
}

/** Who it is shared with, as `sharedWith` names them: "Ana and Ben". */
export const sharedNames = (shares: ShareTo[] | undefined): string | undefined => sharedWith(shares)?.replace(/^Shared with /, "");

/** "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana, Ben, and Cy", "Shared with Ana, Ben, and 2 others". */
export function sharedWith(shares: ShareTo[] | undefined): string | undefined {
  return kit.sharedWith((shares ?? []).map((s) => s.name));
}
