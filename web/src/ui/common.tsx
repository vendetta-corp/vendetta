// Shared controls: buttons, avatars, menus, dialogs, and small states.
import { Apple, BellOff, Bookmark, Cloud, Flame, Check as CheckIcon, Container, Cpu, Crown, FileCog, Folder, Laptop, Loader2, Monitor, Palette, RefreshCw, Server, Terminal, Users } from "lucide-react";
import { type ReactNode, type RefObject, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { AgentPlace, AgentSandbox, AgentState, Avatar as ChatAvatar, SandboxState } from "../kit/models";
import { stateLabel } from "../kit/models";
import { belowButton } from "../kit/press";
import { reasonText } from "../kit/projectFiles";
import { deletesIn, initials, limitResets, staleFor } from "../kit/support";
import { handSet } from "../kit/avatar";
import { clip, isManager, memberNames, memberSpoken, memberTags, teamSize } from "../kit/teams";
import { PROJECT_COLOR_NAMES, colorsByProject, managerColor, projectColor } from "../kit/colors";
import { providerName } from "../kit/usage";
import { type ReceivedShare, groupTitle } from "../kit/sharing";
import { store, useApp } from "../model/store";
import { holdFor } from "./press";
import { finePointer } from "./viewport";

export function cx(...names: (string | false | null | undefined)[]): string {
  return names.filter(Boolean).join(" ");
}

type ButtonProps = {
  children?: ReactNode;
  icon?: ReactNode;
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
  busy?: boolean;
  disabled?: boolean;
  onClick?: (event: React.MouseEvent<HTMLButtonElement>) => void;
  title?: string;
  className?: string;
  type?: "button" | "submit";
  pressed?: boolean;
  label?: string;
  id?: string;
};

export function Button({ children, icon, variant = "secondary", size = "md", busy, disabled, onClick, title, className, type = "button", pressed, label, id }: ButtonProps) {
  return (
    <button
      id={id}
      type={type}
      className={cx("btn", `btn--${variant}`, `btn--${size}`, !children && "btn--icon", busy && "is-busy", className)}
      disabled={disabled || busy}
      onClick={onClick}
      title={title ?? label}
      aria-label={label}
      aria-pressed={pressed}
      aria-busy={busy || undefined}
    >
      {busy ? <Loader2 className="spin" size={16} aria-hidden /> : icon}
      {children}
    </button>
  );
}

export function Spinner({ size = 16, label = "Loading", className }: { size?: number; label?: string; className?: string }) {
  return <Loader2 className={cx("spin", className)} size={size} role="status" aria-label={label} />;
}

export const stateTone: Record<AgentState, string> = {
  running: "live",
  idle: "ready",
  question: "ask",
  approval: "alarm",
  starting: "quiet",
  team_working: "live",
  limited: "limit",
  unknown: "quiet",
  exited: "quiet",
};

/** Vendetta's mark: "VT" at a prompt, its underscore cursor in the brand red. */
export function Logo({ size = 16 }: { size?: number }) {
  return (
    <svg className="logo" width={(size * 94) / 40} height={size} viewBox="3 12 94 40" aria-hidden>
      <path d="M4 14h10.5L22 39.5 29.5 14H40L28 50H16Z" fill="currentColor" />
      <path d="M42 14h33v9H63v27H54V23H42Z" fill="currentColor" />
      <rect x="78" y="45" width="18" height="5" fill="#ff4d5e" />
    </svg>
  );
}

/** A glyph in the state's tone: its shape says the state too. A starting agent's spins; a manager whose team works shows the team glyph. */
export function StateDot({ state, size = 10 }: { state: AgentState; size?: number }) {
  return (
    <span
      className={cx("state-dot", `tone-${stateTone[state]}`, state === "starting" && "is-starting", state === "team_working" && "is-team")}
      style={{ width: size, height: size }}
      role="img"
      aria-label={stateLabel[state]}
      title={stateLabel[state]}
    >
      {state === "team_working" && <TeamGlyph size={size} />}
    </span>
  );
}

/** The team glyph a manager whose team works shows for its state. */
function TeamGlyph({ size }: { size: number }) {
  return <Users className="state-dot__team" size={Math.max(size, 9)} fill="currentColor" strokeWidth={1.5} aria-hidden />;
}

/**
 * The chat's picture, or else its initials on a neutral tile (Master's crown),
 * with the state in a corner.
 */
export function Avatar({ name, state, master, size = 40, dim, avatar: set, team }: { name: string; state?: AgentState; master?: boolean; size?: number; dim?: boolean; avatar?: ChatAvatar; team?: boolean }) {
  const avatar = useShownPicture(set, team);
  const emoji = avatar && "emoji" in avatar ? avatar.emoji : undefined;
  const fallback = master ? <Crown size={size * 0.44} strokeWidth={1.75} /> : <span style={{ fontSize: size * 0.36 }}>{initials(name)}</span>;
  return (
    <span className={cx("avatar", master && "avatar--master", emoji && "avatar--emoji", dim && "is-dim")} style={{ width: size, height: size }} aria-hidden>
      {emoji ? (
        <span className="avatar__emoji" style={{ fontSize: size * 0.55 }}>
          {emoji}
        </span>
      ) : avatar && "image" in avatar ? (
        <AvatarImage id={avatar.image} fallback={fallback} />
      ) : (
        fallback
      )}
      {state && <StateDot state={state} size={Math.max(11, size * 0.38)} />}
    </span>
  );
}

/** The picture a chat's mark shows: the owner's, else the drawn one; a manager (`team`) keeps its team mark over a drawn one, but in Simple, which has no teams. */
function useShownPicture(avatar: ChatAvatar | undefined, team?: boolean): ChatAvatar | undefined {
  const simple = useApp((s) => s.simple);
  return team && !simple && !handSet(avatar) ? undefined : avatar;
}

/** A picture filling the circle, fetched once and cached; the initials while it loads or when it cannot be shown. */
function AvatarImage({ id, fallback }: { id: string; fallback: ReactNode }) {
  const { url } = useBlobUrl(id);
  const [broken, setBroken] = useState<string>();
  if (!url || url === broken) return fallback;
  return <img className="avatar__image" src={url} alt="" draggable={false} onError={() => setBroken(url)} />;
}

/** A muted agent's mark beside its name: nothing about it notifies the owner, but for its alerts. */
export function MutedMark({ className }: { className?: string }) {
  return (
    <span className={cx("muted-mark", className)} role="img" aria-label="Muted" title="Muted: no notifications but its alerts">
      <BellOff size={12} aria-hidden />
    </span>
  );
}

/** A kept conversation's mark beside its name: auto-delete never removes it. */
export function KeptMark({ className }: { className?: string }) {
  return (
    <span className={cx("kept-mark", className)} role="img" aria-label="Kept" title="Kept: never deleted automatically">
      <Bookmark size={12} aria-hidden />
    </span>
  );
}

/** An ephemeral conversation's mark beside its name: it goes once idle for the server's time. */
export function EphemeralMark({ className }: { className?: string }) {
  return (
    <span className={cx("ephemeral-mark", className)} role="img" aria-label="Ephemeral" title="Ephemeral: deleted after a while idle">
      <Flame size={12} aria-hidden />
    </span>
  );
}

/** What a chat waiting to reload for new tools says: plain words in Simple, when it happens in Advanced. */
export function reloadWords(simple: boolean): { label: string; title: string } {
  return simple
    ? { label: "Updating tools", title: "Updating tools: new tools arrive once it finishes what it is doing" }
    : { label: "Updating tools when idle", title: "Updating tools when idle: its session reloads for the new tools it was given" };
}

/** A chat whose session reloads for new tools once it is idle: a quiet mark beside its name, never a state of its own; with `words`, it says so. */
export function ReloadMark({ words = false, className }: { words?: boolean; className?: string }) {
  const simple = useApp((s) => s.simple);
  const { label, title } = reloadWords(simple);
  if (words)
    return (
      <span className={cx("reload-mark", "reload-mark--words", className)} title={title}>
        <RefreshCw size={11} aria-hidden />
        {label}
      </span>
    );
  return (
    <span className={cx("reload-mark", className)} role="img" aria-label={label} title={title}>
      <RefreshCw size={12} aria-hidden />
    </span>
  );
}

/** The Manager tag after a manager's name, wherever it shows. */
export function ManagerTag({ className, title = "Manager: it has a team", color }: { className?: string; title?: string; color?: number }) {
  return (
    <span className={cx("team-tag", "team-tag--manager", className, ...colored(color))} style={colorStyle(color)} title={title}>
      <Users size={11} className="team-tag__glyph" fill="currentColor" strokeWidth={1.5} aria-hidden />
      <span className="team-tag__word">Manager</span>
    </span>
  );
}

/** How long a member's reference names its manager; shorter when it names two. */
const MEMBER_REFERENCE = 18;
const MEMBER_REFERENCE_OF_TWO = 14;

/** Where the last press went down, before a touch screen moves it onto something it can press. */
let pressedAt: { x: number; y: number } | undefined;
if (typeof window !== "undefined") window.addEventListener("pointerdown", (e) => (pressedAt = { x: e.clientX, y: e.clientY }), true);

/** Whether a point lies on a member tag's drawn glyph or names: its separator and the room around them are the row's. */
function onDrawnTag(tag: HTMLElement, point: { x: number; y: number }): boolean {
  return [...tag.querySelectorAll(".team-tag__glyph, .team-tag__names")].some((part) => {
    const r = part.getBoundingClientRect();
    return point.x >= r.left && point.x <= r.right && point.y >= r.top && point.y <= r.bottom;
  });
}

/**
 * A member's reference after its name, away from its managers, as on iOS: the
 * team glyph in the first one's colour, "also" beneath another of them, the
 * first two names and how many more; read as "Managed by" or "Also managed by"
 * with every name. `link` makes each name open that manager's chat.
 */
export function MemberTag({ tags, also = false, opens = false, member, className, color }: { tags: [string, string][]; also?: boolean; opens?: boolean; member?: string; className?: string; color?: number }) {
  const menu = useMenu();
  const names = tags.map(([, name]) => name);
  const says = memberSpoken(names, also);
  const limit = tags.length > 1 ? MEMBER_REFERENCE_OF_TWO : MEMBER_REFERENCE;
  // One manager's chat at a tap; several from a short list of their names. Inside a row's link, never the row's.
  const open = (event: React.MouseEvent<HTMLElement> | React.KeyboardEvent<HTMLElement>) => {
    // A press beside the drawn tag, or one a touch screen moved onto it, is the row's.
    if ("clientX" in event && event.detail > 0 && !onDrawnTag(event.currentTarget, pressedAt ?? { x: event.clientX, y: event.clientY })) return;
    event.preventDefault();
    event.stopPropagation();
    if (tags.length === 1) store.show({ kind: "topic", topic: tags[0][0] });
    else {
      // One layer: a confirmation still showing would cover the menu.
      if (store.toast && !store.toast.error && !store.toast.warning) store.dismissToast();
      const box = event.currentTarget.getBoundingClientRect();
      menu.openAt({ x: box.left, y: box.bottom + 4 });
    }
  };
  const editable = useApp((s) => {
    const t = member ? s.state.topics[member] : undefined;
    return !!t && !t.master && !t.declared && !t.shared && !s.simple;
  });
  const content = (
    <>
      <Users size={11} className="team-tag__glyph" fill="currentColor" strokeWidth={1.5} aria-hidden />
      <span className="team-tag__names" aria-hidden>
        {memberNames(names, also, limit)}
      </span>
      <span className="visually-hidden">{says}</span>
    </>
  );
  const classes = cx("team-tag", "team-tag--member", also && "team-also", opens && "is-opening", className, ...colored(color));
  if (!opens)
    return (
      <span className={classes} style={colorStyle(color)} title={says}>
        {content}
      </span>
    );
  return (
    <>
      <span
        className={classes}
        style={colorStyle(color)}
        role="button"
        tabIndex={0}
        aria-haspopup={tags.length > 1 ? "menu" : undefined}
        onClick={open}
        onPointerDown={(e) => onDrawnTag(e.currentTarget, { x: e.clientX, y: e.clientY }) && e.stopPropagation()}
        onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && open(e)}
      >
        {content}
      </span>
      {menu.at && (
        <Menu
          at={menu.at}
          onClose={menu.close}
          title="Open a Manager's Chat"
          items={[
            ...tags.map(([id, name]): MenuItem => ({ label: name, onSelect: () => store.show({ kind: "topic", topic: id }) })),
            ...(editable && member ? [separator, { label: "Managers…", icon: <Users size={15} aria-hidden />, onSelect: () => store.editManagers(member) }] : []),
          ]}
        />
      )}
    </>
  );
}

/**
 * A chat's team tags after its name: Manager on a manager; on a member, a
 * sub-manager too, its managers' names, each but `under`, the manager its row is
 * drawn beneath, where those read "also". `opens` makes the names open a
 * manager's chat, as everywhere but a picker. `part` draws only one of
 * them, for a row that puts the member tags on their own line.
 */
export function TeamTags({ topic, under, opens = false, part, className }: { topic?: string; under?: string; opens?: boolean; part?: "manager" | "member"; className?: string }) {
  const simple = useApp((s) => s.simple);
  const manager = useApp((s) => isManager(topic ? s.state.topics[topic] : undefined));
  const size = useApp((s) => (manager && topic ? teamSize(s.state, topic) : 0));
  // As one string, so the selector's value stays the same between renders.
  const leads = useApp((s) => memberTags(s.state, topic, under).map((t) => `${t.id}\t${t.name}`).join("\n"));
  const own = useManagerColor(manager ? topic : undefined);
  // Simple mode has no teams to show.
  if (simple) return null;
  const managerTag = manager && part !== "member" ? <ManagerTag className={className} color={own} title={`Manager of ${size} agent${size === 1 ? "" : "s"}`} /> : null;
  const tags = leads ? leads.split("\n").map((line) => line.split("\t") as [string, string]) : [];
  // A sub-manager wears both: Manager, and its managers' names where it is not beneath them.
  const memberChip = tags.length && part !== "manager" ? <MemberTagOf tags={tags} also={!!under} opens={opens} member={topic} className={className} /> : null;
  return managerTag && memberChip ? (
    <>
      {managerTag}
      {memberChip}
    </>
  ) : (
    managerTag ?? memberChip
  );
}

/**
 * On a member's row at the top of its own project, in place of its member tag:
 * "Managed by" its manager in another project, the team glyph in the manager's
 * colour; a press opens the manager's chat.
 */
export function ManagedByTag({ manager, className }: { manager: string; className?: string }) {
  const name = useApp((s) => s.state.topics[manager]?.title.trim() ?? "");
  const color = useManagerColor(manager);
  if (!name) return null;
  const open = (event: React.MouseEvent<HTMLElement> | React.KeyboardEvent<HTMLElement>) => {
    // A press beside the drawn tag, or one a touch screen moved onto it, is the row's.
    if ("clientX" in event && event.detail > 0 && !onDrawnTag(event.currentTarget, pressedAt ?? { x: event.clientX, y: event.clientY })) return;
    event.preventDefault();
    event.stopPropagation();
    store.show({ kind: "topic", topic: manager });
  };
  return (
    <span
      className={cx("team-tag", "team-tag--member", "managed-by", "is-opening", className, ...colored(color))}
      style={colorStyle(color)}
      role="button"
      tabIndex={0}
      title={`Managed by ${name}`}
      aria-label={`Managed by ${name}`}
      data-testid="managed-by"
      onClick={open}
      onPointerDown={(e) => onDrawnTag(e.currentTarget, { x: e.clientX, y: e.clientY }) && e.stopPropagation()}
      onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && open(e)}
    >
      <Users size={11} className="team-tag__glyph" fill="currentColor" strokeWidth={1.5} aria-hidden />
      <span className="team-tag__names" aria-hidden>
        Managed by {clip(name, MEMBER_REFERENCE)}
      </span>
    </span>
  );
}

/** On a member's row beneath a manager in another project: the member's own project, after its colour's bar. */
export function ElsewhereTag({ topic, className }: { topic: string; className?: string }) {
  const project = useApp((s) => {
    const group = s.state.topics[topic]?.group;
    return group && s.state.groups[group] ? groupTitle(s.state.groups[group]) : "Other";
  });
  return (
    <span className={cx("team-tag", "elsewhere-tag", className)} title={`Runs in ${project}`} role="img" aria-label={`In ${project}`} data-testid="elsewhere-project">
      <ProjectBar project={project} small />
      <span className="team-tag__names" aria-hidden>
        {clip(project, MEMBER_REFERENCE)}
      </span>
    </span>
  );
}

function MemberTagOf(props: { tags: [string, string][]; also: boolean; opens: boolean; member?: string; className?: string }) {
  const color = useManagerColor(props.tags[0][0]);
  return <MemberTag {...props} color={color} />;
}

const SANDBOX_DOWN: Record<Exclude<SandboxState, "running">, string> = {
  stopped: "stopped",
  unreachable: "unreachable",
  unavailable: "unavailable",
  updating: "updating",
};
const SANDBOX_TITLE: Record<SandboxState, string> = {
  running: "runs in this project's sandbox",
  stopped: "its sandbox is stopped: resuming the conversation starts it",
  unreachable: "its sandbox is out of reach: the state shown is the last one reported, and it takes no input until the sandbox is back",
  unavailable: "the container runtime cannot be used",
  updating: "its sandbox is being updated to Vendetta's new version: it takes input again once it runs",
};

/** The worker an agent, or a project's agents, run on, while chats run on more than one. */
export function WorkerMark({ names, unreachable, className, symbol = true }: { names: string[]; unreachable?: boolean; className?: string; symbol?: boolean }) {
  if (!names.length) return null;
  const list = names.join(", ");
  return (
    <span className={cx("worker-mark", unreachable && "is-down", className)} title={unreachable ? `Runs on ${list}, which can't be reached now` : `Runs on ${list}`} aria-label={`On ${list}${unreachable ? ", unreachable" : ""}`} role="img">
      {symbol && <Server size={12} aria-hidden />}
      <span className="worker-mark__name">{list}</span>
      {unreachable && <span className="sandbox-mark__state">unreachable</span>}
    </span>
  );
}

const WORKER_GLYPHS: Record<string, typeof Server> = { linux: Terminal, apple: Apple, desktop: Monitor, laptop: Laptop, server: Server, "raspberry-pi": Cpu, cloud: Cloud };

/** A worker's icon as the kit names it (`workerIcon`): a built-in one's glyph, or the owner's emoji. */
export function WorkerGlyph({ icon, size = 12 }: { icon: string; size?: number }) {
  const Glyph = WORKER_GLYPHS[icon];
  return Glyph ? <Glyph size={size} aria-hidden /> : <span className="worker-glyph__emoji" style={{ fontSize: size }} aria-hidden>{icon}</span>;
}

/** The worker a chat runs on, at a glance by its icon; hovering names it. */
export function WorkerIcon({ worker, size = 12, className }: { worker: { id: string; name: string }; size?: number; className?: string }) {
  const icon = useApp((s) => s.workerIconOf(worker.id));
  return (
    <span className={cx("worker-icon", className)} title={worker.name} aria-label={`Worker ${worker.name}`} role="img" data-icon={icon} data-worker={worker.name}>
      <WorkerGlyph icon={icon} size={size} />
    </span>
  );
}

/** Where an agent runs (#381), quietly: a rack and its worker's name, or a box and its sandbox's (`arch`, `arch/home`). */
export function PlaceMark({ place, className, symbol = true }: { place: AgentPlace; className?: string; symbol?: boolean }) {
  const Icon = place.sandbox ? Container : Server;
  return (
    <span className={cx("place-mark", className)} title={`Runs on ${place.full}`} aria-label={`On ${place.full}`} role="img" data-place={place.short}>
      {symbol && <Icon size={12} aria-hidden />}
      <span className="place-mark__name">{place.short}</span>
    </span>
  );
}

/** An agent in a project sandbox: the sandbox's name, and its state when it is not running, dimmed. */
export function SandboxMark({ sandbox, className, named = true }: { sandbox?: AgentSandbox; className?: string; named?: boolean }) {
  if (!sandbox) return null;
  const down = sandbox.state === "running" ? undefined : SANDBOX_DOWN[sandbox.state];
  return (
    <span className={cx("sandbox-mark", down && "is-down", className)} title={`Sandbox ${sandbox.name}: ${SANDBOX_TITLE[sandbox.state]}`} aria-label={`Sandbox ${sandbox.name}${down ? `, ${down}` : ""}`} role="img">
      <Container size={12} aria-hidden />
      {named && <span className="sandbox-mark__name">{sandbox.name}</span>}
      {down && <span className="sandbox-mark__state">{down}</span>}
    </span>
  );
}

/**
 * An agent its project's vendetta.toml declares: an icon, and "paused" or
 * "failed" while it waits for the owner's Start, or "idle stopped" until a
 * prompt starts it. Failure alone takes colour.
 */
export function DeclaredMark({ declared, state, reason, className }: { declared?: { paused: boolean; idle_stopped?: boolean; failed?: string }; state?: string; reason?: string; className?: string }) {
  if (!declared && !state) return null;
  const shown = state ?? (declared?.failed ? "failed" : declared?.paused ? "paused" : declared?.idle_stopped ? "idle_stopped" : undefined);
  const why = reasonText(reason ?? declared?.failed);
  const title = `Declared in its project’s vendetta.toml: it always runs, a stop pauses it${shown === "paused" ? ". Paused: Start runs it again" : shown === "idle_stopped" ? ". Stopped while idle: a prompt, schedule, or team update starts it again" : shown === "failed" ? `. Failed${why ? `: ${why}` : ""}. Start runs it again` : ""}`;
  return (
    <span className={cx("team-tag", "declared-mark", shown === "failed" && "is-failed", className)} title={title} role="img" aria-label={`Declared in vendetta.toml${shown && shown !== "running" ? `, ${shown.replace("_", " ")}` : ""}`}>
      <FileCog size={12} aria-hidden />
      {shown && shown !== "running" && <span className="declared-mark__state">{shown.replace("_", " ")}</span>}
    </span>
  );
}

/** When auto-delete removes a stopped conversation, where its state shows; nothing for one it keeps. */
export function DeletesIn({ deletesMs, className }: { deletesMs?: number; className?: string }) {
  const simple = useApp((s) => s.simple);
  const text = deletesIn(deletesMs);
  // Simple mode leaves auto-delete's countdown to Advanced.
  if (!text || simple) return null;
  return (
    <span className={cx("deletes-in", className)} title={`Vendetta deletes this conversation ${new Date(deletesMs!).toLocaleString()}; its files stay. Keep it to stop that.`}>
      {text}
    </span>
  );
}

/** How long an agent's status has gone unreported, where its state shows; nothing while it is reported. */
export function StaleFor({ staleMs, className }: { staleMs?: number; className?: string }) {
  const text = staleFor(staleMs);
  if (!text) return null;
  return (
    <span className={cx("stale-for", className)} title={`Its status was last reported ${new Date(staleMs!).toLocaleString()}.`}>
      {text}
    </span>
  );
}

/** The time now, again every `every` ms while `on`: for words that count down. */
function useClock(every: number, on: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(timer);
  }, [every, on]);
  return now;
}

/**
 * A limited chat's state as its row and header say it: "Usage limit · Resets in 2h 10m", the
 * reset words counting down each half minute; "Usage limit" alone while the reset time is unknown.
 */
export function LimitedWords({ resetsMs }: { resetsMs?: number }) {
  const now = useClock(30_000, resetsMs !== undefined);
  const resets = limitResets(resetsMs, now);
  return (
    <span title={resetsMs !== undefined ? `Its provider’s usage limit resets ${new Date(resetsMs).toLocaleString()}.` : "Its provider’s usage limit is reached."}>
      {stateLabel.limited}
      {resets && <span className="limit-resets"> · {resets}</span>}
    </span>
  );
}

/** Unread messages; a muted chat's own count is drawn quiet, and never joins a total. */
export function UnreadBadge({ count, muted = false }: { count: number; muted?: boolean }) {
  if (!count) return null;
  return (
    <span className={cx("badge", muted && "is-muted")} data-count={count} aria-label={`${count} unread${muted ? ", muted" : ""}`}>
      {count > 99 ? "99+" : count}
    </span>
  );
}

export function Empty({ icon, title, children, action }: { icon?: ReactNode; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      {icon && <div className="empty__icon">{icon}</div>}
      <h3>{title}</h3>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

/** Placeholder rows while a list loads; with a label, it is announced as loading. */
export function SkeletonRows({ count = 4, label }: { count?: number; label?: string }) {
  return (
    <div className="skeletons" role={label ? "status" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
      {Array.from({ length: count }, (_, i) => (
        <div className="skeleton-row" key={i}>
          <span className="skeleton skeleton--circle" />
          <span className="skeleton-lines">
            <span className="skeleton" style={{ width: "40%" }} />
            <span className="skeleton" style={{ width: "70%" }} />
          </span>
        </div>
      ))}
    </div>
  );
}

export function Segmented<T extends string>({ value, options, onChange, label, size = "md", disabled }: { value: T; options: { value: T; label: ReactNode; title?: string; disabled?: boolean }[]; onChange: (value: T) => void; label: string; size?: "sm" | "md"; disabled?: boolean }) {
  return (
    <div className={cx("segmented", `segmented--${size}`)} role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <button
          type="button"
          key={option.value}
          role="radio"
          aria-checked={option.value === value}
          className={cx("segmented__option", option.value === value && "is-on")}
          disabled={disabled || option.disabled}
          onClick={() => onChange(option.value)}
          title={option.title}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

/** A number set one step at a time, as iOS's Stepper: its label, the value in mono, − and +. */
export function Stepper({ label, value, min, max, step = 1, unit, onChange, id }: { label: string; value: number; min: number; max: number; step?: number; unit?: string; onChange: (value: number) => void; id?: string }) {
  const shown = unit ? `${value} ${unit}` : String(value);
  return (
    <div className="stepper" id={id} role="group" aria-label={label}>
      <span className="stepper__label">{label}</span>
      <span className="stepper__value" aria-live="polite">
        {shown}
      </span>
      <span className="stepper__buttons">
        <button type="button" className="stepper__button" aria-label={`Less ${label.toLowerCase()}`} disabled={value - step < min} onClick={() => onChange(Math.max(min, value - step))}>
          −
        </button>
        <button type="button" className="stepper__button" aria-label={`More ${label.toLowerCase()}`} disabled={value + step > max} onClick={() => onChange(Math.min(max, value + step))}>
          +
        </button>
      </span>
    </div>
  );
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (value: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" aria-checked={checked} aria-label={label} className={cx("switch", checked && "is-on")} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="switch__thumb" />
    </button>
  );
}

/** A modal dialog on the platform's own `<dialog>`: focus is trapped and Escape closes it. */
export function Dialog({
  title,
  onClose,
  children,
  footer,
  wide,
  className,
  closeLabel = "Close",
  dismissable = true,
  actions,
}: {
  title: ReactNode;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  wide?: boolean | "full";
  className?: string;
  closeLabel?: string;
  dismissable?: boolean;
  /** Controls in the header, before the close button. */
  actions?: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    // A tap opened it: the sheet holds the focus, not its first button or a field the keyboard would cover it for.
    if (dialog && !finePointer() && !(document.activeElement instanceof HTMLInputElement || document.activeElement instanceof HTMLTextAreaElement)) dialog.querySelector<HTMLElement>(".dialog__frame")?.focus();
  }, []);
  return createPortal(
    <dialog
      ref={ref}
      aria-labelledby={heading}
      className={cx("dialog", wide === "full" ? "dialog--full" : wide && "dialog--wide", className)}
      onCancel={(event) => {
        event.preventDefault();
        if (dismissable) onClose();
      }}
      onClick={(event) => {
        if (event.target === ref.current && dismissable) onClose();
      }}
    >
      <div className="dialog__frame" tabIndex={-1}>
        <header className="dialog__head">
          <h2 id={heading}>{title}</h2>
          {actions && <div className="dialog__actions">{actions}</div>}
          {dismissable && <Button variant="ghost" size="sm" label={closeLabel} icon={<CloseGlyph />} onClick={onClose} />}
        </header>
        <div className="dialog__body">{children}</div>
        {footer && <footer className="dialog__foot">{footer}</footer>}
      </div>
    </dialog>,
    document.body,
  );
}

function CloseGlyph() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden>
      <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
    </svg>
  );
}

export interface Confirmation {
  title: string;
  message?: ReactNode;
  /** What the action affects, listed above the message. */
  items?: string[];
  confirm: string;
  danger?: boolean;
  /** A text field whose value the confirmation passes on, such as a new name. */
  field?: { label: string; value: string };
  onConfirm: (value: string) => void;
}

export function ConfirmDialog({ confirmation, onClose }: { confirmation: Confirmation; onClose: () => void }) {
  const [value, setValue] = useState(confirmation.field?.value ?? "");
  const confirm = () => {
    onClose();
    confirmation.onConfirm(value);
  };
  return (
    <Dialog
      title={confirmation.title}
      onClose={onClose}
      className="dialog--confirm"
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant={confirmation.danger ? "danger" : "primary"} onClick={confirm}>
            {confirmation.confirm}
          </Button>
        </>
      }
    >
      {confirmation.field && (
        <label className="field">
          <span className="field__label">{confirmation.field.label}</span>
          <input value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => e.key === "Enter" && confirm()} autoFocus spellCheck={false} autoComplete="off" />
        </label>
      )}
      {confirmation.items && (
        <ul className="confirm__items">
          {confirmation.items.map((item, index) => (
            <li key={index}>{item}</li>
          ))}
        </ul>
      )}
      {confirmation.message && <p className="muted">{confirmation.message}</p>}
    </Dialog>
  );
}

export interface MenuItem {
  label: string;
  icon?: ReactNode;
  onSelect?: () => void;
  danger?: boolean;
  disabled?: boolean;
  checked?: boolean;
  items?: MenuItem[];
  separator?: boolean;
  hint?: string;
  /** A quiet line under its label: why it cannot be picked, say. */
  detail?: string;
  /** One of a set to choose from: shown as chosen or not, its own icon kept. */
  selected?: boolean;
}

export const separator: MenuItem = { label: "", separator: true };

/** A menu at a point: opened by a button, a right-click, or the keyboard. */
/** `within` is where it goes instead of the page, such as the modal dialog its button is in. */
export function Menu({ items, at, onClose, side, anchor, within, title }: { items: MenuItem[]; at: { x: number; y: number }; onClose: () => void; side?: ReactNode; anchor?: RefObject<HTMLElement | null>; within?: Element | null; title?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(at);
  const [open, setOpen] = useState<string | null>(null);
  // Opened on an element, it moves with it, as a reply arriving moves a message, and stays on screen.
  useEffect(() => {
    const element = anchor?.current;
    if (!element) return;
    const start = element.getBoundingClientRect().top;
    let frame = requestAnimationFrame(function follow() {
      const menu = ref.current;
      if (menu) {
        const top = parseFloat(menu.style.top) || 0;
        const height = menu.getBoundingClientRect().height;
        const wanted = top + element.getBoundingClientRect().top - start;
        const shift = Math.max(8, Math.min(wanted, window.innerHeight - height - 8)) - top;
        menu.style.translate = shift ? `0 ${shift}px` : "";
      }
      frame = requestAnimationFrame(follow);
    });
    return () => cancelAnimationFrame(frame);
  }, [anchor]);
  useLayoutEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    const rect = menu.getBoundingClientRect();
    setPosition({
      x: Math.max(8, Math.min(at.x, window.innerWidth - rect.width - 8)),
      y: Math.max(8, Math.min(at.y, window.innerHeight - rect.height - 8)),
    });
    menu.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }, [at, open]);
  useEffect(() => {
    const away = (event: Event) => {
      if (ref.current && !ref.current.contains(event.target as Node)) onClose();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // The menu's Escape, never also the dialog's under it.
        event.preventDefault();
        onClose();
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
      }
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);
  const render = (list: MenuItem[], depth = 0) =>
    list.map((item, index) =>
      item.separator ? (
        <hr key={`s${depth}-${index}`} className="menu__rule" />
      ) : (
        <div key={`${depth}-${item.label}`}>
          <button
            type="button"
            role={item.selected === undefined ? "menuitem" : "menuitemradio"}
            aria-checked={item.selected}
            className={cx("menu__item", item.danger && "is-danger", depth > 0 && "is-nested", item.selected && "is-selected")}
            disabled={item.disabled}
            aria-expanded={item.items ? open === item.label : undefined}
            onClick={() => {
              if (item.items) {
                setOpen(open === item.label ? null : item.label);
                return;
              }
              onClose();
              item.onSelect?.();
            }}
          >
            <span className="menu__icon">{item.checked ? <Check /> : item.icon}</span>
            <span className="menu__label">
              {item.label}
              {item.detail && <span className="menu__detail">{item.detail}</span>}
            </span>
            {item.hint && <kbd className="menu__hint">{item.hint}</kbd>}
            {item.items && <span className="menu__more" aria-hidden>{open === item.label ? "–" : "+"}</span>}
          </button>
          {item.items && open === item.label && <div className="menu__sub">{render(item.items, depth + 1)}</div>}
        </div>
      ),
    );
  return createPortal(
    <div className={cx("menu-layer", !!side && "has-side")} style={{ left: position.x, top: position.y }} ref={ref}>
      <div className="menu" role="menu" aria-label={title}>
        {title && (
          <div className="menu__title" aria-hidden>
            {title}
          </div>
        )}
        {render(items)}
      </div>
      {side && <div className="menu-side">{side}</div>}
    </div>,
    within ?? document.body,
  );
}

function Check() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden>
      <path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Open state for a menu at a point, with handlers for buttons, right-clicks, and held presses. */
export function useMenu() {
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const close = useCallback(() => setAt(null), []);
  const fromButton = useCallback((event: React.MouseEvent<HTMLElement>) => {
    event.stopPropagation();
    const rect = event.currentTarget.getBoundingClientRect();
    setAt((current) => (current ? null : belowButton(rect)));
  }, []);
  const fromContext = useCallback((event: React.MouseEvent) => {
    event.preventDefault();
    setAt({ x: event.clientX, y: event.clientY });
  }, []);
  const openAt = useCallback((point: { x: number; y: number }) => setAt({ x: point.x, y: point.y }), []);
  const fromHold = useMemo(() => holdFor(openAt), [openAt]);
  return { at, close, fromButton, fromContext, fromHold, openAt, open: !!at };
}

/** An attachment's object URL, downloaded once and cached in this browser. */
export function useBlobUrl(id: string | undefined): { url?: string; done: boolean } {
  const online = useOnline();
  // Given up, it fetches again when the store offers it: a picture that failed while a worker restarted shows without a reload.
  const round = useApp((s) => (id ? (s.fetchRounds.get(id) ?? 0) : 0));
  const [result, setResult] = useState<{ id?: string; url?: string; done: boolean }>(() => ({ id, url: id ? store.blobs.url(id) : undefined, done: !!(id && store.blobs.url(id)) }));
  useEffect(() => {
    if (!id) return;
    let alive = true;
    const cached = store.blobs.url(id);
    if (cached) {
      setResult({ id, url: cached, done: true });
      return;
    }
    setResult({ id, done: false });
    // Offline, it keeps loading until the connection returns.
    if (!online) return;
    void (async () => {
      // A chat opened while reconnecting asks too early, and one refused fetch fails every pending one.
      for (const pause of [0, 1, 3]) {
        await new Promise((resolve) => setTimeout(resolve, pause * 1000));
        if (!alive) return;
        const url = await store.blobUrl(id);
        if (url) return alive && setResult({ id, url, done: true });
      }
      if (!alive) return;
      setResult({ id, done: true });
      store.gaveUpFetch(id);
    })();
    return () => {
      alive = false;
    };
  }, [id, online, round]);
  return result.id === id ? result : { done: false };
}

function useOnline(): boolean {
  const [online, setOnline] = useState(store.isOnline);
  useEffect(() => store.subscribe(() => setOnline(store.isOnline)), []);
  return online;
}

export const isMac = /Mac|iPhone|iPad/.test(navigator.platform);
export const mod = isMac ? "⌘" : "Ctrl";

// MARK: Colour: projects' colours and managers' own (COLOR-DECISIONS.md)

const noColors = new Map<string, number>();
const colorsOf = new WeakMap<object, { received?: readonly ReceivedShare[]; map: Map<string, number> }>();

/** Each project's colour index, by the name the lists give it, a shared project's included. */
export function useBoardColors(): Map<string, number> {
  return useApp((s) => {
    const colors = s.projectColors;
    if (!colors) return noColors;
    const received = s.state.shares?.received;
    let held = colorsOf.get(colors);
    if (!held || held.received !== received) colorsOf.set(colors, (held = { received, map: colorsByProject(colors, received) }));
    return held.map;
  });
}

/** What `canvas_color` names for a project's group: its own name, or a shared one's name and sharer's person; none while that is unknown. */
export function useColorTarget(group?: { id: string; name: string; sharedBy?: string }, title?: string): { project: string; person?: string } | undefined {
  const share = useApp((s) => (group?.sharedBy ? s.state.shares?.received.find((r) => r.group === group.id) : undefined));
  if (!group?.sharedBy) return { project: group?.name ?? title ?? "" };
  return share ? { project: share.project, person: share.person } : undefined;
}

/** Whether the theme shows dark, following the system unless Settings pick one. */
export function useDark(): boolean {
  const appearance = useApp((s) => s.appearance);
  const [system, setSystem] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)");
    const change = () => setSystem(query.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  return appearance === "system" ? system : appearance === "dark";
}

/** The 12 project colours as named swatches, `current` ticked; picking another calls `pick` with it. */
export function colorItems(current: number | undefined, dark: boolean, pick: (color: number) => void): MenuItem[] {
  return PROJECT_COLOR_NAMES.map((name, index) => ({
    label: name,
    icon: (
      <span className="swatch-dot" style={{ "--swatch": projectColor(index, dark) } as React.CSSProperties} aria-hidden>
        {index === current && <CheckIcon size={11} strokeWidth={3} />}
      </span>
    ),
    selected: index === current,
    onSelect: () => {
      if (index !== current) pick(index);
    },
  }));
}

/** A project's Color submenu for its menus, applied at once; a shared project's with its sharer's person. */
export function projectColorItem(target: { project: string; person?: string }, current: number | undefined, dark: boolean): MenuItem {
  return { label: "Color", icon: <Palette size={15} />, items: colorItems(current, dark, (color) => void store.setProjectColor(target.project, color, target.person)) };
}

/** A project's board colour index; none until the board has given it one. */
export function useProjectColor(project?: string): number | undefined {
  const colors = useBoardColors();
  return project === undefined ? undefined : colors.get(project);
}

/** A manager's own colour index, from its chat id, apart from its project's; always there for a chat. */
export function useManagerColor(topic?: string): number | undefined {
  const colors = useBoardColors();
  const project = useApp((s) => {
    const group = topic ? s.state.topics[topic]?.group : undefined;
    return group && s.state.groups[group] ? groupTitle(s.state.groups[group]) : undefined;
  });
  return topic ? managerColor(topic, project === undefined ? undefined : colors.get(project)) : undefined;
}

/** The class that draws an element in a palette colour, through `--pc`, in either theme. */
export function colored(color?: number): string[] {
  return color === undefined ? [] : ["has-pc"];
}

/** A palette colour for CSS: both themes' values, which `.has-pc` picks between. */
export function colorStyle(color?: number): React.CSSProperties | undefined {
  return color === undefined ? undefined : ({ "--pc-l": projectColor(color, false), "--pc-d": projectColor(color, true) } as React.CSSProperties);
}

/** A short bar in a project's colour before its name; grey while the board has not given it one. */
export function ProjectBar({ project, small = false, className }: { project?: string; small?: boolean; className?: string }) {
  const color = useProjectColor(project);
  return <span className={cx("q-pbar", small && "is-small", className, ...colored(color))} style={colorStyle(color)} aria-hidden />;
}

/** A project's mark: a folder in its colour on a tile tinted with it; grey with no colour known. */
export function ProjectTile({ project, state, className }: { project: string; state?: AgentState; className?: string }) {
  const color = useProjectColor(project);
  return (
    <RowMark state={state} className={cx("q-tile", className, ...colored(color))} style={colorStyle(color)} icon={<Folder size={16} fill="currentColor" strokeWidth={1.5} />} />
  );
}

/** A manager's mark: the team glyph in its colour on a tile tinted with it, its state at the corner. */
export function ManagerMark({ topic, state, dim }: { topic: string; state?: AgentState; dim?: boolean }) {
  const color = useManagerColor(topic);
  return (
    <RowMark state={state} dim={dim} className={cx("q-tile", "manager-mark", ...colored(color))} style={colorStyle(color)} icon={<Users size={16} fill="currentColor" strokeWidth={1.5} />} />
  );
}

/** A harness's declared name; an id no harness has as itself. */
export { providerName };

/** A harness's logo as an image: its dark variant on a dark page when it has one; none for an id no harness has or one without a logo. */
function useHarnessLogo(provider: string): { light?: string; dark?: string } {
  const logo = useApp((s) => s.harnesses.find((h) => h.id === provider)?.logo);
  const light = useBlobUrl(logo?.svg).url;
  const dark = useBlobUrl(logo?.svg_dark ?? undefined).url;
  return { light, dark };
}

/** A harness as its declared logo, drawn as an image from a blob URL; the generic agent icon for an id no harness has, one without a logo, or while it loads. Its name is the label. */
export function ProviderIcon({ provider, size = 12, className, decorative }: { provider: string; size?: number; className?: string; decorative?: boolean }) {
  // Read here so a new harness list renames it.
  useApp((s) => s.harnesses);
  const { light, dark } = useHarnessLogo(provider);
  const name = providerName(provider);
  // Beside its name, it is the name's picture alone.
  const named = decorative ? { "aria-hidden": true } : { role: "img", "aria-label": name, title: name };
  return (
    <span className={cx("provider-icon", className)} {...named} data-provider={light ? provider : undefined}>
      {light ? (
        <>
          <img src={light} width={size} height={size} alt="" draggable={false} className={cx("provider-icon__logo", dark && "is-light")} />
          {dark && <img src={dark} width={size} height={size} alt="" draggable={false} className="provider-icon__logo is-dark" />}
        </>
      ) : (
        <Cpu size={size} strokeWidth={2} aria-hidden className="provider-icon__generic" />
      )}
    </span>
  );
}

// MARK: Quiet: the redesign's primitives (REDESIGN-SPEC.md), named as iOS's Quiet.swift names them; styles in quiet.css.

/** The state as its shape in its tone. `mono` greys it, but for the states that need the owner. */
export function StateGlyph({ state, size = 10, mono = false }: { state: AgentState; size?: number; mono?: boolean }) {
  return (
    <span
      className={cx("state-dot", `tone-${stateTone[state]}`, state === "starting" && "is-starting", state === "team_working" && "is-team", mono && "is-mono")}
      style={{ width: size, height: size, "--glyph": `${size}px` } as React.CSSProperties}
      role="img"
      aria-label={stateLabel[state]}
      title={stateLabel[state]}
    >
      {state === "team_working" && <TeamGlyph size={size} />}
    </span>
  );
}

export interface StateCount {
  state: AgentState;
  count: number;
}

/** Mono numbers beside their glyphs, both in the state's tone; exited stays grey. */
export function GlyphCounts({ counts, label }: { counts: StateCount[]; label?: string }) {
  const shown = counts.filter((c) => c.count > 0);
  if (!shown.length) return null;
  return (
    <span className="q-counts" role="img" aria-label={label ?? shown.map((c) => `${c.count} ${stateLabel[c.state].toLowerCase()}`).join(", ")}>
      {shown.map((c) => (
        <span key={c.state} className={cx("q-counts__item", `tone-${stateTone[c.state]}`)} aria-hidden>
          {c.count}
          <StateGlyph state={c.state} size={9} />
        </span>
      ))}
    </span>
  );
}

/** A quiet section heading: room above, a small semibold label, counts and a menu at the end, and a hairline beneath. */
export function SectionLabel({ title, counts, children, className, as: Tag = "h2" }: { title: ReactNode; counts?: StateCount[]; children?: ReactNode; className?: string; as?: "h2" | "h3" | "div" }) {
  return (
    <div className={cx("q-section", className)}>
      <Tag className="q-section__title">{title}</Tag>
      {counts && <GlyphCounts counts={counts} />}
      {children && <span className="q-section__end">{children}</span>}
    </div>
  );
}

/** A small property chip, like Linear's: provider, model, mode. Outlined; filled only when active (muted, kept). */
export function Chip({ children, icon, active = false, title, className }: { children: ReactNode; icon?: ReactNode; active?: boolean; title?: string; className?: string }) {
  return (
    <span className={cx("q-label", active && "is-active", className)} title={title}>
      {icon}
      {children}
    </span>
  );
}

/** Key and value rows: the label in muted sans at the left, the value at the right, a hairline beneath; no boxes. */
export function RuledTable({ children, className, label }: { children: ReactNode; className?: string; label?: string }) {
  return (
    <dl className={cx("q-ruled", className)} aria-label={label}>
      {children}
    </dl>
  );
}

/** `mono` sets a figure, code, or path in mono. */
export function RuledRow({ label, children, mono = false, className }: { label: ReactNode; children: ReactNode; mono?: boolean; className?: string }) {
  return (
    <div className={cx("q-ruled__row", className)}>
      <dt className="q-ruled__label">{label}</dt>
      <dd className={cx("q-ruled__value", mono && "is-mono")}>{children}</dd>
    </div>
  );
}

/** A state's glyph and words in its tone, with no fill behind them: `◆ Asks: …`. */
export function TintedStatus({ state, children, glyph = true, className }: { state: AgentState; children: ReactNode; glyph?: boolean; className?: string }) {
  return (
    <span className={cx("q-status", `tone-${stateTone[state]}`, className)}>
      {glyph && <StateGlyph state={state} size={9} />}
      <span className="q-status__text">{children}</span>
    </span>
  );
}

/** Unread: a small dot before the title, in ink, grey for a muted chat. */
export function UnreadDot({ muted = false }: { muted?: boolean }) {
  return <span className={cx("q-unread-dot", muted && "is-muted")} aria-hidden />;
}

/** A figure set large and light in tabular numerals, with a small label; muted once finished. */
export function BigNumerals({ value, label, finished = false }: { value: ReactNode; label?: ReactNode; finished?: boolean }) {
  return (
    <span className={cx("q-numerals", finished && "is-finished")}>
      <span className="q-numerals__value">{value}</span>
      {label && <span className="q-numerals__label">{label}</span>}
    </span>
  );
}

export type StepStatus = "done" | "current" | "pending" | "blocked" | "abandoned";
export interface QuietStep {
  text: ReactNode;
  status: StepStatus;
}

const STEP_MARK: Record<StepStatus, string> = { done: "✓", current: "", pending: "", blocked: "!", abandoned: "–" };
const STEP_SPOKEN: Record<StepStatus, string> = { done: "Done", current: "In progress", pending: "Pending", blocked: "Blocked", abandoned: "Abandoned" };

/** Steps joined by a hairline: a check disc when done, a turning arc when current, hollow while pending. */
export function StepTimeline({ steps, className }: { steps: QuietStep[]; className?: string }) {
  return (
    <ol className={cx("q-steps", className)}>
      {steps.map((step, i) => (
        <li key={i} className={cx("q-step", `is-${step.status}`)}>
          <span className="q-step__marker" aria-hidden>
            {STEP_MARK[step.status]}
          </span>
          <span>
            <span className="visually-hidden">{STEP_SPOKEN[step.status]}: </span>
            {step.text}
          </span>
        </li>
      ))}
    </ol>
  );
}

/** How long ago, as Linear writes it: `now`, `2m`, `3h`, `1d`, `2w`. */
export function age(at: number, now = Date.now()): string {
  const s = Math.max(0, (now - at) / 1000);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h`;
  if (s < 604_800) return `${Math.floor(s / 86_400)}d`;
  return `${Math.floor(s / 604_800)}w`;
}

/**
 * A row's leading mark: a monochrome icon (or the chat's own picture) in a neutral circle, the state at its corner.
 * With `plain` and nothing to hold, no circle: the state's glyph alone, centred in the same width, so titles line up.
 */
export function RowMark({ state, icon, dim, children, className, plain = false, style }: { state?: AgentState; icon?: ReactNode; dim?: boolean; children?: ReactNode; className?: string; plain?: boolean; style?: React.CSSProperties }) {
  const inner = children ?? icon;
  return (
    <span className={cx("q-mark", dim && "is-dim", plain && !inner && "is-plain", className)} style={style} aria-hidden>
      {inner ?? (state && <StateGlyph state={state} size={13} />)}
      {inner && state && (
        <span className="q-mark__state">
          <StateGlyph state={state} size={12} />
        </span>
      )}
    </span>
  );
}

/** A chat's `RowMark`: its own picture or emoji, the Master's crown, or else its state alone, centred. */
export function ChatMark({ state, master, avatar: set, dim, team }: { state?: AgentState; master?: boolean; avatar?: ChatAvatar; dim?: boolean; team?: boolean }) {
  const avatar = useShownPicture(set, team);
  const crown = master ? <Crown size={16} strokeWidth={1.75} /> : undefined;
  const emoji = avatar && "emoji" in avatar ? avatar.emoji : undefined;
  const inner = emoji ? <span className="avatar__emoji">{emoji}</span> : avatar && "image" in avatar ? <AvatarImage id={avatar.image} fallback={crown} /> : crown;
  return (
    <RowMark state={state} dim={dim} plain className={cx("chat-mark", master && "is-master", avatar && "has-picture")}>
      {inner}
    </RowMark>
  );
}
