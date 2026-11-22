// The inspector's Changes: the reviewable changes of the chat's agent, and a
// manager's team's, as the diff plugin's pages for them list them. Hidden when
// there are none, or no plugin offers them.
import { useEffect, useMemo, useState } from "react";
import type { UiNode, UiPage } from "../kit/ui";
import { pageKey } from "../model/slices/ui";
import { store, useApp } from "../model/store";
import { Button } from "./common";
import { toneClass } from "./plugin/PluginPage";

/** The plugin whose chat menu opens a chat's changes. */
const PLUGIN = "diff";
/** Rows shown before the rest are left to the full page. */
const SHOWN = 8;

export interface ChangeRow {
  /** The change's page, which a click opens. */
  page: string;
  title: string;
  state?: { text: string; tone?: unknown };
  counts?: string;
}

/**
 * The change rows of the plugin's list pages, in their order, once each: a
 * `row` opening a `change-` page, its state the toned span after the branch
 * and its counts the `+N −M` one.
 */
export function changeRows(pages: (UiPage | undefined)[]): ChangeRow[] {
  const rows: ChangeRow[] = [];
  const seen = new Set<string>();
  for (const page of pages) {
    if (!page) continue;
    const walk = (key: string, depth: number) => {
      const node: UiNode | undefined = page.nodes[key];
      if (!node || depth > 16) return;
      const on = node.on as { page?: unknown } | undefined;
      if (node.kind === "row" && typeof on?.page === "string" && on.page.startsWith("change-")) {
        if (seen.has(on.page)) return;
        seen.add(on.page);
        const spans = Array.isArray(node.spans) ? (node.spans as Record<string, unknown>[]).filter((s) => s && typeof s === "object") : [];
        const state = spans.find((s) => typeof s.text === "string" && s.tone !== undefined && s.tone !== "ask" && !s.faint);
        const counts = spans.find((s) => s.mono === true && typeof s.text === "string" && s.text.startsWith("+"));
        rows.push({
          page: on.page,
          title: typeof node.title === "string" ? node.title : on.page,
          ...(state ? { state: { text: state.text as string, tone: state.tone } } : {}),
          ...(counts ? { counts: counts.text as string } : {}),
        });
        return;
      }
      for (const child of node.children ?? []) walk(child, depth + 1);
    };
    walk(page.root, 0);
  }
  return rows;
}

export function InspectorChanges({ topic, manager }: { topic: string; manager: boolean }) {
  const menu = useApp((s) => s.uiSlots.find((c) => c.slot === "chat_menu" && c.plugin === PLUGIN && "action" in c.on));
  const online = useApp((s) => s.link.kind === "online");
  const menuId = menu?.id;
  // The plugin names the chat's page (`agent-HASH`, from its conversation's key); a manager's team page shares the hash.
  const [agentPage, setAgentPage] = useState<{ topic: string; page: string }>();
  useEffect(() => {
    if (!menuId || !online) return;
    let live = true;
    void store.uiAction(PLUGIN, menuId, { context: { topic }, inline: true, follow: false }).then((outcome) => {
      if (!live || outcome.kind !== "done") return;
      const page = (outcome.value as { on?: { page?: unknown } } | undefined)?.on?.page;
      if (typeof page === "string" && page.startsWith("agent-")) setAgentPage({ topic, page });
    });
    return () => {
      live = false;
    };
  }, [topic, menuId, online]);
  const own = agentPage?.topic === topic ? agentPage.page : undefined;
  const pages = useMemo(() => (own ? [own, ...(manager ? [`team-${own.slice("agent-".length)}`] : [])] : []), [own, manager]);
  const pagesKey = pages.join(" ");
  useEffect(() => {
    if (!pagesKey) return;
    const list = pagesKey.split(" ");
    for (const page of list) store.openUiPage(PLUGIN, page);
    return () => {
      for (const page of list) store.closeUiPage(PLUGIN, page);
    };
  }, [pagesKey]);
  const uiPages = useApp((s) => s.uiPages);
  const rows = useMemo(() => changeRows(pages.map((page) => uiPages.get(pageKey(PLUGIN, page))?.data)), [uiPages, pages]);
  if (!rows.length) return null;
  return (
    <section className="inspector__section" aria-label="Changes">
      <header>
        <h3>Changes</h3>
        <span className="muted small num">{rows.length}</span>
      </header>
      <ul className="inspector__changes">
        {rows.slice(0, SHOWN).map((row) => (
          <li key={row.page}>
            <button type="button" onClick={() => store.show({ kind: "plugin", plugin: PLUGIN, page: row.page })}>
              <span className="inspector__change-title">{row.title}</span>
              <span className="inspector__change-meta small">
                {row.state && <span className={toneClass(row.state.tone) ?? "muted"}>{row.state.text}</span>}
                {row.counts && <span className="num muted">{row.counts}</span>}
              </span>
            </button>
          </li>
        ))}
      </ul>
      {rows.length > SHOWN && own && (
        <Button variant="ghost" size="sm" onClick={() => store.show({ kind: "plugin", plugin: PLUGIN, page: manager ? `team-${own.slice("agent-".length)}` : own })}>
          All {rows.length} changes
        </Button>
      )}
    </section>
  );
}
