// Stacks, text, tabs, headers, buttons, and collapsible sections for PluginPage.
import { ArrowLeft, ArrowUpRight, ChevronRight, ListFilter } from "lucide-react";
import { useId, useState } from "react";
import { type UiAsk, type UiNode, type UiPage, childrenOf, readOf } from "../../../kit/ui";
import { readLocal, writeLocal } from "../../../model/storage";
import { uiBusyKey } from "../../../model/slices/ui";
import { store, useApp } from "../../../model/store";
import { Button, ProviderIcon, cx } from "../../common";
import { AskDialog } from "../Ask";
import { SearchField, barOnPhone, narrowsMore } from "../filters";
import { UiIcon } from "../icons";
import { type PageContext, Place, shownChildren, text, toneClass, useCameFrom, usePage } from "./context";
import { Children, Node } from "./Node";

export function StackNode({ node }: { node: UiNode }) {
  const c = usePage();
  if (node.style === "strip") {
    return (
      <section className="dash-strip" aria-label={text(node.title) || undefined}>
        <Place.Provider value={{ rows: "strip" }}>
          <Children node={node} />
        </Place.Provider>
      </section>
    );
  }
  return (
    <div className={cx("ui-stack", node.axis === "row" ? "is-row" : "is-column", node.style === "media" && "is-media", holdsFiles(c.page, node) && "is-files")}>
      <ToggleRuns node={node} />
    </div>
  );
}

/** Whether a stack is a change's files, or the parts they come in. */
function holdsFiles(page: UiPage, node: UiNode): boolean {
  const first = page.nodes[childrenOf(page, node)[0]];
  return first?.kind === "diff_file" || (first?.kind === "stack" && page.nodes[childrenOf(page, first)[0]]?.kind === "diff_file");
}

/** A row's `media`: the `page_preview` node it names, drawn atop its tile. */
export function mediaOf(page: UiPage, node: UiNode | undefined): UiNode | undefined {
  const key = node?.kind === "row" && typeof node.media === "string" ? node.media : undefined;
  const media = key ? page.nodes[key] : undefined;
  return media?.kind === "page_preview" ? media : undefined;
}

/** A layout's children, each run of switches (`toggle_row`) together as one list of ruled rows. */
function ToggleRuns({ node }: { node: UiNode }) {
  const c = usePage();
  const runs: string[][] = [];
  for (const k of shownChildren(c, node)) {
    const toggle = c.page.nodes[k].kind === "toggle_row";
    const last = runs.at(-1);
    if (toggle && last && c.page.nodes[last[0]].kind === "toggle_row") last.push(k);
    else runs.push([k]);
  }
  return (
    <>
      {runs.map((run) =>
        c.page.nodes[run[0]].kind === "toggle_row" ? (
          <div key={run[0]} className="ui-toggles" role="list">
            {run.map((k) => (
              <Node key={k} k={k} />
            ))}
          </div>
        ) : (
          <Node key={run[0]} k={run[0]} />
        ),
      )}
    </>
  );
}

export function TextNode({ node }: { node: UiNode }) {
  const style = text(node.style) || "body";
  const className = cx("ui-text", `is-${style}`, style === "mono" && "mono num", toneClass(node.tone));
  return style === "title" ? <h2 className={className}>{text(node.text)}</h2> : <p className={className}>{text(node.text)}</p>;
}

export function TabsNode({ node }: { node: UiNode }) {
  const c = usePage();
  const tabs = shownChildren(c, node).filter((k) => c.page.nodes[k].kind === "tab");
  const [open, setOpen] = useState(0);
  const at = Math.min(open, Math.max(0, tabs.length - 1));
  if (!tabs.length) return null;
  return (
    <div className="ui-tabs">
      <div className="dash-tabs ui-tabs__bar" role="tablist" style={{ gridTemplateColumns: `repeat(${tabs.length}, minmax(0, 1fr))` }}>
        {tabs.map((k, i) => (
          <button key={k} type="button" role="tab" aria-selected={i === at} className={cx("dash-tab", i === at && "is-on")} onClick={() => setOpen(i)}>
            {text(c.page.nodes[k].title)}
          </button>
        ))}
      </div>
      <div role="tabpanel" aria-label={text(c.page.nodes[tabs[at]].title)}>
        <Node k={tabs[at]} />
      </div>
    </div>
  );
}

export function HeaderNode({ node }: { node: UiNode }) {
  const c = usePage();
  const picked = narrowsMore(c.facets, c.filter);
  // Narrow, a page of lanes has no room for it; any other page shows it whole under the title, as iOS does.
  const subtitle = text(node.subtitle) && (!c.narrow || !Object.values(c.page.nodes).some((n) => n.kind === "lanes"));
  // Opened from another of the plugin's pages, without a way back of its own: one to that page (a phone's is the shell's).
  const from = useCameFrom();
  const back = !c.narrow && !c.embedded && from?.title && !Object.values(c.page.nodes).some((n) => n.back === true);
  return (
    <PageHead
      title={text(node.title)}
      subtitle={subtitle ? text(node.subtitle) : undefined}
      panel={c.embedded}
      back={
        back && (
          <Button size="sm" variant="ghost" className="page-back" icon={<ArrowLeft size={15} aria-hidden />} label={`Back to ${from.title}`} onClick={() => store.goBack()}>
            {from.title}
          </Button>
        )
      }
    >
      {node.search === true && <SearchField query={c.filter.query} onChange={(query) => c.setFilter({ ...c.filter, query })} field={c.search} label={text(node.search_label) || "Search"} />}
      <Children node={node} field="trailing" />
      {c.narrow && c.facets.length > 0 && !barOnPhone(c.facets) && <Button size="sm" variant="ghost" icon={<ListFilter size={16} />} label="Filter" pressed={picked} onClick={c.openFilters} />}
    </PageHead>
  );
}

/** A page's title bar, as every screen's; in the side panel its title whole over what it is about. */
export function PageHead({ title, subtitle, panel, back, children }: { title: string; subtitle?: string; panel?: boolean; back?: React.ReactNode; children?: React.ReactNode }) {
  if (panel) {
    return (
      <header className="page-head is-panel">
        <h1>{title}</h1>
        <div className="page-head__line">
          {subtitle && <p className="screen__sub">{subtitle}</p>}
          {children}
        </div>
      </header>
    );
  }
  return (
    <header className="screen__head page-head">
      {back}
      <div className="page-head__words">
        <h1 title={title}>{title}</h1>
        {subtitle && <p className="screen__sub">{subtitle}</p>}
      </div>
      <span className="screen__spacer" />
      {children}
    </header>
  );
}

export function ButtonNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  const on = readOf(node).on;
  const label = text(node.label);
  const style = node.style === "primary" || node.style === "ghost" ? node.style : "secondary";
  if (on && "url" in on) {
    // A web link: a real link, opened outside the app, as its arrow says.
    return (
      <a className={cx("btn", `btn--${style}`, "btn--sm", "btn--link")} href={on.url} target="_blank" rel="noopener noreferrer">
        {!!node.icon && <UiIcon icon={node.icon as { symbol?: string }} size={15} />}
        {label}
        <ArrowUpRight size={14} aria-hidden />
      </a>
    );
  }
  const ask = readOf(node).ask;
  // A way back (`back`): the web has no back of its own to the page this one came from, so it draws it, with an arrow. Where the shell has one, that leads there.
  const icon = node.icon ? <UiIcon icon={node.icon as { symbol?: string }} size={15} /> : node.back === true ? <ArrowLeft size={15} aria-hidden /> : undefined;
  const busy = useApp((s) => s.uiBusy.has(uiBusyKey(c.plugin, k, { page: c.pageId })));
  const [asking, setAsking] = useState<UiAsk>();
  if (node.back === true && c.narrow && !c.embedded) return null;
  // A quiet one with an icon is its icon alone.
  const alone = style === "ghost" && !!node.icon;
  const run = () => {
    if (ask) return setAsking(ask);
    if (!on) return;
    if (text(node.confirm)) c.onConfirm({ title: text(node.confirm), confirm: label, onConfirm: () => c.follow(on, k) });
    else c.follow(on, k);
  };
  return (
    <>
      <Button size="sm" variant={style} busy={busy} icon={icon} label={alone ? label : undefined} onClick={run} className={node.back === true ? "page-back" : undefined}>
        {alone ? undefined : label}
      </Button>
      {asking && <AskDialog ask={asking} title={label} onClose={() => setAsking(undefined)} onChoose={(choice, fields) => c.follow(choice.on!, k, undefined, choice.index, false, fields)} />}
    </>
  );
}

/** Whether a shown node draws anything, as the kit laid the page out: a grid or section only while one of its children does, a section with a subtitle always. */
const drawsSomething = (c: PageContext, key: string): boolean => !c.vis.blank.has(key);

/** The sections open on this page on this device, by key: a `collapsed` one stays open as left. */
const openKey = (plugin: string, page: string) => `ui:${plugin}:${page}:open`;
function sectionOpen(plugin: string, page: string, key: string): boolean {
  const kept = readLocal<unknown>(openKey(plugin, page), null);
  return Array.isArray(kept) && kept.includes(key);
}
function keepSectionOpen(plugin: string, page: string, key: string, open: boolean) {
  const kept = readLocal<unknown>(openKey(plugin, page), null);
  const keys = new Set(Array.isArray(kept) ? kept.filter((k): k is string => typeof k === "string") : []);
  if (open) keys.add(key);
  else keys.delete(key);
  writeLocal(openKey(plugin, page), keys.size ? [...keys] : null);
}

export function SectionNode({ k, node }: { k: string; node: UiNode }) {
  const c = usePage();
  // `collapsed`: closed until its title is pressed, on this device only.
  const [open, setOpenState] = useState(() => sectionOpen(c.plugin, c.pageId, k));
  const setOpen = (next: (open: boolean) => boolean) =>
    setOpenState((was) => {
      const now = next(was);
      keepSectionOpen(c.plugin, c.pageId, k, now);
      return now;
    });
  // A child layout with nothing left to draw counts as hidden, so a section of emptied grids goes too.
  const keys = shownChildren(c, node).filter((key) => drawsSomething(c, key));
  const title = text(node.title);
  const subtitle = text(node.subtitle);
  const trailing = shownChildren(c, node, "trailing");
  // A subtitle keeps its title line when nothing under it draws: an unreachable host's, say.
  if (!keys.length && childrenOf(c.page, node).length && !subtitle) return null;
  const rows = keys.length > 0 && keys.every((key) => c.page.nodes[key].kind === "toggle_row");
  const body = rows ? (
    <div className="ui-toggles" role="list" aria-label={title || undefined}>
      <Children node={node} />
    </div>
  ) : (
    <Children node={node} />
  );
  const card = node.style === "card";
  const provider = text(node.provider);
  const heading = (
    <>
      {provider && <ProviderIcon provider={provider} size={14} decorative />}
      <span>{title}</span>
    </>
  );
  if (!card && (subtitle || trailing.length || toneClass(node.tone))) return <SectionLine k={k} node={node} keys={keys} trailing={trailing} open={open} onToggle={() => setOpen((o) => !o)} body={body} />;
  if (node.collapsed === true && title) {
    return (
      <section className={cx("ui-section", card && "is-card", "is-collapsible", open && "is-open")} aria-label={title}>
        <h2 className="ui-section__title">
          <button type="button" className="ui-section__toggle" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
            <ChevronRight size={14} aria-hidden className="ui-section__chevron" />
            {heading}
          </button>
        </h2>
        {open && body}
      </section>
    );
  }
  return (
    <section className={cx("ui-section", card && "is-card")} aria-label={title || undefined}>
      {title && (
        <h2 className="ui-section__title">
          {heading}
          {node.count === "visible" && <span className="ui-section__count num">{c.vis.counts[k] ?? keys.length}</span>}
        </h2>
      )}
      {body}
    </section>
  );
}

const TONES: ReadonlySet<string> = new Set(["ask", "alarm", "ok", "accent", "muted"]);

/**
 * A section with a title line of its own: a state dot (`tone`), the title, its `subtitle` beside
 * it (under it when narrow), and its `trailing` compact meters at the line's end (below when
 * narrow), shown open or not. `collapsed` opens it from the line; one with nothing to open is
 * the line alone.
 */
function SectionLine({ k, node, keys, trailing, open, onToggle, body }: { k: string; node: UiNode; keys: string[]; trailing: string[]; open: boolean; onToggle: () => void; body: React.ReactNode }) {
  const c = usePage();
  const title = text(node.title);
  const subtitle = text(node.subtitle);
  const tone = typeof node.tone === "string" && TONES.has(node.tone) ? node.tone : undefined;
  const folds = node.collapsed === true;
  const opens = folds && keys.length > 0;
  const shown = keys.length > 0 && (!folds || open);
  const id = useId();
  const name = (
    <>
      {/* Without a tone, its place is kept when a sibling's line has one, so titles line up. */}
      <span className={cx("ui-section__dot", `is-${tone ?? "none"}`)} aria-hidden />
      <span className="ui-section__name">{title}</span>
    </>
  );
  return (
    <section className={cx("ui-section", "has-line", opens && "is-collapsible", shown && "is-open", tone && `is-${tone}`, c.narrow && "is-narrow")} aria-label={title || undefined} data-section={k}>
      <div className="ui-section__head">
        <h2 className="ui-section__title">
          {opens ? (
            <button type="button" className="ui-section__toggle" aria-expanded={open} aria-controls={open ? id : undefined} onClick={onToggle}>
              <ChevronRight size={14} aria-hidden className="ui-section__chevron" />
              {name}
            </button>
          ) : (
            <span className="ui-section__toggle is-still">
              {/* Beside others that open, its title lines up with theirs. */}
              <span className="ui-section__chevron is-space" aria-hidden />
              {name}
            </span>
          )}
        </h2>
        {subtitle && <p className="ui-section__subtitle">{subtitle}</p>}
        {trailing.length > 0 && (
          <div className="ui-section__trailing">
            {trailing.map((key) => (
              <Node key={key} k={key} />
            ))}
          </div>
        )}
      </div>
      {shown && (
        <div id={id} className="ui-section__body">
          {body}
        </div>
      )}
    </section>
  );
}
