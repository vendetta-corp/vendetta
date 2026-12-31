// A chat's own marks, team tags, the sandbox's, and a project's.
import { Apple, BellOff, Bookmark, Cloud, Container, Cpu, FileCog, Flame, Laptop, Monitor, Pin, RefreshCw, Server, Terminal, Users } from "lucide-react";
import { useState } from "react";
import type { AgentSandbox, Avatar as ChatAvatar, SandboxState, Topic } from "../../kit/models";
import type { Declared } from "../../kit/wire";
import { DECLARED_LABEL, reasonText } from "../../kit/projectFiles";
import { deletesIn } from "../../kit/support";
import { memberNames, memberSpoken, memberTags } from "../../kit/teams";
import type * as Wire from "../../kit/wire";
import { useApp } from "../../model/store";
import { cx } from "./controls";
import { useBlobUrl } from "./media";
import { SANDBOX_DOWN } from "./place";
import { RunMark, colorStyle, colored, useManagerColor } from "./theme";

/** A picture filling its square, fetched once and cached; nothing while it loads or when it cannot be shown. */
function AvatarImage({ id }: { id: string }) {
  const { url } = useBlobUrl(id);
  const [broken, setBroken] = useState<string>();
  if (!url || url === broken) return null;
  return <img className="avatar__image" src={url} alt="" draggable={false} onError={() => setBroken(url)} />;
}

/** A chat's own picture before its title, the same wherever its title shows. Nothing stands in for a missing one. */
export function ChatPicture({ avatar, size = 18, className }: { avatar?: ChatAvatar; size?: number; className?: string }) {
  if (!avatar) return null;
  return (
    <span className={cx("chat-picture", className)} style={{ width: size, height: size, fontSize: size * 0.72 }} aria-hidden>
      {"emoji" in avatar ? avatar.emoji : <AvatarImage id={avatar.image} />}
    </span>
  );
}

/** What each mark means, as its tooltip says it. */
const MARK_SAYS = {
  pinned: "Pinned: first in its project",
  muted: "Muted: no notifications but its alerts",
  declared: "Declared in the project's vendetta.toml: never deleted automatically",
  kept: "Kept: never deleted automatically",
  ephemeral: "Ephemeral: deleted after a while idle",
};

/** `untitled`: no tooltip of its own, where one over it says what it means (`marksSay`). */
type Untitled = { untitled?: boolean };

/** A muted agent's mark beside its name: nothing about it notifies the owner, but for its alerts. */
export function MutedMark({ untitled }: Untitled) {
  return (
    <span className="muted-mark" role="img" aria-label="Muted" title={untitled ? undefined : MARK_SAYS.muted}>
      <BellOff size={12} aria-hidden />
    </span>
  );
}

/** A pinned chat's mark beside its name: it stays first in its project. */
export function PinnedMark({ untitled }: Untitled) {
  return (
    <span className="pinned-mark" role="img" aria-label="Pinned" title={untitled ? undefined : MARK_SAYS.pinned}>
      <Pin size={12} aria-hidden />
    </span>
  );
}

/** A kept conversation's mark beside its name: auto-delete never removes it. */
export function KeptMark({ className, untitled }: Untitled & { className?: string }) {
  return (
    <span className={cx("kept-mark", className)} role="img" aria-label="Kept" title={untitled ? undefined : MARK_SAYS.kept}>
      <Bookmark size={12} aria-hidden />
    </span>
  );
}

/** An ephemeral conversation's mark beside its name: it goes once idle for the server's time. */
export function EphemeralMark({ className, untitled }: Untitled & { className?: string }) {
  return (
    <span className={cx("ephemeral-mark", className)} role="img" aria-label="Ephemeral" title={untitled ? undefined : MARK_SAYS.ephemeral}>
      <Flame size={12} aria-hidden />
    </span>
  );
}

/**
 * The mark of an agent its project's vendetta.toml declares: auto-delete leaves it alone. Its label adds why it is
 * stopped, unless the row says that itself and gives no `declared`; a failed start has a warning of its own, which says so.
 */
export function DeclaredMark({ declared, untitled }: Untitled & { declared?: Declared }) {
  const state = !declared || declared.failed ? undefined : declared.paused ? DECLARED_LABEL.paused : declared.idle_stopped ? DECLARED_LABEL.idle_stopped : undefined;
  return (
    <span className="from-file-mark" role="img" aria-label={["Declared in vendetta.toml", state].filter(Boolean).join(", ")} title={untitled ? undefined : MARK_SAYS.declared}>
      <FileCog size={12} aria-hidden />
    </span>
  );
}

/** Whether the owner pinned this chat, on any device. */
export const usePinned = (topic?: string): boolean => useApp((s) => !!topic && s.state.pinned.agents.includes(topic));

type Marked = Pick<Topic, "muted" | "declared" | "kept" | "ephemeral" | "start">;

/** A declared agent's failed start and why, as its row's warning says it; none where it did not fail, or starts again. */
export const failedStart = (topic?: Pick<Topic, "declared" | "start">): string | undefined => (topic?.declared?.failed && !topic.start ? `Failed to start: ${reasonText(topic.declared.failed)}` : undefined);

/** What a chat's marks mean, for a tooltip where something lies over them: each on a line of its own. */
export function marksSay(topic: Marked, pinned = false): string[] {
  const failed = failedStart(topic);
  return [
    ...(failed ? [failed] : []),
    ...(topic.muted ? [MARK_SAYS.muted] : []),
    ...(pinned ? [MARK_SAYS.pinned] : []),
    ...(topic.declared ? [MARK_SAYS.declared] : []),
    ...(topic.kept ? [MARK_SAYS.kept] : topic.ephemeral ? [MARK_SAYS.ephemeral] : []),
  ];
}

/**
 * What stays true of a chat, on its row and in its header, as on iOS: muted, pinned, declared in a file, kept or ephemeral.
 * All follow its name; on a phone the name keeps `muted` alone, and the others (`stays`) follow the place under it.
 */
export function ChatMarks({ topic, untitled, only }: Untitled & { topic: Marked & Pick<Topic, "id">; only?: "muted" | "stays" }) {
  const pinned = usePinned(topic.id);
  const muted = only !== "stays" && topic.muted && <MutedMark untitled={untitled} />;
  if (only === "muted") return muted || null;
  return (
    <>
      {muted}
      {pinned && <PinnedMark untitled={untitled} />}
      {topic.declared && <DeclaredMark declared={topic.declared} untitled={untitled} />}
      {topic.kept ? <KeptMark untitled={untitled} /> : topic.ephemeral && <EphemeralMark untitled={untitled} />}
    </>
  );
}

/** How long a member's reference names its manager; shorter when it names two. */
const MEMBER_REFERENCE = 18;
const MEMBER_REFERENCE_OF_TWO = 14;

/**
 * A member's team tag after its name, away from its managers, as on iOS: the team glyph in the first one's
 * colour, the first two names and how many more; read as "Managed by" with every name. A manager carries none.
 */
export function TeamTags({ topic, className }: { topic?: string; className?: string }) {
  // As one string, so the selector's value stays the same between renders.
  const leads = useApp((s) => memberTags(s.state, topic).map((t) => `${t.id}\t${t.name}`).join("\n"));
  const color = useManagerColor(leads.split("\t")[0] || undefined);
  if (!leads) return null;
  const names = leads.split("\n").map((line) => line.split("\t")[1]);
  const says = memberSpoken(names, false);
  return (
    <span className={cx("team-tag", "team-tag--member", className, ...colored(color))} style={colorStyle(color)} title={says}>
      <Users size={11} className="team-tag__glyph" fill="currentColor" strokeWidth={1.5} aria-hidden />
      <span className="team-tag__names" aria-hidden>
        {memberNames(names, false, names.length > 1 ? MEMBER_REFERENCE_OF_TWO : MEMBER_REFERENCE)}
      </span>
      <span className="visually-hidden">{says}</span>
    </span>
  );
}

const SANDBOX_TITLE: Record<SandboxState, string> = {
  running: "runs in this project's sandbox",
  stopped: "its sandbox is stopped: resuming the conversation starts it",
  unreachable: "its sandbox is out of reach: the state shown is the last one reported, and it takes no input until the sandbox is back",
  unavailable: "the container runtime cannot be used",
  updating: "its sandbox is being updated to Vendetta's new version: it takes input again once it runs",
};

const WORKER_GLYPHS: Record<string, typeof Server> = { auto: RefreshCw, linux: Terminal, apple: Apple, desktop: Monitor, laptop: Laptop, server: Server, "raspberry-pi": Cpu, cloud: Cloud };

/** A worker's icon as the kit names it (`workerIcon`): a built-in one's glyph, or the owner's emoji; a run's, its kind's mark. */
export function WorkerGlyph({ icon, run, size = 12 }: { icon: string; run?: Wire.RunKind; size?: number }) {
  if (run) return <RunMark run={run} size={size} decorative />;
  const Glyph = WORKER_GLYPHS[icon];
  return Glyph ? <Glyph size={size} aria-hidden /> : <span className="worker-glyph__emoji" style={{ fontSize: size }} aria-hidden>{icon}</span>;
}

/** A project's sandbox: a box, and its state in a word when it is not running. */
export function SandboxMark({ sandbox }: { sandbox: AgentSandbox }) {
  const down = sandbox.state === "running" ? undefined : SANDBOX_DOWN[sandbox.state];
  return (
    <span className={cx("sandbox-mark", down && "is-down")} title={`Sandbox ${sandbox.name}: ${SANDBOX_TITLE[sandbox.state]}`} aria-label={`Sandbox ${sandbox.name}${down ? `, ${down}` : ""}`} role="img">
      <Container size={12} aria-hidden />
      {down}
    </span>
  );
}

/** When auto-delete removes a stopped conversation, where its state shows; nothing for one it keeps. */
export function DeletesIn({ deletesMs, className }: { deletesMs?: number; className?: string }) {
  const text = deletesIn(deletesMs);
  if (!text) return null;
  return (
    <span className={cx("deletes-in", className)} title={`Vendetta deletes this conversation ${new Date(deletesMs!).toLocaleString()}; its files stay. Keep it to stop that.`}>
      {text}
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
