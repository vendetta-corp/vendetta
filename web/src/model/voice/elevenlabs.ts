// The `elevenlabs-websocket` transport: ElevenLabs' agent WebSocket at the signed URL the
// provider minted, and its nudges, the provider's way to speak first. A nudge is a
// `user_message` with the provider's nonce, sent only when it can't take a turn's place.
import type { CallView, Transport, TransportEvents, TransportModule } from "./call";

export const KIND = "elevenlabs-websocket";

/** A nudge waits for this much quiet on both sides; a continuation's only for its piece to end. */
export const NUDGE_QUIET_MS = 500;
/** A nudge older than this is dropped. */
export const NUDGE_MAX_AGE_MS = 30_000;
/** After a turn (the owner's or a nudge's), a nudge waits for its answer to start, or this long. */
export const NUDGE_ANSWER_MS = 6000;

const NONCE = /^[0-9a-f]{32}$/;
const NUDGE = /⟦vt [0-9a-f]{32}⟧/;

/** The text a nudge sends ElevenLabs. */
export const nudgeText = (nonce: string) => `⟦vt ${nonce}⟧`;
/** A transcript of a nudge, which nobody said. */
export const isNudge = (text: string) => NUDGE.test(text);

/** What ElevenLabs' socket reports. */
export interface SocketEvents {
  speaking(on: boolean): void;
  interrupted(): void;
  transcript(role: "owner" | "voice", text: string): void;
  closed(): void;
}

/** ElevenLabs' socket once connected: `@elevenlabs/client` in the app, a stand-in in tests. */
export interface Socket {
  sendUserMessage(text: string): void;
  setMicMuted(muted: boolean): void;
  /** 0 to 1. */
  inputLevel(): number;
  /** 0 to 1. */
  outputLevel(): number;
  end(): void | Promise<void>;
}

export type Connector = (url: string, events: SocketEvents) => Promise<Socket>;

/** Loads the client only when a call starts. */
const connectClient: Connector = async (url, events) => (await import("./elevenlabsClient")).connectElevenLabs(url, events);

export function elevenLabs(connect: Connector = connectClient, now: () => number = Date.now): TransportModule {
  return {
    kind: KIND,
    async open(fields, events) {
      const url = fields.url;
      if (typeof url !== "string" || !/^wss?:\/\//.test(url)) throw new Error("No ElevenLabs URL");
      const transport = new ElevenLabsTransport(events, now);
      transport.socket = await connect(url, transport.socketEvents());
      return transport;
    },
  };
}

export class ElevenLabsTransport implements Transport {
  socket!: Socket;
  /** For tests: the nudges sent, in order. */
  readonly nudged: string[] = [];
  private nudges: { nonce: string; at: number; continues: boolean }[] = [];
  private playing = false;
  private quietSince?: number;
  /** A turn waits for its answer until then; 0 once it started. */
  private answerBy = 0;

  constructor(
    private events: TransportEvents,
    private now: () => number,
  ) {}

  /** Nudges held for quiet. */
  get held(): number {
    return this.nudges.length;
  }

  socketEvents(): SocketEvents {
    return {
      speaking: (on) => {
        this.playing = on;
        // The answer is playing: the next nudge may follow once it ends.
        if (on) this.answerBy = 0;
        this.events.speaking(on);
      },
      interrupted: () => {
        this.playing = false;
        this.events.interrupted();
      },
      transcript: (role, text) => {
        if (role === "owner") {
          if (isNudge(text)) return;
          // The owner's turn waits for its answer: a nudge now would take its place.
          this.answerBy = this.now() + NUDGE_ANSWER_MS;
        } else this.answerBy = 0;
        this.events.transcript(role, text);
      },
      closed: () => this.events.closed(),
    };
  }

  event(event: Record<string, unknown>) {
    // The last turn closed without a word: no answer to wait for.
    if (event.kind === "unanswered") return void (this.answerBy = 0);
    if (event.kind !== "nudge" || typeof event.nonce !== "string" || !NONCE.test(event.nonce)) return;
    const continues = event.continue === true;
    // A held nonce again, marked: it became a continuation.
    const held = this.nudges.find((n) => n.nonce === event.nonce);
    if (held) held.continues ||= continues;
    else this.nudges.push({ nonce: event.nonce, at: this.now(), continues });
  }

  /** Sends a held nudge once both sides were quiet long enough and no turn waits. */
  tick(call: CallView) {
    const now = this.now();
    const before = this.nudges.length;
    this.nudges = this.nudges.filter((n) => now - n.at <= NUDGE_MAX_AGE_MS);
    if (this.nudges.length !== before) this.events.changed();
    // Thinking is a turn being answered: a nudge would replace it.
    if (this.playing || call.playing || call.hearing || call.thinking) {
      this.quietSince = undefined;
      return;
    }
    this.quietSince ??= now;
    const quiet = this.nudges[0]?.continues ? 0 : NUDGE_QUIET_MS;
    if (!this.nudges.length || now - this.quietSince < quiet || now < this.answerBy) return;
    const { nonce } = this.nudges.shift()!;
    this.socket.sendUserMessage(nudgeText(nonce));
    this.events.send({ kind: "nudged", nonce });
    this.nudged.push(nonce);
    this.answerBy = now + NUDGE_ANSWER_MS;
    this.quietSince = undefined;
    this.events.changed();
  }

  setMuted(muted: boolean) {
    this.socket.setMicMuted(muted);
  }

  inputLevel() {
    return this.socket.inputLevel();
  }

  outputLevel() {
    return this.socket.outputLevel();
  }

  end() {
    this.nudges = [];
    return this.socket.end();
  }
}
