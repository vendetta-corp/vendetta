// Chat list tree views, reordering, team subtrees, and message search.
import { CHATS } from "../constants";
import { type Message, type ProjectGroup, type Topic, topicPlace } from "../models";
import * as kit from "../rust";
import { foldText } from "../rust";
import { groupTitle } from "../sharing";
import type * as Wire from "../wire";
import { type ChatState, engineReading, sectionTitle, viewing } from "./engine";
import { find } from "./messages";
import { unreadCounts } from "./reading";

/** A chat as its section lists it: beneath its manager, or at the top level. */
export interface TreeRow {
  topic: Topic;
  /** 0 at the top level; beneath its manager, one more than the manager's row: the nearest row above it one level up. */
  depth: number;
  /**
   * The managers it is listed beneath, outermost first, one per level: the last is
   * the manager of this row. A member of several managers has a row beneath each.
   */
  above?: string[];
  /**
   * At the top of its own project, a member none of whose managers run there:
   * its oldest manager's chat, which the row's "Managed by" opens.
   */
  managedBy?: string;
  /** Beneath a manager in another project than its own: the row shows its project. */
  elsewhere?: boolean;
  /** The group it sorts in among its siblings (docs/protocol.md, List order); absent is `live`. */
  band?: Band;
}

/** The groups a project's rows, and each team's, are listed in, top to bottom. */
export type Band = "pinned" | "declared" | "live" | "exited";

/** A row's marks, only those it has. */
function marksOf(row: TreeRow | undefined): Pick<TreeRow, "managedBy" | "elsewhere" | "band"> {
  return { ...(row?.managedBy ? { managedBy: row.managedBy } : {}), ...(row?.elsewhere ? { elsewhere: true } : {}), ...(row?.band && row.band !== "live" ? { band: row.band } : {}) };
}

/** The rows a manual reorder may move `rows[at]` among, by position, itself included: its level's rows beneath the same manager, in its group. */
export function siblings(rows: readonly TreeRow[], at: number): number[] {
  return [...kit.listSiblings(JSON.stringify({ rows: rows.map((r) => ({ depth: r.depth, band: r.band ?? "live" })), at }))];
}

/** The rows with each one's `above` read from where it is listed: the rows above it, one level up each. */
export function placed(rows: readonly TreeRow[]): TreeRow[] {
  const chain: string[] = [];
  return rows.map((row) => {
    chain.length = Math.min(chain.length, row.depth);
    const above = chain.slice(0, row.depth);
    chain[row.depth] = row.topic.id;
    return { ...row, above };
  });
}

/** A key for a row, unique in its list though a member is listed beneath each of its managers. */
export function rowKey(row: TreeRow): string {
  return [...(row.above ?? []), row.topic.id].join("/");
}

export interface TreeSection {
  id: string;
  title: string;
  /** Its chats in list order, each manager's members right beneath it. */
  rows: TreeRow[];
  /** The same chats in the same order, without their depth. */
  topics: Topic[];
  /** The project's group: its sharer and sandbox. */
  group?: ProjectGroup;
}

export interface Tree {
  master?: Topic;
  sections: TreeSection[];
}

/** Whether a list has no agents to show: no Master, and no section but an empty Chats. */
export function noAgents(tree: Tree): boolean {
  return !tree.master && tree.sections.every((s) => s.title === CHATS && !s.topics.length);
}

/** A section listing these rows. */
export function withRows<S extends TreeSection>(section: S, rows: TreeRow[]): S {
  return { ...section, rows, topics: rows.map((row) => row.topic) };
}

/** The deepest a member is listed beneath its managers; one deeper starts again at the top level, with its member tag. */
export const MAX_TEAM_DEPTH = 8;

/** Rows split into blocks, each starting at a row no deeper than the first's, with every row nested beneath it. */
export function subtrees(rows: readonly TreeRow[]): TreeRow[][] {
  const blocks: TreeRow[][] = [];
  const top = rows.length ? Math.min(...rows.map((row) => row.depth)) : 0;
  for (const row of rows) {
    const last = blocks[blocks.length - 1];
    if (row.depth > top && last) last.push(row);
    else blocks.push([row]);
  }
  return blocks;
}

/** A section's rows in teams: each top-level row with every row nested beneath it, at any depth. */
export function teams(rows: TreeRow[]): TreeRow[][] {
  return subtrees(rows);
}

/** Only these rows, a member whose manager is left out listed at the top level with its own members beneath it. */
export function keepRows(rows: TreeRow[], keep: (topic: Topic) => boolean): TreeRow[] {
  /** By level, the row last met there: whether it was kept, and at what depth. */
  const stack: ({ depth: number } | undefined)[] = [];
  const kept: TreeRow[] = [];
  for (const row of rows) {
    stack.length = row.depth;
    if (!keep(row.topic)) {
      stack[row.depth] = undefined;
      continue;
    }
    const parent = row.depth > 0 ? stack[row.depth - 1] : undefined;
    const depth = parent ? parent.depth + 1 : 0;
    stack[row.depth] = { depth };
    kept.push(depth === row.depth ? row : { ...row, depth });
  }
  return placed(kept);
}

/**
 * The server's list (docs/app-protocol.md, Chat list) as a view shows it, in
 * its order, as the shared kit decides it (`crates/kit/src/list_view.rs`):
 * without `exited`, exited chats hidden unless they start again or hold
 * unread messages in a chat that is not muted; with `filter`, only what the
 * search keeps; with `project`, only that project's section, its teams
 * beneath their managers wherever they run; with `once`, each chat once
 * across the list (`dropEmpty`: a section it empties goes). `starting`
 * chats the server still lists as exited read as starting.
 */
export function tree(state: ChatState, filter = "", exited = true, options: { starting?: Iterable<string>; project?: string; once?: boolean; dropEmpty?: boolean } = {}): Tree {
  const starting = [...(options.starting ?? [])];
  // Every chat's unread count in one crossing.
  const counts = unreadCounts(state);
  const held = heldTrees(state, counts);
  const key = JSON.stringify([filter, exited, starting, options.project, !!options.once, !!options.dropEmpty]);
  let made = held.get(key);
  if (!made) {
    // A search leaves a tree a letter: only so many are held.
    if (held.size >= HELD_TREES) held.clear();
    held.set(key, (made = newTree(state, counts, filter, exited, new Set(starting), options)));
  }
  return made;
}

const HELD_TREES = 16;
const trees = new WeakMap<ChatState["topics"], { groups: ChatState["groups"]; list: ChatState["list"]; unread: string; made: Map<string, Tree> }>();

/** The trees made of these chats as they are: a message or progress changes none of what a tree is made of, so what lists them holds still. */
function heldTrees(state: ChatState, counts: Record<string, number>): Map<string, Tree> {
  // Unread messages list only a chat that ended.
  const unread = JSON.stringify(Object.entries(counts).filter(([id]) => state.topics[id]?.state === "exited"));
  const held = trees.get(state.topics);
  if (held && held.groups === state.groups && held.list === state.list && held.unread === unread) return held.made;
  const made = new Map<string, Tree>();
  trees.set(state.topics, { groups: state.groups, list: state.list, unread, made });
  return made;
}

function newTree(state: ChatState, counts: Record<string, number>, filter: string, exited: boolean, startingSet: ReadonlySet<string>, options: { project?: string; once?: boolean; dropEmpty?: boolean }): Tree {
  const chats = Object.values(state.topics).map((t) => ({
    topic: t.id,
    title: t.title,
    place: topicPlace(t)?.full ?? "",
    project: t.group && state.groups[t.group] ? groupTitle(state.groups[t.group]) : "Other",
    group: t.group ?? null,
    exited: t.state === "exited",
    starting: startingSet.has(t.id) || !!t.start,
    muted: !!t.muted,
    unread: t.state === "exited" ? (counts[t.id] ?? 0) : 0,
  }));
  const sections = options.project === undefined ? undefined : (state.list.sections ?? []).filter((section) => sectionTitle(state, section) === options.project).map((section) => section.id);
  const input = { list: state.list, chats, query: filter, exited, sections, once: !!options.once, dropEmpty: !!options.dropEmpty };
  return fromList(state, JSON.parse(kit.listView(JSON.stringify(input))) as Wire.ChatList, startingSet);
}

/** A wire list as the views read it, each row with its chat; rows of chats this client does not hold yet are left out. */
function fromList(state: ChatState, list: Wire.ChatList, startingSet: ReadonlySet<string>): Tree {
  const topic = (id: string): Topic | undefined => {
    const t = state.topics[id];
    return t && t.state === "exited" && startingSet.has(id) ? { ...t, state: "starting" } : t;
  };
  const sections = (list.sections ?? []).map((section) => {
    const rows: TreeRow[] = [];
    for (const row of section.rows) {
      const shown = topic(row.topic);
      if (!shown) continue;
      rows.push({ topic: shown, depth: row.depth, ...marksOf({ topic: shown, depth: row.depth, managedBy: row.managed_by, elsewhere: row.elsewhere, band: row.band }) });
    }
    return withRows({ id: section.id, title: sectionTitle(state, section), rows: [], topics: [], ...(state.groups[section.id] ? { group: state.groups[section.id] } : {}) }, placed(rows));
  });
  return { master: list.master ? topic(list.master) : undefined, sections };
}

/** Rows as the kit reads them: `[topic, depth, …]` by index into `topics`. */
export function kitRows(rows: readonly TreeRow[]): { flat: Uint32Array; topics: Topic[] } {
  const flat = new Uint32Array(rows.length * 2);
  rows.forEach((row, i) => {
    flat[2 * i] = i;
    flat[2 * i + 1] = row.depth;
  });
  return { flat, topics: rows.map((row) => row.topic) };
}

/** Rows back from the kit, each with the marks of `source`'s row at its topic index: the rows that went in. */
function fromKitRows(pairs: ArrayLike<number> | [number, number][], topics: Topic[], source: readonly TreeRow[]): TreeRow[] {
  const row = (topic: number, depth: number): TreeRow => ({ topic: topics[topic], depth, ...marksOf(source[topic]) });
  if (Array.isArray(pairs) && Array.isArray(pairs[0])) return placed((pairs as [number, number][]).map(([topic, depth]) => row(topic, depth)));
  const flat = pairs as ArrayLike<number>;
  const rows: TreeRow[] = [];
  for (let i = 0; i + 1 < flat.length; i += 2) rows.push(row(flat[i], flat[i + 1]));
  return placed(rows);
}

/** A project page's teams: those with anyone still running or declared by a file, then those that ended, each team whole. */
export function liveAndEnded(rows: readonly TreeRow[]): { live: TreeRow[]; ended: TreeRow[] } {
  const { flat, topics } = kitRows(rows);
  const split = JSON.parse(kit.treeLiveAndEnded(flat, Uint8Array.from(topics.map((t) => (t.state !== "exited" || !!t.declared || !!t.start ? 1 : 0))))) as { live: [number, number][]; ended: [number, number][] };
  return { live: fromKitRows(split.live, topics, rows), ended: fromKitRows(split.ended, topics, rows) };
}

/**
 * The list as a pin or unpin of `topic` shows it before the server's comes back, as the shared kit moves it:
 * pinned, it follows the level's pinned rows; unpinned, it leads the rest, read as `band` until the server places it.
 */
export function pinMoved(list: Wire.ChatList, topic: string, pinned: boolean, band: Band): Wire.ChatList {
  return JSON.parse(kit.listPinMoved(JSON.stringify({ list, topic, pinned, band }))) as Wire.ChatList;
}

/** The list as a reorder of `topics` (siblings, in the order asked) shows it before the server's comes back, as the shared kit moves it. */
export function moved(list: Wire.ChatList, topics: readonly string[]): Wire.ChatList {
  return JSON.parse(kit.listMoved(JSON.stringify({ list, topics }))) as Wire.ChatList;
}

/** The state with these chats read as starting, as while their conversations resume; the same state when none changes. */
export function starting(state: ChatState, topics: Iterable<string>): ChatState {
  let changed: Record<string, Topic> | undefined;
  for (const id of topics) {
    const topic = state.topics[id];
    if (!topic || topic.state === "starting") continue;
    changed ??= { ...state.topics };
    changed[id] = { ...topic, state: "starting" };
  }
  return changed ? viewing(state, { topics: changed }) : state;
}

export interface SearchHit {
  topic?: string;
  message: Message;
  /** The message's text around the query, plain, as the list previews it. */
  snippet: string;
  /** The routine run it sits in, folded: its id. */
  run?: string;
}

/** Text as a search compares it, ignoring case and diacritics, from the shared kit; text with nothing that folds further is only lowercased, without crossing into it. */
export function fold(text: string): string {
  return FOLDS.test(text) ? foldText(text) : text.toLowerCase();
}

/**
 * A character `fold` may change by more than lowercasing: anything but ASCII,
 * dashes and quotes, arrows, box drawing and symbols, and emoji. Variation
 * selectors are marks, which folding drops.
 */
const FOLDS = /[^\x00-\x7f\u00a0\u00d7\u2010-\u2027\u2030-\u205e\u2190-\u2199\u2500-\u27bf\u{1f300}-\u{1faff}]/u;

/**
 * Messages whose text, responses, or transcript contain the query, ignoring case
 * and diacritics: unmuted chats' first, each newest first, as the engine finds and
 * ranks them, each with its snippet. `topic` keeps one chat's (`null`: the root chat's).
 */
export function search(state: ChatState, query: string, options: { topic?: string | null; limit?: number } = {}): SearchHit[] {
  const engine = engineReading(state);
  if (!engine) return [];
  const scoped = options.topic !== undefined;
  const hits = JSON.parse(engine.searchMessages(query, scoped, options.topic ?? undefined, options.limit ?? 50)) as { topic?: string; id: string; snippet: string; run?: string }[];
  return hits.flatMap((hit) => {
    const message = find(state, hit.topic, hit.id);
    return message ? [{ ...(hit.topic ? { topic: hit.topic } : {}), message, snippet: hit.snippet, ...(hit.run ? { run: hit.run } : {}) }] : [];
  });
}
