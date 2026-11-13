// An agent's managers: each one it is under, to remove, and the agents that can be added.
import { Search, X } from "lucide-react";
import { useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import { count, managerChoices, managersOf, teamSize } from "../kit/teams";
import { store, useApp } from "../model/store";
import { Avatar, Dialog, Spinner, TeamTags } from "./common";
import { finePointer } from "./viewport";

/**
 * Sets an agent's managers, one change at a time: each manager removed or added
 * is told. A manager that would make the agent its own manager is refused by
 * the server, changing nothing, and the dialog says why.
 */
export function ManagersDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const current = managersOf(state, topic);
  const chosen = useMemo(() => [topic], [topic]);
  const choices = useMemo(() => managerChoices(state, chosen), [state, chosen]);
  const q = query.trim().toLowerCase();
  const shown = choices.filter((t) => !q || t.title.toLowerCase().includes(q) || (t.group && state.groups[t.group]?.name.toLowerCase().includes(q)));
  const name = chat.displayName(state, topic);
  const change = async (id: string, managers: string[]) => {
    setBusy(id);
    setError(null);
    const outcome = await store.setManagers(topic, managers);
    setBusy(null);
    if (outcome.kind === "failed") setError(outcome.message);
  };
  const where = (id: string) => {
    const group = state.topics[id]?.group;
    return (group && state.groups[group]?.name) || "Other";
  };
  return (
    <Dialog title={`${name}’s managers`} onClose={onClose}>
      <p className="muted small">Every manager hears its turns, questions, and approvals, and it shows beneath each of them. Muxscope tells each one added or removed.</p>
      <div className="project-picker managers-dialog__current" role="list" aria-label="Managers">
        {!current.length && <p className="muted">In no team.</p>}
        {current.map((id) => {
          const manager = state.topics[id];
          return (
            <div role="listitem" key={id} className="project-option managers-dialog__row">
              <Avatar name={manager.title} state={manager.state} avatar={manager.avatar} size={28} />
              <span className="project-option__text">
                <span className="project-option__title">{chat.displayName(state, id)}</span>
                <span className="mono muted">{where(id)}</span>
              </span>
              {busy === id ? (
                <Spinner label={`Removing ${manager.title}`} />
              ) : (
                <button type="button" className="icon-button" aria-label={`Remove ${chat.displayName(state, id)}`} title="Remove this manager" disabled={busy !== null} onClick={() => void change(id, current.filter((m) => m !== id))}>
                  <X size={15} aria-hidden />
                </button>
              )}
            </div>
          );
        })}
      </div>
      {error && (
        <p className="field__help is-error" role="alert">
          {error}
        </p>
      )}
      <h3 className="managers-dialog__add">Add a manager</h3>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus={finePointer()} />
      </span>
      <div className="project-picker" role="list" aria-label="Agents">
        {!shown.length && <p className="muted">{choices.length ? "No agent matches." : "No agent can manage it: an agent never joins a team beneath it."}</p>}
        {shown.map((t) => (
          <button type="button" role="listitem" key={t.id} className="project-option" disabled={busy !== null} onClick={() => void change(t.id, [...current, t.id])}>
            <Avatar name={t.title} state={t.state} avatar={t.avatar} size={28} />
            <span className="project-option__text">
              <span className="project-option__title">{t.title}</span>
              <span className="mono muted">
                <TeamTags topic={t.id} className="line-tag" />
                {where(t.id)}
                {t.manager && ` · manages ${count(teamSize(state, t.id), "agent")}`}
              </span>
            </span>
            {busy === t.id ? <Spinner label={`Adding ${t.title}`} /> : null}
          </button>
        ))}
      </div>
    </Dialog>
  );
}
