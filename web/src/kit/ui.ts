// Plugin UI (docs/dev/plugin-ui.md): the slots' contributions, plugin pages as
// keyed nodes, their patches and filters (through the shared kit), and what
// the renderer needs to know about each kind, route, and icon.
import { type OverviewAgent } from "./overview";
import * as kit from "./rust";

/** The layer's version this client draws. */
export const UI_VERSION = 1;

export type UiRoute = Record<string, Record<string, unknown>>;

/** What a click does. */
export type UiOn = { page: string } | { navigate: UiRoute } | { action: string } | { filter: Record<string, string[]> };

export interface UiContribution {
  plugin: string;
  id: string;
  slot: string;
  label: string;
  icon?: { symbol?: string };
  badge?: number;
  home?: boolean;
  modes?: string[];
  order?: number;
  when?: { live?: boolean };
  on: UiOn;
}

/** One keyed node; layouts name their children's keys. */
export interface UiNode {
  kind: string;
  children?: string[];
  show?: "wide" | "narrow";
  facets?: Record<string, string[]>;
  /** Texts a page's search finds it by; a `header`'s `true` makes it the search field. */
  search?: string[] | boolean;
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
]);

/** The app pages a `navigate` names. */
export const UI_ROUTES: ReadonlySet<string> = new Set(["chat", "terminal", "new_agent", "schedules", "schedule", "tasks", "task", "project", "settings", "home"]);

/** The icons a contribution or button names, besides the providers' symbols; any other is drawn as `box`. */
export const UI_SYMBOLS = ["code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box", "grid", "plus", "team", "list", "bell"] as const;
export type UiSymbol = (typeof UI_SYMBOLS)[number];

export function uiSymbol(symbol: unknown): UiSymbol {
  return (UI_SYMBOLS as readonly unknown[]).includes(symbol) ? (symbol as UiSymbol) : "box";
}

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** A click's `on` this client can follow; nothing for an unknown kind or route. */
export function knownOn(value: unknown): UiOn | undefined {
  const on = obj(value);
  if (typeof on.page === "string") return { page: on.page };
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
      ...(c.home === true ? { home: true } : {}),
      ...(Array.isArray(c.modes) ? { modes: strings(c.modes) } : {}),
      ...(typeof c.order === "number" ? { order: c.order } : {}),
      ...(c.when && typeof c.when === "object" ? { when: { ...(typeof obj(c.when).live === "boolean" ? { live: obj(c.when).live as boolean } : {}) } } : {}),
    });
  }
  return list;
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

/** The page with a patch applied by the kit; nodes the patch leaves alone keep their identity, so what draws them need not draw again. */
export function applyPatch(page: UiPage, patch: UiPatch): UiPage {
  const next = JSON.parse(kit.uiApply(JSON.stringify(page), JSON.stringify(patch))) as UiPage;
  const nodes: Record<string, UiNode> = {};
  for (const [key, node] of Object.entries(next.nodes)) nodes[key] = key in (patch.set ?? {}) ? node : (page.nodes[key] ?? node);
  return { ...next, nodes };
}

/** What a filter hides on a page, and each counting layout's visible children, from the kit. */
export interface Visible {
  hidden: ReadonlySet<string>;
  counts: Readonly<Record<string, number>>;
}

export function visible(page: UiPage, filter: UiFilter): Visible {
  // A header's `search: true` names its field, not texts to find it by: the kit would hide it while searching.
  const json = JSON.stringify(page, (key, value) => (key === "search" && value === true ? undefined : value));
  const read = JSON.parse(kit.uiVisible(json, JSON.stringify(filter))) as { hidden?: string[]; counts?: Record<string, number> };
  return { hidden: new Set(read.hidden ?? []), counts: read.counts ?? {} };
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

/** The keys a layout draws, in order, that exist. */
export const childrenOf = (page: UiPage, node: UiNode | undefined, field: "children" | "footer" | "trailing" = "children"): string[] => strings(node?.[field]).filter((k) => !!page.nodes[k]);

/** Whether a node shows at this width. */
export const showsAt = (node: UiNode, narrow: boolean) => node.show === undefined || node.show === (narrow ? "narrow" : "wide");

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
