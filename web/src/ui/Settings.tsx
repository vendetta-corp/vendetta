// Settings and pairing.
import { Bell, BellOff, BellRing, Brain, Check, ChevronRight, Layers, Link2, ListTree, Palette, Monitor, Moon, Paintbrush, RotateCw, Server, SlidersHorizontal, Sun, UnfoldVertical, Unlink, Volume2 } from "lucide-react";
import { useEffect, useState } from "react";
import { ALERT_SOUNDS, alertLabel } from "../kit/alerts";
import { type PairingLink, enteredPairing, parsePairingLink, sameOriginServer } from "../kit/support";
import { PROJECT_LIMITS, store, useApp } from "../model/store";
import { WorkersPanel } from "./Workers";
import { Button, type Confirmation, ConfirmDialog, Logo, RuledRow, RuledTable, SectionLabel, Segmented, Spinner, Switch, cx } from "./common";
import { ConnectionsPanel } from "./Connections";
import { HomeScreenPanel } from "./HomePins";
import { UiIcon } from "./plugin/icons";
import { runContribution, useSlot } from "./plugin/slots";
import { ShortcutsPanel } from "./shortcuts";

function deviceName(): string {
  const ua = navigator.userAgent;
  const browser = /Firefox\//.test(ua) ? "Firefox" : /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const os = /Mac/.test(ua) ? "macOS" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : /Android/.test(ua) ? "Android" : "";
  return `${browser} on ${os || "the web"}`.trim();
}

export function Pairing() {
  const error = useApp((s) => s.pairingError);
  const link = useApp((s) => s.link);
  const here = sameOriginServer(location);
  // Served from a Vendetta endpoint, the page is its own server: only the code is asked.
  const servedHere = location.protocol === "https:" || location.protocol === "http:";
  const [server, setServer] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [otherServer, setOtherServer] = useState(!servedHere);
  useEffect(() => {
    if (error) setBusy(false);
  }, [error]);
  const pair = (target: PairingLink | undefined) => {
    if (!target) {
      store.pairingError = "That isn’t a Vendetta pairing code.";
      store.changed();
      return;
    }
    setBusy(true);
    store.pair(target.url, target.code, deviceName());
  };
  useEffect(() => {
    // A pairing link opened in the browser (?pair=vendetta://pair?…) pairs at once, as on iOS.
    // The address drops it first, so a second render or a reload never spends the code again.
    const params = new URLSearchParams(location.search);
    const fromUrl = params.get("pair");
    if (!fromUrl) return;
    params.delete("pair");
    const rest = params.toString();
    history.replaceState(history.state, "", `${location.pathname}${rest ? `?${rest}` : ""}${location.hash}`);
    const parsed = parsePairingLink(fromUrl);
    if (parsed) pair(parsed);
    else setCode(fromUrl);
  }, []);
  const entered = enteredPairing(code, otherServer ? server : "", servedHere ? here : undefined);
  const hostHere = servedHere ? location.host : undefined;
  return (
    <main className="pairing">
      <div className="pairing__card">
        <h1>
          <Logo size={20} />
          vendetta
        </h1>
        <h2 className="pairing__title">Pair with Vendetta</h2>
        <p className="pairing__lead muted">Ask whoever set up Vendetta for you for a pairing link or code.</p>
        {/* The command is for whoever runs Vendetta themselves, not the person they pair. */}
        <details className="pairing__self small muted">
          <summary>Set it up yourself</summary>
          On the computer Vendetta runs on, run <code>vendetta app pair</code> and paste the link it prints.
        </details>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            pair(entered);
          }}
        >
          <label className="field">
            <span className="field__label">Pairing code or link</span>
            <input className="mono" value={code} onChange={(e) => setCode(e.target.value)} placeholder="ABCDE-FGHJK-LMNPQ-RSTUV" spellCheck={false} autoComplete="one-time-code" />
          </label>
          {otherServer ? (
            <label className="field">
              <span className="field__label">Server</span>
              <input value={server} onChange={(e) => setServer(e.target.value)} placeholder="Server, e.g. vendetta.tailnet.ts.net" spellCheck={false} autoComplete="url" inputMode="url" />
            </label>
          ) : (
            <Button size="sm" variant="ghost" className="pairing__other" onClick={() => setOtherServer(true)}>
              {hostHere ? `Another server… (now ${hostHere})` : "Another server…"}
            </Button>
          )}
          <Button type="submit" variant="primary" icon={<Link2 size={16} />} disabled={!code.trim() || busy} busy={busy && link.kind !== "refused"}>
            Pair
          </Button>
        </form>
        {error && (
          <p className="pairing__error" role="alert">
            {error}
          </p>
        )}
        <p className="muted small">The token is kept in this browser only.</p>
      </div>
    </main>
  );
}

const ACCENTS = ["default", "teal", "blue", "indigo", "purple", "pink", "red", "orange", "green", "graphite"];

/** Swatches for the theme's color, each preset, and any other color. */
function AccentPicker() {
  const accent = useApp((s) => s.accent);
  const custom = useApp((s) => s.accentCustom);
  return (
    <div className="setting setting--stacked">
      <span className="setting__text">
        <strong>App color</strong>
        <span className="small muted">Buttons, links, your messages, and highlights.</span>
      </span>
      <div className="swatches" role="radiogroup" aria-label="App color">
        {ACCENTS.map((choice) => (
          <button
            key={choice}
            type="button"
            role="radio"
            aria-checked={accent === choice}
            aria-label={choice === "default" ? "Default" : choice[0].toUpperCase() + choice.slice(1)}
            title={choice === "default" ? "Default" : choice[0].toUpperCase() + choice.slice(1)}
            className={cx("swatch", `swatch--${choice}`, accent === choice && "is-selected")}
            onClick={() => store.setAccent(choice)}
          >
            {accent === choice && <Check size={14} strokeWidth={3} aria-hidden />}
          </button>
        ))}
        <label className={cx("swatch", "swatch--custom", accent === "custom" && "is-selected")} title="Custom color" style={{ ["--accent-base" as string]: custom }}>
          <input type="color" value={custom} aria-label="Custom color" onChange={(e) => store.setAccent("custom", e.target.value)} />
          {accent === "custom" ? <Check size={14} strokeWidth={3} aria-hidden /> : <Palette size={16} aria-hidden />}
        </label>
      </div>
    </div>
  );
}

/**
 * The `settings` slot (docs/dev/plugin-ui-settings.md), after the app's own
 * entries as on iOS: a row per contribution, by order, opening its page, with
 * its badge, the count of what waits for the owner there, and "from PLUGIN"
 * when another plugin than the worker's own offers it.
 */
function PluginSettings() {
  // The admin's Secrets live on Sharing.
  const admin = useApp((s) => !!s.state.admin);
  const slot = useSlot("settings").filter((c) => !(admin && c.plugin === "vendetta" && c.id === "secrets"));
  if (!slot.length) return null;
  return (
    <section className="panel panel--slot" aria-label="More settings">
      {slot.map((c) => (
        <div key={`${c.plugin}/${c.id}`} className="setting" data-testid={`settings-ui-${c.plugin}-${c.id}`}>
          <UiIcon icon={c.icon} size={18} />
          <div className="setting__text">
            <strong>{c.label}</strong>
            {/* Only the worker's own pages go unnamed: another plugin's row says whose it is. */}
            {c.plugin !== "vendetta" && <span className="small muted">from {c.plugin}</span>}
          </div>
          {!!c.badge && (
            <span className="setting__count num" aria-label={`${c.badge} waiting`}>
              {c.badge > 99 ? "99+" : c.badge}
            </span>
          )}
          <Button size="sm" label={`Open ${c.label}`} onClick={() => runContribution(c)}>
            Open
          </Button>
        </div>
      ))}
    </section>
  );
}

/** Fleet: the hosts this fleet's workers made as VMs, the admin's only. */
function FleetPanel() {
  // Counted once Hosts has read them; Settings asks no worker by itself.
  const count = useApp((s) => (s.hostWorkers.length ? s.hostWorkers.reduce((n, w) => n + w.hosts.length, 0) : undefined));
  return (
    <section className="panel" aria-label="Fleet">
      <SectionLabel title="Fleet" />
      <a className="setting setting--link" href="#/hosts" id="settings-hosts">
        <Server size={18} aria-hidden />
        <span className="setting__text">
          <strong>Hosts</strong>
          <span className="small muted">VMs and micro VMs your workers made.</span>
        </span>
        {count !== undefined && <span className="mono small muted">{count}</span>}
        <ChevronRight size={15} aria-hidden className="muted" />
      </a>
    </section>
  );
}

export function Settings({ section }: { section?: "connections" | "shortcuts" }) {
  // `#/connections` and `#/shortcuts` open here, at that panel, as iOS opens their screens.
  useEffect(() => {
    if (!section) return;
    const label = section === "connections" ? "Connections" : "Shortcuts";
    let tries = 0;
    const find = () => {
      const panel = document.querySelector<HTMLElement>(`.settings section[aria-label="${label}"]`);
      if (panel) panel.scrollIntoView({ block: "start" });
      else if (++tries < 40) timer = setTimeout(find, 100);
    };
    let timer = setTimeout(find, 0);
    return () => clearTimeout(timer);
  }, [section]);
  const server = useApp((s) => s.server);
  const link = useApp((s) => s.link);
  const direct = useApp((s) => s.direct);
  const device = useApp((s) => s.state.device);
  const appearance = useApp((s) => s.appearance);
  const foldResponses = useApp((s) => s.foldResponses);
  const showThinking = useApp((s) => s.showThinking);
  const showToolCalls = useApp((s) => s.showToolCalls);
  const projectLimit = useApp((s) => s.projectLimit);
  const notifications = useApp((s) => s.notificationsEnabled);
  const push = useApp((s) => s.pushEnabled);
  const pushProblem = useApp((s) => s.pushProblem);
  const alertSounds = useApp((s) => s.alertSounds);
  const matchProjects = useApp((s) => s.matchProjects);
  const narration = useApp((s) => s.state.narration);
  const simple = useApp((s) => s.simple);
  const admin = useApp((s) => !!s.state.admin);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [permission, setPermission] = useState(() => ("Notification" in window ? Notification.permission : "unsupported"));
  const host = server ? new URL(server.replace(/^ws/, "http")).host : "Not paired";
  const status =
    link.kind === "online" && direct ? `Direct to ${direct.name}` : link.kind === "online" ? "Connected" : link.kind === "connecting" ? "Connecting" : link.kind === "waiting" ? "Reconnecting" : link.kind === "refused" ? link.message : "Idle";
  return (
    <main className="screen" aria-label="Settings">
      <header className="screen__head">
        <h1>Settings</h1>
      </header>
      <div className="screen__body">
        <div className="settings">
          {/* First, so a device can be switched at once: every device starts in Simple. */}
          <section className="panel">
            <SectionLabel title="Mode" />
            <div className="setting">
              <SlidersHorizontal size={18} aria-hidden />
              <div className="setting__text">
                <strong>Advanced</strong>
                <span className="small muted">Models, managers, history, the overview, tasks, and schedules. Off, the app keeps to your chats by project.</span>
              </div>
              <Switch checked={!simple} label="Advanced" onChange={(on) => store.setSimple(!on)} />
            </div>
          </section>
          <section className="panel">
            <SectionLabel title="Connection" />
            <div className="setting">
              <Server size={18} aria-hidden />
              <div className="setting__text">
                <strong>{host}</strong>
                <span className={cx("small", link.kind === "online" ? "tone-live-text" : link.kind === "refused" ? "tone-alarm-text" : "muted")}>
                  {link.kind === "connecting" && <Spinner size={12} />} {status}
                </span>
              </div>
              <Button size="sm" icon={<RotateCw size={14} />} onClick={() => store.reconnectNow()}>
                Reconnect
              </Button>
            </div>
            {device && (
              <div className="setting">
                <Monitor size={18} aria-hidden />
                <div className="setting__text">
                  <strong>This browser</strong>
                  <span className="mono small muted">{device}</span>
                </div>
              </div>
            )}
          </section>
          <WorkersPanel />
          {admin && <FleetPanel />}
          <ConnectionsPanel />
          <PluginSettings />
          <HomeScreenPanel />
          <section className="panel">
            <SectionLabel title="Appearance" />
            <div className="setting">
              <span className="setting__text">
                <strong>Theme</strong>
              </span>
              <Segmented
                label="Theme"
                value={appearance}
                onChange={(v) => store.setAppearance(v)}
                options={[
                  { value: "system", label: <><Monitor size={14} aria-hidden /> System</> },
                  { value: "light", label: <><Sun size={14} aria-hidden /> Light</> },
                  { value: "dark", label: <><Moon size={14} aria-hidden /> Dark</> },
                ]}
              />
            </div>
          </section>
          <section className="panel">
            <SectionLabel title="Color" />
            <AccentPicker />
            <div className="setting">
              <Paintbrush size={18} aria-hidden />
              <div className="setting__text">
                <strong>Match project colors</strong>
                <span className="small muted">A chat takes its team’s color, or its project’s, and a project’s pages take the project’s.</span>
              </div>
              <Switch checked={matchProjects} label="Match project colors" onChange={(on) => store.setMatchProjects(on)} />
            </div>
          </section>
          {!simple && (
          <section className="panel">
              <SectionLabel title="Chats" />
              <div className="setting">
                <Layers size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Agents per project</strong>
                  <span className="small muted">Each project lists this many agents before See all.</span>
                </div>
                <select className="setting__select" value={projectLimit} onChange={(e) => store.setProjectLimit(Number(e.target.value))} aria-label="Agents per project">
                  {PROJECT_LIMITS.map((limit) => (
                    <option key={limit} value={limit}>
                      {limit === 0 ? "All" : limit}
                    </option>
                  ))}
                </select>
              </div>
              <div className="setting">
                <UnfoldVertical size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Show in-between responses</strong>
                  <span className="small muted">What agents write between your prompt and their final reply. Off, it folds into one row that still shows what they are working on. Final replies are outlined.</span>
                </div>
                <Switch checked={!foldResponses} label="Show in-between responses" onChange={(on) => store.setFoldResponses(!on)} />
              </div>
              <div className="setting">
                <Brain size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Show thinking</strong>
                  <span className="small muted">The agent’s reasoning between replies, set apart and never read aloud. Only this browser; the other apps choose for themselves.</span>
                </div>
                <Switch checked={showThinking} label="Show thinking" onChange={(on) => store.setShowThinking(on)} />
              </div>
              <div className="setting">
                <ListTree size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Show tool calls</strong>
                  <span className="small muted">Each tool call the agent made, one line each between its replies. Only this browser; the other apps choose for themselves.</span>
                </div>
                <Switch checked={showToolCalls} label="Show tool calls" onChange={(on) => store.setShowToolCalls(on)} />
              </div>
            </section>
          )}
          <section className="panel">
            <SectionLabel title="Notifications" />
            <div className="setting">
              {notifications ? <Bell size={18} aria-hidden /> : <BellOff size={18} aria-hidden />}
              <div className="setting__text">
                <strong>Desktop notifications</strong>
                <span className="small muted">
                  {permission === "denied"
                    ? "Blocked in the browser’s site settings."
                    : permission === "unsupported"
                      ? "This browser has no notifications."
                      : "New agent messages while this tab is in the background or on another chat. A focused tab also quiets the phone."}
                </span>
              </div>
              <Switch
                checked={notifications && permission === "granted"}
                label="Desktop notifications"
                disabled={permission === "denied" || permission === "unsupported"}
                onChange={async (on) => {
                  if (on) setPermission(await store.enableNotifications());
                  else store.disableNotifications();
                }}
              />
            </div>
            <div className="setting">
              {push && !pushProblem ? <BellRing size={18} aria-hidden /> : <BellOff size={18} aria-hidden />}
              <div className="setting__text">
                <strong>Push notifications</strong>
                <span className={pushProblem ? "small push-problem" : "small muted"}>
                  {pushProblem ?? "Agent messages, questions, and alerts reach this browser with no tab open, as the iPhone app’s pushes do. A click opens the chat."}
                </span>
              </div>
              <Switch
                checked={push && !pushProblem}
                label="Push notifications"
                onChange={async (on) => {
                  if (on) await store.enablePush();
                  else await store.disablePush();
                  if ("Notification" in window) setPermission(Notification.permission);
                }}
              />
            </div>
          </section>
          <section className="panel">
            <SectionLabel title="Alerts" />
            <div className="setting">
              {alertSounds ? <BellRing size={18} aria-hidden /> : <BellOff size={18} aria-hidden />}
              <div className="setting__text">
                <strong>Alert sounds</strong>
                <span className="small muted">An agent can sound an alert, such as when to start the next set. It plays as it arrives, even with notifications off. Only this browser.</span>
              </div>
              <Switch checked={alertSounds} label="Alert sounds" onChange={(on) => store.setAlertSounds(on)} />
            </div>
            <div className="setting setting--stacked">
              <span className="setting__text">
                <strong>Try a sound</strong>
              </span>
              <div className="alert-tries">
                {ALERT_SOUNDS.map((sound) => (
                  <Button key={sound} size="sm" icon={<Volume2 size={14} />} onClick={() => store.alerts.play(sound)}>
                    {alertLabel(sound)}
                  </Button>
                ))}
              </div>
            </div>
            <div className="setting">
              <Bell size={18} aria-hidden />
              <div className="setting__text">
                <strong>Alerts in the background</strong>
                <span className="small muted">
                  {permission === "granted"
                    ? "Allowed: an alert also shows as a notification while this tab is hidden."
                    : permission === "denied"
                      ? "Blocked in the browser’s site settings."
                      : permission === "unsupported"
                        ? "This browser has no notifications."
                        : "Allow notifications so an alert also shows while this tab is hidden."}
                </span>
              </div>
              {permission === "default" && (
                <Button size="sm" onClick={async () => setPermission(await store.allowNotifications())}>
                  Allow notifications
                </Button>
              )}
            </div>
          </section>
          {!simple && (
          <section className="panel">
              <SectionLabel title="Listening" />
              <p className="muted small">{narration ? "Replies are read with the server’s voice, and cached in this browser so a replay is instant." : "The server has no voice service, so the browser’s own voice reads replies."}</p>
            </section>
          )}
          <section className="panel">
            <SectionLabel title="This browser" />
            <div className="setting">
              <Unlink size={18} aria-hidden />
              <div className="setting__text">
                <strong>Unpair</strong>
                <span className="small muted">Removes the token and local history. Revoke it on the server with <code>{store.coordinator ? "vendetta coordinator revoke" : "vendetta app revoke"}</code>.</span>
              </div>
              <Button
                variant="danger"
                size="sm"
                onClick={() =>
                  setConfirm({ title: "Unpair this browser?", message: "Its token, history, and cached media are removed from this browser.", confirm: "Unpair", danger: true, onConfirm: () => store.unpair() })
                }
              >
                Unpair
              </Button>
            </div>
          </section>
          <section className="panel">
            <SectionLabel title="About" />
            <RuledTable label="About">
              <RuledRow label="Version" mono>
                {__APP_VERSION__}
              </RuledRow>
              <RuledRow label="Build" mono>
                {__APP_COMMIT__}
              </RuledRow>
            </RuledTable>
          </section>
          <ShortcutsPanel />
        </div>
      </div>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
