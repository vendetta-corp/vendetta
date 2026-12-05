// A voice call (docs/app-protocol.md, Voice conversation): the server's session, and the
// transport module of the kind the provider picked, which carries the audio and the
// provider's events.
import type * as Wire from "../../kit/wire";

/** What the screen shows: the server's phase, with what this device hears and plays over it. */
export type CallPhase = "starting" | "connecting" | "listening" | "hearing" | "thinking" | "speaking" | "muted" | "ended";

/** The server's reasons, and `failed`: it never started or never connected. */
export type EndReason = Wire.VoiceCallEnd | "failed";

/** What a transport module tells the call. */
export interface TransportEvents {
  /** Audio started or stopped playing. */
  speaking(on: boolean): void;
  /** The owner spoke over the voice: what was queued is gone. */
  interrupted(): void;
  /** Words the provider heard or spoke. */
  transcript(role: "owner" | "voice", text: string): void;
  /** The transport closed. */
  closed(): void;
  /** A client event for the provider, as `voice_provider`. */
  send(event: Record<string, unknown>): void;
  /** Something the screen shows changed. */
  changed(): void;
}

/** What a transport module reads of the call each tick. */
export interface CallView {
  readonly playing: boolean;
  readonly hearing: boolean;
  readonly thinking: boolean;
}

/** An open transport. */
export interface Transport {
  /** A provider event from `voice_provider`. */
  event(event: Record<string, unknown>): void;
  /** Called every tick and after each change. */
  tick(call: CallView): void;
  setMuted(muted: boolean): void;
  /** 0 to 1. */
  inputLevel(): number;
  /** 0 to 1. */
  outputLevel(): number;
  end(): void | Promise<void>;
}

/** One wire protocol to a provider (`transport.kind`). */
export interface TransportModule {
  kind: string;
  /** Connects with the kind's fields from `voice_started`. */
  open(fields: Record<string, unknown>, events: TransportEvents): Promise<Transport>;
}

export type CallOutcome = { kind: "done"; value: unknown } | { kind: "failed" | "uncertain"; message: string };

export type CallFrame = ({ type: "voice_focus" } & Wire.VoiceCallFocus) | ({ type: "voice_provider" } & Wire.VoiceCallProvider) | ({ type: "voice_stop" } & Wire.VoiceCallStop);

export interface CallHost {
  request(fields: { type: "voice_start" } & Omit<Wire.VoiceCallStart, "request">): Promise<CallOutcome>;
  send(frame: CallFrame): boolean;
  toast(text: string, error?: boolean): void;
  /** The call ended; the store lets it go. */
  ended(call: VoiceCall): void;
}

/** Input above this level is the owner speaking. */
export const SPEECH_LEVEL = 0.06;
/** The owner still speaks for this long after the level drops, so a breath isn't quiet. */
export const SPEECH_HOLD_MS = 300;
const TICK_MS = 100;
/** When the transport closes, the server's reason may follow this late. */
export const CLOSE_GRACE_MS = 1000;

const ENDINGS: Record<EndReason, string | undefined> = {
  stopped: undefined,
  hangup: undefined,
  limit: "The conversation reached its time limit.",
  connection: "The conversation's connection dropped.",
  provider: "The voice service ended the conversation.",
  brain: "The conversation's model stopped.",
  refused: "Vendetta refused the conversation.",
  replaced: "A new conversation took over.",
  failed: undefined,
};

type Early = { kind: "voice"; event: Wire.VoiceCall } | { kind: "provider"; event: Record<string, unknown> };

export class VoiceCall implements CallView {
  session?: string;
  /** The agent talked to; undefined for the Master. */
  topic?: string;
  /** That agent's state, as the server last said. */
  agent?: Wire.TopicState;
  server: Wire.VoiceCallPhase = "connecting";
  /** Audio is playing. */
  playing = false;
  /** The owner is speaking. */
  hearing = false;
  muted = false;
  ending?: EndReason;
  /** The owner's last words, as the provider heard them. */
  said?: string;
  /** The voice's last words. */
  spoken?: string;
  /** For tests: each barge-in. */
  interruptions = 0;
  /** 0 to 1, for the orb: the voice while it speaks, the owner otherwise; as of the last tick. */
  level = 0;
  onChange?: () => void;

  private link?: Transport;
  private heardAt = 0;
  private early: Early[] = [];
  private timer?: ReturnType<typeof setInterval>;

  constructor(
    topic: string | undefined,
    private host: CallHost,
    private modules: TransportModule[],
    private now: () => number = Date.now,
  ) {
    this.topic = topic;
  }

  get phase(): CallPhase {
    if (this.ending) return "ended";
    if (!this.session) return "starting";
    if (!this.link || this.server === "connecting") return "connecting";
    if (this.playing) return "speaking";
    if (this.muted) return "muted";
    if (this.hearing) return "hearing";
    if (this.server === "thinking") return "thinking";
    return "listening";
  }

  get thinking(): boolean {
    return this.server === "thinking";
  }

  async start(): Promise<void> {
    const transports = this.modules.map((m) => m.kind);
    const outcome = await this.host.request({ type: "voice_start", ...(this.topic ? { topic: this.topic } : {}), transports });
    if (this.ending) return;
    if (outcome.kind !== "done") return this.finish("failed", outcome.message);
    const reply = outcome.value as Wire.VoiceCallStarted;
    const fields = reply.transport;
    const module = this.modules.find((m) => m.kind === fields?.kind);
    if (!reply.session || !fields || !module) return this.finish("failed", "Vendetta didn't start the conversation.");
    const session = reply.session;
    this.session = session;
    // Provider events stay held until the transport is open.
    const early = this.early;
    this.early = early.filter((e) => e.kind === "provider");
    for (const e of early) if (e.kind === "voice") this.voice(e.event);
    this.changed();
    if (this.ending) return;
    try {
      const link = await module.open(fields, {
        speaking: (on) => {
          this.playing = on;
          this.changed();
        },
        interrupted: () => {
          this.interruptions += 1;
          this.playing = false;
          this.changed();
        },
        transcript: (role, text) => {
          if (role === "owner") this.said = text;
          else this.spoken = text;
          this.changed();
        },
        closed: () => {
          // The server's `voice` event says why, when it ended the call itself.
          setTimeout(() => {
            if (this.ending) return;
            this.send({ type: "voice_stop", session });
            this.finish("connection");
          }, CLOSE_GRACE_MS);
        },
        send: (event) => {
          if (!this.ending) this.send({ type: "voice_provider", session, event });
        },
        changed: () => this.changed(),
      });
      if (this.ending) return void link.end();
      this.link = link;
      link.setMuted(this.muted);
      for (const e of this.early.splice(0)) if (e.kind === "provider") link.event(e.event);
      this.timer = setInterval(() => this.tick(), TICK_MS);
      this.changed();
    } catch (error) {
      console.warn("The voice conversation didn't connect", error);
      if (this.ending) return;
      this.send({ type: "voice_stop", session });
      this.finish("failed", "The voice conversation didn't connect.");
    }
  }

  /** A `voice` event; another session's is ignored. The first may be any phase. */
  voice(event: Wire.VoiceCall) {
    if (this.ending) return;
    if (!this.session) return void this.early.push({ kind: "voice", event });
    if (event.session !== this.session) return;
    if (event.phase === "ended") return this.finish(event.reason && event.reason in ENDINGS ? event.reason : "stopped");
    this.server = event.phase;
    this.topic = event.topic || undefined;
    this.agent = event.agent;
    this.link?.tick(this);
    this.changed();
  }

  /** A `voice_provider` event, for the transport. */
  provider({ session, event }: Wire.VoiceCallProvider) {
    if (this.ending || !event || typeof event !== "object") return;
    if (!this.session || (session === this.session && !this.link)) return void this.early.push({ kind: "provider", event });
    if (session !== this.session) return;
    this.link?.event(event);
  }

  /** Follows the levels, then lets the transport act on them. */
  tick() {
    const link = this.link;
    if (this.ending || !link) return;
    const now = this.now();
    const level = this.playing ? link.outputLevel() : this.muted ? 0 : link.inputLevel();
    // The orb follows the levels.
    if (Math.abs(level - this.level) > 0.02) {
      this.level = level;
      this.changed();
    }
    const loud = !this.muted && link.inputLevel() > SPEECH_LEVEL;
    if (loud) this.heardAt = now;
    const hearing = loud || (this.hearing && now - this.heardAt < SPEECH_HOLD_MS);
    if (hearing !== this.hearing) {
      this.hearing = hearing;
      this.changed();
    }
    link.tick(this);
  }

  /** Talks about another agent, or the Master. */
  focus(topic: string | undefined) {
    if (!this.session || this.ending) return;
    this.send({ type: "voice_focus", session: this.session, ...(topic ? { topic } : {}) });
  }

  /** Muted, the provider hears nothing; the voice still speaks. */
  setMuted(on: boolean) {
    this.muted = on;
    this.link?.setMuted(on);
    if (on) this.hearing = false;
    this.changed();
  }

  /** The owner ends it. */
  stop() {
    if (this.ending) return;
    if (this.session) this.send({ type: "voice_stop", session: this.session });
    this.finish("stopped");
  }

  /** The app's connection dropped, which ended the call on the server. */
  dropped() {
    if (this.session) this.finish("connection");
  }

  private send(frame: CallFrame) {
    this.host.send(frame);
  }

  private finish(reason: EndReason, message?: string) {
    if (this.ending) return;
    this.ending = reason;
    clearInterval(this.timer);
    this.playing = this.hearing = false;
    this.level = 0;
    const link = this.link;
    this.link = undefined;
    if (link) void Promise.resolve(link.end()).catch(() => {});
    const text = message ?? ENDINGS[reason];
    if (text) this.host.toast(text, reason !== "limit");
    this.changed();
    this.host.ended(this);
  }

  private changed() {
    this.onChange?.();
  }
}
