// A chat's managers, as iOS chooses them: those it has, checked, then the agents that could be.
import { Check, Search } from "lucide-react";
import { useMemo, useState } from "react";
import * as chat from "../kit/chatState";
import type { Topic } from "../kit/models";
import { above, canManage, count, managersOf, teamSize } from "../kit/teams";
import { store, useApp } from "../model/store";
import { Button, Dialog, SectionLabel, cx } from "./common";
import { AgentPick } from "./picks";
import { finePointer } from "./viewport";

/**
 * Chooses a chat's managers: those it has, checked, oldest first, then any other
 * agent but the Master, another person's, and those in its own team at any depth,
 * which would make a cycle. Save sets exactly the ones checked (`managers`), those it had first;
 * the server's refusal, such as a cycle only it knows, shows here and changes nothing.
 */
export function ManagersDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const state = useApp((s) => s.state);
  const [query, setQuery] = useState("");
  const [chosen, setChosen] = useState<string[] | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const current = managersOf(state, topic);
  const picked = chosen ?? current;
  const theirs = current.map((id) => state.topics[id]);
  const others = useMemo(() => {
    const seen = new Set<string>();
    // A member of several managers is listed beneath each: once here.
    return chat
      .tree(state, query)
      .sections.flatMap((section) => section.topics)
      .filter((t) => !seen.has(t.id) && !!seen.add(t.id))
      .filter((t) => canManage(t) && t.id !== topic && !current.includes(t.id) && !above(state, t.id).includes(topic));
  }, [state, query, topic, current]);
  const changed = picked.length !== current.length || picked.some((id, i) => id !== current[i]);
  const toggle = (id: string) => setChosen(picked.includes(id) ? picked.filter((m) => m !== id) : [...picked, id]);
  const save = async () => {
    setSaving(true);
    setError(null);
    const outcome = await store.setManagers(topic, picked);
    setSaving(false);
    if (outcome.kind === "done") onClose();
    else setError(outcome.message);
  };
  const row = (t: Topic) => {
    const on = picked.includes(t.id);
    return (
      <button type="button" role="checkbox" aria-checked={on} key={t.id} className="item" disabled={saving} onClick={() => toggle(t.id)}>
        <span className={cx("check", on && "is-on")} aria-hidden>
          {on && <Check size={12} strokeWidth={2.5} />}
        </span>
        <AgentPick topic={t} title={chat.displayName(state, t.id)} end={t.manager ? `manages ${count(teamSize(state, t.id), "agent")}` : undefined} />
      </button>
    );
  };
  return (
    <Dialog
      title="Managers"
      className="dialog--picker"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={!changed} busy={saving} onClick={() => void save()}>
            Save
          </Button>
        </>
      }
    >
      <p className="dialog__lead">It shows beneath each of its managers, and each hears what it does.</p>
      <span className="search">
        <Search size={15} aria-hidden />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Find an agent" aria-label="Find an agent" autoFocus={finePointer()} />
      </span>
      {error && (
        <p className="field__help is-error" role="alert">
          {error}
        </p>
      )}
      {theirs.length > 0 && (
        <div role="group" aria-label="Its managers">
          <SectionLabel as="h3" title="Its managers" />
          <div className="rows">{theirs.map(row)}</div>
        </div>
      )}
      <div role="group" aria-label="Agents">
        <SectionLabel as="h3" title="Agents" />
        <div className="rows">{others.map(row)}</div>
        {!others.length && <p className="project-picker__none">{query.trim() ? "No agent matches." : "No other agent can manage it."}</p>}
      </div>
    </Dialog>
  );
}
