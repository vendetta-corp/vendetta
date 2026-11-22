// Command mode's agent rows: a Master reply's line that is one agent's link, drawn as that agent live.
import { createContext, useContext, useMemo } from "react";
import * as chat from "../kit/chatState";
import { stateLabel } from "../kit/models";
import { parseReference } from "../kit/references";
import { store, useApp } from "../model/store";
import { ProjectBar, StateGlyph, cx } from "./common";

/** Inside the command screen's Master chat: the chat each conversation hash its replies name opens, as their `refs` say. */
export const AgentRows = createContext<ReadonlyMap<string, string> | null>(null);

/** The chats a chat's messages name by conversation hash. */
export function useLinkedTopics(topic?: string): ReadonlyMap<string, string> {
  const list = useApp((s) => s.state.messages[chat.key(topic)]);
  return useMemo(() => {
    const out = new Map<string, string>();
    for (const message of list ?? [])
      for (const ref of message.refs ?? []) {
        const hash = parseReference(ref.link)?.hash;
        if (hash && ref.topic) out.set(hash, ref.topic);
      }
    return out;
  }, [list]);
}

/** Whether this is the command screen, where agent lines are rows. */
export function useInCommand(): boolean {
  return useContext(AgentRows) !== null;
}

/** An agent line naming a conversation this client has no chat for: its link text, else a plain stand-in, never the address. */
export function UnknownAgentRow({ label }: { label?: string }) {
  return (
    <span className="agent-row agent-row--unknown" title="An agent this client doesn't know">
      <span className="agent-row__title">{label ?? "An agent this client doesn't know"}</span>
      {label && <span className="agent-row__now">not on this client</span>}
    </span>
  );
}

/** The chat an agent line names, in the command screen: none outside it, or for a hash this client does not know. */
export function useAgentRow(hash: string | undefined): string | undefined {
  const linked = useContext(AgentRows);
  return useApp((s) => {
    if (!linked || !hash) return undefined;
    const topic = linked.get(hash) ?? s.topicOfHash(hash);
    return topic && s.state.topics[topic] ? topic : undefined;
  });
}

/** One agent the Master named: its state, title, project, and what it does now, kept current. Opens its chat beside the Master. */
export function AgentRow({ topic, hash }: { topic: string; hash: string }) {
  const info = useApp((s) => s.view.topics[topic]);
  const title = useApp((s) => chat.displayName(s.state, topic));
  const project = useApp((s) => (info?.group ? s.state.groups[info.group]?.name : undefined));
  const now = useApp((s) => {
    const agent = s.state.topics[topic];
    if (!agent) return undefined;
    const plan = s.state.progress[topic]?.summary.now?.text;
    if (agent.state === "running" && plan) return plan;
    return chat.rowPreview(s.state, topic, agent.state) || stateLabel[agent.state];
  });
  const open = useApp((s) => s.command?.lookingAt?.topic === topic);
  if (!info) return null;
  return (
    <button type="button" className={cx("agent-row", open && "is-open")} aria-pressed={open} onClick={() => store.lookAt(open ? undefined : { topic, hash })}>
      <StateGlyph state={info.state} size={9} />
      <span className="agent-row__title">{title}</span>
      {project && (
        <span className="agent-row__project">
          <ProjectBar project={project} small />
          {project}
        </span>
      )}
      <span className="agent-row__now">{now}</span>
    </button>
  );
}

