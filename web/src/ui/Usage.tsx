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
import { choiceOffered, loginsLine, modelProblem, providerChoices } from "../kit/launch";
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

/** The model choice that reveals a field for typing any other model. */
const OTHER_MODEL = "\u0000other";

/**
 * Moves a chat's running agent to another model or effort, where its provider
 * takes that live: each choice is sent as it is picked, a typed model on
 * Switch or Enter, and the figures are read again once it was taken.
 */
function Switcher({ topic, info, reread }: { topic: string; info: AgentInfo; reread: () => void }) {
  const offered = useApp((s) => choiceOffered(s.state.topics[topic], providerChoices(s.launchOptions, info.provider)));
  const choices = useApp((s) => providerChoices(s.launchOptions, info.provider));
  const [typing, setTyping] = useState(false);
  const [typed, setTyped] = useState("");
  const [sending, setSending] = useState(false);
  useEffect(() => {
    void store.refreshLaunchOptions();
  }, []);
  if (!offered || !choices) return null;
  const send = async (choice: { model: string; effort: string }) => {
    setSending(true);
    const taken = await store.setAgentChoice(topic, choice, choices);
    setSending(false);
    if (taken) {
      setTyping(false);
      setTyped("");
      reread();
    }
  };
  const problem = modelProblem(typed);
  return (
    <div className="usage__switch" aria-busy={sending || undefined}>
      <label>
        <span>Switch model</span>
        <select
          value={typing ? OTHER_MODEL : ""}
          disabled={sending}
          onChange={(e) => {
            const value = e.target.value;
            if (value === OTHER_MODEL) setTyping(true);
            else if (value) void send({ model: value, effort: "" });
          }}
        >
          <option value="" disabled>
            Change…
          </option>
          {choices.models.map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
            </option>
          ))}
          <option value={OTHER_MODEL}>Other…</option>
        </select>
      </label>
      {choices.efforts.length > 0 && (
        <label>
          <span>Switch effort</span>
          <select value={info.model?.effort ?? ""} disabled={sending} onChange={(e) => e.target.value && void send({ model: "", effort: e.target.value })}>
            {!info.model?.effort && <option value="">Default</option>}
            {choices.efforts.map((effort) => (
              <option key={effort} value={effort}>
                {effort}
              </option>
            ))}
          </select>
        </label>
      )}
      {typing && (
        <div className="usage__typed">
          <input
            className="mono"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing && typed.trim() && !problem) void send({ model: typed, effort: "" });
              if (e.key === "Escape") setTyping(false);
            }}
            placeholder="Model name"
            aria-label="Model name"
            aria-invalid={!!problem}
            disabled={sending}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            autoFocus
          />
          <Button size="sm" disabled={!typed.trim() || !!problem} busy={sending} onClick={() => void send({ model: typed, effort: "" })}>
            Switch
          </Button>
          {problem && <span className="field__help is-error">{problem}</span>}
        </div>
      )}
      {sending && <Spinner size={12} label="Switching" />}
    </div>
  );
}

function Details({ info, now, topic, reread }: { info: AgentInfo; now: number; topic: string; reread: () => void }) {
  if (!info.supported) {
    return <p className="usage__unsupported">Vendetta can’t read usage for {providerName(info.provider)} agents yet.</p>;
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
          {info.logins && <p className="usage__detail">Logins · {loginsLine(info.logins)}</p>}
          <Switcher topic={topic} info={info} reread={reread} />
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

  /** Reads the agent, or joins the read that is out. */
  const read = useCallback(() => {
    reading.current ??= (async () => {
      const result = await store.agentInfo(topic, true);
      reading.current = undefined;
      if (!alive.current) return;
      const at = Date.now();
      if ("info" in result) {
        setInfo(result.info);
        setError(undefined);
        setReadAt(at);
      } else setError(result.error);
      setNow(at);
    })();
    return reading.current;
  }, [topic]);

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
  }, [online, read]);

  return { info, error, readAt, asked, now, refresh };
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
  );
}

/** The figures, or what keeps them away: a reading, or why it failed. */
function Body({ topic, info, error, asked, now, refresh }: { topic: string; info?: AgentInfo; error?: string; asked: boolean; now: number; refresh: () => void }) {
  return (
    <div className="usage" aria-busy={asked || (!info && !error) || undefined}>
      {error && (
        <div className="usage__error" role="alert">
          <p>{info ? `Couldn’t refresh: ${error}` : error}</p>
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
            <Spinner /> Reading the agent’s records
          </div>
        )
      )}
    </div>
  );
}

/** Usage & Context in the inspector, as the dialog shows it, kept current beside the chat. */
export function UsagePanel({ topic }: { topic: string }) {
  const usage = useAgentInfo(topic);
  return (
    <section className="inspector__section inspector__usage" aria-label="Usage & Context">
      <header>
        <h3>Usage &amp; Context</h3>
        <Button variant="ghost" size="sm" label="Refresh usage" icon={<RotateCw size={14} />} onClick={() => void usage.refresh()} busy={usage.asked} />
      </header>
      <Body topic={topic} {...usage} refresh={() => void usage.refresh()} />
      <p className="muted small">
        <Source {...usage} />
      </p>
    </section>
  );
}

/** The Usage & Context dialog for a chat's agent, read as `useAgentInfo` says; its foot says when the figures shown were read. */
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
          <Button size="sm" icon={<RotateCw size={14} />} onClick={() => void usage.refresh()} busy={usage.asked}>
            Refresh
          </Button>
        </>
      }
    >
      <Body topic={topic} {...usage} refresh={() => void usage.refresh()} />
    </Dialog>
  );
}
