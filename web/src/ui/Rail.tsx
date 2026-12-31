// The rail at the window's edge: the inbox, then every screen by its icon and name; the plan's usage and Settings at its foot.
import { ChartColumn, Inbox, LayoutGrid, Settings } from "lucide-react";
import { type ReactNode, useCallback, useState } from "react";
import type { BindingId } from "../kit/keymap";
import { fill, shortLimit } from "../kit/usage";
import { store, useApp } from "../model/store";
import { cx, providerName } from "./common";
import { useMasterUsage } from "./plugin/UsagePart";
import { type Screen, useNeeds, useScreens } from "./screens";
import { HintChip, runAction, useActionKey, useHint, useShortcut } from "./shortcuts";
import { UsageDialog } from "./Usage";
import { useNarrow, usePhone } from "./viewport";

/** One place to go: its icon over its name, a count or what is new beside the icon, its key in the tooltip and as a chip while Alt is held. */
function RailItem({ id, label, icon, count, dot, detail, title, current, asks = false, onClick }: {
  /** The action it runs, whose key it shows; none for what has no key. */
  id?: BindingId;
  label: string;
  icon: ReactNode;
  count?: string;
  /** Something new or asking, in its tone. */
  dot?: "ask" | "alarm";
  /** The count or status, read aloud after the name. */
  detail?: string;
  title?: string;
  current?: boolean;
  /** Its count is what needs the owner. */
  asks?: boolean;
  onClick: () => void;
}) {
  const key = useActionKey(id);
  const chip = useHint(id);
  const name = title ?? label;
  return (
    <button type="button" className={cx("rail__item", current && "is-current")} data-action={id} aria-label={detail ? `${label}, ${detail}` : label} aria-current={current ? "page" : undefined} title={key ? `${name} (${key})` : name} onClick={onClick}>
      <span className="rail__icon" aria-hidden>
        {icon}
        {dot ? <span className={cx("rail__dot", `tone-${dot}`)} /> : count && <span className={cx("rail__count num", asks && "is-asking")}>{count}</span>}
      </span>
      <span className="rail__label">{label}</span>
      {chip && <HintChip keys={chip} />}
    </button>
  );
}

function ScreenItem({ screen }: { screen: Screen }) {
  const tone = screen.status?.tone;
  // The Overview counts who needs the owner, as Inbox beside it does: said once.
  const text = screen.status?.text ?? (screen.count && !screen.home ? String(screen.count) : undefined);
  return <RailItem id={screen.id} label={screen.label} icon={screen.icon(18)} count={text} dot={tone === "ask" || tone === "alarm" ? tone : undefined} detail={text} title={text ? `${screen.label}: ${text}` : undefined} current={screen.current} onClick={screen.run} />;
}

/** Without the usage screen, the Master's plan: a dot near a limit, every limit in the tooltip and in the dialog it opens. */
function MasterUsageItem() {
  const { topic, info } = useMasterUsage();
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  if (!topic || !info?.limits.length) return null;
  const name = providerName(info.provider);
  const percent = Math.round(Math.max(...info.limits.map((limit) => limit.usedPercent)));
  const full = fill(percent);
  const every = info.limits.map((limit) => `${shortLimit(limit)} ${Math.round(limit.usedPercent)}% used`).join(", ");
  return (
    <>
      <RailItem label="Usage" icon={<ChartColumn size={18} />} dot={full === "high" ? "alarm" : full === "mid" ? "ask" : undefined} detail={full === "low" ? undefined : `${name} ${percent}%`} title={`${name} usage: ${every}`} onClick={() => setOpen(true)} />
      {open && <UsageDialog topic={topic} onClose={close} />}
    </>
  );
}

/** The chats again, from History as from any other screen. */
const showChats = () => void runAction("chats");

/** Its own tab bar takes a phone's bottom. */
export function Rail() {
  return usePhone() ? null : <Screens />;
}

function Screens() {
  const route = useApp((s) => s.route);
  const needs = useNeeds();
  const screens = useScreens();
  const usage = screens.find((screen) => screen.usage);
  const narrow = useNarrow();
  const home = screens.find((screen) => screen.home);
  // A plugin's home page has the key as a screen of its own.
  useShortcut("overview", () => store.showOverview(), !home);
  // The chats: the list, and what was open from it; with nothing open, Home beside it, unless that is all the Overview there is.
  const chats = route.kind === "topic" || route.kind === "notices" || route.kind === "log" || route.kind === "project" || (route.kind === "home" && (narrow || !!home));
  return (
    <nav className="rail" aria-label="Screens">
      <RailItem id="chats" label="Inbox" icon={<Inbox size={18} />} count={needs ? String(needs) : undefined} asks detail={needs ? `${needs} ${needs === 1 ? "needs" : "need"} you` : undefined} current={chats} onClick={showChats} />
      {home ? <ScreenItem screen={{ ...home, current: home.current || route.kind === "overview" }} /> : <RailItem id="overview" label="Overview" icon={<LayoutGrid size={18} />} current={route.kind === "overview" || (route.kind === "home" && !narrow)} onClick={() => store.showOverview()} />}
      {screens.filter((screen) => !screen.plugin).map((screen) => (
        <ScreenItem key={screen.id} screen={screen} />
      ))}
      {screens.filter((screen) => screen.plugin && screen !== home && screen !== usage).map((screen) => (
        <ScreenItem key={screen.id} screen={screen} />
      ))}
      <span className="rail__space" />
      {usage ? <ScreenItem screen={usage} /> : <MasterUsageItem />}
      <RailItem id="settings" label="Settings" icon={<Settings size={18} />} current={route.kind === "settings"} onClick={() => store.show({ kind: "settings" })} />
    </nav>
  );
}
