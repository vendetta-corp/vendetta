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

/** The Usage & Context dialog for a chat's agent; Refresh asks again. */
export function UsageDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const exists = useApp((s) => !!s.state.topics[topic]);
  const name = useApp((s) => (s.state.topics[topic]?.master ? "Master" : displayName(s.state, topic)));
  const [info, setInfo] = useState<AgentInfo>();
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(true);
  const [now, setNow] = useState(Date.now);
  const alive = useRef(true);

  const load = useCallback(async () => {
    setLoading(true);
    const result = await store.agentInfo(topic);
    if (!alive.current) return;
    if ("info" in result) {
      setInfo(result.info);
      setError(undefined);
    } else setError(result.error);
    setLoading(false);
    setNow(Date.now());
  }, [topic]);

  useEffect(() => {
    alive.current = true;
    void load();
    // Countdowns and ages stay current while it is open.
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => {
      alive.current = false;
      clearInterval(timer);
    };
  }, [load]);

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
            {info?.supported ? (
              <>
                From the agent’s own records
                {info.asOfMs ? ` · as of ${recordedAgo(info.asOfMs, now)}` : ""}
              </>
            ) : null}
          </span>
          <Button size="sm" icon={<RotateCw size={14} />} onClick={() => void load()} busy={loading && !!(info || error)} disabled={loading}>
            Refresh
          </Button>
        </>
      }
    >
      <div className="usage" aria-busy={loading || undefined}>
        {error && (
          <div className="usage__error" role="alert">
            <p>{info ? `Couldn’t refresh: ${error}` : error}</p>
            {!info && (
              <Button size="sm" onClick={() => void load()} disabled={loading}>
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
