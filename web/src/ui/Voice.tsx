// Voice mode: the full panel, and a pill while you look at another chat.
import { ArrowUp, Ellipsis, Hand, Loader2, Mic, MicOff, Volume2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import type { VoicePhase } from "../model/speech";
import { store, useApp } from "../model/store";
import { Button, TeamTags, cx } from "./common";

function phaseText(phase: VoicePhase, heard: boolean): { status: string; hint: string; tone: string } {
  switch (phase) {
    case "listening":
      return { status: heard ? "Listening" : "Speak now", hint: heard ? "Pause when you’re done; it sends by itself." : "Start talking.", tone: heard ? "alarm" : "accent" };
    case "sending":
      return { status: "Sending", hint: "Its reply will be read aloud.", tone: "quiet" };
    case "waiting":
      return { status: "The agent is working", hint: "Its reply will be read aloud.", tone: "quiet" };
    case "speaking":
      return { status: "The agent is speaking", hint: "Drag down, press Escape, or close to stop.", tone: "live" };
    case "paused":
      return { status: "Paused", hint: "Allow the microphone to talk.", tone: "quiet" };
    case "needsScreen":
      return { status: "The agent needs you on screen", hint: "Answer in the chat.", tone: "ask" };
    case "muted":
      return { status: "Muted", hint: "Nothing is heard or sent.", tone: "quiet" };
  }
}

function PhaseIcon({ phase }: { phase: VoicePhase }) {
  switch (phase) {
    case "listening":
      return <Mic size={30} />;
    case "speaking":
      return <Volume2 size={30} />;
    case "paused":
    case "muted":
      return <MicOff size={30} />;
    case "needsScreen":
      return <Hand size={30} />;
    case "sending":
      return <Loader2 className="spin" size={30} />;
    default:
      return <Ellipsis size={30} />;
  }
}

/** Talking with the agent instead of typing: an orb that follows your voice, what is happening, and how to leave. */
export function VoicePanel({ showsChat, floating }: { showsChat?: boolean; floating?: boolean }) {
  const voice = useApp((s) => s.voiceMode);
  const phase = useApp((s) => s.voiceMode?.phase ?? "paused");
  const heard = useApp((s) => s.voiceMode?.heard ?? false);
  const level = useApp((s) => s.voiceMode?.level ?? 0);
  const name = useApp((s) => (s.voiceMode ? (s.voiceMode.topic && s.state.topics[s.voiceMode.topic]?.master ? "Master" : displayName(s.state, s.voiceMode.topic)) : ""));
  const [drag, setDrag] = useState(0);
  const start = useRef<number | null>(null);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !document.querySelector("dialog[open]")) store.endVoiceMode();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  if (!voice) return null;
  const { status, hint, tone } = phaseText(phase, heard);
  return (
    <section
      className={cx("voice-panel", floating && "voice-panel--floating")}
      aria-label="Voice mode"
      style={{ transform: drag ? `translateY(${drag}px)` : undefined, opacity: drag ? Math.max(0.3, 1 - drag / 300) : undefined }}
      onPointerDown={(event) => {
        if ((event.target as HTMLElement).closest("button")) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        start.current = event.clientY;
      }}
      onPointerMove={(event) => {
        if (start.current !== null) setDrag(Math.max(0, event.clientY - start.current));
      }}
      onPointerUp={() => {
        // Dragging the panel down ends voice mode.
        if (drag > 90) store.endVoiceMode();
        start.current = null;
        setDrag(0);
      }}
    >
      <span className="voice-panel__grabber" aria-hidden />
      <Button className="voice-panel__close" variant="ghost" label="End voice mode" icon={<X size={18} />} onClick={() => store.endVoiceMode()} />
      {showsChat && (
        <button type="button" className="voice-panel__who" onClick={() => store.show({ kind: "topic", topic: voice.topic })}>
          {name}
          <TeamTags topic={voice.topic} />
        </button>
      )}
      <div className={cx("orb", `tone-${tone}`)} role="img" aria-label={status}>
        <span className="orb__halo" style={{ transform: `scale(${phase === "listening" ? 1 + level * 0.35 : 1})` }} />
        <span className="orb__core">
          <PhaseIcon phase={phase} />
        </span>
      </div>
      <p className="voice-panel__status" aria-live="polite">
        {status}
      </p>
      <p className="voice-panel__hint">{hint}</p>
      {phase === "listening" && (
        <Button variant="primary" icon={<ArrowUp size={16} />} onClick={() => voice.sendNow()}>
          Send now
        </Button>
      )}
    </section>
  );
}

/** Voice mode while another chat is open: its state, and a way back or out. */
export function VoicePill() {
  const voice = useApp((s) => s.voiceMode);
  const phase = useApp((s) => s.voiceMode?.phase ?? "paused");
  const heard = useApp((s) => s.voiceMode?.heard ?? false);
  const name = useApp((s) => (s.voiceMode ? (s.voiceMode.topic && s.state.topics[s.voiceMode.topic]?.master ? "Master" : displayName(s.state, s.voiceMode.topic)) : ""));
  if (!voice) return null;
  const { status, tone } = phaseText(phase, heard);
  return (
    <div className="voice-pill">
      <span className={cx("voice-pill__icon", `tone-${tone}`)} aria-hidden>
        <PhaseIcon phase={phase} />
      </span>
      <button type="button" className="voice-pill__text" onClick={() => store.show({ kind: "topic", topic: voice.topic })}>
        <strong>{name}</strong>
        <span>
          <TeamTags topic={voice.topic} className="line-tag" />
          {status}
        </span>
      </button>
      <Button variant="ghost" size="sm" label="End voice mode" icon={<X size={15} />} onClick={() => store.endVoiceMode()} />
    </div>
  );
}
