// Providers on screen (docs/app-protocol.md "Providers"): Settings → Connections,
// and the project source picker New project opens. Everything shown comes from
// the provider's own data; nothing here names one.
import { KIT } from "../kit/constants";
import { Box, ChevronRight, Cloud, Code, Copy, Crown, ExternalLink, GitBranch, KeyRound, Lock, Mic, Search, Server, Sparkles, UserRound, UsersRound } from "lucide-react";
import { type ComponentType, useEffect, useRef, useState } from "react";
import {
  type ButtonAction,
  type Provider,
  type ProviderEntry,
  type ConnectFlow,
  type ProviderItem,
  type ProviderSymbol,
  SEARCH_AFTER,
  buttons,
  entryEveryone,
  entryGroups,
  entryStatus,
  entrySwitch,
  flowOf,
  iconSymbol,
  parseProviderItems,
  expiry,
  statusLine,
  statusTone,
} from "../kit/providers";
import { relative } from "../kit/time";
import { type RequestOutcome, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, SectionLabel, Spinner, Switch, cx } from "./common";

const SYMBOLS: Record<ProviderSymbol, ComponentType<{ size?: number; "aria-hidden"?: boolean }>> = {
  code: Code,
  git: GitBranch,
  cloud: Cloud,
  key: KeyRound,
  mic: Mic,
  sparkles: Sparkles,
  server: Server,
  person: UserRound,
  crown: Crown,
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

/** Settings → Connections: every provider, its status, and what can be done with it now; yours, then the admin's. */
export function ConnectionsPanel() {
  const version = useApp((s) => s.state.providersVersion);
  const providers = useApp((s) => s.state.providers);
  const error = useApp((s) => s.providersError);
  const online = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (online && version && !providers) void store.refreshProviders();
  }, [online, version]);
  if (!version) return null;
  const own = providers?.filter((p) => p.origin === "own") ?? [];
  const given = providers?.filter((p) => p.origin !== "own") ?? [];
  return (
    <section className="panel" aria-label="Connections">
      <SectionLabel title="Connections" />
      {providers ? (
        providers.length === 0 ? (
          <p className="small muted">Nothing to connect here yet. Plugins that offer a connection list it here.</p>
        ) : (
          <>
            {!!own.length && !!given.length && <h3 className="provider-section">Yours</h3>}
            {own.map((p) => (
              <ProviderRow key={p.id} provider={p} />
            ))}
            {!!given.length && (
              <>
                <h3 className="provider-section">From the admin</h3>
                {given.map((p) => (
                  <ProviderRow key={p.id} provider={p} />
                ))}
                <p className="small muted">The admin gives these; they turn them on or off for you.</p>
              </>
            )}
          </>
        )
      ) : error ? (
        <div className="provider__error">
          <p className="small tone-alarm-text" role="alert">
            {error}
          </p>
          <Button size="sm" variant="secondary" disabled={!online} onClick={() => void store.refreshProviders()}>
            Try again
          </Button>
        </div>
      ) : (
        <p className="small muted">
          <Spinner size={12} /> Loading…
        </p>
      )}
    </section>
  );
}

function ProviderRow({ provider }: { provider: Provider }) {
  const simple = useApp((s) => s.simple);
  const busy = useApp((s) => s.providerBusy);
  const [refusal, setRefusal] = useState<string>();
  const [confirm, setConfirm] = useState<Confirmation>();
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
          <Button
            key={action}
            size="sm"
            variant={action === "connect" ? "primary" : "secondary"}
            busy={busy.has(`${provider.id}:${action}`)}
            onClick={() =>
              action === "disconnect"
                ? setConfirm({
                    title: `Disconnect ${provider.name}?`,
                    message: "Muxscope forgets this connection. Projects that use it stop reaching it until you connect again.",
                    confirm: "Disconnect",
                    danger: true,
                    onConfirm: () => void call("disconnect"),
                  })
                : void call(action)
            }
          >
            {ACTION_LABEL[action]}
          </Button>
        ))}
      </div>
      {flow && <Flow provider={provider} flow={flow} call={call} />}
      {!!provider.items?.length && <ProviderItemsLink provider={provider} owner="" />}
      {refusal && (
        <p className="small tone-alarm-text provider__refusal" role="alert">
          {refusal}
        </p>
      )}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </div>
  );
}

/**
 * A provider with rows, as one row that opens them on their own screen, as iOS
 * has it: its icon, name, status line, and how many rows of each kind. `owner`
 * is a person, `OWN_MACHINES`, or "" for this person's own (read-only).
 */
export function ProviderItemsLink({ provider, owner }: { provider: Provider; owner: string }) {
  const counts = entryGroups(provider.items ?? []);
  const href = `#/items/${encodeURIComponent(provider.id)}${owner ? `/${encodeURIComponent(owner)}` : ""}`;
  return (
    <a className="provider-items-link setting" href={href} aria-label={`${provider.name}: ${statusLine(provider)}`}>
      <ProviderGlyph provider={provider} size={16} />
      <span className="setting__text">
        <strong>{provider.name}</strong>
        <span className={cx("small", statusTone(provider) === "alarm" ? "tone-alarm-text" : "muted")}>{statusLine(provider)}</span>
        {counts.length > 0 && <span className="small muted">{counts.map((g) => `${g.title || "Other"} ${g.entries.length}`).join(" · ")}</span>}
      </span>
      <ChevronRight size={16} aria-hidden className="muted" />
    </a>
  );
}

/** What a picker of a provider's rows may change: a row's switch and its "Share with everyone". */
export interface EntryEdits {
  /** The row being changed, shown as asked until the answer is read back. */
  pending?: { id: string; on: boolean; everyone: boolean };
  disabled: boolean;
  /** No "Share with everyone" where it means nothing. */
  everyone: boolean;
  onSwitch: (entry: ProviderEntry, on: boolean) => void;
  onEveryone: (entry: ProviderEntry, on: boolean) => void;
}

/**
 * A provider's rows (`items`), grouped by subtitle with a search box once
 * there are many: read-only, or with each row's switch and "Share with
 * everyone" when `edits` is given. Everything shown is the row's own data.
 */
export function ProviderEntries({ entries, label, edits }: { entries: ProviderEntry[]; label: string; edits?: EntryEdits }) {
  const [query, setQuery] = useState("");
  const groups = entryGroups(entries, query);
  return (
    <div className="entries">
      {entries.length > SEARCH_AFTER && (
        <span className="source-picker__search entries__search">
          <Search size={14} aria-hidden />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label={`Search ${label}`} spellCheck={false} autoComplete="off" autoCapitalize="none" autoCorrect="off" />
        </span>
      )}
      {groups.length === 0 && <p className="small muted">Nothing matches.</p>}
      {groups.map((group) => (
        <div key={group.title} className="entries__group">
          {group.title && (
            <h4 className="entries__heading">
              {group.title}
              <span className="mono">{group.entries.length}</span>
            </h4>
          )}
          <ul aria-label={group.title || label}>
            {group.entries.map((entry) => (
              <EntryRow key={entry.id} entry={entry} edits={edits} />
            ))}
          </ul>
        </div>
      ))}
    </div>
  );
}

function EntryRow({ entry, edits }: { entry: ProviderEntry; edits?: EntryEdits }) {
  const status = entryStatus(entry);
  const pending = edits?.pending?.id === entry.id ? edits.pending : undefined;
  const toggle = edits && entrySwitch(entry);
  const everyone = edits?.everyone ? entryEveryone(entry) : undefined;
  const everyoneOn = pending?.everyone ? pending.on : everyone?.on;
  return (
    <li className={cx("entry", entry.status === "unavailable" && "is-unavailable")} aria-label={entry.title}>
      <div className="entry__text">
        <span className="entry__top">
          <strong>{entry.title}</strong>
          {status.text && <span className={cx("small", TONE_CLASS[status.tone])}>{status.text}</span>}
        </span>
        {status.known && entry.detail && <span className="small muted">{entry.detail}</span>}
      </div>
      {pending && <Spinner size={13} label="Working" />}
      {everyone && edits && (
        <Button
          size="sm"
          variant="ghost"
          className={cx("entry__everyone", everyoneOn && "is-on")}
          icon={<UsersRound size={14} />}
          pressed={!!everyoneOn}
          label={`Share ${entry.title} with everyone`}
          disabled={edits.disabled}
          onClick={() => edits.onEveryone(entry, !everyone.on)}
        >
          Everyone
        </Button>
      )}
      {toggle && edits && (
        <span title={toggle.locked ? "Shared with everyone" : undefined}>
          <Switch checked={pending && !pending.everyone ? pending.on : toggle.on} label={entry.title} disabled={edits.disabled || toggle.locked} onChange={(on) => edits.onSwitch(entry, on)} />
        </span>
      )}
    </li>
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

function Flow({ provider, flow, call }: { provider: Provider; flow: ConnectFlow; call: (action: string, args?: Record<string, unknown>) => Promise<RequestOutcome> }) {
  const busy = useApp((s) => s.providerBusy);
  const [secret, setSecret] = useState("");
  const timed = (flow.kind === "device_code" || flow.kind === "open_url") && flow.expiresMs !== undefined;
  const now = useNow(timed);
  // Cancel always shows, as on iOS: a flow is never a dead end.
  const cancel = (
    <Button size="sm" variant="ghost" busy={busy.has(`${provider.id}:cancel`)} onClick={() => void call("cancel")}>
      Cancel
    </Button>
  );
  const open = (url: URL) => (
    <a className="btn btn--primary btn--sm" href={url.href} target="_blank" rel="noopener noreferrer">
      <ExternalLink size={14} aria-hidden /> Open {url.host || "the page"}
    </a>
  );
  const left = expiry(flow, now);
  const expiryText = left && (
    <span className="small muted mono" aria-label="Time left">
      {left}
    </span>
  );
  if (flow.kind === "device_code")
    return (
      <div className="provider-flow" aria-label={`Connect ${provider.name}`}>
        <span className="small muted">Enter this code at {flow.url.host}:</span>
        <div className="provider-flow__code">
          <code className="mono">{flow.code}</code>
          <Button size="sm" variant="ghost" label="Copy code" icon={<Copy size={14} />} onClick={() => void navigator.clipboard?.writeText(flow.code).then(() => store.showToast("Copied the code"))} />
        </div>
        <div className="provider-flow__actions">
          {open(flow.url)}
          {cancel}
        </div>
        {expiryText}
      </div>
    );
  if (flow.kind === "open_url")
    return (
      <div className="provider-flow" aria-label={`Connect ${provider.name}`}>
        <span className="small muted">Finish connecting at {flow.url.host}, then come back.</span>
        <div className="provider-flow__actions">
          {open(flow.url)}
          {cancel}
        </div>
        {expiryText}
      </div>
    );
  if (flow.kind === "secret")
    return (
      <form
        className="provider-flow"
        aria-label={`Connect ${provider.name}`}
        onSubmit={async (e) => {
          e.preventDefault();
          if (!secret) return;
          // The field forgets the secret once the provider takes it; a refusal leaves it to fix.
          const outcome = await call("submit", { secret });
          if (outcome.kind === "done") setSecret("");
        }}
      >
        <label className="field">
          <span className="field__label">{flow.label}</span>
          <input type="password" value={secret} onChange={(e) => setSecret(e.target.value)} placeholder={flow.placeholder ?? flow.label} autoComplete="off" spellCheck={false} className="mono" />
          {flow.helpUrl && (
            <a className="field__help" href={flow.helpUrl.href} target="_blank" rel="noopener noreferrer">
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
      <span className="small muted">{KIT.updateNote}</span>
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
