// The `provider` element (docs/dev/plugin-ui-providers.md): a connection as
// Settings → Connections draws it, from its node alone: icon, name, status
// line, Connect or Disconnect (asked first), and while connecting its flow
// with Cancel. Its rows open on their own screen. Each action is the node's
// `actions[item]`, called through the plugin.
import { KIT } from "../../kit/constants";
import { Box, ChevronRight, Cloud, Code, Copy, Crown, ExternalLink, GitBranch, KeyRound, Mic, Server, Sparkles, UserRound } from "lucide-react";
import { type ComponentType, useEffect, useState } from "react";
import { type ButtonAction, type ConnectFlow, type ProviderNode, type ProviderSymbol, buttons, entryGroups, expiry, flowOf, iconSymbol, statusLine, statusTone } from "../../kit/providers";
import { uiBusyKey } from "../../model/slices/ui";
import { type RequestOutcome, routePath, store, useApp } from "../../model/store";
import type * as Wire from "../../kit/wire";
import { Button, type Confirmation, ConfirmDialog, Spinner, cx } from "../common";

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
export function ProviderGlyph({ icon, size = 18 }: { icon: Wire.ProviderIcon; size?: number }) {
  if (icon.image) return <img className="provider-glyph" src={icon.image} width={size} height={size} alt="" aria-hidden />;
  const Symbol = SYMBOLS[iconSymbol(icon.symbol ?? undefined)];
  return <Symbol size={size} aria-hidden />;
}

const ACTION_LABEL: Record<ButtonAction, string> = { connect: "Connect", disconnect: "Disconnect", cancel: "Cancel" };
const TONE_CLASS = { live: "tone-live-text", alarm: "tone-alarm-text", muted: "muted" } as const;

/** Where a page's provider rows open: their own screen. */
export const itemsHref = (plugin: string, page: string) => `#/${routePath({ kind: "items", plugin, page })}`;

/** A `provider` node on page `page` of `plugin`, under key `k`. */
export function ProviderElement({ plugin, page, k, provider }: { plugin: string; page: string; k: string; provider: ProviderNode }) {
  const simple = useApp((s) => s.simple);
  const [refusal, setRefusal] = useState<string>();
  const [confirm, setConfirm] = useState<Confirmation>();
  const flow = flowOf(provider);
  const itemOf = (id: string) => provider.actions.find((a) => a.id === id)?.item;
  const busyKey = (id: string) => {
    const item = itemOf(id);
    return item === undefined ? "" : uiBusyKey(plugin, k, { page, item });
  };
  const busy = useApp((s) => s.uiBusy);
  const call = async (id: string, context?: Record<string, unknown>): Promise<RequestOutcome | undefined> => {
    const item = itemOf(id);
    if (item === undefined) return undefined;
    setRefusal(undefined);
    const outcome = await store.uiAction(plugin, k, { page, item, inline: true, ...(context ? { context } : {}) });
    if (outcome.kind === "failed") setRefusal(outcome.message);
    else if (outcome.kind === "uncertain") setRefusal(`${outcome.message} It may or may not have happened; look before trying again.`);
    return outcome;
  };
  // Cancel belongs to the flow's own block while one shows.
  const shown = buttons(provider).filter((a) => !(flow && a === "cancel"));
  return (
    <div className="provider" role="group" aria-label={provider.name}>
      <div className="setting">
        <ProviderGlyph icon={provider.icon} />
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
            busy={busy.has(busyKey(action))}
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
      {flow && <Flow provider={provider} flow={flow} call={call} busy={(id) => busy.has(busyKey(id))} canCancel={itemOf("cancel") !== undefined} canSubmit={itemOf("submit") !== undefined} />}
      {!!provider.items?.length && <ItemsLink plugin={plugin} page={page} provider={provider} />}
      {refusal && (
        <p className="small tone-alarm-text provider__refusal" role="alert">
          {refusal}
        </p>
      )}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </div>
  );
}

/** A provider with rows, as one row that opens them on their own screen, as iOS has it: its icon, name, status line, and how many rows of each kind. */
function ItemsLink({ plugin, page, provider }: { plugin: string; page: string; provider: ProviderNode }) {
  const counts = entryGroups(provider.items ?? []);
  return (
    <a className="provider-items-link setting" href={itemsHref(plugin, page)} aria-label={`${provider.name}: ${statusLine(provider)}`}>
      <ProviderGlyph icon={provider.icon} size={16} />
      <span className="setting__text">
        <strong>{provider.name}</strong>
        <span className={cx("small", statusTone(provider) === "alarm" ? "tone-alarm-text" : "muted")}>{statusLine(provider)}</span>
        {counts.length > 0 && <span className="small muted">{counts.map((g) => `${g.title || "Other"} ${g.entries.length}`).join(" · ")}</span>}
      </span>
      <ChevronRight size={16} aria-hidden className="muted" />
    </a>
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

function Flow({
  provider,
  flow,
  call,
  busy,
  canCancel,
  canSubmit,
}: {
  provider: ProviderNode;
  flow: ConnectFlow;
  call: (id: string, context?: Record<string, unknown>) => Promise<RequestOutcome | undefined>;
  busy: (id: string) => boolean;
  canCancel: boolean;
  canSubmit: boolean;
}) {
  const [secret, setSecret] = useState("");
  const timed = (flow.kind === "device_code" || flow.kind === "open_url") && flow.expiresMs !== undefined;
  const now = useNow(timed);
  // Cancel shows whenever the plugin offers it, as on iOS: a flow is never a dead end.
  const cancel = canCancel && (
    <Button size="sm" variant="ghost" busy={busy("cancel")} onClick={() => void call("cancel")}>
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
          // The field forgets the secret once the plugin takes it; a refusal leaves it to fix.
          const outcome = await call("submit", { secret });
          if (outcome?.kind === "done") setSecret("");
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
          <Button type="submit" size="sm" variant="primary" disabled={!secret || !canSubmit} busy={busy("submit")}>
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

/** Shown while a page's rows are read: a placeholder row. */
export function ProviderLoading() {
  return (
    <p className="small muted">
      <Spinner size={12} /> Loading…
    </p>
  );
}
