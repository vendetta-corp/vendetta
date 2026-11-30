// The strip above the composer that lists the subagents a chat's agent has working, and the sheet each opens.
import { useEffect, useState } from "react";
import { type Subagent, elapsedText, subagentLine, subagentStatus, subagentsLabel, toolText } from "../kit/models";
import { Dialog, RuledRow, RuledTable, cx } from "./common";

/** Rows the strip shows before "+N more". */
const SHOWN = 3;

/** Now, ticking each second while mounted. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

const running = (subagent: Subagent, now: number): string | undefined => (subagent.started_ms ? elapsedText(now - subagent.started_ms) : undefined);

function SubagentRow({ subagent, now, onOpen }: { subagent: Subagent; now: number; onOpen: () => void }) {
  const line = subagentLine(subagent);
  const time = running(subagent, now);
  return (
    <li>
      <button type="button" className="subagents__row" onClick={onOpen} aria-label={`${subagent.description}, ${subagentStatus(subagent.status).toLowerCase()}${time ? `, ${time}` : ""}`}>
        <span className={cx("subagents__dot", `is-${subagent.status}`)} aria-hidden />
        <span className="subagents__text">
          <span className="subagents__task">{subagent.description}</span>
          {line && <span className="subagents__line">{line}</span>}
        </span>
        {time && <span className="subagents__time num">{time}</span>}
      </button>
    </li>
  );
}

/** A subagent's sheet: what it was asked, its type and model, how long it has run, and what it is doing. */
function SubagentSheet({ subagent, now, onClose }: { subagent: Subagent; now: number; onClose: () => void }) {
  const time = running(subagent, now);
  const tools = subagent.tools ?? [];
  return (
    <Dialog title={subagent.description} onClose={onClose} className="subagent-sheet">
      <RuledTable label="Subagent">
        {subagent.kind && <RuledRow label="Type">{subagent.kind}</RuledRow>}
        {subagent.model && (
          <RuledRow label="Model" mono>
            {subagent.model}
          </RuledRow>
        )}
        <RuledRow label="Status">
          <span className="subagents__status">
            <span className={cx("subagents__dot", `is-${subagent.status}`)} aria-hidden />
            {subagentStatus(subagent.status)}
          </span>
        </RuledRow>
        {time && (
          <RuledRow label="Running for" mono>
            {time}
          </RuledRow>
        )}
        {subagent.started_ms && (
          <RuledRow label="Started" mono>
            {new Date(subagent.started_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}
          </RuledRow>
        )}
        {subagent.activity && <RuledRow label="Doing now">{subagent.activity}</RuledRow>}
      </RuledTable>
      {tools.length > 0 && (
        <ul className="subagent-sheet__tools" aria-label="Tool calls">
          {tools.map((call, index) => (
            <li key={index} className={cx(call.done && "is-done")}>
              ⏺ {toolText({ name: call.name, detail: call.detail })}
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}

/** The chat's working subagents above its composer, whatever its state: each opens its sheet. */
export function SubagentStrip({ subagents }: { subagents: Subagent[] }) {
  const now = useNow();
  const [opened, setOpened] = useState<string>();
  const [all, setAll] = useState(false);
  const open = subagents.find((s) => s.id === opened);
  // One that finished closes its sheet; with none left, the list goes too.
  useEffect(() => {
    if (opened && !open) setOpened(undefined);
    if (!subagents.length) setAll(false);
  }, [opened, open, subagents.length]);
  if (!subagents.length) return null;
  const more = subagents.length - SHOWN;
  return (
    <section className="subagents" aria-label="Subagents">
      <h3 className="subagents__head">{subagentsLabel(subagents.length)}</h3>
      <ul className="subagents__list">
        {subagents.slice(0, SHOWN).map((subagent) => (
          <SubagentRow key={subagent.id} subagent={subagent} now={now} onOpen={() => setOpened(subagent.id)} />
        ))}
      </ul>
      {more > 0 && (
        <button type="button" className="subagents__more" onClick={() => setAll(true)}>
          +{more} more
        </button>
      )}
      {all && !open && (
        <Dialog title={subagentsLabel(subagents.length)} onClose={() => setAll(false)} className="subagent-sheet">
          <ul className="subagents__list">
            {subagents.map((subagent) => (
              <SubagentRow key={subagent.id} subagent={subagent} now={now} onOpen={() => setOpened(subagent.id)} />
            ))}
          </ul>
        </Dialog>
      )}
      {open && <SubagentSheet subagent={open} now={now} onClose={() => setOpened(undefined)} />}
    </section>
  );
}
