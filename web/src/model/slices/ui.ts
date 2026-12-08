// Plugin UI: the slots' contributions, the plugin pages open on this device
// and their patches, and a contribution's or node's action
// (docs/dev/plugin-ui.md, "Messaging and the app").

import { type UiContribution, type UiOn, type UiPage, type UiPatch, applyPatch, follows, pageViewOf, parseContributions, parsePage } from "../../kit/ui";
import type { AppStore, RequestOutcome, Route } from "../store";

/** What names a plugin action beyond its node: the page it is on, one of its `actions`, one of its `ask`'s choices, and the caller's context. */
export interface UiCall {
  page?: string;
  item?: number;
  choice?: number;
  context?: Record<string, unknown>;
}

/** Names a running plugin action, so what started it waits. */
export const uiBusyKey = (plugin: string, node: string, call: Pick<UiCall, "page" | "item"> = {}) => `${plugin}/${call.page ?? ""}/${node}/${call.item ?? ""}`;

/** A plugin page as this device holds it: asked for, drawn, or gone. */
export interface UiHeld {
  plugin: string;
  page: string;
  status: "loading" | "open" | "gone";
  data?: UiPage;
}

export const pageKey = (plugin: string, page: string) => `${plugin}/${page}`;

/** Where a click's `on` leads in this app, or nothing for what the page itself does (a filter, an action). */
export type UiTarget =
  | { kind: "route"; route: Route }
  | { kind: "terminal"; topic: string }
  | { kind: "new_agent"; project?: string; draft?: string }
  /** The owner picks a live chat, which opens with `draft` in its composer. */
  | { kind: "forward"; draft: string };

/** An app page a `navigate` names, as this app opens it. */
export function targetOf(plugin: string, on: UiOn): UiTarget | undefined {
  if ("page" in on) return { kind: "route", route: { kind: "plugin", plugin, page: on.page } };
  if (!("navigate" in on)) return undefined;
  const [name, args] = Object.entries(on.navigate)[0] ?? [];
  const text = (field: string) => (typeof args?.[field] === "string" ? (args[field] as string) : undefined);
  switch (name) {
    case "chat":
      return text("topic") ? { kind: "route", route: { kind: "topic", topic: text("topic") } } : undefined;
    case "terminal":
      return text("topic") ? { kind: "terminal", topic: text("topic")! } : undefined;
    case "new_agent":
      return { kind: "new_agent", project: text("project"), ...(text("draft") ? { draft: text("draft") } : {}) };
    case "forward":
      return text("draft") ? { kind: "forward", draft: text("draft")! } : undefined;
    case "schedules":
      return { kind: "route", route: { kind: "schedules" } };
    case "schedule":
      return text("id") ? { kind: "route", route: { kind: "schedule", id: text("id")! } } : undefined;
    case "tasks":
      return { kind: "route", route: { kind: "tasks" } };
    case "task":
      return text("id") ? { kind: "route", route: { kind: "tasks", task: text("id") } } : undefined;
    case "project":
      return text("name") ? { kind: "route", route: { kind: "project", project: text("name")! } } : undefined;
    case "settings":
      return { kind: "route", route: { kind: "settings" } };
    case "home":
      return { kind: "route", route: { kind: "home" } };
    // Another plugin's page, as its `nav` entry opens it.
    case "plugin_page":
      return text("plugin") && text("page") ? { kind: "route", route: { kind: "plugin", plugin: text("plugin")!, page: text("page")! } } : undefined;
    case "page_view": {
      const view = pageViewOf(on.navigate);
      return view ? { kind: "route", route: { kind: "page_view", page: view.page, ...(view.preview ? { preview: true } : {}), ...(view.topic ? { topic: view.topic } : {}) } } : undefined;
    }
    default:
      return undefined;
  }
}

export class UiSlice {
  /** The layer's contributions as the newest `ui` frame listed them. */
  uiContributions(this: AppStore): UiContribution[] {
    return this.uiSlots;
  }

  /**
   * A `ui`, `ui_page`, or `ui_patch` frame; true when it was one. A patch that
   * does not follow on from the page held means one was missed: the page is
   * asked for again.
   */
  takeUi(this: AppStore, frame: Record<string, unknown>): boolean {
    switch (frame.type) {
      case "ui": {
        // As on iOS: the same list keeps its identity, so nothing redraws.
        const list = parseContributions(frame.contributions);
        if (JSON.stringify(list) !== JSON.stringify(this.uiSlots)) this.uiSlots = list;
        return true;
      }
      case "ui_page": {
        const plugin = String(frame.plugin ?? "");
        const page = String(frame.page ?? "");
        const key = pageKey(plugin, page);
        // A reply to an earlier ask, overtaken by a newer one, is dropped.
        if (typeof frame.request === "string" && this.uiAsked.get(key) !== frame.request) return true;
        if (!this.uiOpen.has(key)) return true;
        const data = frame.gone === true ? undefined : parsePage(frame);
        this.setUiPage(key, { plugin, page, status: data ? "open" : "gone", data });
        return true;
      }
      case "ui_patch": {
        const key = pageKey(String(frame.plugin ?? ""), String(frame.page ?? ""));
        const held = this.uiPages.get(key);
        if (!held?.data || !this.uiOpen.has(key)) return true;
        const patch = { rev: Number(frame.rev) || 0, set: (frame.set ?? {}) as UiPatch["set"], ...(typeof frame.root === "string" ? { root: frame.root } : {}), ...(typeof frame.title === "string" ? { title: frame.title } : {}) };
        // Already held: a page sent after this patch was made has it.
        if (patch.rev <= held.data.rev) return true;
        if (!follows(held.data, patch)) {
          this.askUiPage(held.plugin, held.page);
          return true;
        }
        this.setUiPage(key, { ...held, data: applyPatch(held.data, patch) });
        return true;
      }
      default:
        return false;
    }
  }

  setUiPage(this: AppStore, key: string, held: UiHeld) {
    const next = new Map(this.uiPages);
    next.set(key, held);
    this.uiPages = next;
  }

  /** A screen shows a plugin page: asked for when first shown, its patches applied while any shows it. */
  openUiPage(this: AppStore, plugin: string, page: string) {
    const key = pageKey(plugin, page);
    const viewers = this.uiOpen.get(key) ?? 0;
    this.uiOpen.set(key, viewers + 1);
    if (viewers) return;
    if (!this.uiPages.has(key)) this.setUiPage(key, { plugin, page, status: "loading" });
    this.askUiPage(plugin, page);
    this.changed();
  }

  /** The last screen showing it went: no more patches. What was drawn stays, to show while it is asked for again. */
  closeUiPage(this: AppStore, plugin: string, page: string) {
    const key = pageKey(plugin, page);
    const viewers = (this.uiOpen.get(key) ?? 0) - 1;
    if (viewers > 0) return void this.uiOpen.set(key, viewers);
    this.uiOpen.delete(key);
    this.uiAsked.delete(key);
    this.sendFrame({ type: "ui_close", plugin, page });
  }

  askUiPage(this: AppStore, plugin: string, page: string) {
    const request = crypto.randomUUID();
    this.uiAsked.set(pageKey(plugin, page), request);
    this.sendFrame({ type: "ui_open", request, plugin, page });
  }

  /** A new connection: every page shown is asked for again, as the old one's patches stopped with it. */
  reopenUiPages(this: AppStore) {
    for (const key of this.uiOpen.keys()) {
      const held = this.uiPages.get(key);
      if (held) this.askUiPage(held.plugin, held.page);
    }
  }

  /**
   * Calls a plugin's action through a contribution (by id) or a page's node
   * (by key), its `item` (one of the node's `actions`) and `choice` (one of
   * its `ask`'s); shows what its reply says and follows its `on`. A refusal is
   * toasted unless `inline`, where the caller shows it. Busy under
   * `uiBusyKey` while it runs. `follow: false` reads the reply's `on` without going there.
   */
  async uiAction(this: AppStore, plugin: string, node: string, options: UiCall & { inline?: boolean; timeout?: number; follow?: boolean } = {}): Promise<RequestOutcome> {
    const busy = uiBusyKey(plugin, node, options);
    this.uiBusy = new Set(this.uiBusy).add(busy);
    this.changed();
    const outcome = await this.request(
      {
        type: "ui_action",
        plugin,
        ...(options.page ? { page: options.page } : {}),
        node,
        ...(options.item !== undefined ? { item: options.item } : {}),
        ...(options.choice !== undefined ? { choice: options.choice } : {}),
        ...(options.context ? { context: options.context } : {}),
      },
      options.timeout ?? 15,
    );
    const left = new Set(this.uiBusy);
    left.delete(busy);
    this.uiBusy = left;
    this.changed();
    if (outcome.kind !== "done") {
      if (!options.inline) this.showToast(outcome.kind === "uncertain" ? `${outcome.message} It may or may not have happened; look before trying again.` : outcome.message, true);
      return outcome;
    }
    const reply = (outcome.value ?? {}) as { notice?: unknown; on?: unknown };
    if (typeof reply.notice === "string" && reply.notice) this.showToast(reply.notice);
    if (options.follow === false) return outcome;
    const on = reply.on && typeof reply.on === "object" ? (reply.on as UiOn) : undefined;
    const target = on ? targetOf(plugin, on) : undefined;
    if (target?.kind === "route") this.show(target.route);
    else if (target?.kind === "terminal") this.inspect(target.topic);
    return outcome;
  }
}
