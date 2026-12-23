// A chat's own marks, team tags, the sandbox's, and a project's.
import { Apple, BellOff, Bookmark, Cloud, Container, Cpu, Flame, Laptop, Monitor, Server, Terminal, Users } from "lucide-react";
import { useState } from "react";
import { type AgentSandbox, type Avatar as ChatAvatar, type SandboxState, sandboxWord } from "../../kit/models";
import { deletesIn } from "../../kit/support";
import { memberNames, memberSpoken, memberTags } from "../../kit/teams";
import { useApp } from "../../model/store";
import { cx } from "./controls";
import { ComputerName } from "./fitted";
import { useBlobUrl } from "./media";
import { colorStyle, colored, useManagerColor } from "./theme";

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
  unavailable: "its computer can't run it now: it takes no input until it runs again",
  updating: "its sandbox is being updated to Vendetta's new version: it takes input again once it runs",
  starting: "its sandbox is starting: it takes input once it runs",
};

const WORKER_GLYPHS: Record<string, typeof Server> = { linux: Terminal, apple: Apple, desktop: Monitor, laptop: Laptop, server: Server, "raspberry-pi": Cpu, cloud: Cloud };

/** A worker's icon as the kit names it (`workerIcon`): a built-in one's glyph, or the owner's emoji. */
export function WorkerGlyph({ icon, size = 12 }: { icon: string; size?: number }) {
  const Glyph = WORKER_GLYPHS[icon];
  return Glyph ? <Glyph size={size} aria-hidden /> : <span className="worker-glyph__emoji" style={{ fontSize: size }} aria-hidden>{icon}</span>;
}

/** A project's sandbox: a box, its state in a word when it is not running, and the host it is on, where that is not its
    computer and nothing beneath (`named`) says so already. Only one out of reach or that can't run is an alarm: a
    message starts a stopped one. */
export function SandboxMark({ sandbox, named, className }: { sandbox: AgentSandbox; named?: boolean; className?: string }) {
  const word = sandboxWord(sandbox);
  const on = sandbox.host ? ` on ${sandbox.host}` : "";
  const down = sandbox.state === "unreachable" || sandbox.state === "unavailable";
  return (
    <span className={cx("sandbox-mark", word && "is-stated", down && "is-down", className)} title={`Sandbox ${sandbox.name}${on}: ${sandbox.reason ?? SANDBOX_TITLE[sandbox.state]}`} aria-label={`Sandbox ${sandbox.name}${on}${word ? `, ${word}` : ""}`} role="img">
      <span className="sandbox-mark__is">
        <Container size={12} aria-hidden />
        {word}
      </span>
      {sandbox.host && !named && (
        <span className="sandbox-mark__on">
          on <ComputerName name={sandbox.host} />
        </span>
      )}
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
