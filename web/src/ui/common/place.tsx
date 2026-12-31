// Where an agent runs, in words: its harness's logo, then host, sandbox, project, branch and manager. One line,
// drawn the same in a row, a chat's title, a card and a search hit; short of room it gives up its end, the host never.
import { Container } from "lucide-react";
import { type ReactNode, useMemo } from "react";
import { type PlaceFacts, type PlacePart, placeLine } from "../../kit/lists";
import { type SandboxState, type Topic, unreachableWorker } from "../../kit/models";
import type { HistoryEntry } from "../../kit/support";
import { startPlace } from "../../kit/start";
import type * as Wire from "../../kit/wire";
import { useApp } from "../../model/store";
import { cx } from "./controls";
import { ProviderIcon, RunMark } from "./theme";

/** Why a sandbox takes no input, in a word. */
export const SANDBOX_DOWN: Record<Exclude<SandboxState, "running">, string> = {
  stopped: "stopped",
  unreachable: "unreachable",
  unavailable: "unavailable",
  updating: "updating",
};

/** A part of the line; the host's that is a run, with its kind, by whose mark it is drawn. */
type Part = PlacePart & { run?: Wire.RunKind };

/** A chat's line. `without`: what is said elsewhere on the screen, as the project under its own heading. */
export function usePlace(topic: Topic | undefined, without?: readonly PlacePart["kind"][]): Part[] {
  // A shared chat runs at its sharer's, named only while they are out of reach: its project says whose it is.
  const sharer = topic?.shared && topic.shared.state !== "linked" ? topic.shared.by : undefined;
  const away = useApp((s) => !!sharer || (!!topic && !!unreachableWorker(topic, s.endpoints)));
  const workers = useApp((s) => s.workerList);
  // Until its agent runs, its start says where it will.
  const start = topic?.start;
  const to = useMemo(() => (start ? startPlace(start, workers) : undefined), [start, workers]);
  const host = useApp((s) => sharer ?? to?.host ?? s.workerNameOf(topic?.worker));
  const run = useApp((s) => (sharer ? undefined : to?.host ? to.run : s.runOf(topic?.worker?.id)));
  const group = useApp((s) => (topic?.group ? s.state.groups[topic.group] : undefined));
  const manager = useApp((s) => (topic ? s.managerNameOf(topic.id) : undefined));
  return useMemo(() => {
    if (!topic) return [];
    const down = topic.sandbox && topic.sandbox.state !== "running" ? SANDBOX_DOWN[topic.sandbox.state] : undefined;
    const facts: PlaceFacts = {
      host,
      away,
      sandbox: topic.sandbox?.name ?? to?.sandbox ?? undefined,
      sandboxDown: down,
      project: group?.name,
      sharedBy: group?.sharedBy,
      branch: topic.checkout?.branch,
      manager,
      members: topic.groupChat?.members,
    };
    const parts = placeLine(facts).filter((part) => !without?.includes(part.kind));
    return run ? parts.map((part) => (part.kind === "host" ? { ...part, run } : part)) : parts;
  }, [topic, host, to, away, run, group, manager, without]);
}

/** A conversation without a chat here: history and the Overview name its project and sandbox, and no host. */
export function entryPlace(entry: Pick<HistoryEntry, "project" | "sandbox" | "shared">): PlacePart[] {
  const { sandbox, shared } = entry;
  return placeLine({
    sandbox: sandbox?.name,
    sandboxDown: sandbox && sandbox.state !== "running" ? SANDBOX_DOWN[sandbox.state] : undefined,
    project: entry.project,
    sharedBy: shared?.by,
  });
}

/** The line: `provider` puts its harness's logo first. Nothing at all where there is nothing to say. Each part sits
    beside all that comes before it, so the end gives way first (`.place__fit`). */
export function PlaceLine({ parts, provider, className }: { parts: readonly Part[]; provider?: string; className?: string }) {
  if (!parts.length && !provider) return null;
  const words = parts.map((part) => (part.kind === "sandbox" ? `sandbox ${part.text}` : part.text)).join(" · ");
  return (
    <span className={cx("place", className)} title={words || undefined}>
      {provider && <ProviderIcon provider={provider} size={13} />}
      {parts.reduce<ReactNode>((before, part) => {
        const own = (
          <span key={part.kind} className={cx("place__part", `is-${part.kind}`, part.down && "is-down")}>
            {before && <span className="place__dot"> · </span>}
            {part.run && <RunMark run={part.run} size={12} className="place__run" />}
            {part.kind === "sandbox" && <Container size={12} className="place__box" aria-label="Sandbox" />}
            {part.text}
          </span>
        );
        return before ? <span className="place__fit">{before}{own}</span> : own;
      }, null)}
    </span>
  );
}
