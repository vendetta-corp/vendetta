// The screens beside the chats: Tasks, Calendar, Schedules and the plugins' own. Their keys stay
// bound wherever the list is; the rail and the palette list them.
import { CalendarDays, Clock, ListChecks } from "lucide-react";
import type { ReactNode } from "react";
import type { BindingId } from "../kit/keymap";
import { scheduleOn } from "../kit/schedules";
import type { UiStatus } from "../kit/ui";
import { store, useApp } from "../model/store";
import { navCurrent, navIcon, runContribution, useHome, useSlot } from "./plugin/slots";
import { useWaitingCards } from "./SecretCard";
import { useSections } from "./sections";
import { navId, useShortcut } from "./shortcuts";

/** A screen the owner can go to, with what shows beside its name. */
export interface Screen {
  id: BindingId;
  label: string;
  icon: (size: number) => ReactNode;
  count?: number;
  status?: UiStatus;
  current?: boolean;
  /** A plugin's screen, as opposed to the app's own. */
  plugin?: boolean;
  /** The home page: the palette calls it Home. */
  home?: boolean;
  /** The usage plugin's: the rail keeps it at its foot, as a gauge. */
  usage?: boolean;
  /** When the computer running this plugin is off. */
  away?: string;
  run: () => void;
}

/** How much needs the owner: the list's Needs you and the computers' own cards, the same number wherever it shows. */
export function useNeeds(): number {
  const chats = useSections("state").sections.find((section) => section.kind === "needs_you")?.count ?? 0;
  return chats + useWaitingCards().length;
}

export function openTasks() {
  store.setTasksCalendar(false);
  store.show({ kind: "tasks" });
}

export function openCalendar() {
  store.setTasksCalendar(true);
  store.show({ kind: "tasks" });
}

/** Every screen now: the plugins', then Tasks and Calendar with a personal hub, then Schedules. */
export function useScreens(): Screen[] {
  const route = useApp((s) => s.route);
  const calendar = useApp((s) => s.tasksCalendar);
  const nav = useSlot("nav");
  const home = useHome();
  const personalHub = useApp((s) => !!s.state.personalHub);
  const tasks = useApp((s) => s.tasks?.tasks.filter((t) => t.status !== "done" && t.status !== "canceled").length ?? 0);
  const schedules = useApp((s) => s.schedules?.schedules.filter(scheduleOn).length ?? 0);
  return [
    ...nav.map(
      (c): Screen => ({
        id: c === home ? "overview" : navId(c.plugin, c.id),
        label: c.label,
        icon: (size) => navIcon(c, size),
        count: c.away ? 0 : c.badge,
        status: c.status ?? (c.away ? { text: "Off", tone: "muted", dot: false } : undefined),
        current: navCurrent(c, route),
        plugin: true,
        home: c === home,
        usage: c.plugin === "usage",
        away: c.away,
        run: () => runContribution(c),
      }),
    ),
    ...(personalHub
      ? [
          { id: "tasks", label: "Tasks", icon: (size) => <ListChecks size={size} />, count: tasks, current: route.kind === "tasks" && !route.project && !calendar, run: openTasks } satisfies Screen,
          { id: "calendar", label: "Calendar", icon: (size) => <CalendarDays size={size} />, current: route.kind === "tasks" && !route.project && calendar, run: openCalendar } satisfies Screen,
        ]
      : []),
    { id: "schedules", label: "Schedules", icon: (size) => <Clock size={size} />, count: schedules, current: (route.kind === "schedules" || route.kind === "schedule") && !route.project, run: () => store.show({ kind: "schedules" }) },
  ];
}

function ScreenKey({ screen }: { screen: Screen }) {
  useShortcut(screen.id, screen.run);
  return null;
}

/** Keeps every screen's key bound while the sidebar is up. */
export function ScreenKeys({ screens }: { screens: Screen[] }) {
  return (
    <>
      {screens.map((screen) => (
        <ScreenKey key={screen.id} screen={screen} />
      ))}
    </>
  );
}
