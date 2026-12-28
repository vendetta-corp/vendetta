// What an agent is at now, in a line of words: the strip on its message box and the info window say it.
import { useEffect, useMemo, useState } from "react";
import * as chat from "../../kit/chatState";
import { type StripLine, stripLine } from "../../kit/lists";
import { type AgentState, type Topic, currentTool, elapsedText, unreachableWorker } from "../../kit/models";
import { teamStates } from "../../kit/teams";
import { store, useApp } from "../../model/store";
import { SANDBOX_DOWN } from "../common";
import { useMinute } from "../minute";

/**
 * Nothing while its agent is simply ready. `doing` says a running turn's step in hand or its call in flight; without
 * it, only that it works. `inChat`: it stands in the chat itself, where the card that takes an answer says what waits.
 */
export function useStrip(topic: string | undefined, { doing = false, inChat = false } = {}): StripLine | null {
  const info = useApp((s) => (topic ? s.view.topics[topic] : undefined));
  // Its sharer's Vendetta, out of reach, says so as its host does.
  const away = useApp((s) => (unlinked(info) ? `${info!.shared!.by}'s Vendetta` : unreachableWorker(info, s.endpoints) ? s.workerNameOf(info?.worker) : undefined));
  const list = useApp((s) => (topic ? s.state.messages[topic] : undefined));
  const team = useApp((s) => (topic && s.state.topics[topic]?.state === "team_working" ? teamStates(s.state, topic).join(",") : ""));
  const progress = useApp((s) => (doing && topic ? s.state.progress[topic] : undefined));
  const waited = useApp((s) => (info ? chat.activity(s.state, info) : 0));
  const asked = useApp((s) => inChat && !!info && !!chat.asking(s.state, info.id, info.state)?.message);
  const running = info?.state === "running";
  const seen = useApp((s) => (topic ? s.runningSince.get(topic) : undefined));
  const started = info?.turnStartedMs;
  const since = useMemo(
    () => (running ? chat.turnStart(store.state, topic, seen ?? Date.now(), started) : undefined),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [list, topic, seen, started, running],
  );
  // The step in hand, never one that waits or is blocked.
  const step = useMemo(() => {
    const plan = progress && chat.planBar(store.state, topic);
    return plan?.stepStatus === "running" ? plan.step : undefined;
  }, [topic, progress]);
  const minute = useMinute();
  if (!info) return null;
  const call = doing ? currentTool(info)?.call : undefined;
  const sandbox = info.sandbox && info.sandbox.state !== "running" ? info.sandbox : undefined;
  return stripLine({
    state: info.start ? "starting" : info.state,
    asked,
    sharer: info.shared?.by,
    away,
    sandbox: sandbox?.name,
    sandboxDown: sandbox && SANDBOX_DOWN[sandbox.state as keyof typeof SANDBOX_DOWN],
    step,
    call: call && !call.done ? { name: call.name, detail: call.detail } : undefined,
    team: team ? (team.split(",") as AgentState[]) : undefined,
    jobs: info.backgroundJobs,
    jobsSinceMs: info.backgroundSinceMs,
    resetsMs: info.state === "limited" ? info.limitResetsMs : undefined,
    compactingMs: info.compactingMs,
    sinceMs: running ? since : waited,
    over: !!info.ended,
    nowMs: info.state === "limited" ? minute * 60_000 : 0,
  });
}

const unlinked = (info: Topic | undefined): boolean => !!info?.shared && info.shared.state !== "linked";

/** How long something has gone on, counting while it shows: "40s", then "12m", "1h 5m". */
export function Since({ ms, className }: { ms: number; className?: string }) {
  const [now, setNow] = useState(Date.now);
  const early = now - ms < 60_000;
  useEffect(() => {
    const tick = () => setNow(Date.now());
    tick();
    const timer = setInterval(tick, early ? 1000 : 15_000);
    return () => clearInterval(timer);
  }, [early, ms]);
  return <span className={`num ${className ?? ""}`.trim()}>{elapsedText(Math.max(0, now - ms))}</span>;
}
