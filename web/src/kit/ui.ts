// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, plugin pages as
// keyed nodes, their patches and filters (through the shared kit), and what
// the renderer needs to know about each kind, route, and icon.
import { type OverviewAgent } from "./overview";
import * as kit from "./rust";
import type * as Wire from "./wire";

export type UiRoute = Record<string, Record<string, unknown>>;

/** What a click does. */
export type UiOn = { page: string } | { navigate: UiRoute } | { action: string } | { filter: Record<string, string[]> } | { url: string } | { copy: string };

export interface UiContribution {
  plugin: string;
  id: string;
  slot: string;
  label: string;
  icon?: { symbol?: string };
  badge?: number;
  /** `nav`: a short figure drawn where the count goes, in its tone; the badge is then left out. */
  status?: UiStatus;
  /** `nav`: the letter its plugin asks for. */
  key?: string;
  /** `nav`: a page's letter, the worker's, the same in every client. */
  letter?: string;
  home?: boolean;
  modes?: string[];
  order?: number;
  when?: { live?: boolean };
  /** `people`: its page drawn in each person's card rather than a row opening it. */
  inline?: boolean;
  on: UiOn;
}

/** A `nav` entry's `status`: at most 12 characters, in a tone. */
export interface UiStatus {
  text: string;
  tone?: string;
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

/** Every kind this client draws; any other is skipped with its subtree. */
export const UI_KINDS: ReadonlySet<string> = new Set([
  "page_preview",
  "stack",
  "lanes",
  "lane",
  "list",
  "grid",
  "sections",
  "section",
  "tabs",
  "tab",
  "header",
  "text",
  "badge",
  "button",
  "row",
  "notice",
  "filter_bar",
  "empty",
  "agent",
  "usage",
  "segmented",
  "picker",
  "file_tree",
  "diff_file",
  "diff_hunk",
  "thread",
  "provider",
  "toggle_row",
  "meter",
  "sparkline",
  "table",
]);

/** The app pages a `navigate` names. */
export const UI_ROUTES: ReadonlySet<string> = new Set(["chat", "terminal", "new_agent", "forward", "schedules", "schedule", "tasks", "task", "project", "settings", "home", "page_view", "plugin_page"]);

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

/** A `page_preview` node's page and box, through the shared kit; nothing for any other node. */
export function previewOf(node: unknown): PreviewNode | undefined {
  if (!node || typeof node !== "object") return undefined;
  const parsed = JSON.parse(kit.uiPagePreview(JSON.stringify(node))) as PreviewNode | null;
  return parsed ?? undefined;
}

/** The icons a contribution or button names, besides the providers' symbols; any other is drawn as `box`. */
export const UI_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box", "grid", "plus", "team", "list", "bell", "check", "image", "table", "form", "chart", "cards", "calendar", "columns", "utensils", "calculator", "pin", "undo"] as const;
export type UiSymbol = (typeof UI_SYMBOLS)[number];

export function uiSymbol(symbol: unknown): UiSymbol {
  return (UI_SYMBOLS as readonly unknown[]).includes(symbol) ? (symbol as UiSymbol) : "box";
}

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** The longest web link an `on` may open. */
export const URL_MAX = 2000;

/** Whether a web link may be opened from a page: https, at most URL_MAX characters. */
export function webUrl(value: unknown): value is string {
  if (typeof value !== "string" || value.length > URL_MAX) return false;
  try {
    return new URL(value).protocol === "https:";
  } catch {
    return false;
  }
}

/** The most a `copy` may put on the clipboard, in bytes. */
export const COPY_MAX = 4096;

/** Whether `copy` text may go on the clipboard: 1 byte to COPY_MAX. */
export function copyText(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && new TextEncoder().encode(value).length <= COPY_MAX;
}

/** A click's `on` this client can follow; nothing for an unknown kind or route. */
export function knownOn(value: unknown): UiOn | undefined {
  const on = obj(value);
  if (typeof on.page === "string") return { page: on.page };
  if ("url" in on) return webUrl(on.url) ? { url: on.url } : undefined;
  if ("copy" in on) return copyText(on.copy) ? { copy: on.copy } : undefined;
  if (typeof on.action === "string") return { action: on.action };
  if (on.filter && typeof on.filter === "object") {
    const facets: Record<string, string[]> = {};
    for (const [facet, values] of Object.entries(obj(on.filter))) facets[facet] = strings(values);
    return { filter: facets };
  }
  const navigate = obj(on.navigate);
  const names = Object.keys(navigate);
  if (names.length === 1 && UI_ROUTES.has(names[0])) return { navigate: { [names[0]]: obj(navigate[names[0]]) } };
  return undefined;
}

/** The contributions of a `ui` frame this client can draw. */
export function parseContributions(value: unknown): UiContribution[] {
  const list: UiContribution[] = [];
  for (const item of Array.isArray(value) ? value : []) {
    const c = obj(item);
    const on = knownOn(c.on);
    if (typeof c.plugin !== "string" || typeof c.id !== "string" || typeof c.slot !== "string" || typeof c.label !== "string" || !on) continue;
    list.push({
      plugin: c.plugin,
      id: c.id,
      slot: c.slot,
      label: c.label,
      on,
      ...(c.icon && typeof c.icon === "object" ? { icon: { symbol: typeof obj(c.icon).symbol === "string" ? (obj(c.icon).symbol as string) : undefined } } : {}),
      ...(typeof c.badge === "number" && c.badge > 0 ? { badge: c.badge } : {}),
      ...statusOf(c.status),
      ...(typeof c.key === "string" && /^[a-z]$/.test(c.key) ? { key: c.key } : {}),
      ...(typeof c.letter === "string" && /^[a-z]$/.test(c.letter) ? { letter: c.letter } : {}),
      ...(c.home === true ? { home: true } : {}),
      ...(c.inline === true ? { inline: true } : {}),
      ...(Array.isArray(c.modes) ? { modes: strings(c.modes) } : {}),
      ...(typeof c.order === "number" ? { order: c.order } : {}),
      ...(c.when && typeof c.when === "object" ? { when: { ...(typeof obj(c.when).live === "boolean" ? { live: obj(c.when).live as boolean } : {}) } } : {}),
    });
  }
  return list;
}

/** A contribution's `status`, when it reads: text of 1 to 12 characters, a tone if it names one. */
function statusOf(value: unknown): { status?: UiStatus } {
  const s = obj(value);
  if (typeof s.text !== "string" || !s.text || [...s.text].length > 12) return {};
  return { status: { text: s.text, ...(typeof s.tone === "string" && s.tone ? { tone: s.tone } : {}) } };
}

/** A slot's contributions shown in this mode, by `order`, then id. */
export function slotted(list: readonly UiContribution[], slot: string, simple: boolean): UiContribution[] {
  const mode = simple ? "simple" : "advanced";
  return list
    .filter((c) => c.slot === slot && (!c.modes || c.modes.includes(mode)))
    .sort((a, b) => (a.order ?? 0) - (b.order ?? 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0) || (a.plugin < b.plugin ? -1 : 1));
}

/** The `nav` contribution whose page is the desktop's home in this mode: the first with `home`. */
export function homeOf(list: readonly UiContribution[], simple: boolean): (UiContribution & { on: { page: string } }) | undefined {
  return slotted(list, "nav", simple).find((c): c is UiContribution & { on: { page: string } } => !!c.home && "page" in c.on);
}

/** A chat-menu contribution's `when` against a chat: `live` narrows to chats whose agent is there or gone. */
export function showsFor(c: UiContribution, live: boolean): boolean {
  return c.when?.live === undefined || c.when.live === live;
}

/** A page as `ui_page` sends it; nothing when it does not read. */
export function parsePage(frame: Record<string, unknown>): UiPage | undefined {
  if (typeof frame.root !== "string" || !frame.nodes || typeof frame.nodes !== "object") return undefined;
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

/**
 * What the kit's filter reads of a page: each node's facets and search texts, and
 * the children of those that count them. Everything else (a hunk's lines, a
 * tree's entries) stays here, so a big page is not copied through it.
 */
export function filtered(page: UiPage): UiPage {
  const nodes: Record<string, UiNode> = {};
  for (const [key, node] of Object.entries(page.nodes)) {
    const kept: UiNode = { kind: node.kind };
    if (node.facets !== undefined) kept.facets = node.facets;
    if (node.search !== undefined) kept.search = node.search;
    if (node.only !== undefined) kept.only = node.only;
    // A tree's counts read its members' states.
    if (node.team !== undefined) kept.team = node.team;
    if (node.kind === "agent" && node.agent && typeof node.agent === "object") kept.agent = { state: (node.agent as { state?: unknown }).state };
    if (node.count !== undefined) {
      kept.count = node.count;
      kept.children = node.children;
    }
    nodes[key] = kept;
  }
  return { ...page, nodes };
}

export function visible(page: UiPage, filter: UiFilter): Visible {
  const read = JSON.parse(kit.uiVisible(JSON.stringify(filtered(page)), JSON.stringify(filter))) as { hidden?: string[]; counts?: Record<string, number>; trees?: Record<string, TeamTree> };
  return { hidden: new Set(read.hidden ?? []), counts: read.counts ?? {}, trees: read.trees ?? {} };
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

/** A node's kind and its click are drawable here. */
export function drawable(node: UiNode | undefined): node is UiNode {
  return !!node && UI_KINDS.has(node.kind) && (node.on === undefined || !!knownOn(node.on));
}

/**
 * Whether the page needs a newer app: a node reached from the root that this
 * client skips (an unknown kind or route) and is marked `required`.
 */
export function needsUpdate(page: UiPage): boolean {
  const seen = new Set<string>();
  const walk = (key: string): boolean => {
    if (seen.has(key)) return false;
    seen.add(key);
    const node = page.nodes[key];
    if (!node) return false;
    if (!drawable(node)) return (node as UiNode).required === true;
    const keys = [...strings(node.children), ...strings(node.footer), ...strings(node.trailing)];
    return keys.some(walk);
  };
  return walk(page.root);
}

/** A choice of an `ask`, with its index in the plugin's `choices` (what `ui_action`'s `choice` names). */
export interface UiChoice {
  index: number;
  label: string;
  style?: string;
  on?: UiOn;
}

/** A question asked before a click acts: its text, a note, Cancel, and each choice. */
export interface UiAsk {
  title?: string;
  text: string;
  note?: string;
  cancel: string;
  choices: UiChoice[];
  /** Fields above the choices; a choice sends what was typed, or a switch's "true" or "false", as `context.fields`. */
  fields?: UiField[];
  /** A field of a kind this client does not know: the ask shows its words and Cancel alone. */
  unknown?: true;
}

export interface UiField {
  id: string;
  label: string;
  placeholder?: string;
  /** `toggle`: a switch, off unless `value`, sent as "true" or "false"; `multiline`: text with its newlines; else one line of text. */
  kind?: "toggle" | "multiline";
  value?: boolean;
  /** The text a field starts with. */
  text?: string;
}

/** The most an `ask` has, and the longest text a field sends, or a `multiline` one. */
export const ASK_FIELDS = 4;
export const FIELD_MAX = 2000;
export const MULTILINE_MAX = 16384;

/** An `ask` this client can show; nothing without text or a choice. A choice whose `on` this client cannot follow is left out. */
export function askOf(value: unknown): UiAsk | undefined {
  const ask = obj(value);
  if (typeof ask.text !== "string" || !ask.text) return undefined;
  const choices = (Array.isArray(ask.choices) ? ask.choices : []).flatMap((c, index): UiChoice[] => {
    const choice = obj(c);
    if (typeof choice.label !== "string" || !choice.label) return [];
    const on = choice.on === undefined || choice.on === null ? undefined : knownOn(choice.on);
    if (choice.on !== undefined && choice.on !== null && !on) return [];
    return [{ index, label: choice.label, ...(typeof choice.style === "string" ? { style: choice.style } : {}), ...(on ? { on } : {}) }];
  });
  if (!choices.length) return undefined;
  const given = (Array.isArray(ask.fields) ? ask.fields : []).map(obj);
  // A kind this client cannot draw would send the wrong text: no choice runs.
  const unknown = given.some((field) => field.kind !== undefined && field.kind !== null && field.kind !== "toggle" && field.kind !== "multiline");
  const fields = given.flatMap((field): UiField[] => {
    if (typeof field.id !== "string" || !/^[a-z][a-z0-9_-]{0,63}$/.test(field.id) || typeof field.label !== "string" || !field.label) return [];
    if (field.kind === "toggle") return [{ id: field.id, label: field.label, kind: "toggle", value: field.value === true }];
    const multiline = field.kind === "multiline";
    const text = typeof field.value === "string" ? field.value.slice(0, multiline ? MULTILINE_MAX : FIELD_MAX) : "";
    return [{ id: field.id, label: field.label, ...(multiline ? { kind: "multiline" as const } : {}), ...(typeof field.placeholder === "string" && field.placeholder ? { placeholder: field.placeholder } : {}), ...(text ? { text } : {}) }];
  }).slice(0, ASK_FIELDS);
  return {
    ...(fields.length && !unknown ? { fields } : {}),
    ...(unknown ? { unknown: true as const } : {}),
    ...(typeof ask.title === "string" && ask.title ? { title: ask.title } : {}),
    text: ask.text,
    ...(typeof ask.note === "string" && ask.note ? { note: ask.note } : {}),
    cancel: typeof ask.cancel === "string" && ask.cancel ? ask.cancel : "Cancel",
    choices: unknown ? [] : choices,
  };
}

/** A page's `provider` node: its root when it is one, else the first it holds. */
export function providerKey(page: UiPage): string | undefined {
  if (page.nodes[page.root]?.kind === "provider") return page.root;
  return Object.keys(page.nodes).find((k) => page.nodes[k]?.kind === "provider");
}

/** The keys a layout draws, in order, that exist. */
export const childrenOf = (page: UiPage, node: UiNode | undefined, field: "children" | "footer" | "trailing" = "children"): string[] => strings(node?.[field]).filter((k) => !!page.nodes[k]);

/** Whether a node shows at this width. */
export const showsAt = (node: UiNode, narrow: boolean) => node.show === undefined || node.show === (narrow ? "narrow" : "wide");

/** One of a `segmented` node's options: this page's (`selected`, nothing to follow), or another view to open. */
export interface SegmentOption {
  /** Its index in the node's options, the `item` an action names. */
  item: number;
  label: string;
  /** The label where room is short, such as a phone. */
  short?: string;
  count?: number;
  selected: boolean;
  on?: UiOn;
}

/** A `segmented` node's options this client can draw: the selected one, and those whose `on` it can follow. */
export function segmentOptions(node: UiNode): SegmentOption[] {
  return (Array.isArray(node.options) ? node.options : []).flatMap((o, item): SegmentOption[] => {
    const option = obj(o);
    if (typeof option.label !== "string") return [];
    const selected = option.selected === true;
    const on = selected ? undefined : knownOn(option.on);
    if (!selected && !on) return [];
    return [
      {
        item,
        label: option.label,
        ...(typeof option.short === "string" && option.short && option.short !== option.label ? { short: option.short } : {}),
        selected,
        ...(typeof option.count === "number" && Number.isFinite(option.count) && option.count >= 0 ? { count: Math.floor(option.count) } : {}),
        ...(on ? { on } : {}),
      },
    ];
  });
}

/** One of a `picker` node's options: the one shown (`selected`), or another of the same view to open in its place. */
export interface PickerOption {
  /** Its index in the node's options, the `item` an action names. */
  item: number;
  label: string;
  /** Its quiet line: the row spans its row would show. */
  spans: Record<string, unknown>[];
  selected: boolean;
  on?: UiOn;
}

/** A `picker` node's options this client can draw, as `segmentOptions` reads a segmented control's. */
export function pickerOptions(node: UiNode): PickerOption[] {
  return (Array.isArray(node.options) ? node.options : []).flatMap((o, item): PickerOption[] => {
    const option = obj(o);
    if (typeof option.label !== "string" || !option.label) return [];
    const selected = option.selected === true;
    const on = selected ? undefined : knownOn(option.on);
    if (!selected && !on) return [];
    const spans = Array.isArray(option.spans) ? option.spans.filter((x): x is Record<string, unknown> => !!x && typeof x === "object" && !Array.isArray(x)) : [];
    return [{ item, label: option.label, spans, selected, ...(on ? { on } : {}) }];
  });
}

/** A node's `actions` (a diff element's, a `row`'s) this client can follow, each with its index, the `item` a call names. */
export interface NodeAction {
  label: string;
  on: UiOn;
  item: number;
  ask?: UiAsk;
  icon?: { symbol?: string };
  /** Its accessible name, when its label alone does not say it. */
  aria?: string;
}

export function nodeActions(node: UiNode | undefined): NodeAction[] {
  return (Array.isArray(node?.actions) ? node.actions : []).flatMap((a, item): NodeAction[] => {
    const action = obj(a);
    const on = knownOn(action.on);
    if (typeof action.label !== "string" || !action.label || !on) return [];
    const icon = obj(action.icon);
    const ask = askOf(action.ask);
    return [{ label: action.label, on, item, ...(ask ? { ask } : {}), ...(typeof icon.symbol === "string" ? { icon: { symbol: icon.symbol } } : {}), ...(typeof action.aria === "string" && action.aria ? { aria: action.aria } : {}) }];
  });
}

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

/** A team badge's words: a manager's team size, or a member's first manager. */
export function teamBadge(manager: boolean, members: number, firstManager?: string): string | undefined {
  if (manager) return `Manages ${members}`;
  return firstManager ? `↳ ${firstManager}` : undefined;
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
}

const OPS: ReadonlySet<string> = new Set([" ", "+", "-"]);
const count = (v: unknown) => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? Math.floor(v) : 0);

/** Where a hunk's numbers start: its own, else on from where the one before it ended. */
export interface HunkStart {
  old: number;
  new: number;
}

/** A hunk's lines, numbered from its starts (or `from`, for a part that continues one), and where the next part would start. */
export function hunkLines(node: UiNode, from?: HunkStart): { lines: DiffLine[]; next: HunkStart } {
  let old = typeof node.old_start === "number" ? count(node.old_start) : (from?.old ?? 1);
  let now = typeof node.new_start === "number" ? count(node.new_start) : (from?.new ?? 1);
  const lines: DiffLine[] = [];
  (Array.isArray(node.lines) ? node.lines : []).forEach((entry, index) => {
    if (!Array.isArray(entry) || !OPS.has(entry[0]) || typeof entry[1] !== "string") return;
    const op = entry[0] as DiffOp;
    const line: DiffLine = { index, op, text: entry[1] };
    if (op !== "+") line.old = old++;
    if (op !== "-") line.new = now++;
    lines.push(line);
  });
  return { lines, next: { old, new: now } };
}

/** One row of a side-by-side hunk: the old line on the left, the new on the right. */
export interface SplitRow {
  left?: DiffLine;
  right?: DiffLine;
}

/** A hunk side by side: context on both sides, each run of removals paired with the additions after it. */
export function splitRows(lines: readonly DiffLine[]): SplitRow[] {
  const rows: SplitRow[] = [];
  for (let i = 0; i < lines.length; ) {
    if (lines[i].op === " ") {
      rows.push({ left: lines[i], right: lines[i] });
      i++;
      continue;
    }
    const removed: DiffLine[] = [];
    const added: DiffLine[] = [];
    while (i < lines.length && lines[i].op === "-") removed.push(lines[i++]);
    while (i < lines.length && lines[i].op === "+") added.push(lines[i++]);
    for (let k = 0; k < Math.max(removed.length, added.length); k++) rows.push({ ...(removed[k] ? { left: removed[k] } : {}), ...(added[k] ? { right: added[k] } : {}) });
  }
  return rows;
}

/** A file a `file_tree` lists. */
export interface TreeFile {
  path: string;
  status: string;
  add: number;
  del: number;
  node?: string;
}

/** A `file_tree` drawn as rows: folders folded to their common path, then their files, each at its depth. */
export type TreeRow = { kind: "folder"; key: string; name: string; depth: number } | { kind: "file"; key: string; name: string; depth: number; file: TreeFile };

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

export function treeFiles(value: unknown): TreeFile[] {
  return (Array.isArray(value) ? value : []).flatMap((e): TreeFile[] => {
    const f = obj(e);
    if (typeof f.path !== "string" || !f.path) return [];
    return [{ path: f.path, status: typeof f.status === "string" ? f.status : "modified", add: count(f.add), del: count(f.del), ...(typeof f.node === "string" ? { node: f.node } : {}) }];
  });
}

interface Folder {
  folders: Map<string, Folder>;
  files: { name: string; file: TreeFile }[];
}

export function treeRows(files: readonly TreeFile[]): TreeRow[] {
  const root: Folder = { folders: new Map(), files: [] };
  for (const file of files) {
    const parts = file.path.split("/").filter(Boolean);
    let at = root;
    for (const part of parts.slice(0, -1)) {
      let next = at.folders.get(part);
      if (!next) at.folders.set(part, (next = { folders: new Map(), files: [] }));
      at = next;
    }
    at.files.push({ name: parts.at(-1) ?? file.path, file });
  }
  const rows: TreeRow[] = [];
  const walk = (folder: Folder, depth: number, prefix: string) => {
    for (const [name, child] of [...folder.folders].sort(([a], [b]) => (a < b ? -1 : 1))) {
      // A folder holding only one folder folds into it: `src/kit` rather than `src`, then `kit`.
      let label = name;
      let inner = child;
      while (!inner.files.length && inner.folders.size === 1) {
        const [[more, next]] = [...inner.folders];
        label += `/${more}`;
        inner = next;
      }
      const key = `${prefix}${label}/`;
      rows.push({ kind: "folder", key, name: label, depth });
      walk(inner, depth + 1, key);
    }
    for (const { name, file } of folder.files) rows.push({ kind: "file", key: file.path, name, depth, file });
  };
  walk(root, 0, "");
  return rows;
}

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

/** A range's lines past its first, at most. */
export const MARK_SPAN = 50;
export const PAGE_MARKS_MAX = 20;
export const PAGE_NOTE_MAX = 1000;

/** Where a mark is, in its node's labels: `new 42`, `new 42 to new 44`; nothing for the node itself. */
export function markWhere(mark: UiMark, line?: number, endLine?: number): string | undefined {
  if (line === undefined) return undefined;
  const first = mark.labels[line] ?? `line ${line + 1}`;
  if (endLine === undefined || endLine === line) return first;
  return `${first} to ${mark.labels[endLine] ?? `line ${endLine + 1}`}`;
}

/** A page mark as the owner drafts it on this device. */
export interface PageMarkDraft {
  id: string;
  node: string;
  line?: number;
  endLine?: number;
  note: string;
}

/** A range the owner picked, first line first, within MARK_SPAN of where it began. */
export function markRange(from: number, to: number): { line: number; endLine?: number } {
  const end = to > from ? Math.min(to, from + MARK_SPAN) : Math.max(to, from - MARK_SPAN);
  const [line, last] = from <= end ? [from, end] : [end, from];
  return last === line ? { line } : { line, endLine: last };
}

/** Why these drafts can't go yet, else nothing: the server's limits. */
export function pageMarksProblem(drafts: readonly PageMarkDraft[]): string | undefined {
  if (!drafts.length) return "Mark a line first";
  if (drafts.length > PAGE_MARKS_MAX) return `At most ${PAGE_MARKS_MAX} marks in one send`;
  const empty = drafts.findIndex((d) => !d.note.trim());
  if (empty >= 0) return `Write a note for mark ${empty + 1}`;
  if (drafts.some((d) => [...d.note.trim()].length > PAGE_NOTE_MAX)) return `A note is at most ${PAGE_NOTE_MAX} characters`;
  return undefined;
}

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
export function pageLink(href: string): { plugin: string; page: string } | undefined {
  const match = /^vendetta:\/\/page\/([^/?#\s]+)\/([^/?#\s]+)$/i.exec(href.trim());
  if (!match) return undefined;
  try {
    return { plugin: decodeURIComponent(match[1]), page: decodeURIComponent(match[2]) };
  } catch {
    return undefined;
  }
}

/** Where a settings row's value comes from, as its row says it: "From coordinator", "Set here"; nothing for the default or a value this app does not know. */
export function settingSourceLabel(source: unknown): string | undefined {
  return source === "coordinator" ? "From coordinator" : source === "here" ? "Set here" : undefined;
}
