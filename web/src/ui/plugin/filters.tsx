// A page's filter: the `filter_bar`'s facets as chips or menus, the chips of
// what narrows it with Clear, and the header's search field. The filter stays
// on this device; the page's nodes say which facets and texts they pass on.
import { ChevronDown, Search, X } from "lucide-react";
import { UiIcon } from "./icons";
import { useRef } from "react";
import { type UiFilter, NO_UI_FILTER } from "../../kit/ui";
import { Menu, type MenuItem, ProviderIcon, cx, providerName, useMenu } from "../common";
import { ProjectSquare } from "./AgentCard";

export interface FacetOption {
  value: string;
  label: string;
  project?: string;
  provider?: string;
}

export interface Facet {
  id: string;
  label: string;
  /** `toggle`: one option, a two-way switch between `label` (nothing picked) and the option's label. */
  style: "chips" | "menu" | "toggle";
  options: FacetOption[];
  /** Drawn on a menu's button and beside options with no icon of their own. */
  icon?: { symbol?: string };
}

const text = (v: unknown) => (typeof v === "string" ? v : "");
/** A project as a node names it: `{name}`, or its name. */
const projectName = (v: unknown) => (v && typeof v === "object" ? text((v as Record<string, unknown>).name) : text(v));

/** A `filter_bar`'s facets as this client reads them. */
export function facetsOf(value: unknown): Facet[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((f): Facet[] => {
    if (!f || typeof f !== "object" || !text(f.id)) return [];
    const options = (Array.isArray(f.options) ? f.options : []).flatMap((o: Record<string, unknown>): FacetOption[] =>
      o && typeof o === "object" && text(o.value) ? [
            {
              value: text(o.value),
              // A provider's option says its name as the app spells it.
              label: text(o.provider) && (!text(o.label) || text(o.label) === text(o.provider)) ? providerName(text(o.provider)) : text(o.label) || text(o.value),
              ...(projectName(o.project) ? { project: projectName(o.project) } : {}),
              ...(text(o.provider) ? { provider: text(o.provider) } : {}),
            },
          ] : [],
    );
    const icon = f.icon && typeof f.icon === "object" && text(f.icon.symbol) ? { symbol: text(f.icon.symbol) } : undefined;
    return [{ id: text(f.id), label: text(f.label) || text(f.id), style: f.style === "chips" ? "chips" : f.style === "toggle" && options.length === 1 ? "toggle" : f.style === "toggle" ? "chips" : "menu", options, ...(icon ? { icon } : {}) }];
  });
}

const optionIcon = (o: FacetOption, size: number) => (o.project ? <ProjectSquare project={o.project} /> : o.provider ? <ProviderIcon provider={o.provider} size={size} /> : null);

const toggle = (list: string[], value: string) => (list.includes(value) ? list.filter((v) => v !== value) : [...list, value]);

export function SearchField({ query, onChange, field, label }: { query: string; onChange: (q: string) => void; field: React.RefObject<HTMLInputElement | null>; label: string }) {
  return (
    <label className="dash-search">
      <Search size={14} aria-hidden />
      <input
        ref={field}
        type="search"
        value={query}
        placeholder={label}
        aria-label={label}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onChange("");
            e.currentTarget.blur();
          }
        }}
      />
      {query && (
        <button type="button" className="icon-button dash-search__clear" onClick={() => onChange("")} aria-label="Clear the search">
          <X size={13} />
        </button>
      )}
    </label>
  );
}

function Chips({ facet, chosen, onChange }: { facet: Facet; chosen: string[]; onChange: (values: string[]) => void }) {
  return (
    <>
      <button type="button" className={cx("dash-chip", !chosen.length && "is-on")} aria-pressed={!chosen.length} onClick={() => onChange([])}>
        All {facet.label.toLowerCase()}s
      </button>
      {facet.options.map((o) => {
        const on = chosen.includes(o.value);
        return (
          <button key={o.value} type="button" className={cx("dash-chip", on && "is-on")} aria-pressed={on} onClick={() => onChange(toggle(chosen, o.value))}>
            {optionIcon(o, 13)}
            {o.label}
          </button>
        );
      })}
    </>
  );
}

function FacetMenu({ facet, chosen, onChange }: { facet: Facet; chosen: string[]; onChange: (values: string[]) => void }) {
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const any = `Any ${facet.label.toLowerCase()}`;
  const name = (v: string) => facet.options.find((o) => o.value === v)?.label ?? v;
  const items: MenuItem[] = [{ label: any, selected: !chosen.length, onSelect: () => onChange([]) }, ...facet.options.map((o) => ({ label: o.label, icon: optionIcon(o, 13) ?? (facet.icon ? <UiIcon icon={facet.icon} size={13} /> : undefined), selected: chosen.includes(o.value), onSelect: () => onChange(toggle(chosen, o.value)) }))];
  return (
    <>
      <button ref={button} type="button" className={cx("dash-chip", chosen.length > 0 && "is-on")} onClick={menu.fromButton} aria-haspopup="menu" disabled={!facet.options.length && !chosen.length}>
        {facet.icon && <UiIcon icon={facet.icon} size={13} />}
        {chosen.length ? chosen.map(name).join(", ") : any}
        <ChevronDown size={13} aria-hidden />
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} within={button.current?.closest("dialog")} />}
    </>
  );
}

/** A two-way switch: the facet's label with nothing picked, its one option's when picked. */
function Toggle({ facet, chosen, onChange }: { facet: Facet; chosen: string[]; onChange: (values: string[]) => void }) {
  const option = facet.options[0];
  const on = chosen.includes(option.value);
  const sides = [
    { label: facet.label, picked: !on, values: [] as string[] },
    { label: option.label, picked: on, values: [option.value] },
  ];
  return (
    <span className="segmented segmented--sm dash-toggle" role="radiogroup" aria-label={`${facet.label} or ${option.label}`}>
      {sides.map((side) => (
        <button
          key={side.label}
          type="button"
          role="radio"
          className={cx("segmented__option dash-toggle__side", side.picked && "is-on")}
          aria-checked={side.picked}
          tabIndex={side.picked ? 0 : -1}
          onClick={() => onChange(side.values)}
          onKeyDown={(e) => {
            if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
            e.preventDefault();
            e.stopPropagation();
            onChange(on ? [] : [option.value]);
            const other = e.currentTarget.parentElement?.querySelector<HTMLButtonElement>(`.dash-toggle__side:not(.is-on)`);
            other?.focus();
          }}
        >
          {side.label}
        </button>
      ))}
    </span>
  );
}

export function FacetControl({ facet, filter, onChange }: { facet: Facet; filter: UiFilter; onChange: (f: UiFilter) => void }) {
  const chosen = filter.facets[facet.id] ?? [];
  const set = (values: string[]) => onChange({ ...filter, facets: { ...filter.facets, [facet.id]: values } });
  if (facet.style === "toggle") return <Toggle facet={facet} chosen={chosen} onChange={set} />;
  return facet.style === "chips" ? <Chips facet={facet} chosen={chosen} onChange={set} /> : <FacetMenu facet={facet} chosen={chosen} onChange={set} />;
}

const isToggle = (facets: readonly Facet[], id: string) => facets.some((f) => f.id === id && f.style === "toggle");

/** The filter without its picks, but for the toggles': a view the owner chose, which Clear keeps. */
export function cleared(facets: readonly Facet[], filter: UiFilter): UiFilter {
  return { ...NO_UI_FILTER, facets: Object.fromEntries(Object.entries(filter.facets).filter(([id, values]) => values.length && isToggle(facets, id))) };
}

/** Whether anything narrows the page beyond the toggles. */
export function narrowsMore(facets: readonly Facet[], filter: UiFilter): boolean {
  return !!filter.query.trim() || Object.entries(filter.facets).some(([id, values]) => values.length > 0 && !isToggle(facets, id));
}

function FilterChip({ label, onRemove }: { label: string; onRemove: () => void }) {
  return (
    <span className="dash-chip is-on dash-active">
      {label}
      <button type="button" className="dash-active__remove" onClick={onRemove} aria-label={`Remove ${label}`}>
        <X size={12} aria-hidden />
      </button>
    </span>
  );
}

/** Every pick that narrows the page as a chip that removes it, and Clear. */
export function ActiveFilters({ facets, filter, onChange, sheet = false }: { facets: Facet[]; filter: UiFilter; onChange: (f: UiFilter) => void; sheet?: boolean }) {
  if (!narrowsMore(facets, filter)) return null;
  const label = (id: string) => facets.find((f) => f.id === id)?.label ?? id;
  const name = (id: string, v: string) => facets.find((f) => f.id === id)?.options.find((o) => o.value === v)?.label ?? v;
  const without = (id: string, value: string) => onChange({ ...filter, facets: { ...filter.facets, [id]: (filter.facets[id] ?? []).filter((v) => v !== value) } });
  return (
    <div className={cx("dash-filters dash-actives", sheet && "is-sheet")} role="group" aria-label="Active filters">
      {Object.entries(filter.facets).filter(([id]) => !isToggle(facets, id)).flatMap(([id, values]) => values.map((v) => <FilterChip key={`${id}-${v}`} label={`${label(id)}: ${name(id, v)}`} onRemove={() => without(id, v)} />))}
      {filter.query.trim() && <FilterChip label={`Search: ${filter.query.trim()}`} onRemove={() => onChange({ ...filter, query: "" })} />}
      <button type="button" className="dash-clear" onClick={() => onChange(cleared(facets, filter))}>
        Clear
      </button>
    </div>
  );
}

/** The bar on a wide page: the chips' facets and the menus in one toolbar, then what narrows it. */
export function FilterBar({ facets, filter, onChange }: { facets: Facet[]; filter: UiFilter; onChange: (f: UiFilter) => void }) {
  return (
    <>
      <div className="dash-filters" role="toolbar" aria-label="Filters">
        {facets.map((f) => (
          <FacetControl key={f.id} facet={f} filter={filter} onChange={onChange} />
        ))}
      </div>
      <ActiveFilters facets={facets} filter={filter} onChange={onChange} />
    </>
  );
}

/** The same in a narrow page's sheet: the chips' facets on their own, then the menus, then what narrows it. */
export function FilterSheetBody({ facets, filter, onChange }: { facets: Facet[]; filter: UiFilter; onChange: (f: UiFilter) => void }) {
  const chips = facets.filter((f) => f.style === "chips" || f.style === "toggle");
  const menus = facets.filter((f) => f.style === "menu");
  return (
    <>
      {chips.map((f) => (
        <div key={f.id} className="dash-filters is-sheet" role="toolbar" aria-label="Filters">
          <FacetControl facet={f} filter={filter} onChange={onChange} />
        </div>
      ))}
      {menus.length > 0 && (
        <div className="dash-filters is-sheet">
          {menus.map((f) => (
            <FacetControl key={f.id} facet={f} filter={filter} onChange={onChange} />
          ))}
        </div>
      )}
      <ActiveFilters facets={facets} filter={filter} onChange={onChange} sheet />
    </>
  );
}
