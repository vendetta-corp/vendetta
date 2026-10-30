// The slash commands a chat's agent takes, offered above the composer while a
// command name is typed: the matched part of each name in bold, its arguments,
// what it does, and where it comes from when it is not the agent's own.
import { useEffect, useRef } from "react";
import { type CommandMatch, type SlashCommand, sourceBadge } from "../kit/commands";
import { Spinner, cx } from "./common";

export const COMMAND_LIST = "command-list";
export const commandOption = (index: number) => `command-${index}`;

function Name({ match }: { match: CommandMatch }) {
  const { name } = match.command;
  const span = match.span;
  return (
    <span className="command__name">
      /
      {span ? (
        <>
          {name.slice(0, span[0])}
          <b>{name.slice(span[0], span[1])}</b>
          {name.slice(span[1])}
        </>
      ) : (
        name
      )}
    </span>
  );
}

/** The matching commands, or one loading row while the list is on its way. */
export function CommandPicker({ matches, loading, active, pick }: { matches: CommandMatch[]; loading: boolean; active: number; pick: (command: SlashCommand) => void }) {
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (active >= 0) list.current?.children[active]?.scrollIntoView({ block: "nearest" });
  }, [active]);
  if (!matches.length) {
    if (!loading) return null;
    return (
      <p className="commands commands--loading muted small">
        <Spinner size={13} label="Loading commands" /> Loading commands…
      </p>
    );
  }
  return (
    <ul className="commands" role="listbox" aria-label="Commands" id={COMMAND_LIST} ref={list}>
      {matches.map((match, index) => {
        const { command } = match;
        const badge = sourceBadge(command.source);
        const id = commandOption(index);
        return (
          <li
            key={command.name}
            id={id}
            role="option"
            aria-selected={index === active}
            // Read as "/compact <instructions>, skill", then what it does.
            aria-label={`/${command.name}${command.hint ? ` ${command.hint}` : ""}${badge ? `, ${badge}` : ""}`}
            aria-describedby={command.description ? `${id}-description` : undefined}
            className={cx("command", index === active && "is-active")}
            // The field keeps focus, so typing goes on after a pick.
            onPointerDown={(event) => event.preventDefault()}
            onClick={() => pick(command)}
          >
            <span className="command__line">
              <Name match={match} />
              {command.hint && <span className="command__hint">{command.hint}</span>}
              {badge && <span className="command__source">{badge}</span>}
            </span>
            {command.description && (
              <span className="command__description" id={`${id}-description`} title={command.description}>
                {command.description}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
