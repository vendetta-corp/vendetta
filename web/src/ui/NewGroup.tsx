// New chat's Group: its name, the agents picked for it with what the group calls each, and the list to pick from.
import { X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import * as chat from "../kit/chatState";
import { GROUP_WORDS, groupTitleOf, joinable } from "../kit/group";
import { store, useApp } from "../model/store";
import { Button, ChatPicture, TopicGlyph } from "./common";
import { AgentPicker } from "./Group";

/** What a group is made by: 16 lowercase hex digits, so the same one asked for again is one group. */
const newId = () => [...crypto.getRandomValues(new Uint8Array(8))].map((byte) => byte.toString(16).padStart(2, "0")).join("");

/** The id each choice was asked for by: the same again is one group, however often the answer is lost, its form is closed or its agents' titles change, and another is another. */
const asked = new Map<string, string>();

/** Its body and foot, under New chat's head. */
export function NewGroup({ onClose }: { onClose: () => void }) {
  const all = useApp((s) => s.state.topics);
  const harnesses = useApp((s) => s.harnesses);
  const online = useApp((s) => s.link.kind === "online");
  const [title, setTitle] = useState("");
  /** The chats picked, in order, with the name typed for each. */
  const [agents, setAgents] = useState<{ topic: string; name?: string }[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => void (live.current = false);
  }, []);
  const topics = agents.map((agent) => agent.topic);
  const picked = topics.join("\n");
  const joins = useMemo(() => joinable(store.state, undefined, picked ? picked.split("\n") : [], harnesses), [all, picked, harnesses]);
  const own = (topic: string) => chat.displayName({ topics: all }, topic);
  const suggested = groupTitleOf(agents.map((agent) => agent.name?.trim() || own(agent.topic)));
  // One that can't join any more, such as a chat deleted meanwhile, holds the group up with its reason in the list.
  const ready = agents.length > 0 && topics.every((topic) => joins.some((it) => it.topic === topic && !it.why));

  const toggle = (topic: string) => {
    setError(undefined);
    setAgents((now) => (now.some((agent) => agent.topic === topic) ? now.filter((agent) => agent.topic !== topic) : [...now, { topic }]));
  };
  const create = async () => {
    if (!ready || busy) return;
    setBusy(true);
    setError(undefined);
    const named = title.trim() || suggested;
    const joining = agents.map(({ topic, name }) => ({ topic, name: name?.trim() || own(topic) }));
    const chosen = JSON.stringify([title.trim(), agents.map(({ topic, name }) => [topic, name?.trim() || null])]);
    const id = asked.get(chosen) ?? newId();
    asked.set(chosen, id);
    const outcome = await store.createGroup(id, named, joining);
    // Made, the same choice is another group next time.
    if (outcome.kind === "done") asked.delete(chosen);
    if (!live.current) {
      if (outcome.kind !== "done") store.showToast(outcome.message, true);
      return;
    }
    setBusy(false);
    if (outcome.kind === "done") onClose();
    else setError(outcome.message);
  };
  return (
    <form
      className="new-group"
      onSubmit={(event) => {
        event.preventDefault();
        void create();
      }}
    >
      <div className="new-group__body">
        <label className="field">
          <span className="field__label">Name</span>
          <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder={suggested || "Named after its agents"} autoComplete="off" />
        </label>
        {agents.length > 0 && (
          <ul className="new-group__agents" aria-label="Agents of the group">
            {agents.map(({ topic, name }) => (
              <li key={topic} className="new-group__agent">
                {all[topic] && <TopicGlyph topic={all[topic]} />}
                <ChatPicture avatar={all[topic]?.avatar} />
                <input
                  value={name ?? own(topic)}
                  aria-label={`What the group calls ${own(topic)}`}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(e) => setAgents((now) => now.map((agent) => (agent.topic === topic ? { topic, name: e.target.value } : agent)))}
                />
                <Button size="sm" variant="ghost" icon={<X size={15} />} label={`Leave out ${own(topic)}`} onClick={() => toggle(topic)} />
              </li>
            ))}
          </ul>
        )}
        <p className="dialog__lead">{GROUP_WORDS.adding}</p>
        <AgentPicker joins={joins} picked={topics} onPick={toggle} />
      </div>
      <footer className="new-chat__foot new-group__foot">
        {error && (
          <p className="new-chat__error" role="alert">
            {error}
          </p>
        )}
        <span className="new-chat__spacer" />
        <Button variant="primary" type="submit" className="new-chat__start" busy={busy} disabled={!ready || !online} label={busy ? "Creating" : "Create the group"}>
          Create
        </Button>
      </footer>
    </form>
  );
}
