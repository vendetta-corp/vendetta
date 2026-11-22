// Command mode: the Master's chat as an open line, its replies' agents as live
// rows, the line's state at the bottom, and one agent's chat beside it.
import { useApp } from "../model/store";
import { AgentRows, useLinkedTopics } from "./AgentRow";
import { Chat } from "./Chat";
import { cx } from "./common";
import { PriorityCards } from "./PriorityCards";

/** The command screen's middle: the Master's chat, voice only. */
export function CommandScreen() {
  const master = useApp((s) => s.masterTopic);
  const on = useApp((s) => !!s.command);
  const linked = useLinkedTopics(master);
  if (!on || !master) return <main className="screen screen--empty" aria-label="Command" aria-busy="true" />;
  return (
    <AgentRows.Provider value={linked}>
      <Chat key={master} topic={master} inspector={false} command="master" pinned={<PriorityCards />} />
    </AgentRows.Provider>
  );
}

/** The agent open beside the Master: its own chat, live, with its composer; a sheet on a narrow window. */
export function AgentColumn({ sheet }: { sheet?: boolean }) {
  const topic = useApp((s) => s.command?.lookingAt?.topic);
  if (!topic) return null;
  return (
    <aside className={cx("command-column", sheet && "command-column--sheet")} aria-label="Agent">
      <Chat key={topic} topic={topic} inspector={false} command="column" />
    </aside>
  );
}
