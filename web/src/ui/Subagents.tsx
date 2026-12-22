// The subagents a chat's agent has working: a row each, wherever they are listed, and the sheet a row opens.
import { useEffect, useMemo, useState } from "react";
import { type AgentState, type Subagent, elapsedText, subagentLine, toolText } from "../kit/models";
import { subagentStatus } from "../kit/words";
import { Dialog, RuledRow, RuledTable, StateGlyph, cx } from "./common";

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

/** Drawn as an agent's state is; one that waits on its parent stands still. */
const GLYPH: Record<Subagent["status"], AgentState> = { pending: "starting", running: "running", waiting: "unknown" };

function SubagentMark({ status }: { status: Subagent["status"] }) {
  return (
    <span className="subagents__mark" aria-hidden>
      <StateGlyph state={GLYPH[status]} size={14} />
    </span>
  );
}

function SubagentRow({ subagent, now, onOpen }: { subagent: Subagent; now: number; onOpen: () => void }) {
  const line = useMemo(() => subagentLine(subagent), [subagent]);
  const time = running(subagent, now);
  return (
    <li>
      <button type="button" className="subagents__row" onClick={onOpen} aria-label={`${subagent.description}, ${subagentStatus(subagent.status).toLowerCase()}${time ? `, ${time}` : ""}`}>
        <SubagentMark status={subagent.status} />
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
        {subagent.model && <RuledRow label="Model">{subagent.model}</RuledRow>}
        <RuledRow label="Status">
          <span className="subagents__status">
            <SubagentMark status={subagent.status} />
            {subagentStatus(subagent.status)}
          </span>
        </RuledRow>
        {time && (
          <RuledRow label="Running for">
            <span className="num">{time}</span>
          </RuledRow>
        )}
        {subagent.started_ms && (
          <RuledRow label="Started">
            <time>{new Date(subagent.started_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
          </RuledRow>
        )}
        {subagent.activity && <RuledRow label="Doing now">{subagent.activity}</RuledRow>}
      </RuledTable>
      {tools.length > 0 && (
        <ul className="subagent-sheet__tools mono" aria-label="Tool calls">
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

/** A chat's working subagents, whatever its state: each opens its sheet. */
export function SubagentList({ subagents }: { subagents: Subagent[] }) {
  const now = useNow();
  const [opened, setOpened] = useState<string>();
  const open = subagents.find((s) => s.id === opened);
  // One that finished closes its sheet.
  useEffect(() => {
    if (opened && !open) setOpened(undefined);
  }, [opened, open]);
  return (
    <>
      <ul className="subagents__list" aria-label="Subagents">
        {subagents.map((subagent) => (
          <SubagentRow key={subagent.id} subagent={subagent} now={now} onOpen={() => setOpened(subagent.id)} />
        ))}
      </ul>
      {open && <SubagentSheet subagent={open} now={now} onClose={() => setOpened(undefined)} />}
    </>
  );
}
