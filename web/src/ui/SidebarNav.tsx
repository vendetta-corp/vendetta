// The sidebar's screen navigation: full labeled list with counts and shortcut badges,
// or collapsed to a compact single-row icon strip, remembered per device.
import { CalendarDays, ChevronDown, ChevronUp, Clock, ListChecks, UsersRound } from "lucide-react";
import { useState } from "react";
import type { BindingId } from "../kit/keymap";
import type { UiStatus } from "../kit/ui";
import { readLocal, writeLocal } from "../model/storage";
import { store, useApp } from "../model/store";
import { cx } from "./common";
import { navCurrent, navIcon, runContribution, useHome, useSlot } from "./plugin/slots";
import { navId, useHint, useShortcut } from "./shortcuts";

/** Local storage key for whether the sidebar navigation list is collapsed to its icon row. */
export const NAV_COLLAPSED_KEY = "navCollapsed";

/** A `nav` entry's status: a figure in its tone, after a dot of that tone when it asks or alarms. */
export function NavStatus({ status, className }: { status: UiStatus; className: string }) {
  const tone = status.tone === "ask" || status.tone === "alarm" || status.tone === "ok" || status.tone === "muted" ? status.tone : undefined;
  return (
    <span className={cx(className, "num", tone && `is-${tone}`)} aria-hidden>
      {(tone === "ask" || tone === "alarm") && <span className="nav-status__dot" />}
      {status.text}
    </span>
  );
}

/** A screen in the sidebar, its key at the line's end, in the column every row's key takes. */
function NavItem({ label, icon, count, status, current, collapsed, onClick, action }: { label: string; icon: React.ReactNode; count?: number; status?: UiStatus; current?: boolean; collapsed: boolean; onClick: () => void; action: BindingId }) {
  const key = useHint(action);
  useShortcut(action, onClick);
  const detail = status ? status.text : count ? String(count) : undefined;
  const title = collapsed ? `${label}${detail ? ` · ${detail}` : ""}${key ? ` (${key})` : ""}` : undefined;
  return (
    <button type="button" className="nav-item" data-action={action} data-key-badge={key} aria-label={status ? `${label}, ${status.text}` : label} aria-current={current ? "page" : undefined} title={title} onClick={onClick}>
      {icon}
      <span className="nav-item__label">{label}</span>
      {/* A plugin's figure in the count's place, in its tone; the count is then left out. */}
      {status ? <NavStatus status={status} className="nav-item__status" /> : !!count && <span className="nav-item__count num">{count}</span>}
    </button>
  );
}

export function SidebarNav({ simple, personalHub, people, openTasks, schedules, narrow }: { simple: boolean; personalHub: boolean; people: boolean; openTasks: number; schedules: number; narrow: boolean }) {
  const route = useApp((s) => s.route);
  const nav = useSlot("nav");
  const home = useHome();
  const [collapsed, setCollapsed] = useState<boolean>(() => readLocal(NAV_COLLAPSED_KEY, false));
  const toggle = () => {
    setCollapsed((prev) => {
      const next = !prev;
      writeLocal(NAV_COLLAPSED_KEY, next);
      return next;
    });
  };
  if (simple && nav.length === 0 && !people) return null;
  return (
    <div className={cx("sidebar__nav", collapsed && "is-collapsed")}>
      {!collapsed && (
        <button type="button" className="sidebar__nav-toggle" aria-expanded={true} aria-label="Collapse navigation" onClick={toggle}>
          <span className="sidebar__nav-heading">Screens</span>
          <ChevronUp size={13} aria-hidden />
        </button>
      )}
      {nav.map((c) => (
        <NavItem key={`${c.plugin}/${c.id}`} label={c.label} action={c === home ? "overview" : navId(c.plugin, c.id)} icon={navIcon(c, 15)} count={c.badge} status={c.status} current={navCurrent(c, route, home, narrow)} collapsed={collapsed} onClick={() => runContribution(c)} />
      ))}
      {people && <NavItem label="Sharing" action="sharing" icon={<UsersRound size={15} />} current={route.kind === "people"} collapsed={collapsed} onClick={() => store.show({ kind: "people" })} />}
      {!simple && personalHub && (
        <NavItem
          label="Tasks"
          action="tasks"
          icon={<ListChecks size={15} />}
          count={openTasks}
          current={route.kind === "tasks" && !route.project}
          collapsed={collapsed}
          onClick={() => {
            writeLocal("tasksCalendar", false);
            store.show({ kind: "tasks" });
          }}
        />
      )}
      {!simple && personalHub && (
        <NavItem
          label="Calendar"
          action="calendar"
          icon={<CalendarDays size={15} />}
          collapsed={collapsed}
          onClick={() => {
            writeLocal("tasksCalendar", true);
            store.show({ kind: "tasks" });
          }}
        />
      )}
      {!simple && <NavItem label="Schedules" action="schedules" icon={<Clock size={15} />} count={schedules} current={(route.kind === "schedules" || route.kind === "schedule") && !route.project} collapsed={collapsed} onClick={() => store.show({ kind: "schedules" })} />}
      {collapsed && (
        <button type="button" className="sidebar__nav-toggle" aria-expanded={false} aria-label="Expand navigation" title="Expand navigation" onClick={toggle}>
          <ChevronDown size={14} aria-hidden />
        </button>
      )}
    </div>
  );
}
