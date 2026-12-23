// Where an agent runs, in words: its harness's logo, then host, sandbox, project, branch and manager. One line,
// drawn the same in a row, a chat's title, a card and a search hit; short of room it gives up its end, the host never.
import { Container } from "lucide-react";
import { type ReactNode, useMemo } from "react";
import { type PlaceFacts, type PlacePart, placeLine } from "../../kit/lists";
import { type Topic, unreachableWorker } from "../../kit/models";
import type { HistoryEntry } from "../../kit/support";
import { useApp } from "../../model/store";
import { cx } from "./controls";
import { Fitted } from "./fitted";
import { ProviderIcon } from "./theme";

/** A chat's line. `without`: what is said elsewhere on the screen, as the project under its own heading. */
export function usePlace(topic: Topic | undefined, without?: readonly PlacePart["kind"][]): PlacePart[] {
  // A shared chat runs at its sharer's, named only while they are out of reach: its project says whose it is.
  const sharer = topic?.shared && topic.shared.state !== "linked" ? topic.shared.by : undefined;
  const away = useApp((s) => !!sharer || (!!topic && !!unreachableWorker(topic, s.endpoints)));
  const host = useApp((s) => sharer ?? s.workerNameOf(topic?.worker));
  const group = useApp((s) => (topic?.group ? s.state.groups[topic.group] : undefined));
  const manager = useApp((s) => (topic ? s.managerNameOf(topic.id) : undefined));
  return useMemo(() => {
    if (!topic) return [];
    const { sandbox } = topic;
    const facts: PlaceFacts = {
      host,
      away,
      sandbox: sandbox?.name,
      sandboxState: sandbox?.state,
      sandboxHost: sandbox?.host,
      project: group?.name,
      sharedBy: group?.sharedBy,
      branch: topic.checkout?.branch,
      manager,
    };
    return placeLine(facts).filter((part) => !without?.includes(part.kind));
  }, [topic, host, away, group, manager, without]);
}

/** A conversation without a chat here: history and the Overview name its project and sandbox, and no host. */
export function entryPlace(entry: Pick<HistoryEntry, "project" | "sandbox" | "shared">): PlacePart[] {
  const { sandbox, shared } = entry;
  return placeLine({
    sandbox: sandbox?.name,
    sandboxState: sandbox?.state,
    sandboxHost: sandbox?.host,
    project: entry.project,
    sharedBy: shared?.by,
  });
}

/** The line: `provider` puts its harness's logo first, `title` says it is a chat's own. Nothing at all where there is
    nothing to say. Each part sits beside all that comes before it, so the end gives way first (`.place__fit`); one that
    names two computers is cut so that both stay (`Fitted`). */
export function PlaceLine({ parts, provider, title, className }: { parts: readonly PlacePart[]; provider?: string; title?: boolean; className?: string }) {
  if (!parts.length && !provider) return null;
  const words = parts.map((part) => (part.kind === "sandbox" ? `sandbox ${part.text}` : part.text)).join(" · ");
  return (
    <span className={cx("place", className)} title={words || undefined}>
      {provider && <ProviderIcon provider={provider} size={13} />}
      {parts.some((part) => part.on) ? (
        <Fitted parts={parts} title={title} />
      ) : (
        parts.reduce<ReactNode>((before, part) => {
          const own = (
            <span key={part.kind} className={cx("place__part", `is-${part.kind}`, part.down && "is-down")}>
              {before && <span className="place__dot"> · </span>}
              {part.kind === "sandbox" && <Container size={12} className="place__box" aria-label="Sandbox" />}
              {part.text}
            </span>
          );
          return before ? <span className="place__fit">{before}{own}</span> : own;
        }, null)
      )}
    </span>
  );
}
