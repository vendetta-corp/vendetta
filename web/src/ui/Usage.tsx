// A chat's agent as its own records describe it: the model, how full the
// context window is, the session's tokens, and the plan's limits.
import { RotateCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import {
  type AgentInfo,
  type SessionUsage,
  type UsageLimit,
  contextLine,
  dollars,
  fill,
  limitLabel,
  modelProvider,
  percentOf,
  planName,
  providerName,
  readTime,
  recordedAgo,
  resetsIn,
  tokens,
  whole,
} from "../kit/usage";
import { loginsLine } from "../kit/launch";
import { store, useApp } from "../model/store";
import { Button, Dialog, ProviderIcon, Spinner } from "./common";
import { ModelPicks } from "./ModelPicks";
import { StartStatus } from "./Start";
import { noteFacts } from "./agentFacts";

/** A horizontal bar of how much is used, colored by how full it is. */
export function Meter({ percent, label, text }: { percent: number; label: string; text: string }) {
  const shown = Math.round(Math.min(100, Math.max(0, percent)));
  return (
    <div className="usage__track" data-fill={fill(shown)} role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={shown} aria-valuetext={text}>
      <span className="usage__bar" style={{ width: `${shown}%` }} />
    </div>
  );
}

/** Past this a limit's figure says how old it is. */
const FRESH_MS = 2 * 60_000;

/** A plan's limits, a line each, wherever they show: how much of it is used, and when it starts again. */
export function Limits({ title, limits, now }: { title: string; limits: UsageLimit[]; now: number }) {
  const age = (limit: UsageLimit) => {
    if (!limit.asOfMs) return "age unknown";
    return now - limit.asOfMs > FRESH_MS ? `as of ${recordedAgo(limit.asOfMs, now)}` : undefined;
  };
  // One age for all of them is said once, beside the plan's name.
  const ages = new Set(limits.map(age));
  const shared = ages.size === 1 ? [...ages][0] : undefined;
  return (
    <ul className="limits" aria-label={title}>
      <li className="limits__head" aria-hidden>
        <span className="limits__title">
          {title}
          {shared && <span className="limits__age"> · {shared}</span>}
        </span>
        <span>used</span>
        <span>resets</span>
      </li>
      {limits.map((limit, index) => {
        const label = limitLabel(limit);
        const percent = Math.round(limit.usedPercent);
        const resets = limit.resetsAtMs ? resetsIn(limit.resetsAtMs, now) : undefined;
        const read = age(limit);
        return (
          <li key={`${limit.name}-${limit.scope ?? ""}-${index}`} title={[label, `${percent}% used`, resets, read].filter(Boolean).join(" · ")}>
            <span className="limits__name">{label}</span>
            <Meter percent={percent} label={label} text={`${percent}% used`} />
            <span className="limits__used num">{percent}%</span>
            <span className="limits__reset num">{resets?.replace(/^resets /, "")}</span>
            {read && !shared && <span className="limits__read">{read}</span>}
          </li>
        );
      })}
    </ul>
  );
}

/** Why a plan shows none. */
const NO_LIMITS = "No limits yet: they come with the next answer";

/** What the limits belong to: the plan by its name. */
export const limitsTitle = (plan?: string): string => (plan ? `${planName(plan)} plan` : "Plan limits");

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="usage__section" aria-label={title}>
      <h3>{title}</h3>
      {children}
    </section>
  );
}

function Stat({ label, value, note }: { label: string; value: string; note?: string }) {
  return (
    <div className="usage__stat">
      <dt>{label}</dt>
      <dd>
        <span className="num">{value}</span>
        {note && <span className="usage__note">{note}</span>}
      </dd>
    </div>
  );
}

function Session({ session }: { session: SessionUsage }) {
  return (
    <dl className="usage__grid">
      <Stat label="Input" value={tokens(session.input)} />
      <Stat label="Output" value={tokens(session.output)} note={session.reasoning ? `${tokens(session.reasoning)} reasoning` : undefined} />
      <Stat label="Cache read" value={tokens(session.cacheRead)} />
      <Stat label="Cache write" value={tokens(session.cacheWrite)} />
      <Stat label="Responses" value={whole(session.responses)} />
      {session.costUsd !== undefined && <Stat label="Cost" value={dollars(session.costUsd)} />}
    </dl>
  );
}

function Details({ info, now, topic, reread }: { info: AgentInfo; now: number; topic: string; reread: () => void }) {
  const host = useApp((s) => s.workerNameOf(s.state.topics[topic]?.worker));
  if (!info.supported) {
    return <p className="usage__unsupported">Vendetta can't read usage for {providerName(info.provider)} agents yet.</p>;
  }
  const { model, context, session, limits, plan, credits } = info;
  const percent = context?.window ? percentOf(context.used, context.window) : undefined;
  const from = [modelProvider(info), info.logins && `Logins: ${loginsLine(info.logins, host)}`].filter(Boolean).join(" · ");
  return (
    <>
      <Section title="Model">
        <ModelPicks topic={topic} info={info} reread={reread} />
        <p className="usage__detail">
          <ProviderIcon provider={info.provider} size={13} decorative />
          <span>{from}</span>
        </p>
        {model?.detail && <p className="usage__detail">{model.detail}</p>}
      </Section>
      <Section title="Context">
        {percent !== undefined && <Meter percent={percent} label="Context used" text={contextLine(context)} />}
        <p className={context ? "usage__line num" : "usage__line muted"}>{contextLine(context)}</p>
      </Section>
      {(limits.length > 0 || plan || credits) && (
        <section className="usage__section" aria-label="Limits">
          {limits.length > 0 ? (
            <Limits title={limitsTitle(plan)} limits={limits} now={now} />
          ) : (
            <>
              <h3>{limitsTitle(plan)}</h3>
              <p className="usage__line muted">{NO_LIMITS}</p>
            </>
          )}
          {credits && (
            <dl className="usage__grid">
              <Stat label="Credits" value={credits.unlimited ? "Unlimited" : credits.balance ?? ""} />
            </dl>
          )}
        </section>
      )}
      <Section title="This session">{session ? <Session session={session} /> : <p className="usage__line muted">Not recorded</p>}</Section>
    </>
  );
}

/** How often the open dialog reads its agent again. */
const REREAD_MS = 10_000;
/** How long a Refresh shows it is working at least, so a quick answer still shows. */
const SHOWN_MS = 400;

/**
 * A chat's agent as its records describe it, kept current: read at once, again
 * every 10 seconds while the page shows, at once when it shows again or the link
 * changes, and on `refresh`. A failure keeps the figures shown and says why.
 */
export function useAgentInfo(topic: string) {
  const online = useApp((s) => s.link.kind === "online");
  /** Until it runs it has no records: the server refuses. */
  const starting = useApp((s) => !!s.state.topics[topic]?.start);
  const [info, setInfo] = useState<AgentInfo>();
  const [error, setError] = useState<string>();
  /** When the figures shown arrived. */
  const [readAt, setReadAt] = useState<number>();
  /** The owner asked for the read that is out: Refresh shows it working. */
  const [asked, setAsked] = useState(false);
  const [now, setNow] = useState(Date.now);
  const alive = useRef(true);
  const choice = useApp((s) => s.state.topics[topic]?.choiceMs);
  /** The read that is out, which another joins rather than doubles. */
  const reading = useRef<Promise<void>>(undefined);

  /** Reads the agent, or joins the read that is out. */
  const read = useCallback(() => {
    reading.current ??= (async () => {
      const result = await store.agentInfo(topic, true);
      reading.current = undefined;
      if (!alive.current) return;
      const at = Date.now();
      if ("info" in result) {
        setInfo(result.info);
        noteFacts(topic, result.info);
        setError(undefined);
        setReadAt(at);
      } else setError(result.error);
      setNow(at);
    })();
    return reading.current;
  }, [topic]);

  // Its model or effort changed: a read already out may be from before that.
  const seen = useRef(choice);
  useEffect(() => {
    if (seen.current === choice) return;
    seen.current = choice;
    void Promise.resolve(reading.current).then(read);
  }, [choice, read]);

  // It restarted, maybe with another login.
  const restarting = useApp((s) => s.restarting.has(topic));
  const restarted = useRef(restarting);
  useEffect(() => {
    if (restarted.current && !restarting) void Promise.resolve(reading.current).then(read);
    restarted.current = restarting;
  }, [restarting, read]);

  const refresh = useCallback(async () => {
    const started = Date.now();
    setAsked(true);
    await read();
    const left = SHOWN_MS - (Date.now() - started);
    if (left > 0) await new Promise((done) => setTimeout(done, left));
    if (alive.current) setAsked(false);
  }, [read]);

  // Another chat's figures never show under this one.
  useEffect(() => {
    setInfo(undefined);
    setError(undefined);
    setReadAt(undefined);
  }, [topic]);

  useEffect(() => {
    alive.current = true;
    // Countdowns and ages stay current.
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => {
      alive.current = false;
      clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (starting) return;
    const again = () => {
      if (document.visibilityState === "visible") void read();
    };
    again();
    const timer = setInterval(again, REREAD_MS);
    document.addEventListener("visibilitychange", again);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", again);
    };
  }, [online, starting, read]);

  return { info, error, readAt, asked, now, starting, refresh };
}

/** When the figures shown were read, and from what. */
function Source({ info, error, readAt, asked, now }: { info?: AgentInfo; error?: string; readAt?: number; asked: boolean; now: number }) {
  return (
    <span className="usage__source">
      {readAt !== undefined && (
        <span className="usage__read">
          {asked ? (
            "Refreshing…"
          ) : (
            <>
              {error ? "Not updated since" : "Updated"}{" "}
              <time dateTime={new Date(readAt).toISOString()}>
                {readTime(readAt)}
              </time>
            </>
          )}
        </span>
      )}
      {info?.supported && (
        <>
          {readAt !== undefined && " · "}
          From the agent's own records
          {info.asOfMs ? ` · as of ${recordedAgo(info.asOfMs, now)}` : ""}
        </>
      )}
    </span>
  );
}

/** The figures, or what keeps them away: a reading, or why it failed. */
function Body({ topic, info, error, asked, now, refresh }: { topic: string; info?: AgentInfo; error?: string; asked: boolean; now: number; refresh: () => void }) {
  const start = useApp((s) => s.state.topics[topic]?.start);
  if (start)
    return (
      <div className="inspection-state" role="status">
        <StartStatus start={start} />
      </div>
    );
  return (
    <div className="usage" aria-busy={asked || (!info && !error) || undefined}>
      {error && (
        <div className="usage__error" role="alert">
          <p>{info ? `Couldn't refresh: ${error}` : error}</p>
          {!info && (
            <Button size="sm" onClick={refresh} busy={asked}>
              Try again
            </Button>
          )}
        </div>
      )}
      {info ? (
        <Details info={info} now={now} topic={topic} reread={refresh} />
      ) : (
        !error && (
          <div className="inspection-state" role="status">
            <Spinner /> Reading the agent's records
          </div>
        )
      )}
    </div>
  );
}

/** Usage & context in the inspector, as the dialog shows it, kept current beside the chat. */
export function UsagePanel({ topic }: { topic: string }) {
  const usage = useAgentInfo(topic);
  return (
    <section aria-label="Usage & context">
      <Body topic={topic} {...usage} refresh={() => void usage.refresh()} />
      <footer className="usage__foot">
        <Source {...usage} />
        <Button variant="ghost" size="sm" label="Refresh usage" icon={<RotateCw size={14} />} onClick={() => void usage.refresh()} busy={usage.asked} disabled={usage.starting} />
      </footer>
    </section>
  );
}

/** The Usage & context dialog for a chat's agent, read as `useAgentInfo` says; its foot says when the figures shown were read. */
export function UsageDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const exists = useApp((s) => !!s.state.topics[topic]);
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : displayName(s.state, topic)));
  const usage = useAgentInfo(topic);

  // A deleted chat has no agent to describe.
  useEffect(() => {
    if (!exists) onClose();
  }, [exists, onClose]);

  return (
    <Dialog
      title={name}
      onClose={onClose}
      className="dialog--usage"
      footer={
        <>
          <Source {...usage} />
          <Button size="sm" icon={<RotateCw size={14} />} onClick={() => void usage.refresh()} busy={usage.asked} disabled={usage.starting}>
            Refresh
          </Button>
        </>
      }
    >
      <Body topic={topic} {...usage} refresh={() => void usage.refresh()} />
    </Dialog>
  );
}
