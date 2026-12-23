// The marks shared chats and projects carry (docs/app-protocol.md), and starting an agent in a shared project.
import { ArrowLeftRight, Users } from "lucide-react";
import type { ProjectGroup } from "../kit/models";
import { type SharedFrom, inputBlocked } from "../kit/sharing";
import * as kit from "../kit/rust";
import { store } from "../model/store";
import { cx } from "./common";

/** A chat or project another person shares: two people and their name, as iOS shows it, dimmed while their Vendetta is out of reach. */
export function SharedMark({ shared }: { shared?: SharedFrom }) {
  if (!shared) return null;
  const down = shared.state !== "linked";
  const title = kit.sharingAccessibility(shared.by, !down);
  return (
    <span className={cx("shared-mark", down && "is-down")} title={title} aria-label={title} role="img">
      <Users size={11} fill="currentColor" aria-hidden />
      <span className="shared-mark__by">{shared.by}</span>
    </span>
  );
}

/** Whose project it is, as iOS's group mark: nothing on one of the owner's own. */
export function GroupMark({ group }: { group?: ProjectGroup }) {
  return group?.sharedBy ? <SharedMark shared={{ by: group.sharedBy, state: sharedStateOf(group) ?? "linked" }} /> : null;
}

/** In place of the composer, why a shared chat takes no input. */
export function SharedInputLine({ shared }: { shared: SharedFrom }) {
  const why = inputBlocked(shared);
  if (!why) return null;
  return (
    <div className={cx("shared-line", shared.state !== "linked" && "is-down")} role="status">
      <ArrowLeftRight size={14} aria-hidden />
      <span>{why}</span>
    </div>
  );
}

/** Whether a shared project's sharer is in reach, as its group says. */
function sharedStateOf(group?: { id: string; sharedBy?: string; sharedState?: SharedFrom["state"] }): SharedFrom["state"] | undefined {
  return group?.sharedBy ? group.sharedState : undefined;
}

/**
 * How a project's New agent or + behaves: one's own opens the usual dialog
 * (`own`); a shared one starts an agent at the sharer's while their Vendetta is
 * linked (`start`), and offers nothing while it is out of reach.
 */
export function useSharedStart(group?: { id: string; name: string; sharedBy?: string; sharedState?: SharedFrom["state"] }): { own: true } | { own: false; start?: () => void } {
  const state = sharedStateOf(group);
  if (!group?.sharedBy) return { own: true };
  if (state !== "linked") return { own: false };
  return { own: false, start: () => void store.createAgent({ project: group.name, cwd: "", group: group.id }) };
}
