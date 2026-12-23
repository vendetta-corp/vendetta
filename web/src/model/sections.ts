// The list's sections as the kit makes them from what this device holds of each chat: worked out once for a state
// of the chats, whoever asks, and again when a snooze runs out.
import * as chat from "../kit/chatState";
import { type Sections, type StateChat, listSections } from "../kit/lists";

/** What the kit reads of every chat. */
export function stateChats(state: chat.ChatState): StateChat[] {
  return Object.values(state.topics).map((topic) => ({
    topic: topic.id,
    state: topic.state,
    unread: chat.unread(state, topic.id) > 0,
    sinceMs: chat.activity(state, topic),
    snoozedUntilMs: topic.snoozedUntilMs,
    settled: !!topic.settled,
    group: topic.group,
    muted: topic.muted,
  }));
}

type View = "state" | "project";

/** Sections, and when the next snooze to end changes them. */
interface Made {
  sections: Sections;
  until: number;
}

const made = new WeakMap<chat.ChatState, Partial<Record<View, Made>>>();

/** The list's sections now, by state or by project. */
export function sectionsNow(view: View, state: chat.ChatState): Made {
  const now = Date.now();
  const views = made.get(state) ?? {};
  const held = views[view];
  if (held && now < held.until) return held;
  const ends = Object.values(state.topics).flatMap((t) => (t.snoozedUntilMs && t.snoozedUntilMs > now ? [t.snoozedUntilMs] : []));
  const fresh = { sections: listSections(view, state.list, stateChats(state), now), until: Math.min(Infinity, ...ends) };
  made.set(state, { ...views, [view]: fresh });
  return fresh;
}
