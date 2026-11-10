// Settings and pairing.
import { Bell, BellOff, BellRing, Brain, Check, FoldVertical, Layers, Link2, Palette, Monitor, Moon, RotateCw, Server, SlidersHorizontal, Sun, Unlink, Volume2, Wrench } from "lucide-react";
import { useEffect, useState } from "react";
import { ALERT_SOUNDS, alertLabel } from "../kit/alerts";
import { pairing, parsePairingLink, sameOriginServer } from "../kit/support";
import { PROJECT_LIMITS, store, useApp } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, Logo, RuledRow, RuledTable, SectionLabel, Segmented, Spinner, Switch, cx } from "./common";
import { ConnectionsPanel } from "./Connections";
import { ClaudeLoginPanel, PeopleRow } from "./Sharing";

function deviceName(): string {
  const ua = navigator.userAgent;
  const browser = /Firefox\//.test(ua) ? "Firefox" : /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const os = /Mac/.test(ua) ? "macOS" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : /Android/.test(ua) ? "Android" : "";
  return `${browser} on ${os || "the web"}`.trim();
}

export function Pairing() {
  const error = useApp((s) => s.pairingError);
  const link = useApp((s) => s.link);
  const [server, setServer] = useState(() => sameOriginServer(location));
  const [code, setCode] = useState("");
  const [paste, setPaste] = useState("");
  /** The form whose pairing is underway. */
  const [busy, setBusy] = useState<"link" | "code" | null>(null);
  // Served from a Muxscope endpoint, the page is its own server: only the code is asked.
  const servedHere = location.protocol === "https:" || location.protocol === "http:";
  const [otherServer, setOtherServer] = useState(!servedHere);
  useEffect(() => {
    if (error) setBusy(null);
  }, [error]);
  useEffect(() => {
    // A pairing link opened in the browser: muxscope://pair?… pasted, or ?pair=… in the address.
    const params = new URLSearchParams(location.search);
    const fromUrl = params.get("pair");
    const parsed = fromUrl ? parsePairingLink(fromUrl) : undefined;
    if (parsed) {
      setServer(parsed.url);
      setCode(parsed.code);
      if (parsed.url !== sameOriginServer(location)) setOtherServer(true);
    }
  }, []);
  const manual = pairing(server, code);
  const pair = (target = manual, via: "link" | "code" = "code") => {
    if (!target) return;
    setBusy(via);
    store.pair(target.url, target.code, deviceName());
  };
  return (
    <main className="pairing">
      <div className="pairing__card">
        <h1>
          <Logo size={20} />
          muxscope
        </h1>
        <p className="lead">Pair this browser with Muxscope to see and talk to your agents.</p>
        <ol className="pairing__steps">
          <li>Ask whoever set up Muxscope for you for a pairing link or code.</li>
          <li>Paste the link, or enter the code.</li>
        </ol>
        {/* The command is for whoever runs Muxscope themselves, not the person they pair. */}
        <details className="pairing__self small muted">
          <summary>Set it up yourself</summary>
          On the computer Muxscope runs on, run <code>muxscope-messaging app pair</code> and paste the link it prints.
        </details>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            const parsed = parsePairingLink(paste);
            if (parsed) pair(parsed, "link");
            else store.pairingError = "That isn’t a Muxscope pairing link.";
            store.changed();
          }}
        >
          <label className="field">
            <span className="field__label">Pairing link</span>
            <span className="input-row">
              <input value={paste} onChange={(e) => setPaste(e.target.value)} placeholder="muxscope://pair?url=…&code=…" spellCheck={false} autoComplete="off" />
              <Button type="submit" variant="primary" icon={<Link2 size={16} />} disabled={!paste.trim() || !!busy} busy={busy === "link" && link.kind !== "refused"}>
                Pair
              </Button>
            </span>
          </label>
        </form>
        <p className="pairing__or muted small">or enter it</p>
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            pair();
          }}
        >
          <label className="field">
            <span className="field__label">Pairing code</span>
            <input className="mono" value={code} onChange={(e) => setCode(e.target.value)} placeholder="ABCDE-FGHJK-LMNPQ-RSTUV" spellCheck={false} autoComplete="one-time-code" />
          </label>
          {otherServer ? (
            <label className="field">
              <span className="field__label">Server</span>
              <input value={server} onChange={(e) => setServer(e.target.value)} placeholder="wss://muxscope.tailnet.ts.net/v1" spellCheck={false} autoComplete="url" inputMode="url" />
            </label>
          ) : (
            <Button size="sm" variant="ghost" className="pairing__other" onClick={() => setOtherServer(true)}>
              Another server…
            </Button>
          )}
          <Button type="submit" variant="primary" disabled={!manual || !!busy} busy={busy === "code" && link.kind !== "refused"}>
            Pair
          </Button>
        </form>
        {error && (
          <p className="pairing__error" role="alert">
            {error}
          </p>
        )}
        <p className="muted small">The token is kept in this browser only. Revoke it on the server with <code>muxscope-messaging app revoke</code>.</p>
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

export function Settings() {
  const server = useApp((s) => s.server);
  const link = useApp((s) => s.link);
  const device = useApp((s) => s.state.device);
  const appearance = useApp((s) => s.appearance);
  const foldResponses = useApp((s) => s.foldResponses);
  const showThinking = useApp((s) => s.showThinking);
  const showCurrentTools = useApp((s) => s.showCurrentTools);
  const projectLimit = useApp((s) => s.projectLimit);
  const notifications = useApp((s) => s.notificationsEnabled);
  const push = useApp((s) => s.pushEnabled);
  const pushProblem = useApp((s) => s.pushProblem);
  const alertSounds = useApp((s) => s.alertSounds);
  const narration = useApp((s) => s.state.narration);
  const admin = useApp((s) => s.state.admin);
  const simple = useApp((s) => s.simple);
  const [confirm, setConfirm] = useState<Confirmation>();
  const [permission, setPermission] = useState(() => ("Notification" in window ? Notification.permission : "unsupported"));
  const host = server ? new URL(server.replace(/^ws/, "http")).host : "Not paired";
  const status =
    link.kind === "online" ? "Connected" : link.kind === "connecting" ? "Connecting" : link.kind === "waiting" ? "Reconnecting" : link.kind === "refused" ? link.message : "Idle";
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
          <ConnectionsPanel />
          {admin && (
            <section className="panel">
              <SectionLabel title="People" />
              <PeopleRow />
            </section>
          )}
          {admin && !simple && <ClaudeLoginPanel />}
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
                <FoldVertical size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Collapse in-between responses</strong>
                  <span className="small muted">What agents write between your prompt and their final reply folds into one row that still shows what they are working on. Final replies are outlined.</span>
                </div>
                <Switch checked={foldResponses} label="Collapse in-between responses" onChange={(on) => store.setFoldResponses(on)} />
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
                <Wrench size={18} aria-hidden />
                <div className="setting__text">
                  <strong>Show current tools</strong>
                  <span className="small muted">A running agent’s tool call in flight, in the line above the message box. Only this browser; the other apps choose for themselves.</span>
                </div>
                <Switch checked={showCurrentTools} label="Show current tools" onChange={(on) => store.setShowCurrentTools(on)} />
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
                    {alertLabel[sound]}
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
                <span className="small muted">Removes the token and local history. Revoke it on the server with <code>muxscope-messaging app revoke</code>.</span>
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
          {!simple && (
          <section className="panel">
              <SectionLabel title="Keyboard" />
              <RuledTable label="Keyboard" className="shortcuts">
                <RuledRow label="Search chats"><kbd className="kbd">Ctrl K</kbd></RuledRow>
                <RuledRow label="Search in chat"><kbd className="kbd">/</kbd></RuledRow>
                <RuledRow label="Next or previous chat"><kbd className="kbd">Alt ↓</kbd> <kbd className="kbd">Alt ↑</kbd></RuledRow>
                <RuledRow label="Send"><kbd className="kbd">Enter</kbd></RuledRow>
                <RuledRow label="New line"><kbd className="kbd">Shift Enter</kbd></RuledRow>
                <RuledRow label="Add to queue"><kbd className="kbd">Ctrl Enter</kbd></RuledRow>
                <RuledRow label="Talk to Master"><kbd className="kbd">Alt M</kbd></RuledRow>
              </RuledTable>
            </section>
          )}
        </div>
      </div>
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </main>
  );
}
