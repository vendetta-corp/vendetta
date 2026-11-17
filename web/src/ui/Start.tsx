// A new agent's start in its chat and its row, only as the kit's `start_view` words it.
import { CircleAlert, Loader2, RotateCw, TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
import { type StartView, startView } from "../kit/start";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { Button, cx } from "./common";

/** The web's tone for each of the kit's: grey while starting, yellow when it needs the owner, red once failed. */
export const startTone: Record<StartView["tone"], string> = { quiet: "quiet", attention: "ask", error: "alarm" };

/** What the start shows now; a start still spinning is worded again each second, so "taking longer" comes on time. */
export function useStartView(start: Wire.Start | undefined): StartView | undefined {
  const [now, setNow] = useState(Date.now);
  const ticking = !!start && start.phase !== "failed";
  useEffect(() => {
    if (!ticking) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [ticking, start?.since_ms]);
  return start ? startView(start, Math.max(now, start.since_ms)) : undefined;
}

/** The chat's start, above the composer: what it waits on, and what the owner can do. */
export function StartCard({ topic, start }: { topic: string; start: Wire.Start }) {
  const view = useStartView(start);
  const retrying = useApp((s) => s.startRetries.has(topic));
  if (!view) return null;
  const tone = startTone[view.tone];
  return (
    <div className="start-slot">
    <div className={cx("start", `is-${view.phase}`)} data-phase={view.phase}>
      <span className={cx("start__mark", `tone-${tone}-text`)} aria-hidden>
        {view.spinner && view.tone === "quiet" ? <Loader2 size={16} className="spin" /> : view.tone === "attention" ? <TriangleAlert size={16} /> : <CircleAlert size={16} />}
      </span>
      <div className="start__words" role="status" aria-live="polite">
        <span className="start__title">{view.title}</span>
        {view.detail && <span className="start__detail">{view.detail}</span>}
      </div>
      <div className="start__actions">
        {view.retry && (
          <Button size="sm" variant="primary" icon={<RotateCw size={14} />} busy={retrying} onClick={() => void store.retryStart(topic)}>
            Retry
          </Button>
        )}
      </div>
    </div>
    </div>
  );
}

/** A row's second line while its agent starts: the start's title, in its tone. */
export function StartStatus({ start, className }: { start: Wire.Start; className?: string }) {
  const view = useStartView(start);
  if (!view) return null;
  return (
    <span className={cx("q-status", `tone-${startTone[view.tone]}`, className)} data-phase={view.phase} title={view.detail}>
      <span className="q-status__text">{view.title}</span>
    </span>
  );
}
