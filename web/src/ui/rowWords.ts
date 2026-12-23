// What a chat says beside its title wherever it is listed: what it waits for, its team at work, its subagents.
import { useEffect, useState } from "react";
import * as chat from "../kit/chatState";
import { type RowWords, rowWords } from "../kit/lists";
import { type AgentState, type Topic, needsAttention, sandboxOnItsWay } from "../kit/models";
import { teamStates } from "../kit/teams";
import { useApp } from "../model/store";
import { useMinute } from "./minute";

/** Settled, or snoozed; the end of a snooze redraws what asks. */
function usePutAway(topic: Topic | undefined): boolean {
  const until = topic?.snoozedUntilMs ?? 0;
  const [, again] = useState(0);
  useEffect(() => {
    const left = until - Date.now();
    if (left <= 0) return;
    // A timer holds at most 24 days.
    const timer = setTimeout(() => again((n) => n + 1), Math.min(left + 50, 2 ** 31 - 1));
    return () => clearTimeout(timer);
  });
  return !!topic?.settled || until > Date.now();
}

/** `state` as the row shows it: unknown while its host is out of reach; `unread`, for its last words. */
export const useRowWords = (topic: Topic | undefined, state: AgentState | undefined = topic?.state, unread = false): RowWords => useWords(topic, state, unread, "row");

/** The same on a card, which has room for all it asks. */
export const useCardWords = (topic: Topic | undefined, state: AgentState | undefined): RowWords => useWords(topic, state, false, "text");

function useWords(topic: Topic | undefined, shown: AgentState | undefined, unread: boolean, asks: "row" | "text"): RowWords {
  // While its sandbox is on its way it still says what it asked, or said last.
  const state = sandboxOnItsWay(topic?.sandbox) ? topic?.state : shown;
  const preview = useApp((s) => {
    if (!topic || !state) return undefined;
    if (needsAttention(state)) return chat.asking(s.state, topic.id, state)?.[asks] ?? undefined;
    return topic.master || (unread && (state === "idle" || state === "unknown" || state === "exited")) ? chat.rowPreview(s.state, topic.id, topic.state) : undefined;
  });
  const team = useApp((s) => (topic && !topic.master ? teamStates(s.state, topic.id).join(",") : ""));
  const minute = useMinute();
  const putAway = usePutAway(topic);
  return rowWords({
    state,
    preview,
    resetsMs: state === "limited" ? topic?.limitResetsMs : undefined,
    nowMs: state === "limited" ? minute * 60_000 : 0,
    team: team ? (team.split(",") as AgentState[]) : [],
    subagents: topic?.subagents?.length ?? 0,
    master: !!topic?.master,
    unread,
    starting: !!topic?.start || !!topic?.declared?.failed,
    putAway,
  });
}

/** How a screen's agents stand, in its title bar: "3 need you · 2 working". */
export const standing = (asking: number, working: number): string => [asking > 0 && `${asking} ${asking === 1 ? "needs" : "need"} you`, working > 0 && `${working} working`].filter(Boolean).join(" · ");
