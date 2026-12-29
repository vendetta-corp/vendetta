// A live chat drawn from the message log (docs/app-protocol.md, "A live chat from the log"): follows its rows while it is
// shown, and draws them with what came live, again as either changes.
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import * as chatState from "../../kit/chatState";
import type { LogSays, LogStand } from "../../kit/log";
import { formatMoment } from "../../kit/time";
import { store, useApp } from "../../model/store";

export interface Logged {
  /** How its rows stand; none until what this device keeps is read. */
  stand?: LogStand;
  /** Another object each time it was drawn anew: `chat.rows` and what else reads the chat are of that drawing. */
  drawn: object | undefined;
  /** What it says beside its messages; `empty`: it draws none. */
  says(empty: boolean): LogSays | undefined;
  again(): void;
}

/** None for a chat drawn from its messages, also while its rows are first read (`drawsMessages`). */
export function useLogged(topic?: string): Logged | undefined {
  const isLogged = useApp((s) => !!s.logOf(topic));
  const worker = useApp((s) => s.logOf(topic)?.worker ?? "");
  const chat = useApp((s) => s.logOf(topic)?.chat ?? "");
  const view = useApp((s) => (isLogged ? s.log.view(worker, chat) : undefined));
  const live = useApp((s) => (isLogged && topic ? s.state.messages[topic] : undefined));
  const written = useSyncExternalStore(
    useCallback((listener) => (isLogged && topic ? store.subscribeLiveText(topic, listener) : () => {}), [isLogged, topic]),
    () => (isLogged && topic ? store.liveTextVersion(topic) : 0),
  );
  const running = useApp((s) => isLogged && !!topic && s.state.topics[topic]?.state === "running");
  const [due, setDue] = useState(0);
  useEffect(() => (isLogged ? store.log.show(worker, chat) : undefined), [isLogged, worker, chat]);
  const drawn = useMemo(
    () => (view && topic ? store.log.drawLive(topic) : undefined),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [view, topic, live, written, running, due],
  );
  // What never got its row goes, though nothing comes to say so.
  useEffect(() => {
    if (drawn?.againMs === undefined) return;
    const timer = setTimeout(() => setDue((n) => n + 1), drawn.againMs);
    return () => clearTimeout(timer);
  }, [drawn]);
  if (!isLogged || !topic || chatState.drawsMessages(store.state, topic)) return undefined;
  const stand = view?.stand;
  return {
    stand,
    drawn,
    says: (empty) => store.log.says(worker, chat, empty, stand?.as_of === undefined ? "" : formatMoment(new Date(stand.as_of))),
    again: () => store.log.retry(worker, chat),
  };
}
