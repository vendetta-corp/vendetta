// Voice mode and voice calls: the full panel, and a pill while you look at another chat.
import { ArrowUp, Ellipsis, Hand, Loader2, Mic, MicOff, Volume2, X } from "lucide-react";
import type { ReactNode } from "react";
import { useEffect, useRef, useState } from "react";
import { displayName } from "../kit/chatState";
import type { VoicePhase } from "../model/speech";
import type { CallPhase } from "../model/voice/call";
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
  const call = useApp((s) => !!s.voiceCall);
  return call ? <CallPanel showsChat={showsChat} floating={floating} /> : <ModePanel showsChat={showsChat} floating={floating} />;
}

function ModePanel({ showsChat, floating }: { showsChat?: boolean; floating?: boolean }) {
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
  const call = useApp((s) => !!s.voiceCall);
  return call ? <CallPill /> : <ModePill />;
}

function ModePill() {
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

// MARK: A voice call

function callText(phase: CallPhase, name: string, working: boolean): { status: string; hint: string; tone: string } {
  switch (phase) {
    case "starting":
    case "connecting":
      return { status: "Connecting", hint: "Allow the microphone if asked.", tone: "quiet" };
    case "hearing":
      return { status: "Listening", hint: "Pause when you’re done.", tone: "alarm" };
    case "thinking":
      return { status: "Thinking", hint: working ? `${name} is working.` : "", tone: "quiet" };
    case "speaking":
      return { status: "Speaking", hint: "Talk over it to cut in.", tone: "live" };
    case "muted":
      return { status: "Muted", hint: "It doesn’t hear you. It still speaks.", tone: "quiet" };
    case "ended":
      return { status: "Ended", hint: "", tone: "quiet" };
    default:
      return { status: "Listening", hint: working ? `${name} is working. Ask how it’s going.` : "Talk any time.", tone: "accent" };
  }
}

function CallIcon({ phase }: { phase: CallPhase }) {
  switch (phase) {
    case "starting":
    case "connecting":
      return <Loader2 className="spin" size={30} />;
    case "listening":
    case "hearing":
      return <Mic size={30} />;
    case "speaking":
      return <Volume2 size={30} />;
    case "muted":
      return <MicOff size={30} />;
    default:
      return <Ellipsis size={30} />;
  }
}

/** The conversation's agent by name, the Master's as Master. */
function useCallName(): string {
  return useApp((s) => {
    const topic = s.voiceCallTopic;
    if (!topic || s.state.topics[topic]?.master) return "Master";
    return displayName(s.state, topic);
  });
}

function useCall() {
  const call = useApp((s) => s.voiceCall);
  const phase = useApp((s) => s.voiceCall?.phase ?? "ended");
  const working = useApp((s) => s.voiceCall?.agent === "running");
  const muted = useApp((s) => s.voiceCall?.muted ?? false);
  return { call, phase, working, muted, name: useCallName() };
}

/** What was last said, by the owner while they speak or wait, by the voice while it speaks. */
function Caption() {
  const phase = useApp((s) => s.voiceCall?.phase);
  const said = useApp((s) => s.voiceCall?.said);
  const spoken = useApp((s) => s.voiceCall?.spoken);
  const text = phase === "speaking" ? spoken : phase === "hearing" || phase === "thinking" ? said : undefined;
  if (!text) return null;
  return <p className="voice-panel__caption">“{text}”</p>;
}

function MuteButton({ size }: { size?: "sm" }): ReactNode {
  const muted = useApp((s) => s.voiceCall?.muted ?? false);
  return (
    <Button
      size={size}
      variant="ghost"
      label={muted ? "Unmute" : "Mute"}
      icon={muted ? <MicOff size={size ? 15 : 16} /> : <Mic size={size ? 15 : 16} />}
      onClick={() => store.voiceCall?.setMuted(!muted)}
    />
  );
}

/** Talking with the agent in real time: who, what is happening, and Mute and End. */
function CallPanel({ showsChat, floating }: { showsChat?: boolean; floating?: boolean }) {
  const { call, phase, working, name } = useCall();
  const level = useApp((s) => s.voiceCall?.level ?? 0);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !document.querySelector("dialog[open]")) store.endVoiceMode();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  if (!call) return null;
  const { status, hint, tone } = callText(phase, name, working);
  const moving = phase === "listening" || phase === "hearing" || phase === "speaking";
  return (
    <section className={cx("voice-panel", floating && "voice-panel--floating")} aria-label="Voice conversation" data-phase={phase}>
      <span className="voice-panel__grabber" aria-hidden />
      <Button className="voice-panel__close" variant="ghost" label="End voice mode" icon={<X size={18} />} onClick={() => store.endVoiceMode()} />
      {showsChat && (
        <button type="button" className="voice-panel__who" onClick={() => store.show({ kind: "topic", topic: store.voiceCallTopic })}>
          {name}
          <TeamTags topic={store.voiceCallTopic} />
        </button>
      )}
      <div className={cx("orb", `tone-${tone}`)} role="img" aria-label={status}>
        <span className="orb__halo" style={{ transform: `scale(${moving ? 1 + Math.min(1, level * 3) * 0.35 : 1})` }} />
        <span className="orb__core">
          <CallIcon phase={phase} />
        </span>
      </div>
      <p className="voice-panel__status" aria-live="polite">
        {status}
      </p>
      {hint && <p className="voice-panel__hint">{hint}</p>}
      <Caption />
      <MuteButton />
    </section>
  );
}

/** The conversation while another chat is open: its state, and a way back or out. */
function CallPill() {
  const { call, phase, working, name } = useCall();
  if (!call) return null;
  const { status, tone } = callText(phase, name, working);
  return (
    <div className="voice-pill">
      <span className={cx("voice-pill__icon", `tone-${tone}`)} aria-hidden>
        <CallIcon phase={phase} />
      </span>
      <button type="button" className="voice-pill__text" onClick={() => store.show({ kind: "topic", topic: store.voiceCallTopic })}>
        <strong>{name}</strong>
        <span>
          <TeamTags topic={store.voiceCallTopic} className="line-tag" />
          {status}
        </span>
      </button>
      <MuteButton size="sm" />
      <Button variant="ghost" size="sm" label="End voice mode" icon={<X size={15} />} onClick={() => store.endVoiceMode()} />
    </div>
  );
}
