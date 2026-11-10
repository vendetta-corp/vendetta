// Providers on screen (docs/app-protocol.md "Providers"): Settings → Connections,
// and the project source picker New project opens. Everything shown comes from
// the provider's own data; nothing here names one.
import { Box, Cloud, Code, Copy, ExternalLink, GitBranch, KeyRound, Lock, Mic, Search, Server, Sparkles, UserRound } from "lucide-react";
import { type ComponentType, useEffect, useRef, useState } from "react";
import { type ButtonAction, type Provider, type ProviderFlow, type ProviderItem, type ProviderSymbol, buttons, flowOf, iconSymbol, parseProviderItems, remaining, statusLine, statusTone } from "../kit/providers";
import { relative } from "../kit/time";
import { store, useApp } from "../model/store";
import { Button, SectionLabel, Spinner, cx } from "./common";

const SYMBOLS: Record<ProviderSymbol, ComponentType<{ size?: number; "aria-hidden"?: boolean }>> = {
  code: Code,
  git: GitBranch,
  cloud: Cloud,
  key: KeyRound,
  mic: Mic,
  sparkles: Sparkles,
  server: Server,
  person: UserRound,
  box: Box,
};

/** A provider's icon: its own small image, or one of the fixed symbols (any other as a box). */
export function ProviderGlyph({ provider, size = 18 }: { provider: Provider; size?: number }) {
  if (provider.icon.image) return <img className="provider-glyph" src={provider.icon.image} width={size} height={size} alt="" aria-hidden />;
  const Symbol = SYMBOLS[iconSymbol(provider.icon.symbol)];
  return <Symbol size={size} aria-hidden />;
}

const ACTION_LABEL: Record<ButtonAction, string> = { connect: "Connect", disconnect: "Disconnect", cancel: "Cancel" };
const TONE_CLASS = { live: "tone-live-text", alarm: "tone-alarm-text", muted: "muted" } as const;

/** Settings → Connections: every provider, its status, and what can be done with it now. */
export function ConnectionsPanel() {
  const version = useApp((s) => s.state.providersVersion);
  const providers = useApp((s) => s.state.providers);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online && version && !providers) void store.refreshProviders();
  }, [online, version]);
  if (!version) return null;
  return (
    <section className="panel" aria-label="Connections">
      <SectionLabel title="Connections" />
      {!providers ? (
        <p className="small muted">
          <Spinner size={12} /> Reading…
        </p>
      ) : providers.length === 0 ? (
        <p className="small muted">Nothing to connect here yet.</p>
      ) : (
        providers.map((p) => <ProviderRow key={p.id} provider={p} />)
      )}
    </section>
  );
}

function ProviderRow({ provider }: { provider: Provider }) {
  const simple = useApp((s) => s.simple);
  const busy = useApp((s) => s.providerBusy);
  const [refusal, setRefusal] = useState<string>();
  const flow = flowOf(provider);
  const call = async (action: string, args?: Record<string, unknown>) => {
    setRefusal(undefined);
    const outcome = await store.providerCall(provider.id, action, args);
    if (outcome.kind === "failed") setRefusal(outcome.message);
    else if (outcome.kind === "uncertain") setRefusal(`${outcome.message} It may or may not have happened; look before trying again.`);
    return outcome;
  };
  // Cancel belongs to the flow's own block while one shows.
  const shown = buttons(provider).filter((a) => !(flow && a === "cancel"));
  return (
    <div className="provider" role="group" aria-label={provider.name}>
      <div className="setting">
        <ProviderGlyph provider={provider} />
        <div className="setting__text">
          <strong>{provider.name}</strong>
          {!simple && provider.description && <span className="small muted">{provider.description}</span>}
          <span className={cx("small", TONE_CLASS[statusTone(provider)])}>{statusLine(provider)}</span>
        </div>
        {shown.map((action) => (
          <Button key={action} size="sm" variant={action === "connect" ? "primary" : "secondary"} busy={busy.has(`${provider.id}:${action}`)} onClick={() => void call(action)}>
            {ACTION_LABEL[action]}
          </Button>
        ))}
      </div>
      {flow && <Flow provider={provider} kind={flow.kind} flow={flow.flow} call={call} />}
      {refusal && (
        <p className="small tone-alarm-text provider__refusal" role="alert">
          {refusal}
        </p>
      )}
    </div>
  );
}

/** Ticks once a second while mounted, for a countdown. */
function useNow(on: boolean): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!on) return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [on]);
  return now;
}

function Flow({ provider, kind, flow, call }: { provider: Provider; kind: string; flow: ProviderFlow; call: (action: string, args?: Record<string, unknown>) => Promise<unknown> }) {
  const busy = useApp((s) => s.providerBusy);
  const [secret, setSecret] = useState("");
  const now = useNow(flow.expires_ms !== undefined);
  const cancel = provider.actions.includes("cancel") && (
    <Button size="sm" variant="ghost" busy={busy.has(`${provider.id}:cancel`)} onClick={() => void call("cancel")}>
      Cancel
    </Button>
  );
  const open = flow.url && (
    <a className="btn btn--secondary btn--sm" href={flow.url} target="_blank" rel="noopener noreferrer">
      <ExternalLink size={14} aria-hidden /> Open {new URL(flow.url, location.href).host}
    </a>
  );
  const expiry = flow.expires_ms !== undefined && (
    <span className="small muted mono" aria-label="Time left">
      {remaining(flow.expires_ms, now)}
    </span>
  );
  if (kind === "device_code")
    return (
      <div className="provider-flow" aria-label={`Connect ${provider.name}`}>
        <span className="small muted">Enter this code on the page that opens:</span>
        <div className="provider-flow__code">
          <code className="mono">{flow.code}</code>
          <Button size="sm" variant="ghost" label="Copy code" icon={<Copy size={14} />} onClick={() => void navigator.clipboard?.writeText(flow.code ?? "").then(() => store.showToast("Code copied"))} />
          {expiry}
        </div>
        <div className="provider-flow__actions">
          {open}
          {cancel}
        </div>
      </div>
    );
  if (kind === "open_url")
    return (
      <div className="provider-flow" aria-label={`Connect ${provider.name}`}>
        <span className="small muted">Finish connecting on the page that opens. This updates by itself.</span>
        <div className="provider-flow__actions">
          {open}
          {expiry}
          {cancel}
        </div>
      </div>
    );
  if (kind === "secret")
    return (
      <form
        className="provider-flow"
        aria-label={`Connect ${provider.name}`}
        onSubmit={async (e) => {
          e.preventDefault();
          if (!secret) return;
          await call("submit", { secret });
          // Never kept here once sent.
          setSecret("");
        }}
      >
        <label className="field">
          <span className="field__label">{flow.label ?? "Secret"}</span>
          <input type="password" value={secret} onChange={(e) => setSecret(e.target.value)} placeholder={flow.placeholder} autoComplete="off" spellCheck={false} className="mono" />
          {flow.help_url && (
            <a className="field__help" href={flow.help_url} target="_blank" rel="noopener noreferrer">
              Where to find it <ExternalLink size={12} aria-hidden />
            </a>
          )}
        </label>
        <div className="provider-flow__actions">
          <Button type="submit" size="sm" variant="primary" disabled={!secret} busy={busy.has(`${provider.id}:submit`)}>
            Submit
          </Button>
          {cancel}
        </div>
      </form>
    );
  return (
    <div className="provider-flow" aria-label={`Connect ${provider.name}`}>
      <span className="small muted">Update the app to connect this.</span>
      <div className="provider-flow__actions">{cancel}</div>
    </div>
  );
}

// MARK: Project source picker

/**
 * A provider's items for New project: a search box, then each item; picking
 * one hands its clone URL back, to be made as a cloned project is.
 */
export function SourcePicker({ provider, label, picked, onPick }: { provider: string; label: string; picked?: string; onPick: (item: ProviderItem) => void }) {
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<ProviderItem[]>();
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(false);
  const asked = useRef(0);
  useEffect(() => {
    const ask = ++asked.current;
    const t = setTimeout(
      async () => {
        setLoading(true);
        const trimmed = query.trim();
        const outcome = await store.providerCall(provider, "list", { offer: "project_source", ...(trimmed ? { query: trimmed } : {}) });
        // Only the newest search is shown.
        if (ask !== asked.current) return;
        setLoading(false);
        if (outcome.kind === "done") {
          setItems(parseProviderItems(outcome.value).items);
          setError(undefined);
        } else {
          setError(outcome.message);
        }
      },
      query ? 300 : 0,
    );
    return () => clearTimeout(t);
  }, [provider, query]);
  return (
    <div className="source-picker">
      <label className="field">
        <span className="field__label">{label}</span>
        <span className="source-picker__search">
          <Search size={14} aria-hidden />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label="Search" spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
          {loading && <Spinner size={12} label="Searching" />}
        </span>
      </label>
      {error ? (
        <p className="field__help is-error" role="alert">
          {error}
        </p>
      ) : items && items.length === 0 ? (
        <p className="small muted">{query.trim() ? "Nothing matches." : "Nothing here yet."}</p>
      ) : (
        <ul className="source-picker__items" aria-label={label}>
          {(items ?? []).map((item) => (
            <li key={item.id}>
              <button type="button" className={cx("source-picker__item", picked === item.id && "is-selected")} aria-pressed={picked === item.id} onClick={() => onPick(item)}>
                <span className="source-picker__title">
                  <strong>{item.title}</strong>
                  {item.private && (
                    <span className="source-picker__private small muted">
                      <Lock size={11} aria-hidden /> Private
                    </span>
                  )}
                  {item.updated_ms !== undefined && <span className="source-picker__time small muted mono">{relative(item.updated_ms)}</span>}
                </span>
                {item.subtitle && <span className="small muted">{item.subtitle}</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
