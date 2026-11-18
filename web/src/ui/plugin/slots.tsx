// The slots plugins put buttons into: `nav` (the sidebar and the phone's dock,
// where Overview sat) and `chat_menu` (a chat's actions menu).
import { type UiContribution, homeOf, showsFor, slotted } from "../../kit/ui";
import { targetOf } from "../../model/slices/ui";
import { type Route, store, useApp } from "../../model/store";
import { type MenuItem } from "../common";
import { copyToClipboard } from "./Forward";
import { UiIcon } from "./icons";

/** A slot's contributions in this mode, while the server offers the layer. */
export function useSlot(slot: string): UiContribution[] {
  const list = useApp((s) => s.uiContributions());
  const simple = useApp((s) => s.simple);
  return slotted(list, slot, simple);
}

/** The `nav` contribution whose page is the desktop's home now, if any. */
export function useHome(): (UiContribution & { on: { page: string } }) | undefined {
  const list = useApp((s) => s.uiContributions());
  const simple = useApp((s) => s.simple);
  return homeOf(list, simple);
}

/** Runs a contribution: its page, an app page, or its plugin's action with `context`. */
export function runContribution(c: UiContribution, context?: Record<string, unknown>) {
  if ("action" in c.on) return void store.uiAction(c.plugin, c.id, context ? { context } : {});
  if ("url" in c.on) return void window.open(c.on.url, "_blank", "noopener,noreferrer");
  if ("copy" in c.on) return void copyToClipboard(c.on.copy);
  const target = targetOf(c.plugin, c.on);
  if (target?.kind === "route") store.show(target.route);
  else if (target?.kind === "terminal") store.inspect(target.topic);
  else if (target?.kind === "new_agent") store.show({ kind: "home" });
}

/** Whether a `nav` contribution's page is the one showing: opened, or as the desktop's home. */
export function navCurrent(c: UiContribution, route: Route, home: UiContribution | undefined, narrow: boolean): boolean {
  if (!("page" in c.on)) return false;
  if (route.kind === "plugin") return route.plugin === c.plugin && route.page === c.on.page;
  return route.kind === "home" && !narrow && home === c;
}

export const navIcon = (c: UiContribution, size: number) => <UiIcon icon={c.icon} size={size} />;

/** The `chat_menu` contributions for one chat, as menu items; each calls its plugin with the chat. */
export function useChatMenuItems(topic: string | undefined, live: boolean): MenuItem[] {
  const items = useSlot("chat_menu");
  if (!topic) return [];
  return items.filter((c) => showsFor(c, live)).map((c) => ({ label: c.label, icon: <UiIcon icon={c.icon} size={15} />, onSelect: () => runContribution(c, { topic }) }));
}

/** A menu with the plugins' items as a group of their own before its last group (stopping and deleting). */
export function withPluginItems(items: MenuItem[], plugin: MenuItem[]): MenuItem[] {
  if (!plugin.length) return items;
  const last = items.map((i) => !!i.separator).lastIndexOf(true);
  if (last < 0) return [...items, { label: "", separator: true }, ...plugin];
  return [...items.slice(0, last), { label: "", separator: true }, ...plugin, ...items.slice(last)];
}
