// A new agent's start in its chat and its row, only as the kit's `start_view` words it.
import { Loader2, RotateCw, SquareTerminal, TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
import { type StartView, startView } from "../kit/start";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { Button, cx } from "./common";

/** The web's tone for each of the kit's: grey while starting, yellow when it needs the owner, red once failed. */
export const startTone: Record<StartView["tone"], string> = { quiet: "quiet", attention: "ask", error: "alarm" };

/** What the start shows now; a start still going is worded again every two seconds, as iOS, so "taking longer" comes on time. */
export function useStartView(start: Wire.Start | undefined): StartView | undefined {
  const [now, setNow] = useState(Date.now);
  const ticking = !!start && start.phase !== "failed";
  useEffect(() => {
    if (!ticking) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 2000);
    return () => clearInterval(timer);
  }, [ticking, start?.since_ms]);
  return start ? startView(start, Math.max(now, start.since_ms)) : undefined;
}

/** A start's mark, as iOS's `StartMark`: a spinner in its tone while it goes on, a warning once it failed. */
function StartMark({ view, size }: { view: StartView; size: number }) {
  return (
    <span className={cx("start-mark", `tone-${startTone[view.tone]}`)} aria-hidden>
      {view.spinner ? <Loader2 size={size} className="spin" /> : <TriangleAlert size={size} />}
    </span>
  );
}

/** The chat's start, a bar above the composer as iOS's `StartBar`: what it waits on, that it is slow, or why it failed, with Retry. */
export function StartCard({ topic, start }: { topic: string; start: Wire.Start }) {
  const view = useStartView(start);
  const retrying = useApp((s) => s.startRetries.has(topic));
  const headless = useApp((s) => s.state.topics[topic]?.headless);
  if (!view) return null;
  return (
    <div className={cx("start", `tone-${startTone[view.tone]}`)} data-phase={view.phase}>
      <StartMark view={view} size={15} />
      <div className="start__words" role="status" aria-live="polite">
        <span className="start__title">{view.title}</span>
        {view.detail && <span className="start__detail">{view.detail}</span>}
      </div>
      {view.phase === "needs_you" && !headless && (
        // Its terminal holds the prompt: a read-only look at it, beside where to answer.
        <Button size="sm" variant="secondary" icon={<SquareTerminal size={14} />} onClick={() => store.inspect(topic)}>
          Open terminal
        </Button>
      )}
      {view.retry && (
        <Button size="sm" variant="secondary" icon={retrying ? undefined : <RotateCw size={14} />} busy={retrying} title="Starts the agent again in this chat" onClick={() => void store.retryStart(topic)}>
          Retry
        </Button>
      )}
    </div>
  );
}

/** A row's line while its agent starts, as iOS's `StartLine`: its mark and the start's title, in its tone. */
export function StartStatus({ start, className }: { start: Wire.Start; className?: string }) {
  const view = useStartView(start);
  if (!view) return null;
  return (
    <span className={cx("start-line", `tone-${startTone[view.tone]}`, className)} data-phase={view.phase} title={view.detail}>
      <StartMark view={view} size={11} />
      <span className="start-line__text">{view.title}</span>
    </span>
  );
}

/** A one-line row's mark while its agent starts: the start's mark in its tone, its words on hover and to a screen reader. */
export function StartIcon({ start, className }: { start: Wire.Start; className?: string }) {
  const view = useStartView(start);
  if (!view) return null;
  return (
    <span className={cx("start-icon", `tone-${startTone[view.tone]}`, className)} data-phase={view.phase} role="status" aria-label={view.title} title={view.detail ? `${view.title}: ${view.detail}` : view.title}>
      <StartMark view={view} size={12} />
    </span>
  );
}
