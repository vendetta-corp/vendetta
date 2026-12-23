// Adding chosen agents to a manager's team.
import { Search } from "lucide-react";
import { useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { groupTitle } from "../kit/sharing";
import { count, managerChoices, teamSize } from "../kit/teams";
import { store, useApp } from "../model/store";
import { Dialog, Spinner } from "./common";
import { AgentPick } from "./picks";
import { finePointer } from "./viewport";

/** Puts the chosen agents in the team of an agent the owner picks: never the Master, one of them, or one in their teams at any depth. */
export function AddToManagerDialog({ members, onClose }: { members: string[]; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const choices = useMemo(() => managerChoices(state, members), [state, members]);
  const q = query.trim().toLowerCase();
  const shown = choices.filter((t) => !q || t.title.toLowerCase().includes(q) || (t.group && state.groups[t.group] && groupTitle(state.groups[t.group]).toLowerCase().includes(q)));
  const names = members.map((id) => chat.displayName(state, id));
  const add = async (manager: string) => {
    setAdding(manager);
    const outcome = await store.assignAgents(manager, members);
    setAdding(null);
    if (outcome.kind === "failed") return;
    store.endSelecting();
    onClose();
  };
  return (
    <Dialog title="Add to manager" className="dialog--picker" onClose={onClose}>
      <p className="dialog__lead">
        Pick who manages <strong>{names.length <= 3 ? names.join(", ") : count(names.length, "agent")}</strong>. Managers they already have stay.
      </p>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus={finePointer()} />
      </span>
      {!shown.length && <p className="project-picker__none">{choices.length ? "No agent matches." : "No agent can take them: an agent never joins a team beneath it."}</p>}
      <div className="rows" role="list" aria-label="Agents">
        {shown.map((topic) => (
          <button type="button" role="listitem" key={topic.id} className="item project-option" disabled={adding !== null} onClick={() => void add(topic.id)}>
            <AgentPick topic={topic} title={topic.title} className="project-option__title" end={topic.manager ? `manages ${count(teamSize(state, topic.id), "agent")}` : undefined} />
            {adding === topic.id && <Spinner label={`Adding to ${topic.title}`} />}
          </button>
        ))}
      </div>
    </Dialog>
  );
}
