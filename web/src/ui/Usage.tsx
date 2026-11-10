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
import { store, useApp } from "../model/store";
import { Button, Dialog, Spinner } from "./common";

/** A horizontal bar of how much is used, colored by how full it is. */
export function Meter({ percent, label, text }: { percent: number; label: string; text: string }) {
  const shown = Math.round(Math.min(100, Math.max(0, percent)));
  return (
    <div className="usage__track" data-fill={fill(shown)} role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={shown} aria-valuetext={text}>
      <span className="usage__bar" style={{ width: `${shown}%` }} />
    </div>
  );
}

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
      <Stat label="Output" value={tokens(session.output)} note={session.reasoning ? `of which reasoning ${tokens(session.reasoning)}` : undefined} />
      <Stat label="Cache read" value={tokens(session.cacheRead)} />
      <Stat label="Cache write" value={tokens(session.cacheWrite)} />
      <Stat label="Responses" value={whole(session.responses)} />
      {session.costUsd !== undefined && <Stat label="Cost" value={dollars(session.costUsd)} />}
    </dl>
  );
}

function Limit({ limit, now }: { limit: UsageLimit; now: number }) {
  const label = limitLabel(limit);
  const percent = Math.round(limit.usedPercent);
  return (
    <li className="usage__limit">
      <div className="usage__limit-head">
        <span className="usage__limit-name">{label}</span>
        <span className="num">{percent}% used</span>
      </div>
      <Meter percent={percent} label={label} text={`${percent}% used`} />
      {(limit.resetsAtMs || limit.asOfMs) && (
        <div className="usage__limit-foot">
          {limit.resetsAtMs ? <span>{resetsIn(limit.resetsAtMs, now)}</span> : <span />}
          {limit.asOfMs && <span className="muted">as of {recordedAgo(limit.asOfMs, now)}</span>}
        </div>
      )}
    </li>
  );
}

function Details({ info, now }: { info: AgentInfo; now: number }) {
  if (!info.supported) {
    return <p className="usage__unsupported">Muxscope can’t read usage for {providerName(info.provider)} agents yet.</p>;
  }
  const { model, context, session, limits, plan, credits } = info;
  const percent = context?.window ? percentOf(context.used, context.window) : undefined;
  return (
    <>
      <Section title="Model">
        <div className="usage__model">
          <strong className="usage__model-name" title={model?.id || undefined}>
            {model ? model.name || model.id : <span className="muted">Not recorded</span>}
          </strong>
          <div className="usage__model-meta">
            <span>{modelProvider(info)}</span>
            {model?.effort && <span className="chip usage__effort">{model.effort} effort</span>}
          </div>
          {model?.detail && <p className="usage__detail">{model.detail}</p>}
        </div>
      </Section>
      <Section title="Context">
        {percent !== undefined && <Meter percent={percent} label="Context used" text={contextLine(context)} />}
        <p className={context ? "usage__line num" : "usage__line muted"}>{contextLine(context)}</p>
      </Section>
      <Section title="This session">{session ? <Session session={session} /> : <p className="usage__line muted">Not recorded</p>}</Section>
      {(limits.length > 0 || plan || credits) && (
        <Section title="Limits">
          {limits.length > 0 && (
            <ul className="usage__limits">
              {limits.map((limit, index) => (
                <Limit key={`${limit.name}-${limit.scope ?? ""}-${index}`} limit={limit} now={now} />
              ))}
            </ul>
          )}
          {(plan || credits) && (
            <dl className="usage__grid usage__grid--plan">
              {plan && <Stat label="Plan" value={planName(plan)} />}
              {credits && <Stat label="Credits" value={credits.unlimited ? "Unlimited" : credits.balance ?? ""} />}
            </dl>
          )}
        </Section>
      )}
    </>
  );
}

/** How often the open dialog reads its agent again, as the board does its canvas. */
const REREAD_MS = 10_000;
/** How long a Refresh shows it is working at least, so a quick answer still shows. */
const SHOWN_MS = 400;

/** The Usage & Context dialog for a chat's agent. It reads the agent again every 10
 *  seconds while the page shows, at once when the page shows again or the link
 *  changes, and on Refresh; its foot says when the figures shown were read. */
export function UsageDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const exists = useApp((s) => !!s.state.topics[topic]);
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : displayName(s.state, topic)));
  const online = useApp((s) => s.link.kind === "online");
  const [info, setInfo] = useState<AgentInfo>();
  const [error, setError] = useState<string>();
  /** When the figures shown arrived. */
  const [readAt, setReadAt] = useState<number>();
  /** The owner asked for the read that is out: Refresh shows it working. */
  const [asked, setAsked] = useState(false);
  const [now, setNow] = useState(Date.now);
  const alive = useRef(true);
  /** The read that is out, which another joins rather than doubles. */
  const reading = useRef<Promise<void>>(undefined);
  /** The opening read or the owner's is out: its failure is a toast as well. */
  const loud = useRef(false);

  /** Reads the agent, or joins the read that is out. A failure keeps the figures shown. */
  const read = useCallback(
    (byOwner: boolean) => {
      if (byOwner) loud.current = true;
      reading.current ??= (async () => {
        const result = await store.agentInfo(topic, true);
        reading.current = undefined;
        if (!alive.current) return;
        const at = Date.now();
        if ("info" in result) {
          setInfo(result.info);
          setError(undefined);
          setReadAt(at);
        } else {
          // Said in the sheet itself, once: a toast would repeat it over it.
          setError(result.error);
        }
        loud.current = false;
        setNow(at);
      })();
      return reading.current;
    },
    [topic],
  );

  const refresh = useCallback(async () => {
    const started = Date.now();
    setAsked(true);
    await read(true);
    const left = SHOWN_MS - (Date.now() - started);
    if (left > 0) await new Promise((done) => setTimeout(done, left));
    if (alive.current) setAsked(false);
  }, [read]);

  useEffect(() => {
    alive.current = true;
    void read(true);
    // Countdowns and ages stay current while it is open.
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => {
      alive.current = false;
      clearInterval(timer);
    };
  }, [read]);

  // Again every 10 seconds while the page shows, and at once when it shows again or
  // the link comes and goes; a failure here is no toast.
  useEffect(() => {
    const again = () => {
      if (document.visibilityState === "visible") void read(false);
    };
    again();
    const timer = setInterval(again, REREAD_MS);
    document.addEventListener("visibilitychange", again);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", again);
    };
  }, [online, read]);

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
          <span className="usage__source">
            {readAt !== undefined && (
              <span className="usage__read">
                {asked ? (
                  "Refreshing…"
                ) : (
                  <>
                    {error ? "Not updated since" : "Updated"}{" "}
                    <time className="mono num" dateTime={new Date(readAt).toISOString()}>
                      {readTime(readAt)}
                    </time>
                  </>
                )}
              </span>
            )}
            {info?.supported && (
              <>
                {readAt !== undefined && " · "}
                From the agent’s own records
                {info.asOfMs ? ` · as of ${recordedAgo(info.asOfMs, now)}` : ""}
              </>
            )}
          </span>
          <Button size="sm" icon={<RotateCw size={14} />} onClick={() => void refresh()} busy={asked}>
            Refresh
          </Button>
        </>
      }
    >
      <div className="usage" aria-busy={asked || (!info && !error) || undefined}>
        {error && (
          <div className="usage__error" role="alert">
            <p>{info ? `Couldn’t refresh: ${error}` : error}</p>
            {!info && (
              <Button size="sm" onClick={() => void refresh()} busy={asked}>
                Try again
              </Button>
            )}
          </div>
        )}
        {info ? (
          <Details info={info} now={now} />
        ) : (
          !error && (
            <div className="inspection-state" role="status">
              <Spinner /> Reading the agent’s records
            </div>
          )
        )}
      </div>
    </Dialog>
  );
}
