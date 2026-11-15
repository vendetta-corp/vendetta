// Settings → Connections and New project's sources, from the plugins' UI slots
// (docs/dev/plugin-ui-providers.md): each `connections` contribution's page
// drawn inline, yours then the admin's, a connection's rows on their own
// screen, and a `new_project` source's items to clone. Nothing here names a
// provider.
import { ChevronRight, Lock, Search } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { type ProviderItem, type ProviderNode, type ProviderRow, SEARCH_AFTER, entryGroups, entryStatus, parseProviderItems, parseProviderNode, statusLine, statusTone } from "../kit/providers";
import { type UiContribution, providerKey } from "../kit/ui";
import { relative } from "../kit/time";
import { pageKey } from "../model/slices/ui";
import { store, useApp } from "../model/store";
import { SectionLabel, SkeletonRows, Spinner, cx } from "./common";
import { PluginInline } from "./plugin/PluginPage";
import { UiIcon } from "./plugin/icons";
import { useSlot } from "./plugin/slots";
import { usePhone } from "./viewport";

const TONE_CLASS = { live: "tone-live-text", alarm: "tone-alarm-text", muted: "muted" } as const;

/** Opens each page while mounted, as a screen showing it does; closed when it goes. */
export function useOpenPages(pages: readonly { plugin: string; page: string }[]) {
  const keys = pages.map((p) => pageKey(p.plugin, p.page)).join("\n");
  useEffect(() => {
    const open = pages.map((p) => ({ ...p }));
    for (const p of open) store.openUiPage(p.plugin, p.page);
    return () => {
      for (const p of open) store.closeUiPage(p.plugin, p.page);
    };
    // The pages named are what `keys` says.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [keys]);
}

/** A `connections` page's provider node, once it arrived. */
function useProviderOf(plugin: string, page: string): { node?: ProviderNode; status?: "loading" | "open" | "gone" } {
  const held = useApp((s) => s.uiPages.get(pageKey(plugin, page)));
  return useMemo(() => {
    if (!held?.data) return { status: held?.status };
    const key = providerKey(held.data);
    return { status: held.status, node: key ? parseProviderNode(held.data.nodes[key]) : undefined };
  }, [held]);
}

/** Settings → Connections: every `connections` contribution's page, in order, yours then the admin's. */
export function ConnectionsPanel() {
  const slot = useSlot("connections");
  const contributions = useMemo(() => slot.filter((c): c is UiContribution & { on: { page: string } } => "page" in c.on), [slot]);
  const pages = useMemo(() => contributions.map((c) => ({ plugin: c.plugin, page: c.on.page })), [contributions]);
  useOpenPages(pages);
  const held = useApp((s) => s.uiPages);
  const phone = usePhone();
  const read = contributions.map((c) => {
    const page = held.get(pageKey(c.plugin, c.on.page))?.data;
    const key = page ? providerKey(page) : undefined;
    const origin = key ? parseProviderNode(page!.nodes[key])?.origin : undefined;
    return { c, page, origin };
  });
  const shown = read.filter((r) => r.page);
  const own = shown.filter((r) => r.origin !== "admin");
  const given = shown.filter((r) => r.origin === "admin");
  const waiting = read.some((r) => !r.page && held.get(pageKey(r.c.plugin, r.c.on.page))?.status === "loading");
  const draw = (r: (typeof read)[number]) => <PluginInline key={`${r.c.plugin}/${r.c.id}`} plugin={r.c.plugin} page={r.c.on.page} narrow={phone} />;
  return (
    <section className="panel" aria-label="Connections">
      <SectionLabel title="Connections" />
      {shown.length === 0 ? (
        waiting ? (
          <p className="small muted">
            <Spinner size={12} /> Loading…
          </p>
        ) : (
          <p className="small muted">Nothing to connect here yet. Plugins that offer a connection list it here.</p>
        )
      ) : (
        <>
          {!!own.length && !!given.length && <h3 className="provider-section">Yours</h3>}
          {own.map(draw)}
          {!!given.length && (
            <>
              <h3 className="provider-section">From the admin</h3>
              {given.map(draw)}
              <p className="small muted">The admin gives these; they turn them on or off for you.</p>
            </>
          )}
        </>
      )}
    </section>
  );
}

/** A connection's rows on their own screen, read-only: its page's provider node, opened while shown. */
export function ProviderItems({ plugin, page }: { plugin: string; page: string }) {
  useOpenPages(useMemo(() => [{ plugin, page }], [plugin, page]));
  const { node, status } = useProviderOf(plugin, page);
  return (
    <main className="screen screen--items" aria-label={node?.name ?? "Shared"}>
      <header className="screen__head">
        <h1>{node?.name ?? "Shared"}</h1>
      </header>
      <div className="screen__body">
        <div className="settings">
          {node ? (
            <section className="panel" aria-label={node.name}>
              <div role="group" aria-label={node.name}>
                {node.description && <p className="small muted">{node.description}</p>}
                <p className={cx("small", statusTone(node) === "alarm" ? "tone-alarm-text" : "muted")}>{statusLine(node)}</p>
                <ProviderEntries entries={node.items ?? []} label={node.name} />
              </div>
            </section>
          ) : status === "gone" || status === "open" ? (
            <p className="small muted">This is no longer here.</p>
          ) : (
            <SkeletonRows count={3} label="Loading" />
          )}
        </div>
      </div>
    </main>
  );
}

/** A connection's rows, grouped by subtitle with a search box once there are many, read-only. Everything shown is the row's own data. */
export function ProviderEntries({ entries, label }: { entries: ProviderRow[]; label: string }) {
  const [query, setQuery] = useState("");
  const groups = entryGroups(entries, query);
  return (
    <div className="entries">
      {entries.length > SEARCH_AFTER && (
        <span className="source-picker__search entries__search">
          <Search size={14} aria-hidden />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label={`Search ${label}`} spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
        </span>
      )}
      {groups.length === 0 && <p className="small muted">Nothing matches.</p>}
      {groups.map((group) => (
        <div key={group.title} className="entries__group">
          {group.title && (
            <h4 className="entries__heading">
              {group.title}
              <span className="mono">{group.entries.length}</span>
            </h4>
          )}
          <ul aria-label={group.title || label}>
            {group.entries.map((entry) => {
              const status = entryStatus(entry);
              return (
                <li key={entry.id} className={cx("entry", entry.status === "unavailable" && "is-unavailable")} aria-label={entry.title}>
                  <div className="entry__text">
                    <span className="entry__top">
                      <strong>{entry.title}</strong>
                      {status.text && <span className={cx("small", TONE_CLASS[status.tone])}>{status.text}</span>}
                    </span>
                    {status.known && entry.detail && <span className="small muted">{entry.detail}</span>}
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      ))}
    </div>
  );
}

/** A `people` contribution for one person (or, with `_machines`, the admin's own container projects): a row opening its page. */
export function PeoplePickerLink({ contribution, name }: { contribution: UiContribution & { on: { page: string } }; name: string }) {
  return (
    <a className="provider-items-link setting" href={`#/p/${encodeURIComponent(contribution.plugin)}/${encodeURIComponent(`${contribution.on.page}-${name}`)}`}>
      <UiIcon icon={contribution.icon} size={16} />
      <span className="setting__text">
        <strong>{contribution.label}</strong>
      </span>
      <ChevronRight size={16} aria-hidden className="muted" />
    </a>
  );
}

// MARK: Project source picker

/**
 * A `new_project` source's items: a search box, then each item; picking one
 * hands its clone URL back, to be made as a cloned project is. Each search
 * calls the contribution's action with `context.query`.
 */
export function SourcePicker({ source, picked, onPick }: { source: UiContribution; picked?: string; onPick: (item: ProviderItem) => void }) {
  const label = source.label;
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<ProviderItem[]>();
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(false);
  const asked = useRef(0);
  useEffect(() => {
    const ask = ++asked.current;
    const t = setTimeout(
      async () => {
        setLoading(true);
        const trimmed = query.trim();
        const outcome = await store.uiAction(source.plugin, source.id, { context: trimmed ? { query: trimmed } : {}, inline: true, timeout: 35 });
        // Only the newest search is shown.
        if (ask !== asked.current) return;
        setLoading(false);
        if (outcome.kind === "done") {
          setItems(parseProviderItems(outcome.value).items);
          setError(undefined);
        } else {
          setError(outcome.message);
        }
      },
      query ? 300 : 0,
    );
    return () => clearTimeout(t);
  }, [source.plugin, source.id, query]);
  return (
    <div className="source-picker">
      <label className="field">
        <span className="field__label">{label}</span>
        <span className="source-picker__search">
          <Search size={14} aria-hidden />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label="Search" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
          {loading && <Spinner size={12} label="Searching" />}
        </span>
      </label>
      {error ? (
        <p className="field__help is-error" role="alert">
          {error}
        </p>
      ) : items && items.length === 0 ? (
        <p className="small muted">{query.trim() ? "Nothing matches." : "Nothing here yet."}</p>
      ) : (
        <ul className="source-picker__items" aria-label={label}>
          {(items ?? []).map((item) => (
            <li key={item.id}>
              <button type="button" className={cx("source-picker__item", picked === item.id && "is-selected")} aria-pressed={picked === item.id} onClick={() => onPick(item)}>
                <span className="source-picker__title">
                  <strong>{item.title}</strong>
                  {item.private && (
                    <span className="source-picker__private small muted">
                      <Lock size={11} aria-hidden /> Private
                    </span>
                  )}
                  {item.updated_ms !== undefined && <span className="source-picker__time small muted mono">{relative(item.updated_ms)}</span>}
                </span>
                {item.subtitle && <span className="small muted">{item.subtitle}</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
