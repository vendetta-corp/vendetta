// The chat list as the server orders it (docs/app-protocol.md, Chat list), from the same
// `vendetta-list-order` the worker runs, through the kit: in the snapshot and welcome, and
// as a `list` event whenever an event may have moved it and it differs from the last sent.
import { listOrder } from "../src/kit/rust";
import { groupTitle } from "../src/kit/sharing";
import type { J } from "./base";
import { emit } from "./engine";
import { historyEntries } from "./agents";
import { pinnedField } from "./pins";
import { groups, projectFiles, shownState, topics } from "./world";

/** The owner's manual order, by chat ID, as `agents reorder` keeps it. */
export const manualOrder: string[] = [];

/** Events after which the list may differ. */
const MOVES = new Set(["shares", "topic", "topic_deleted", "group", "group_removed", "pinned", "sandboxes", "project_files", "jobs", "history"]);

/** A test's list, sent as given in place of the computed one (`/list`). */
let fixed: J | undefined;

let sent = "";

/** A project's title: another person's names them too. */
const titleOf = (g: J): string => groupTitle({ name: g.name, sharedBy: g.shared_by });

/** The Chats section's ID: this person's Chats group's, else the worker's. */
const chatsId = () => groups.find((g) => !g.shared_by && g.name === "Chats")?.id ?? "chats";

/** Projects home lists though they have no chats, `[id, title]`, as the plugin orders them. */
function empty(history: () => J[]): [string, string][] {
  const own = (name: string) => groups.find((g) => !g.shared_by && g.name === name)?.id ?? `project:${name}`;
  const byName = [...groups].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const out: [string, string][] = [[chatsId(), "Chats"]];
  for (const g of byName) if (g.shared_by) out.push([g.id, titleOf(g)]);
  for (const g of byName) if (!g.shared_by) out.push([g.id, g.name]);
  // The worker's own history: another person's shared conversations are not in it.
  const exited = history().filter((e) => e.state === "exited" && !e.topic && e.project && !e.shared).sort((a, b) => b.updated_ms - a.updated_ms);
  for (const name of new Set(exited.map((e) => e.project as string))) out.push([own(name), name]);
  for (const name of new Set(projectFiles.map((f) => f.project as string))) out.push([own(name), name]);
  return out;
}

export function computeList(): J {
  if (fixed) return fixed;
  const { pinned } = pinnedField();
  const chats = Object.values(topics).map((t) => ({
    id: t.id,
    group: t.group ?? null,
    master: !!t.master,
    managers: ((t.managers as string[] | undefined) ?? []).filter((id) => !!topics[id]),
    createdMs: t.created_ms ?? 0,
    declared: !!t.declared,
    exited: shownState(t) === "exited",
  }));
  return JSON.parse(
    listOrder(JSON.stringify({ chats, groups: groups.map((g) => [g.id, titleOf(g)]), order: manualOrder, pinned: pinned.agents, projects: pinned.projects, empty: empty(historyEntries), chatsId: chatsId() })),
  ) as J;
}

/** The snapshot's and welcome's `list`; what it holds counts as sent. */
export function listField(): J {
  const list = computeList();
  sent = JSON.stringify(list);
  return { list };
}

/** After an event: the list again, sent when it differs from the last. */
export function listAfter(type: string) {
  if (MOVES.has(type)) syncList();
}

/** The list again, sent when it differs from the last: before the reply to a request that moved it. */
export function syncList() {
  const list = computeList();
  const text = JSON.stringify(list);
  if (text === sent) return;
  sent = text;
  emit({ type: "list", ...list });
}

/** `/list` with a JSON body sets the list the mock sends, as given; with none, the computed one again. */
export function setList(list: J | undefined) {
  fixed = list;
  syncList();
}

export function resetList() {
  fixed = undefined;
  manualOrder.length = 0;
  sent = "";
}
