// What an agent's own records say of it, read once when its chat opens and again when a turn starts or ends
// and when the server says its model or effort changed (`choiceMs`):
// and, while its turn runs in view, every 30 seconds for how full its context is:
// the header's model, the composer's chips and the context ring read it. Usage keeps its own, polled read.
import { useEffect, useState } from "react";
import type { AgentInfo } from "../kit/usage";
import { store, useApp } from "../model/store";

/** How often a turn in view is read again. */
export const FIGURE_MS = 30_000;

const known = new Map<string, AgentInfo>();
/** A read already out, and the change it was asked after: a second reader of the same chat joins it, but for a later one. */
const reading = new Map<string, { after?: number; info: Promise<AgentInfo | undefined> }>();

const listeners = new Set<(topic: string, info: AgentInfo) => void>();

/** A fresher read from elsewhere (Usage, after a model or effort switch) replaces what the header and composer show. */
export function noteFacts(topic: string, info: AgentInfo) {
  known.set(topic, info);
  for (const listener of listeners) listener(topic, info);
}

function read(topic: string, after?: number): Promise<AgentInfo | undefined> {
  const out = reading.get(topic);
  if (out && out.after === after) return out.info;
  const asked = {
    after,
    info: store.agentInfo(topic, true).then((result) => {
      // A later read is out: this answer may be from before the change it was asked after.
      if (reading.get(topic) !== asked) return undefined;
      reading.delete(topic);
      if (!("info" in result)) return undefined;
      known.set(topic, result.info);
      return result.info;
    }),
  };
  reading.set(topic, asked);
  return asked.info;
}

export function useAgentFacts(topic: string | undefined, running: boolean): AgentInfo | undefined {
  const online = useApp((s) => s.link.kind === "online");
  const choice = useApp((s) => (topic ? s.state.topics[topic]?.choiceMs : undefined));
  const [info, setInfo] = useState<AgentInfo | undefined>(() => (topic ? known.get(topic) : undefined));
  useEffect(() => {
    const heard = (changed: string, fresh: AgentInfo) => changed === topic && setInfo(fresh);
    listeners.add(heard);
    return () => void listeners.delete(heard);
  }, [topic]);
  useEffect(() => {
    // Another endpoint, or none: what was read belongs to the one before.
    if (!online) {
      known.clear();
      setInfo(undefined);
      return;
    }
    setInfo(topic ? known.get(topic) : undefined);
    if (!topic) return;
    let live = true;
    void read(topic, choice).then((fresh) => {
      if (live && fresh) setInfo(fresh);
    });
    return () => {
      live = false;
    };
  }, [topic, running, online, choice]);
  // One that counts tokens and names no window never says how full it is; after a compaction it has no count yet.
  const tells = !info || (info.supported && (!info.context || !!info.context.window));
  useEffect(() => {
    if (!topic || !online || !running || !tells) return;
    let live = true;
    let at = Date.now();
    const again = () => {
      if (document.visibilityState === "hidden") return;
      at = Date.now();
      void read(topic, choice).then((fresh) => {
        if (live && fresh) setInfo(fresh);
      });
    };
    const back = () => Date.now() - at >= FIGURE_MS && again();
    const timer = setInterval(again, FIGURE_MS);
    document.addEventListener("visibilitychange", back);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", back);
    };
  }, [topic, running, online, choice, tells]);
  return info;
}
