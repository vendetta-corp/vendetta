// Adding chosen agents to a manager's team.
import { Search } from "lucide-react";
import { useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { count, managerChoices, teamSize, isManager } from "../kit/teams";
import { store, useApp } from "../model/store";
import { Avatar, Dialog, TeamTags, Spinner } from "./common";
import { finePointer } from "./viewport";

/** Puts the chosen agents in the team of an agent the owner picks: never the Master, one of them, or one in their teams at any depth. */
export function AddToManagerDialog({ members, onClose }: { members: string[]; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const choices = useMemo(() => managerChoices(state, members), [state, members]);
  const q = query.trim().toLowerCase();
  const shown = choices.filter((t) => !q || t.title.toLowerCase().includes(q) || (t.group && state.groups[t.group]?.name.toLowerCase().includes(q)));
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
    <Dialog title="Add to Manager" onClose={onClose}>
      <p className="muted small">
        Choose who manages {names.length <= 3 ? names.join(", ") : count(names.length, "agent")}. The agent you choose manages them too; they keep their other managers. Vendetta tells it who joined.
      </p>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus={finePointer()} />
      </span>
      <div className="project-picker" role="list" aria-label="Agents">
        {!shown.length && <p className="muted">{choices.length ? "No agent matches." : "No agent can take them: an agent never joins a team beneath it."}</p>}
        {shown.map((topic) => {
          const where = topic.group ? state.groups[topic.group]?.name : undefined;
          const size = teamSize(state, topic.id);
          return (
            <button type="button" role="listitem" key={topic.id} className="project-option" disabled={adding !== null} onClick={() => void add(topic.id)}>
              <Avatar name={topic.title} state={topic.state} avatar={topic.avatar} team={isManager(topic)} size={28} />
              <span className="project-option__text">
                <span className="project-option__title">{topic.title}</span>
                <span className="mono muted">
                  <TeamTags topic={topic.id} className="line-tag" />
                  {where ?? "Other"}
                  {topic.manager && ` · manages ${count(size, "agent")}`}
                </span>
              </span>
              {adding === topic.id ? <Spinner label={`Adding to ${topic.title}`} /> : null}
            </button>
          );
        })}
      </div>
    </Dialog>
  );
}
