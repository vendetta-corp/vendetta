// Settings and pairing.
import { Check, Pipette, Volume2 } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { ALERT_SOUNDS, alertLabel } from "../kit/alerts";
import { type PairingLink, enteredPairing, parsePairingLink, sameOriginServer } from "../kit/support";
import { apart, inPolicy } from "../model/apart";
import { choose, lastPlace, linked, nextPairing, pairNext, placeHere, pushPlace, pushesFor } from "../model/servers";
import { PROJECT_LIMITS, store, useApp } from "../model/store";
import { AllowPage } from "./Bars";
import { Button, type Confirmation, ConfirmDialog, Logo, RuledRow, RuledTable, SectionLabel, Segmented, Spinner, Switch, cx } from "./common";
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
  const shutOut = useApp((s) => s.shutOut);
  const here = sameOriginServer(location);
  // Served from a Vendetta endpoint, the page is its own server: only the code is asked.
  const servedHere = !apart && /^https?:$/.test(location.protocol);
  // A link about a server not paired with yet fills it in; Pair is pressed.
  const [server, setServer] = useState(linked?.host ?? "");
  const [code, setCode] = useState(linked?.code ?? "");
  const [busy, setBusy] = useState(false);
  const [otherServer, setOtherServer] = useState(!servedHere);
  useEffect(() => {
    if (error) setBusy(false);
  }, [error]);
  const pair = (target: PairingLink | undefined) => {
    if (!target) {
      store.pairingError = "That isn't a Vendetta pairing code.";
      store.changed();
      return;
    }
    // The page's policy names the servers it holds tokens of: it loads again with this one too, and pairs.
    if (apart && !inPolicy(target.url) && pairNext(target)) return setBusy(true);
    setBusy(store.pair(target.url, target.code, deviceName()));
  };
  useEffect(() => {
    // A pairing link opened in the browser (?pair=vendetta://pair?…) pairs at once, as on iOS, on the
    // page of the server itself. At an address of its own any server can be named: Pair is pressed.
    // The address drops it first, so a second render or a reload never spends the code again.
    const next = apart ? nextPairing(true) : undefined;
    if (next) {
      setCode(next.code);
      setServer(next.url);
      return pair(next);
    }
    const params = new URLSearchParams(location.search);
    const fromUrl = params.get("pair");
    if (!fromUrl) return;
    params.delete("pair");
    const rest = params.toString();
    history.replaceState(history.state, "", `${location.pathname}${rest ? `?${rest}` : ""}${location.hash}`);
    const parsed = parsePairingLink(fromUrl);
    if (!parsed) setCode(fromUrl);
    else if (apart) {
      setCode(parsed.code);
      setServer(parsed.url);
    } else pair(parsed);
  }, []);
  const entered = enteredPairing(code, otherServer ? server : "", servedHere ? here : undefined);
  // What Pair would do, wherever the code came from.
  const named = apart && entered ? new URL(entered.url).host : undefined;
  // Pairing with one more: the way back to the server left for it.
  const [last] = useState(() => (apart ? lastPlace() : undefined));
  const hostHere = servedHere ? location.host : undefined;
  return (
    <main className="pairing">
      <div className="pairing__card">
        <h1>
          <Logo size={20} />
          vendetta
        </h1>
        <div className="pairing__intro">
          <h2>Pair with Vendetta</h2>
          {linked && (
            <p>
              The link you opened is about <b>{linked.host}</b>, and this browser isn't paired with it yet.
            </p>
          )}
          {!linked?.code && <p>Ask whoever set up Vendetta for you for a pairing link or code.</p>}
        </div>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            pair(entered);
          }}
        >
          <label className="field">
            <span className="field__label">Pairing code or link</span>
            <input className="mono" value={code} onChange={(e) => setCode(e.target.value)} placeholder="ABCDE-FGHJK-LMNPQ-RSTUV" spellCheck={false} autoComplete="one-time-code" aria-invalid={!!error} />
          </label>
          {otherServer && (
            <label className="field">
              <span className="field__label">Server</span>
              <input value={server} onChange={(e) => setServer(e.target.value)} placeholder="Server, e.g. vendetta.tailnet.ts.net" spellCheck={false} autoComplete="url" inputMode="url" />
            </label>
          )}
          {error && (
            <p className="pairing__error" role="alert">
              {error}
            </p>
          )}
          {busy && shutOut && (
            <div className="pairing__error" role="alert">
              <AllowPage host={shutOut} />
            </div>
          )}
          {named && (
            <p className="pairing__with">
              Pair connects this browser to <b>{named}</b>.
            </p>
          )}
          <Button type="submit" variant="primary" disabled={!code.trim() || busy} busy={busy && link.kind !== "refused"}>
            Pair
          </Button>
          {!otherServer && (
            <Button size="sm" variant="ghost" className="pairing__other" onClick={() => setOtherServer(true)}>
              {hostHere ? `Another server… (now ${hostHere})` : "Another server…"}
            </Button>
          )}
          {last && (
            <Button size="sm" variant="ghost" onClick={() => choose(last)}>
              Back to {last.name}
            </Button>
          )}
        </form>
        <div className="pairing__more">
          {/* The command is for whoever runs Vendetta themselves, not the person they pair. */}
          <details>
            <summary>Set it up yourself</summary>
            On the computer Vendetta runs on, run <code>vendetta app pair</code> and paste the link it prints.
          </details>
          <p>The token is kept in this browser only.</p>
        </div>
      </div>
    </main>
  );
}

/** One setting: its name, a line when the name isn't enough, and its control at the end. */
export function SettingRow({ title, children, control, below }: { title: ReactNode; children?: ReactNode; control?: ReactNode; /** Under the words, across the row. */ below?: ReactNode }) {
  return (
    <div className="item setting">
      <div className="item__body">
        <span className="item__title">{title}</span>
        {children && <span className="item__sub is-prose">{children}</span>}
        {below}
      </div>
      {control && <div className="item__control">{control}</div>}
    </div>
  );
}

/** Settings under one name; `note` says what holds for all of them. */
function SettingGroup({ title, note, children }: { title: string; note?: string; children: ReactNode }) {
  return (
    <section>
      <SectionLabel title={title} />
      {note && <p className="settings__scope">{note}</p>}
      <div className="rows">{children}</div>
    </section>
  );
}

/** Whose pushes this browser takes, or would once turned on here. */
function PushesFrom({ on }: { on: boolean }) {
  const from = pushPlace();
  const ours = pushesFor();
  const whichever = ours?.coordinator ? ", whichever of its computers this page is on" : "";
  if (from && !on) return `They come from ${from.name}. Turned on here, they come from ${ours?.name} instead${whichever}.`;
  return `Messages, questions, and alerts reach this browser with no tab open. ${ours ? `They come from ${ours.name}${whichever}. ` : ""}A click opens the chat.`;
}

const HERE = "Only this browser.";

const ACCENTS = ["default", "teal", "blue", "indigo", "purple", "pink", "red", "orange", "green", "graphite"];

/** Swatches for the theme's color, each preset, and any other color. */
function AccentPicker() {
  const accent = useApp((s) => s.accent);
  const custom = useApp((s) => s.accentCustom);
  return (
    <SettingRow
      title="App color"
      control={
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
            {accent === choice && <Check size={12} strokeWidth={3} aria-hidden />}
          </button>
        ))}
        <label className={cx("swatch", "swatch--custom", accent === "custom" && "is-selected")} title="Custom color" style={{ ["--accent-base" as string]: custom }}>
          <input type="color" value={custom} aria-label="Custom color" onChange={(e) => store.setAccent("custom", e.target.value)} />
          {accent === "custom" ? <Check size={12} strokeWidth={3} aria-hidden /> : <Pipette size={12} aria-hidden />}
        </label>
      </div>
      }
    >
      Buttons and focus. Your own messages and links stay blue.
    </SettingRow>
  );
}

export function Settings({ section }: { section?: "shortcuts" }) {
  // `#/shortcuts` opens here, at that panel, as iOS opens its screen.
  useEffect(() => {
    if (!section) return;
    const label = "Shortcuts";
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
  const rowSize = useApp((s) => s.rowSize);
  const showThinking = useApp((s) => s.showThinking);
  const showToolCalls = useApp((s) => s.showToolCalls);
  const showLiveDiffs = useApp((s) => s.showLiveDiffs);
  const projectLimit = useApp((s) => s.projectLimit);
  const followProjects = useApp((s) => s.followProjects);
  const notifications = useApp((s) => s.notificationsEnabled);
  const push = useApp((s) => s.pushEnabled);
  const pushProblem = useApp((s) => s.pushProblem);
  const managerUpdates = useApp((s) => s.managerUpdates);
  const alertSounds = useApp((s) => s.alertSounds);
  const matchProjects = useApp((s) => s.matchProjects);
  const narration = useApp((s) => s.state.narration);
  const place = placeHere();
  const [confirm, setConfirm] = useState<Confirmation>();
  useEffect(() => {
    if (link.kind === "online") void store.loadManagerUpdates();
  }, [link.kind]);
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
        <div className="screen__col settings">
          <SettingGroup title="Connection">
            {place && (
              <SettingRow
                title={place.name}
                control={
                  <Button size="sm" onClick={() => store.showServers(true)}>
                    Choose…
                  </Button>
                }
              >
                What this page is on, until you choose another.
              </SettingRow>
            )}
            <SettingRow
              title={host}
              control={
                <Button size="sm" onClick={() => store.reconnectNow()}>
                  Reconnect
                </Button>
              }
            >
              <span className={cx(link.kind === "online" ? "tone-live-text" : link.kind === "refused" && "tone-alarm-text")}>
                {link.kind === "connecting" && <Spinner size={12} />} {status}
              </span>
            </SettingRow>
            {device && (
              <SettingRow title="This browser">
                <span className="mono small">{device}</span>
              </SettingRow>
            )}
          </SettingGroup>
          <SettingGroup title="Appearance" note={HERE}>
            <SettingRow
              title="Theme"
              control={
                <Segmented
                  label="Theme"
                  value={appearance}
                  onChange={(v) => store.setAppearance(v)}
                  options={[
                    { value: "system", label: "System" },
                    { value: "light", label: "Light" },
                    { value: "dark", label: "Dark" },
                  ]}
                />
              }
            />
            <SettingRow
              title="Row size"
              control={
                <Segmented
                  label="Row size"
                  value={rowSize}
                  onChange={(v) => store.setRowSize(v)}
                  options={[
                    { value: "compact", label: "Compact" },
                    { value: "regular", label: "Regular" },
                    { value: "large", label: "Large" },
                  ]}
                />
              }
            >
              How tall the chat list's rows are.
            </SettingRow>
            <AccentPicker />
            <SettingRow title="Match project colors" control={<Switch checked={matchProjects} label="Match project colors" onChange={(on) => store.setMatchProjects(on)} />}>
              A chat takes its team's color, or its project's, and a project's pages take the project's.
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Chats" note={HERE}>
            <SettingRow
              title="Agents per project"
              control={
                <select className="settings__select" value={projectLimit} onChange={(e) => store.setProjectLimit(Number(e.target.value))} aria-label="Agents per project">
                  {PROJECT_LIMITS.map((limit) => (
                    <option key={limit} value={limit}>
                      {limit === 0 ? "All" : limit}
                    </option>
                  ))}
                </select>
              }
            >
              How many each project lists before See all.
            </SettingRow>
            <SettingRow title="Projects follow the open chat" control={<Switch checked={followProjects} label="Projects follow the open chat" onChange={(on) => store.setFollowProjects(on)} />}>
              The open chat's project lists all its agents, and the others fold to their names.
            </SettingRow>
            <SettingRow title="Show thinking" control={<Switch checked={showThinking} label="Show thinking" onChange={(on) => store.setShowThinking(on)} />}>
              The agent's reasoning between replies. It is never read aloud.
            </SettingRow>
            <SettingRow title="Show tool calls" control={<Switch checked={showToolCalls} label="Show tool calls" onChange={(on) => store.setShowToolCalls(on)} />}>
              A line for each, between the replies.
            </SettingRow>
            <SettingRow title="Show live diffs" control={<Switch checked={showLiveDiffs} label="Show live diffs" onChange={(on) => store.setShowLiveDiffs(on)} />}>
              Code changes while the agent makes them. While off, nothing is sent for them.
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Notifications">
            <SettingRow
              title="Desktop notifications"
              control={
                <Switch
                  checked={notifications && permission === "granted"}
                  label="Desktop notifications"
                  disabled={permission === "denied" || permission === "unsupported"}
                  onChange={async (on) => {
                    if (on) setPermission(await store.enableNotifications());
                    else store.disableNotifications();
                  }}
                />
              }
            >
              {permission === "denied"
                ? "Blocked in the browser's site settings."
                : permission === "unsupported"
                  ? "This browser has no notifications."
                  : "New messages while this tab is hidden or on another chat. A focused tab also quiets the phone."}
            </SettingRow>
            <SettingRow
              title="Push notifications"
              control={
                <Switch
                  checked={push && !pushProblem}
                  label="Push notifications"
                  onChange={async (on) => {
                    if (on) await store.enablePush();
                    else await store.disablePush();
                    if ("Notification" in window) setPermission(Notification.permission);
                  }}
                />
              }
            >
              {pushProblem ? <span className="push-problem">{pushProblem}</span> : <PushesFrom on={push} />}
            </SettingRow>
            <SettingRow title="Manager updates" control={<Switch checked={!!managerUpdates} label="Manager updates" disabled={managerUpdates === undefined} onChange={(on) => void store.setManagerUpdates(on)} />}>
              A manager's replies to its team's updates alert you too. While off, they fold in its chat. Each manager's menu can override this.
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Alerts" note={HERE}>
            <SettingRow title="Alert sounds" control={<Switch checked={alertSounds} label="Alert sounds" onChange={(on) => store.setAlertSounds(on)} />}>
              An agent can sound one, such as when to start the next set. It plays even with notifications off.
            </SettingRow>
            <SettingRow
              title="Try a sound"
              below={
                <div className="alert-tries">
                  {ALERT_SOUNDS.map((sound) => (
                    <Button key={sound} size="sm" icon={<Volume2 size={14} />} onClick={() => store.alerts.play(sound)}>
                      {alertLabel(sound)}
                    </Button>
                  ))}
                </div>
              }
            />
            <SettingRow
              title="Alerts in the background"
              control={
                permission === "default" && (
                  <Button size="sm" onClick={async () => setPermission(await store.allowNotifications())}>
                    Allow notifications
                  </Button>
                )
              }
            >
              {permission === "granted"
                ? "An alert also shows as a notification while this tab is hidden."
                : permission === "denied"
                  ? "Blocked in the browser's site settings."
                  : permission === "unsupported"
                    ? "This browser has no notifications."
                    : "Allow notifications so an alert also shows while this tab is hidden."}
            </SettingRow>
          </SettingGroup>
          <SettingGroup title="Listening">
            <SettingRow title="Voice">{narration ? "The server's voice reads replies. This browser keeps them, so a replay is instant." : "The server has no voice service, so the browser's own voice reads replies."}</SettingRow>
          </SettingGroup>
          <SettingGroup title="This browser">
            <SettingRow
              title="Unpair"
              control={
                <Button
                  variant="danger"
                  size="sm"
                  onClick={() =>
                    setConfirm({ title: "Unpair this browser?", message: "Its token, history, unsent messages and cached media are removed from this browser.", confirm: "Unpair", danger: true, onConfirm: () => store.unpair() })
                  }
                >
                  Unpair
                </Button>
              }
            >
              {place && place.key !== place.pairing.key ? `${place.name} shares the coordinator's pairing, so this ends both. ` : ""}Removes the token and local history. Revoke it on the server with <code>{store.coordinator || (place && place.key !== place.pairing.key) ? "vendetta coordinator revoke" : "vendetta app revoke"}</code>.
            </SettingRow>
          </SettingGroup>
          <section>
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
