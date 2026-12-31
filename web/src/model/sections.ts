// The list's sections as the kit makes them from what this device holds of each chat: worked out once for a state
// of the chats, whoever asks, and again when a snooze runs out.
import * as chat from "../kit/chatState";
import { reads } from "../kit/kept";
import { countedState, waitsOnOwner } from "../kit/models";
import { type Sections, type StateChat, listSections } from "../kit/lists";

/** What the kit reads of every chat. */
export function stateChats(state: chat.ChatState): StateChat[] {
  return Object.values(state.topics).map((topic) => ({
    topic: topic.id,
    state: topic.state,
    unread: chat.unread(state, topic.id) > 0,
    // The kit orders only what waits on the owner by how long it does: an agent's work moves no section.
    sinceMs: waitsOnOwner(countedState(topic)) ? chat.activity(state, topic) : undefined,
    snoozedUntilMs: topic.snoozedUntilMs,
    settled: !!topic.settled,
    group: topic.group,
    muted: topic.muted,
    groupChat: !!topic.groupChat,
  }));
}

type View = "state" | "project";

/** Sections, and when the next snooze to end changes them. */
interface Made {
  sections: Sections;
  until: number;
}

const made = new WeakMap<chat.ChatState, Partial<Record<View, Made>>>();
/** The last made of each view, and what of: another state of the chats often reads the same to the kit. */
const last: Partial<Record<View, { list: chat.ChatState["list"]; chats: StateChat[]; made: Made }>> = {};

/** The list's sections now, by state or by project. */
export function sectionsNow(view: View, state: chat.ChatState): Made {
  const now = Date.now();
  const views = made.get(state) ?? {};
  const held = views[view];
  if (held && now < held.until) return held;
  const chats = stateChats(state);
  const before = last[view];
  if (before && now < before.made.until && before.list === state.list && reads(before.chats, chats)) {
    made.set(state, { ...views, [view]: before.made });
    return before.made;
  }
  const ends = Object.values(state.topics).flatMap((t) => (t.snoozedUntilMs && t.snoozedUntilMs > now ? [t.snoozedUntilMs] : []));
  const fresh = { sections: listSections(view, state.list, chats, now), until: Math.min(Infinity, ...ends) };
  made.set(state, { ...views, [view]: fresh });
  last[view] = { list: state.list, chats, made: fresh };
  return fresh;
}
