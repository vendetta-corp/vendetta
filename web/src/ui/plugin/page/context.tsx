// Page context, shared constants/helpers, followOn navigation, and app dialogs for PluginPage.
import { createContext, useContext, useMemo } from "react";
import type { UiOn, UiPage, PageLayout } from "../../../kit/ui";
import { childrenOf, readOf } from "../../../kit/ui";
import { type UiTarget, pageKey, targetOf } from "../../../model/slices/ui";
import { parseRoute, store, useApp } from "../../../model/store";
import type { Confirmation } from "../../common";
import { NewChat } from "../../NewChat";
import { type Facet } from "../filters";
import { ForwardDialog, copyToClipboard } from "../Forward";

/** A card answered here comes back if the page still asks for its answers this long after. */
export const RESTORE_MS = 8000;

/** What was answered on a card here, and when. */
export interface Answered {
  at: number;
  message: string;
}

export const text = (v: unknown) => (typeof v === "string" ? v : "");
/** A `page_preview` node's page and box, as the kit read it. */
export const readPreview = (node: ReturnType<typeof shown> | undefined) => readOf(node).preview;
const TONE: Record<string, string> = { ask: "tone-ask-text", alarm: "tone-alarm-text", ok: "tone-live-text", accent: "ui-tone-accent", muted: "muted" };
export const toneClass = (tone: unknown) => (typeof tone === "string" ? TONE[tone] : undefined);
/** How wide a page's content must be to show changes side by side. */
export const SPLIT_WIDTH = 860;

/** What a page opened from a link is called until it arrives: the link's words. */
const opening = new Map<string, string>();
export const openingName = (plugin: string, pageId: string) => opening.get(`${plugin}/${pageId}`);
export const openingAs = (plugin: string, on: UiOn | undefined, label: string) => {
  if (on && "page" in on && label) opening.set(`${plugin}/${on.page}`, label);
};

/** The screen the shown page was opened from, for its way back, as iOS has its navigation stack: its address and, of a plugin's page, its title. */
export function useCameFrom(): { href: string; title?: string } | undefined {
  const href = useApp((s) => s.cameFrom[0]);
  const route = useMemo(() => (href ? parseRoute(href) : undefined), [href]);
  const title = useApp((s) => (route?.kind === "plugin" ? s.uiPages.get(pageKey(route.plugin, route.page))?.data?.title : undefined));
  return href ? { href, title } : undefined;
}

/** The page a page's own way back (`back`) opens, by id. */
export function pageAbove(page: UiPage | undefined): string | undefined {
  const node = Object.values(page?.nodes ?? {}).find((n) => n.back === true);
  const on = node && readOf(node).on;
  return on && "page" in on ? on.page : undefined;
}

/** Opens a web link outside the app. */
export const openUrl = (url: string) => void window.open(url, "_blank", "noopener,noreferrer");

/** A lane and the places of the cards it shows now, in order, its open trees' included. */
export interface LaneCards {
  key: string;
  id: string;
  cards: string[];
}

export interface PageContext {
  plugin: string;
  pageId: string;
  page: UiPage;
  narrow: boolean;
  /** Drawn in a chat's side panel rather than as a screen. */
  embedded?: boolean;
  /** The page through the filter at this width, from the kit. */
  vis: PageLayout;
  filter: import("../../../kit/ui").UiFilter;
  setFilter: (f: import("../../../kit/ui").UiFilter) => void;
  /** The `filter_bar`'s facets, for the header's sheet. */
  facets: Facet[];
  lanes: LaneCards[];
  answered: ReadonlyMap<string, Answered>;
  focused?: string;
  onFocus: (key: string) => void;
  /** The cards whose team trees are open, by node key. */
  trees: ReadonlySet<string>;
  onTree: (key: string) => void;
  onConfirm: (c: Confirmation) => void;
  onAnswered: (key: string, message: string) => void;
  /** Follows a node's `on`; `inPlace` opens a page in this one's place, as a picker's choice does. */
  follow: (on: UiOn, node: string, item?: number, choice?: number, inPlace?: boolean, fields?: Record<string, string>) => void;
  openFilters: () => void;
  search: React.RefObject<HTMLInputElement | null>;
}

export const Page = createContext<PageContext | null>(null);
export const usePage = () => useContext(Page)!;
/** Where a node is drawn, which some kinds draw differently in. */
export const Place = createContext<{ lane?: string; rows?: "strip" | "list" | "notices"; tile?: boolean }>({});

/** Whether a node draws: a known kind and route, at this width, through the filter, as the kit laid the page out. */
export function shown(c: PageContext, key: string): import("../../../kit/ui").UiNode | undefined {
  const node = c.page.nodes[key];
  return node && !c.vis.unshown.has(key) ? node : undefined;
}

/** A node's children that draw, without cards answered here. */
export function shownChildren(c: PageContext, node: import("../../../kit/ui").UiNode, field: "children" | "footer" | "trailing" = "children"): string[] {
  const answers = (k: string) => c.page.nodes[k]?.answers === true && c.answered.has(k);
  return childrenOf(c.page, node, field).filter((k) => !c.vis.unshown.has(k) && !answers(k));
}

/** An app dialog a page's node opens: New agent (its project and first message), or Send to agent. */
export type AppDialog = Extract<UiTarget, { kind: "new_agent" | "forward" }>;

/**
 * Follows a click's `on` from a page's node: a web link, the page's filter, the plugin's action (its `item` and `choice`),
 * or an app page, in this one's place with `inPlace`.
 */
export function followOn(
  plugin: string,
  pageId: string,
  on: UiOn,
  node: string,
  item: number | undefined,
  choice: number | undefined,
  here: { filter: (facets: Record<string, string[]>) => void; dialog: (dialog: AppDialog) => void },
  inPlace = false,
  fields?: Record<string, string>,
) {
  if ("url" in on) return openUrl(on.url);
  if ("copy" in on) return void copyToClipboard(on.copy);
  if ("filter" in on) return here.filter(on.filter);
  if ("action" in on) return void store.uiAction(plugin, node, { page: pageId, item, choice, ...(fields ? { context: { fields } } : {}) });
  const target = targetOf(plugin, on);
  if (target?.kind === "route") store.show(target.route, inPlace, "page" in on);
  else if (target?.kind === "terminal") store.inspect(target.topic);
  else if (target?.kind === "new_agent" || target?.kind === "forward") here.dialog(target);
}

/** The dialog a page opened, if any. */
export function AppDialogs({ dialog, onClose }: { dialog: AppDialog | undefined; onClose: () => void }) {
  if (dialog?.kind === "new_agent") return <NewChat project={dialog.project} draft={dialog.draft} onClose={onClose} />;
  if (dialog?.kind === "forward") return <ForwardDialog draft={dialog.draft} onClose={onClose} />;
  return null;
}
