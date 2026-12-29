// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, plugin pages as
// keyed nodes, their patches and filters (through the shared kit), and what
// the renderer needs to know about each kind, route, and icon.
import { type Meter, type Spark, type Table } from "./figures";
import { type OverviewAgent } from "./overview";
import * as kit from "./rust";
import type * as Wire from "./wire";

export type UiRoute = Record<string, Record<string, unknown>>;

/** What a click does. */
export type UiOn = { page: string } | { navigate: UiRoute } | { action: string } | { filter: Record<string, string[]> } | { url: string } | { copy: string };

/** An icon as a plugin gives it: a symbol, and a PNG or SVG data URL picture. */
export interface UiIcon {
  symbol?: string;
  image?: string;
}

/** A button a plugin put into one of the app's slots, read by the kit. */
export interface UiContribution {
  plugin: string;
  id: string;
  slot: string;
  label: string;
  icon: UiIcon;
  badge: number;
  /** `nav`: a short figure drawn where the count goes, in its tone; the badge is then left out. */
  status?: UiStatus;
  /** `nav`: the letter its plugin asks for. */
  key?: string;
  /** `nav`: a page's letter, the worker's, the same in every client. */
  letter?: string;
  home: boolean;
  order: number;
  /** `when.live`: only chats whose agent is live (true) or gone (false). */
  live?: boolean;
  /** `people`: its page drawn in each person's card rather than a row opening it. */
  inline: boolean;
  /** When the computer running this plugin is off (e.g. "Issues runs on laptop, which is off"). */
  away?: string;
  on: UiOn;
}

/** A `nav` entry's `status`: trimmed, at most 12 characters, in a tone; `dot` for `ask` and `alarm`. */
export interface UiStatus {
  text: string;
  tone?: string;
  dot: boolean;
}

/** One keyed node; layouts name their children's keys. */
export interface UiNode {
  kind: string;
  children?: string[];
  show?: "wide" | "narrow";
  facets?: Record<string, string[]>;
  /** Texts a page's search finds it by; a `header`'s `true` makes it the search field. */
  search?: string[] | boolean;
  /** It passes only while the filter picks one of these values for each such facet. */
  only?: Record<string, string[]>;
  /** A row's: the cards put away, which its line counts and shows (`PageLayout.lines`). */
  put_away?: { snoozed: string[]; settled: string[] };
  required?: boolean;
  [field: string]: unknown;
}

export interface UiPage {
  rev: number;
  title: string;
  root: string;
  nodes: Record<string, UiNode>;
}

export interface UiPatch {
  rev: number;
  set: Record<string, UiNode | null>;
  root?: string;
  title?: string;
}

/** What a viewer narrowed a page to, kept per device per page. */
export interface UiFilter {
  facets: Record<string, string[]>;
  query: string;
}

export const NO_UI_FILTER: UiFilter = { facets: {}, query: "" };

/** Whether a plugin page opens the pages-folder page `name` in the viewer, from a node or one of its actions: an app's instance. */
export function opensPageView(page: UiPage, name: string): boolean {
  const opens = (on: unknown) => {
    const navigate = obj(obj(on).navigate);
    return "page_view" in navigate && pageViewOf(navigate as UiRoute)?.page === name;
  };
  return Object.values(page.nodes).some((node) => opens(node.on) || (Array.isArray(node.actions) && node.actions.some((a) => opens(obj(a).on))));
}

/** What the page viewer's Save as app puts in the page's chat, through the shared kit. */
export const saveAsAppDraft = (title: string, page: string): string => kit.saveAsAppDraft(title, page);

/** A pages-folder page a `page_view` route opens in the viewer, through the shared kit; nothing for a route without a page's name. */
export function pageViewOf(route: UiRoute): { page: string; preview: boolean; topic?: string } | undefined {
  const view = JSON.parse(kit.uiPageView(JSON.stringify(route))) as { page: string; preview: boolean; topic?: string } | null;
  return view ?? undefined;
}

/** A `page_preview` node's page and its box's width over height. */
export interface PreviewNode {
  page: string;
  aspect: number;
}

/** The icons a contribution or button names, besides the providers' symbols; any other is drawn as `box`. */
export const UI_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box", "grid", "plus", "team", "list", "bell", "check", "image", "table", "form", "chart", "cards", "calendar", "columns", "utensils", "calculator", "pin", "undo", "refresh"] as const;
export type UiSymbol = (typeof UI_SYMBOLS)[number];

export function uiSymbol(symbol: unknown): UiSymbol {
  return (UI_SYMBOLS as readonly unknown[]).includes(symbol) ? (symbol as UiSymbol) : "box";
}

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** The contributions of a `ui` frame this client can draw, read by the kit. */
export function parseContributions(value: unknown): UiContribution[] {
  return JSON.parse(kit.uiContributions(JSON.stringify(value ?? null))) as UiContribution[];
}

/** A slot's contributions, by `order`, then id. */
export function slotted(list: readonly UiContribution[], slot: string): UiContribution[] {
  return list
    .filter((c) => c.slot === slot)
    .sort((a, b) => (a.order ?? 0) - (b.order ?? 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0) || (a.plugin < b.plugin ? -1 : 1));
}

/** The `nav` contribution whose page is the desktop's home: the first with `home`. */
export function homeOf(list: readonly UiContribution[]): (UiContribution & { on: { page: string } }) | undefined {
  return slotted(list, "nav").find((c): c is UiContribution & { on: { page: string } } => !!c.home && "page" in c.on);
}

/** A chat-menu contribution's `when` against a chat: `live` narrows to chats whose agent is there or gone. */
export function showsFor(c: UiContribution, live: boolean): boolean {
  return c.live === undefined || c.live === live;
}

/** A page as `ui_page` sends it; nothing when it does not read. */
export function parsePage(frame: Record<string, unknown>): UiPage | undefined {
  if (typeof frame.root !== "string" || !frame.nodes || typeof frame.nodes !== "object") return undefined;
  readNodes(Object.values(frame.nodes as Record<string, UiNode>));
  return { rev: Number(frame.rev) || 0, title: typeof frame.title === "string" ? frame.title : "", root: frame.root, nodes: frame.nodes as Record<string, UiNode> };
}

/** Whether a patch follows on from the page held: one past its revision. */
export const follows = (page: UiPage, patch: { rev: number }) => patch.rev === page.rev + 1;

/**
 * The page with a patch applied by the kit; nodes the patch leaves alone keep their
 * identity, so what draws them need not draw again. The kit applies it to the page
 * without its nodes, which only the patch's touch, so a big page is not copied
 * through it for each patch.
 */
export function applyPatch(page: UiPage, patch: UiPatch): UiPage {
  const set = patch.set ?? {};
  const next = JSON.parse(kit.uiApply(JSON.stringify({ ...page, nodes: {} }), JSON.stringify(patch))) as UiPage;
  // Not applied (it did not read): the page as it was.
  if (next.rev !== patch.rev) return page;
  const nodes: Record<string, UiNode> = { ...page.nodes };
  for (const key of Object.keys(set)) {
    if (key in next.nodes) nodes[key] = next.nodes[key];
    else delete nodes[key];
  }
  readNodes(Object.keys(set).map((key) => nodes[key]));
  return { ...next, nodes };
}

/** An agent's team as its disclosure shows it: members at any depth, how many work, and whether one passes the filter. */
export interface TeamTree {
  members: number;
  working: number;
  shown: boolean;
}

/** What a filter hides on a page, each counting layout's visible children, and each card with a team's tree, from the kit. */
export interface Visible {
  hidden: ReadonlySet<string>;
  counts: Readonly<Record<string, number>>;
  trees?: Readonly<Record<string, TeamTree>>;
}

/** A layout's children that show, by field. */
export interface Shown {
  children?: string[];
  footer?: string[];
  trailing?: string[];
}

/** The line that shows or hides a page's cards put away: its words, and what a press makes the `away` facet's picks. */
export interface AwayLine {
  title: string;
  pick: string[];
}

/** A page as it draws through a filter at a width, from the kit: what it hides and counts, each row about cards put away as it reads now, each layout's children that show, what does not show, what draws nothing, and the first header, lanes, and filter bar. */
export interface PageLayout extends Visible {
  lines: Readonly<Record<string, AwayLine>>;
  shown: Readonly<Record<string, Shown>>;
  unshown: ReadonlySet<string>;
  blank: ReadonlySet<string>;
  header?: string;
  lanes?: string;
  filterBar?: string;
  needsUpdate: boolean;
}

export const NO_LAYOUT: PageLayout = { hidden: new Set(), counts: {}, trees: {}, lines: {}, shown: {}, unshown: new Set(), blank: new Set(), needsUpdate: false };

const LAYOUT_FIELDS = ["on", "show", "back", "subtitle", "required", "children", "footer", "trailing"] as const;

/**
 * What the kit's layout reads of a page: what decides whether each node draws
 * and passes the filter. Everything else (a hunk's lines, a tree's entries)
 * stays here, so a big page is not copied through it.
 */
export function filtered(page: UiPage): UiPage {
  const nodes: Record<string, UiNode> = {};
  for (const [key, node] of Object.entries(page.nodes)) {
    const kept: UiNode = { kind: node.kind };
    for (const field of LAYOUT_FIELDS) if (node[field] !== undefined) (kept as Record<string, unknown>)[field] = node[field];
    if (node.facets !== undefined) kept.facets = node.facets;
    if (node.search !== undefined) kept.search = node.search;
    if (node.only !== undefined) kept.only = node.only;
    if (node.put_away !== undefined) kept.put_away = node.put_away;
    // A tree's counts read its members' states.
    if (node.team !== undefined) kept.team = node.team;
    if (node.kind === "agent" && node.agent && typeof node.agent === "object") kept.agent = { state: (node.agent as { state?: unknown }).state };
    if (node.count !== undefined) kept.count = node.count;
    nodes[key] = kept;
  }
  return { ...page, nodes };
}

/** The page's layout through a filter at a width, from the kit; a `back` button shows, the web having no way back of its own to a page opened from a link. */
export function layoutOf(page: UiPage, filter: UiFilter, narrow: boolean): PageLayout {
  const read = JSON.parse(kit.uiLayout(JSON.stringify(filtered(page)), JSON.stringify(filter), !narrow, false)) as {
    hidden: string[];
    counts: Record<string, number>;
    trees: Record<string, TeamTree>;
    lines: Record<string, AwayLine>;
    shown: Record<string, Shown>;
    unshown: string[];
    blank: string[];
    header?: string;
    lanes?: string;
    filter_bar?: string;
    needs_update: boolean;
  };
  return {
    hidden: new Set(read.hidden),
    counts: read.counts,
    trees: read.trees,
    lines: read.lines,
    shown: read.shown,
    unshown: new Set(read.unshown),
    blank: new Set(read.blank),
    ...(read.header ? { header: read.header } : {}),
    ...(read.lanes ? { lanes: read.lanes } : {}),
    ...(read.filter_bar ? { filterBar: read.filter_bar } : {}),
    needsUpdate: read.needs_update,
  };
}

/** The page with each row about cards put away as it reads now. */
export function withLines(page: UiPage, lines: PageLayout["lines"]): UiPage {
  const rows = Object.entries(lines).filter(([key]) => page.nodes[key]);
  if (!rows.length) return page;
  return { ...page, nodes: { ...page.nodes, ...Object.fromEntries(rows.map(([key, { title, pick }]) => [key, { ...page.nodes[key], title, on: { filter: { away: pick } } }])) } };
}

/** Whether a filter narrows anything. */
export const narrows = (f: UiFilter) => Object.values(f.facets).some((v) => v.length > 0) || !!f.query.trim();

/** A filter as this device kept it; anything it cannot read is no filter. */
export function keptUiFilter(value: unknown): UiFilter {
  const v = obj(value);
  const facets: Record<string, string[]> = {};
  for (const [facet, values] of Object.entries(obj(v.facets))) {
    const picked = strings(values);
    if (picked.length) facets[facet] = picked;
  }
  return { facets, query: typeof v.query === "string" ? v.query : "" };
}

/** Where a page's filter is kept on this device. */
export const filterKey = (plugin: string, page: string) => `ui:${plugin}:${page}`;

// MARK: Team trees

/** Where a page's open trees are kept on this device. */
export const treesKey = (plugin: string, page: string) => `ui:${plugin}:${page}:trees`;

/** The open trees as this device kept them: node keys. */
export function keptTrees(value: unknown): Set<string> {
  return new Set(strings(value));
}

/** What joins a tree card's place: its managers' node keys, then its own. */
export const TREE_SEP = "\u001f";
export const treePath = (parent: string, key: string) => `${parent}${TREE_SEP}${key}`;
/** The node a card's place draws. */
export const pathNode = (path: string) => path.slice(path.lastIndexOf(TREE_SEP) + 1);

/** An `agent` node's direct members: the `agent` nodes its `team` names that the page holds. */
export function teamOf(page: UiPage, node: UiNode | undefined): string[] {
  return strings(node?.team).filter((key) => page.nodes[key]?.kind === "agent");
}

/** A tree's disclosure: "4 members · 2 working". */
export function treeWords(tree: TeamTree): string {
  const count = `${tree.members} ${tree.members === 1 ? "member" : "members"}`;
  return tree.working ? `${count} · ${tree.working} working` : count;
}

/**
 * The cards the keyboard walks through, in the order they draw: each card, then
 * its open tree's members that pass, each followed by its own open tree. A tree
 * card's place is its managers' keys and its own, joined; a member already on
 * the path is left out.
 */
export function withTrees(page: UiPage, keys: readonly string[], open: ReadonlySet<string>, passes: (key: string) => boolean): string[] {
  const out: string[] = [];
  const walk = (path: string, key: string, above: ReadonlySet<string>) => {
    out.push(path);
    if (!open.has(key)) return;
    const on = new Set(above).add(key);
    for (const member of teamOf(page, page.nodes[key])) if (!on.has(member) && passes(member)) walk(treePath(path, member), member, on);
  };
  for (const key of keys) walk(key, key, new Set());
  return out;
}

/** A choice of an `ask`, with its index in the plugin's `choices` (what `ui_action`'s `choice` names). */
export interface UiChoice {
  index: number;
  label: string;
  style?: string;
  destructive: boolean;
  on?: UiOn;
}

/** A field above an ask's choices: one line of text, text with its newlines (`multiline`), or a switch (`toggle`, starting at `value`). */
export interface UiField {
  id: string;
  label: string;
  placeholder?: string;
  toggle: boolean;
  value: boolean;
  multiline: boolean;
  /** The text it starts with. */
  text: string;
  /** The most it takes. */
  max: number;
}

/** A question asked before a click acts, read by the kit: its text, a note, Cancel, and each choice. */
export interface UiAsk {
  title: string;
  text: string;
  note?: string;
  cancel: string;
  choices: UiChoice[];
  fields: UiField[];
  /** A field of a kind this client does not know: the ask shows its words and Cancel alone. */
  unknown: boolean;
  message: string;
}

/** What a choice sends of an ask's fields, by the kit: each one's text, one line trimmed, a multiline one's with its newlines, a switch's "true" or "false"; nothing without fields. */
export function askFields(ask: UiAsk, typed: Record<string, string>, switches: Record<string, boolean>): Record<string, string> | undefined {
  const sent = JSON.parse(kit.uiAskContext(JSON.stringify(ask.fields), JSON.stringify(typed), JSON.stringify(switches))) as { fields: Record<string, string> } | null;
  return sent?.fields;
}

/** One of a node's `actions` this client can follow, with its index, the `item` a call names. */
export interface NodeAction {
  item: number;
  label: string;
  on: UiOn;
  icon?: UiIcon;
  pressed: boolean;
  /** Its accessible name, when its label alone does not say it. */
  aria?: string;
  ask?: UiAsk;
}

/** A `toggle_row` as it draws, read by the kit. */
export interface ToggleRowRead {
  title: string;
  detail?: string;
  status?: string;
  tone?: string;
  value: boolean;
  /** Its switch's click; no switch without it. */
  on?: UiOn;
  locked: boolean;
  busy: boolean;
  ask?: UiAsk;
  confirm_off?: string;
  /** "From coordinator", "Set here"; nothing for the default. */
  source?: string;
  actions: NodeAction[];
}

/** One of a `segmented` node's options: this page's (`selected`, nothing to follow), or another view to open. */
export interface SegmentOption {
  item: number;
  label: string;
  short?: string;
  count?: number;
  selected: boolean;
  on?: UiOn;
  /** What it reads as, with its count; `narrow_title` where room is short. */
  title: string;
  narrow_title: string;
}

/** One of a `picker` node's options: the one shown (`selected`), or another of the same view to open in its place. */
export interface PickerOption {
  item: number;
  label: string;
  /** Its quiet line: the row spans its row would show. */
  spans: Record<string, unknown>[];
  selected: boolean;
  on?: UiOn;
}

/** A node read by the kit for drawing, once as it arrives. */
export interface NodeRead {
  drawable: boolean;
  on?: UiOn;
  ask?: UiAsk;
  actions?: NodeAction[];
  toggle_row?: ToggleRowRead;
  segments?: SegmentOption[];
  options?: PickerOption[];
  meter?: Meter;
  sparkline?: Spark;
  table?: Table;
  narrow_table?: Table;
  preview?: PreviewNode;
}

const reads = new WeakMap<UiNode, NodeRead>();
const UNDRAWN: NodeRead = { drawable: false };
/** The kinds whose read takes more than their click, ask, and actions. */
const READ_WHOLE: ReadonlySet<string> = new Set(["toggle_row", "segmented", "picker", "meter", "sparkline", "table", "page_preview"]);
const readable = (node: UiNode): UiNode => (READ_WHOLE.has(node.kind) ? node : { kind: node.kind, on: node.on, ask: node.ask, actions: node.actions });

/** Reads these nodes through the kit at once, those not read yet; a page does it as it arrives and as patches touch it. */
export function readNodes(nodes: Iterable<UiNode | null | undefined>) {
  const pending: Record<string, UiNode> = {};
  const held: UiNode[] = [];
  for (const node of nodes) {
    if (!node || typeof node !== "object" || reads.has(node)) continue;
    pending[held.length] = readable(node);
    held.push(node);
  }
  if (!held.length) return;
  const read = JSON.parse(kit.uiReadNodes(JSON.stringify(pending))) as Record<string, NodeRead>;
  held.forEach((node, i) => reads.set(node, read[i] ?? UNDRAWN));
}

/** A node as the kit read it for drawing. */
export function readOf(node: UiNode | undefined): NodeRead {
  if (!node) return UNDRAWN;
  if (!reads.has(node)) readNodes([node]);
  return reads.get(node) ?? UNDRAWN;
}

/** The keys a layout draws, in order, that exist. */
export const childrenOf = (page: UiPage, node: UiNode | undefined, field: "children" | "footer" | "trailing" = "children"): string[] => strings(node?.[field]).filter((k) => !!page.nodes[k]);

/** A `segmented` node's options this client can draw. */
export const segmentOptions = (node: UiNode): SegmentOption[] => readOf(node).segments ?? [];

/** A `picker` node's options this client can draw. */
export const pickerOptions = (node: UiNode): PickerOption[] => readOf(node).options ?? [];

/** A node's `actions` this client can follow; one it can't is left out, keeping the others' items. */
export const nodeActions = (node: UiNode | undefined): NodeAction[] => readOf(node).actions ?? [];

// MARK: The agent card's words

/** What a ready card says: the agent's newest reply, else what the server says it does. */
export function lastReply(agent: Pick<OverviewAgent, "peek" | "detail">): string {
  const reply = agent.peek?.filter((m) => !m.owner && m.text.trim()).at(-1);
  return reply?.text ?? agent.detail;
}

/** A todo list's share done, 0 to 1. */
export function todoShare(todo: { done: number; total: number }): number {
  return todo.total > 0 ? Math.min(1, Math.max(0, todo.done / todo.total)) : 0;
}

// MARK: Diffs

/** A line of a `diff_hunk`: its op (`" "`, `"+"`, `"-"`), its text, and its numbers on each side. */
export type DiffOp = " " | "+" | "-";
export interface DiffLine {
  /** Its index in the node's `lines`. */
  index: number;
  op: DiffOp;
  text: string;
  old?: number;
  new?: number;
  /** Its label in its node's `mark` (`line N` when the plugin gives none); none when the node takes no marks. */
  label?: string;
}

const count = (v: unknown) => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? Math.floor(v) : 0);

/** One row of a side-by-side hunk: the old line on the left, the new on the right. */
export interface SplitRow {
  left?: DiffLine;
  right?: DiffLine;
}

/** A hunk as it draws: its lines numbered, and side by side. */
export interface HunkRead {
  lines: DiffLine[];
  split: SplitRow[];
}

/**
 * A file's `diff_hunk` nodes read by the kit in one call, each numbered on from
 * the one before. `held` is the last read: a hunk whose node and those before it
 * are the same keeps its read, so it does not draw again.
 */
export function readHunks(nodes: readonly UiNode[], held?: { nodes: readonly UiNode[]; reads: HunkRead[] }): HunkRead[] {
  if (held && held.nodes.length === nodes.length && held.nodes.every((n, i) => n === nodes[i])) return held.reads;
  const read = JSON.parse(kit.uiHunks(JSON.stringify(nodes.map((n) => ({ old_start: n.old_start, new_start: n.new_start, lines: n.lines, mark: n.mark }))))) as { lines: DiffLine[]; split: [number | null, number | null][] }[];
  let same = !!held;
  return read.map((hunk, i) => {
    same = same && held!.nodes[i] === nodes[i];
    if (same) return held!.reads[i];
    return { lines: hunk.lines, split: hunk.split.map(([l, r]) => ({ ...(l !== null ? { left: hunk.lines[l] } : {}), ...(r !== null ? { right: hunk.lines[r] } : {}) })) };
  });
}

/** A file a `file_tree` lists. */
export interface TreeFile {
  path: string;
  status: string;
  add: number;
  del: number;
  node?: string;
}

/**
 * A `file_tree`'s entries, with those of the `file_tree` nodes its `parts` name
 * after them, in order: one list, as big changes send it in parts.
 */
export function treeEntries(page: UiPage, node: UiNode): unknown[] {
  const own = Array.isArray(node.entries) ? node.entries : [];
  const parts = strings(node.parts);
  if (!parts.length) return own;
  const seen = new Set<string>();
  const out = [...own];
  for (const key of parts) {
    const part = page.nodes[key];
    if (seen.has(key) || part?.kind !== "file_tree") continue;
    seen.add(key);
    if (Array.isArray(part.entries)) out.push(...part.entries);
  }
  return out;
}

/** A `diff_file` whose hunks are not on the page yet: they come when its first action is called. */
export const isLazy = (node: UiNode) => node.lazy === true;

/** A `file_tree`'s entries as the files they name, in order, read by the kit. */
export const treeFiles = (entries: unknown[]): TreeFile[] => (JSON.parse(kit.uiFileTree(JSON.stringify(entries))) as { files: TreeFile[] }).files;

// MARK: Marks on page nodes

/** What a node with `mark` says of itself: the item the plugin names it by, and a label per line. */
export interface UiMark {
  item: string;
  labels: string[];
}

export function markOf(node: UiNode | undefined): UiMark | undefined {
  const mark = obj(node?.mark);
  return typeof mark.item === "string" ? { item: mark.item, labels: strings(mark.labels) } : undefined;
}

export const PAGE_NOTE_MAX = 1000;

/** Where a mark is in its node's labels: `new 42`, `new 42 to new 44` (an empty label is `line N`); nothing for the node itself. */
export const markWhere = (node: UiNode, line?: number, endLine?: number): string | undefined => kit.uiMarkWhere(JSON.stringify(node.mark === undefined ? {} : { mark: node.mark }), line, endLine);

/** A draft's place in words: its file's path (else its node's item), then its lines, else "Whole file". */
export const markPlace = (node: UiNode | undefined, key: string, file: UiNode | undefined, line?: number, endLine?: number): string =>
  kit.uiMarkPlace(JSON.stringify(node?.mark === undefined ? {} : { mark: node.mark }), key, JSON.stringify(file ? { path: file.path } : null), line, endLine);

/** A page mark as the owner drafts it on this device. */
export interface PageMarkDraft {
  id: string;
  node: string;
  line?: number;
  endLine?: number;
  note: string;
}

/** The place being marked: a node, a line or range of it, and the draft it is. */
export interface MarkPlace {
  node: string;
  line?: number;
  endLine?: number;
  id?: string;
}

/**
 * What a gesture on a line does, shared with iOS: `tap` (a second tap in the node
 * makes a range, the same line again picks nothing), `press` (the line alone, or
 * the draft starting there), `extend` (shift: the range from the line picked), or
 * `drag` from `from`, at most 50 lines.
 */
export function pickMark(editing: MarkPlace | undefined, drafts: readonly PageMarkDraft[], node: string, line: number, gesture: "tap" | "press" | "extend" | "drag", from?: number): { place: MarkPlace } | { edit: string } | "clear" {
  const place = editing && { node: editing.node, line: editing.line, end_line: editing.endLine, id: editing.id };
  const held = drafts.map((d) => ({ id: d.id, node: d.node, line: d.line }));
  const got = JSON.parse(kit.uiMarkPick(JSON.stringify(place ?? null), JSON.stringify(held), node, line, gesture, from)) as { place: { node: string; line?: number; end_line?: number } } | { edit: string } | "clear";
  if (got === "clear" || "edit" in got) return got;
  return { place: { node: got.place.node, line: got.place.line, ...(got.place.end_line !== undefined ? { endLine: got.place.end_line } : {}) } };
}

/** A note as a mark keeps it: trimmed, at most 1,000 characters; nothing when blank. */
export const markNote = (text: string): string | undefined => kit.uiMarkNote(text);

/** Why these drafts can't go yet, else nothing: the server's limits. */
export const pageMarksProblem = (drafts: readonly PageMarkDraft[]): string | undefined => kit.uiMarksProblem(JSON.stringify(drafts.map((d) => ({ node: d.node, note: d.note }))));

/** The `page_marks` of a send, numbered 1 to N in the order drafted. */
export function pageMarksOf(plugin: string, page: string, drafts: readonly PageMarkDraft[]): Wire.PageMark[] {
  return drafts.map((d, i) => ({
    number: i + 1,
    plugin,
    page,
    node: d.node,
    ...(d.line !== undefined ? { line: d.line } : {}),
    ...(d.line !== undefined && d.endLine !== undefined && d.endLine !== d.line ? { end_line: d.endLine } : {}),
    note: d.note.trim(),
  }));
}

/** Drafts as this device kept them; anything it cannot read is dropped. */
export function keptPageMarks(value: unknown): PageMarkDraft[] {
  return (Array.isArray(value) ? value : []).flatMap((v): PageMarkDraft[] => {
    const d = obj(v);
    if (typeof d.id !== "string" || typeof d.node !== "string") return [];
    const line = typeof d.line === "number" ? count(d.line) : undefined;
    const endLine = line !== undefined && typeof d.endLine === "number" ? count(d.endLine) : undefined;
    return [{ id: d.id, node: d.node, ...(line !== undefined ? { line } : {}), ...(endLine !== undefined ? { endLine } : {}), note: typeof d.note === "string" ? d.note : "" }];
  });
}

/** Where a page's mark drafts are kept on this device. */
export const marksKey = (plugin: string, page: string) => `ui-marks:${plugin}:${page}`;

/** The chat a page's marks go to: its root node's `chat`. */
export function chatOf(page: UiPage): string | undefined {
  const chat = page.nodes[page.root]?.chat;
  return typeof chat === "string" && chat ? chat : undefined;
}

/** The plugin page a `vendetta://page/PLUGIN/PAGE` link names. */
export const pageLink = (href: string): { plugin: string; page: string } | undefined => (JSON.parse(kit.uiPageLink(href)) as { plugin: string; page: string } | null) ?? undefined;
