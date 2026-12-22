// Where an agent runs, in words: its harness's logo, then host, sandbox, project, branch and manager. One line,
// drawn the same in a row, a chat's title, a card and a search hit; short of room it gives up its end, the host never.
import { Container } from "lucide-react";
import { Fragment, type ReactNode, useMemo } from "react";
import { type PlaceFacts, type PlacePart, placeLine } from "../../kit/lists";
import { type SandboxState, type Topic, unreachableWorker } from "../../kit/models";
import { groupTitle } from "../../kit/sharing";
import type { HistoryEntry } from "../../kit/support";
import { useApp } from "../../model/store";
import { cx } from "./controls";
import { ProviderIcon } from "./theme";

/** Why a sandbox takes no input, in a word; none while it runs. */
export const sandboxWord = (sandbox?: { state: SandboxState }): string | undefined => (!sandbox || sandbox.state === "running" ? undefined : sandbox.state);

/** A chat's line. `without`: what is said elsewhere on the screen, as the project under its own heading. */
export function usePlace(topic: Topic | undefined, without?: readonly PlacePart["kind"][]): PlacePart[] {
  // A shared chat runs at its sharer's, named only while they are out of reach: its project says whose it is.
  const sharer = topic?.shared && topic.shared.state !== "linked" ? topic.shared.by : undefined;
  const away = useApp((s) => !!sharer || (!!topic && !!unreachableWorker(topic, s.endpoints)));
  const host = useApp((s) => sharer ?? s.workerNameOf(topic?.worker));
  const project = useApp((s) => (topic?.group && s.state.groups[topic.group] ? groupTitle(s.state.groups[topic.group]) : undefined));
  const manager = useApp((s) => (topic ? s.managerNameOf(topic.id) : undefined));
  return useMemo(() => {
    if (!topic) return [];
    const { sandbox } = topic;
    const facts: PlaceFacts = { host, away, sandbox: sandbox?.name, sandboxDown: sandboxWord(sandbox), sandboxHost: sandbox?.host, project, branch: topic.checkout?.branch, manager };
    return placeLine(facts).filter((part) => !without?.includes(part.kind));
  }, [topic, host, away, project, manager, without]);
}

/** A conversation without a chat here: history and the Overview name its project and sandbox, and no host. */
export function entryPlace(entry: Pick<HistoryEntry, "project" | "sandbox" | "shared">): PlacePart[] {
  const { sandbox, shared } = entry;
  return placeLine({
    sandbox: sandbox?.name,
    sandboxDown: sandboxWord(sandbox),
    sandboxHost: sandbox?.host,
    project: groupTitle({ name: entry.project, sharedBy: shared?.by }),
  });
}

/** A computer's name, which keeps both its ends: cut, it reads "workshop-do…ux-02", as names alike differ at their ends.
    One of eight letters or fewer is never cut. */
export function EndsName({ name, className }: { name: string; className?: string }) {
  const at = name.length > 8 ? name.length - 5 : name.length;
  return (
    <span className={cx("ends", at < name.length && "is-cut", className)}>
      <span className="visually-hidden">{name}</span>
      <span className="ends__head" aria-hidden>
        {name.slice(0, at)}
      </span>
      {at < name.length && (
        <span className="ends__tail" aria-hidden>
          {name.slice(at)}
        </span>
      )}
    </span>
  );
}

/** A computer and a sandbox on another one: "desk · groceries starting on lab", each name always there. */
function PlacePair({ parts }: { parts: readonly PlacePart[] }) {
  const long = parts.reduce((all, part) => all + part.name.length + (part.on?.length ?? 0), 0) > 36;
  return (
    <span className={cx("place__pair", long && "is-long")}>
      {parts.map((part, at) => (
        <Fragment key={part.kind}>
          {at > 0 && <span className="place__dot"> · </span>}
          {part.kind === "sandbox" && <Container size={12} className={cx("place__box", part.down && "is-down")} aria-label="Sandbox" />}
          {part.kind === "sandbox" ? <span className={cx("place__name", part.name.length > 8 && "is-cut", part.down && "is-down")}>{part.name}</span> : <EndsName name={part.name} className={cx(part.down && "is-down")} />}
          {part.word && <span className={cx("place__word place__state", part.down && "is-down")}> {part.word}</span>}
          {part.on && (
            <>
              <span className="place__word"> on </span>
              <EndsName name={part.on} />
            </>
          )}
        </Fragment>
      ))}
    </span>
  );
}

/** The line: `provider` puts its harness's logo first. Nothing at all where there is nothing to say. Each part sits
    beside all that comes before it, so the end gives way first (`.place__fit`). */
export function PlaceLine({ parts, provider, className }: { parts: readonly PlacePart[]; provider?: string; className?: string }) {
  if (!parts.length && !provider) return null;
  const words = parts.map((part) => (part.kind === "sandbox" ? `sandbox ${part.text}` : part.text)).join(" · ");
  // Up to a sandbox on another computer nothing gives way: that is what tells it from its twin.
  const pair = parts.findIndex((part) => part.on) + 1;
  return (
    <span className={cx("place", className)} title={words || undefined}>
      {provider && <ProviderIcon provider={provider} size={13} />}
      {parts.slice(pair).reduce<ReactNode>((before, part) => {
        const own = (
          <span key={part.kind} className={cx("place__part", `is-${part.kind}`, part.down && "is-down")}>
            {before && <span className="place__dot"> · </span>}
            {part.kind === "sandbox" && <Container size={12} className="place__box" aria-label="Sandbox" />}
            {part.text}
          </span>
        );
        return before ? <span className="place__fit">{before}{own}</span> : own;
      }, pair ? <PlacePair parts={parts.slice(0, pair)} /> : null)}
    </span>
  );
}
