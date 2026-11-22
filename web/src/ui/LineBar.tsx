// Command mode's line: its state, what is said or heard, and Mute, Repeat, and End.
import { Mic, MicOff, Repeat2, SkipForward, Square, X } from "lucide-react";
import { useEffect, useState } from "react";
import * as chat from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Button, cx } from "./common";
import { isTextField } from "./viewport";
import { ambiguousText, approvalSubject } from "../model/words";

export function useNow(every: number, on = true): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(timer);
  }, [every, on]);
  return now;
}

/** How long the line has been open, for the header. */
export function CommandSince() {
  const since = useApp((s) => s.command?.since);
  const now = useNow(30_000, !!since);
  if (!since) return null;
  const minutes = Math.floor((now - since) / 60_000);
  return <span className="num">{minutes < 1 ? "· on just now" : `· on for ${minutes} min`}</span>;
}

/** The words being read: what was read last of the text, up to where the reading is. */
function reading(text: string, progress: number): string {
  const flat = text.replace(/\s+/g, " ").trim();
  if (!progress) return flat;
  const at = Math.max(1, Math.round(flat.length * progress));
  const start = Math.max(0, flat.lastIndexOf(" ", Math.max(0, at - 90)));
  return (start > 0 ? "…" : "") + flat.slice(start, Math.max(at, Math.min(flat.length, start + 60))).trim();
}

/** The open line's state, what is said or heard, and Mute, Repeat, and End. */
export function LineBar() {
  const voice = useApp((s) => s.voiceMode);
  const phase = useApp((s) => s.voiceMode?.phase ?? "paused");
  const heard = useApp((s) => s.voiceMode?.heard ?? false);
  // Why the microphone failed, or a lesser way it listens: shown, never a silent line.
  const problem = useApp((s) => s.voiceMode?.problem);
  const level = useApp((s) => s.voiceMode?.level ?? 0);
  const waiting = useApp((s) => s.voiceMode?.waiting ?? 0);
  const sentAt = useApp((s) => s.voiceMode?.sentAt);
  const canRepeat = useApp((s) => !!s.voiceMode?.last);
  const spoken = useApp((s) => (s.speaker.current ? reading(s.speaker.current.text, s.speaker.progress) : ""));
  const looking = useApp((s) => (s.command?.lookingAt ? chat.displayName(s.state, s.command.lookingAt.topic) : undefined));
  const column = useApp((s) => !!s.command?.lookingAt);
  const thinking = phase === "sending" || phase === "waiting";
  // Stop ends the Master's turn, as the composer's Stop does.
  const master = useApp((s) => s.masterTopic);
  const masterRunning = useApp((s) => (s.masterTopic ? s.state.topics[s.masterTopic]?.state === "running" : false));
  const stopping = useApp((s) => !!s.masterTopic && s.interrupting.has(s.masterTopic));
  const now = useNow(1000, thinking);
  const muted = phase === "muted";
  // What the device hears now, where it recognises words itself.
  const live = useApp((s) => s.commandLine?.words.live ?? "");

  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
      if (document.querySelector("dialog[open], .menu-layer")) return;
      const target = event.target instanceof Element ? event.target : null;
      if (event.defaultPrevented) {
        // Escape left the agent's message box, which had no use for it: the column closes too.
        if (event.key === "Escape" && target?.closest(".command-column .composer") && document.activeElement !== target) store.lookAt(undefined);
        return;
      }
      if (event.key === "Escape") {
        // The agent's column closes first; then the line ends.
        if (target && isTextField(target)) return;
        event.preventDefault();
        if (store.command?.lookingAt) store.lookAt(undefined);
        else store.leaveCommand();
        return;
      }
      if (target && isTextField(target)) return;
      const letter = event.key.toLowerCase();
      if (letter === "m") {
        event.preventDefault();
        store.voiceMode?.setMuted(store.voiceMode.phase !== "muted");
      } else if (letter === "r") {
        event.preventDefault();
        store.voiceMode?.repeat();
      } else if (letter === "a" || letter === "d") {
        // The approval "allow" or "deny" would answer, pressed at once as its button is.
        const line = store.commandLine;
        if (!line) return;
        event.preventDefault();
        const subject = approvalSubject(line.approvals(), store.command?.lookingAt?.topic);
        if (subject.kind === "one") line.answer(subject.card, letter === "a");
        else store.showToast(subject.kind === "none" ? "No approval waits." : ambiguousText(subject.cards));
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  if (!voice) return null;
  let state: string;
  let detail: string;
  let tone: string;
  switch (phase) {
    case "listening":
      state = "Listening";
      detail = heard ? (live ? `“${live}”` : "Hearing you…") : problem ?? (looking ? `looking at ${looking}` : "Say what you need.");
      tone = heard ? "alarm" : "accent";
      break;
    case "sending":
    case "waiting":
      state = "Thinking";
      detail = `Master is on it${sentAt ? ` · ${Math.max(0, Math.round((now - sentAt) / 1000))} s` : ""}`;
      tone = "quiet";
      break;
    case "speaking":
      state = "Speaking";
      detail = spoken || "…";
      tone = "live";
      break;
    case "muted":
      state = "Muted";
      detail = waiting ? `${waiting} waiting · read when you unmute` : "Nothing is heard or sent.";
      tone = "quiet";
      break;
    case "needsScreen":
      state = "Needs you";
      detail = "The Master asks something on screen.";
      tone = "ask";
      break;
    default:
      state = "Paused";
      detail = problem ?? "Allow the microphone to talk.";
      tone = "quiet";
  }
  return (
    <section className={cx("line-bar", `tone-${tone}`)} aria-label="Command line">
      <span className="line-bar__orb" aria-hidden style={{ transform: `scale(${phase === "listening" ? 1 + level * 0.6 : 1})` }}>
        {muted ? <MicOff size={14} /> : <Mic size={14} />}
      </span>
      <span className="line-bar__state" role="status" aria-live="polite">
        {state}
      </span>
      <span className="line-bar__detail" data-testid="line-detail">
        {detail}
      </span>
      <span className="line-bar__actions">
        {thinking && master && (
          <Button size="sm" variant="ghost" className="line-bar__extra" icon={<Square size={12} fill="currentColor" />} busy={stopping} disabled={!masterRunning} title="Stop: end the Master's turn" onClick={() => {
              store.commandLine?.hush();
              void store.interruptAgent(master);
            }}>
            Stop
          </Button>
        )}
        {phase === "speaking" && (
          <Button size="sm" variant="ghost" className="line-bar__extra" icon={<SkipForward size={14} />} onClick={() => store.speaker.stop(true)}>
            Skip
          </Button>
        )}
        <Button size="sm" variant={muted ? "primary" : "secondary"} icon={muted ? <Mic size={14} /> : <MicOff size={14} />} pressed={muted} onClick={() => voice.setMuted(!muted)}>
          {muted ? "Unmute" : "Mute"} <kbd className="key-hint">M</kbd>
        </Button>
        <Button size="sm" variant="secondary" className="line-bar__extra" icon={<Repeat2 size={14} />} disabled={!canRepeat || muted} onClick={() => voice.repeat()}>
          Repeat <kbd className="key-hint">R</kbd>
        </Button>
        <Button size="sm" variant="secondary" icon={<X size={14} />} onClick={() => store.leaveCommand()}>
          End {!column && <kbd className="key-hint">Esc</kbd>}
        </Button>
      </span>
    </section>
  );
}

