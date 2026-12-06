import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CLOSE_GRACE_MS, type CallHost, type CallOutcome, SPEECH_HOLD_MS, type TransportModule, VoiceCall } from "./call";
import { KIND, NUDGE_ANSWER_MS, NUDGE_MAX_AGE_MS, NUDGE_QUIET_MS, type Socket, type SocketEvents, elevenLabs, nudgeText } from "./elevenlabs";

const NONCE = "0123456789abcdef0123456789abcdef";
const OTHER = "fedcba9876543210fedcba9876543210";
const URL = "wss://example.invalid/v1/convai/conversation?conversation_signature=x";

/** ElevenLabs' socket as a test plays it: what the client sent, and levels the test sets. */
class FakeSocket implements Socket {
  sent: string[] = [];
  input = 0;
  output = 0;
  muted = false;
  ended = false;
  sendUserMessage(text: string) {
    this.sent.push(text);
  }
  setMicMuted(muted: boolean) {
    this.muted = muted;
  }
  inputLevel() {
    return this.input;
  }
  outputLevel() {
    return this.output;
  }
  end() {
    this.ended = true;
  }
}

const started = (transport: Record<string, unknown> = { kind: KIND, url: URL }): CallOutcome => ({ kind: "done", value: { request: "r", ok: true, session: "s1", transport, expires_ms: 1 } });

function setup(reply: CallOutcome = started(), topic?: string, extra: TransportModule[] = []) {
  let clock = 1_000_000;
  const frames: Parameters<CallHost["send"]>[0][] = [];
  const requests: Parameters<CallHost["request"]>[0][] = [];
  const toasts: string[] = [];
  const socket = new FakeSocket();
  let events!: SocketEvents;
  const connected: string[] = [];
  let endedCalls = 0;
  const module = elevenLabs(
    async (url, e) => {
      connected.push(url);
      events = e;
      return socket;
    },
    () => clock,
  );
  const call = new VoiceCall(
    topic,
    {
      request: async (fields) => {
        requests.push(fields);
        return reply;
      },
      send: (frame) => {
        frames.push(frame);
        return true;
      },
      toast: (text) => toasts.push(text),
      ended: () => endedCalls++,
    },
    [module, ...extra],
    () => clock,
  );
  return {
    call,
    socket,
    frames,
    requests,
    toasts,
    connected,
    events: () => events,
    endedCalls: () => endedCalls,
    nudge: (nonce: string, session = "s1", more: Record<string, unknown> = {}) =>
      call.provider({ session, event: { kind: "nudge", nonce, ...more } }),
    nudged: () => frames.filter((f) => f.type === "voice_provider").map((f) => (f as { event: unknown }).event),
    /** Moves the clock in 100 ms ticks, as the call's timer would. */
    advance(ms: number) {
      for (let t = 0; t < ms; t += 100) {
        clock += 100;
        call.tick();
      }
    },
  };
}

beforeEach(() => vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "setTimeout", "clearTimeout"] }));
afterEach(() => vi.useRealTimers());

describe("VoiceCall", () => {
  it("offers its transport kinds, then connects to the signed URL", async () => {
    const t = setup(undefined, "t4");
    expect(t.call.phase).toBe("starting");
    await t.call.start();
    expect(t.requests).toEqual([{ type: "voice_start", topic: "t4", transports: [KIND] }]);
    expect(t.connected).toEqual([URL]);
    expect(t.call.phase).toBe("connecting");
    t.call.voice({ session: "s1", phase: "connecting", topic: "t4" });
    expect(t.call.phase).toBe("connecting");
    t.call.voice({ session: "s1", phase: "live", topic: "t4", agent: "idle" });
    expect(t.call.phase).toBe("listening");
  });

  it("asks for the Master without a topic", async () => {
    const t = setup();
    await t.call.start();
    expect(t.requests[0]).toEqual({ type: "voice_start", transports: [KIND] });
  });

  it("takes a first event that is already live or thinking", async () => {
    const live = setup();
    await live.call.start();
    live.call.voice({ session: "s1", phase: "live" });
    expect(live.call.phase).toBe("listening");
    const thinking = setup();
    const start = thinking.call.start();
    // Before the start's reply, too.
    thinking.call.voice({ session: "s1", phase: "thinking" });
    await start;
    expect(thinking.call.phase).toBe("thinking");
  });

  it("says why a refused start failed and ends", async () => {
    const t = setup({ kind: "failed", message: "Voice conversation isn't set up." });
    await t.call.start();
    expect(t.call.phase).toBe("ended");
    expect(t.toasts).toEqual(["Voice conversation isn't set up."]);
    expect(t.connected).toEqual([]);
    expect(t.endedCalls()).toBe(1);
  });

  it("ends when the provider picked a kind it has no module for", async () => {
    const t = setup(started({ kind: "elevenlabs-webrtc", token: "x" }));
    await t.call.start();
    expect(t.call.ending).toBe("failed");
    expect(t.connected).toEqual([]);
  });

  it("opens the module of the kind the provider picked", async () => {
    const opened: string[] = [];
    const other: TransportModule = {
      kind: "other-socket",
      open: async (fields) => {
        opened.push(String(fields.kind));
        throw new Error("down");
      },
    };
    const t = setup(started({ kind: "other-socket" }), undefined, [other]);
    await t.call.start();
    expect(t.requests[0]).toEqual({ type: "voice_start", transports: [KIND, "other-socket"] });
    expect(opened).toEqual(["other-socket"]);
    expect(t.connected).toEqual([]);
    // It didn't connect: the server's side is told.
    expect(t.frames).toEqual([{ type: "voice_stop", session: "s1" }]);
    expect(t.toasts).toEqual(["The voice conversation didn't connect."]);
  });

  it("follows the server's phase, topic, and agent, and ignores another session's", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "thinking", topic: "t2", agent: "running" });
    expect([t.call.phase, t.call.topic, t.call.agent]).toEqual(["thinking", "t2", "running"]);
    t.call.voice({ session: "old", phase: "ended", reason: "replaced" });
    expect(t.call.phase).toBe("thinking");
  });

  it("plays and hears over the server's phase", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "thinking" });
    t.events().speaking(true);
    expect(t.call.phase).toBe("speaking");
    t.events().interrupted();
    expect(t.call.phase).toBe("thinking");
    expect(t.call.interruptions).toBe(1);
    t.socket.input = 0.3;
    t.advance(100);
    expect(t.call.phase).toBe("hearing");
    t.socket.input = 0;
    t.advance(SPEECH_HOLD_MS + 100);
    expect(t.call.phase).toBe("thinking");
  });

  it("sends a nudge once both sides were quiet for half a second, and tells the provider", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.nudge(NONCE);
    expect(t.socket.sent).toEqual([]);
    t.advance(NUDGE_QUIET_MS - 100);
    expect(t.socket.sent).toEqual([]);
    t.advance(200);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
    expect(t.frames).toEqual([{ type: "voice_provider", session: "s1", event: { kind: "nudged", nonce: NONCE } }]);
    expect(nudgeText(NONCE)).toBe(`⟦vt ${NONCE}⟧`);
  });

  it("ignores provider events it doesn't know, a malformed nonce, and a repeated one", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.call.provider({ session: "s1", event: { kind: "later", nonce: NONCE } });
    t.nudge("not-hex");
    t.nudge(NONCE);
    t.nudge(NONCE);
    t.nudge(OTHER, "old");
    t.advance(NUDGE_QUIET_MS + NUDGE_ANSWER_MS + 1000);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("holds a nudge while the voice plays or the owner speaks", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().speaking(true);
    t.nudge(NONCE);
    t.advance(3000);
    expect(t.socket.sent).toEqual([]);
    t.events().speaking(false);
    t.socket.input = 0.4;
    t.advance(2000);
    expect(t.socket.sent).toEqual([]);
    t.socket.input = 0;
    // The speech hold, then half a second of quiet.
    t.advance(SPEECH_HOLD_MS);
    expect(t.socket.sent).toEqual([]);
    t.advance(NUDGE_QUIET_MS + 200);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("holds a nudge while a turn is thinking", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "thinking" });
    t.nudge(NONCE);
    t.advance(3000);
    expect(t.socket.sent).toEqual([]);
    t.call.voice({ session: "s1", phase: "live" });
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("holds a nudge until the owner's last turn starts being answered", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("owner", "how is it going");
    t.nudge(NONCE);
    t.advance(2000);
    expect(t.socket.sent).toEqual([]);
    // The answer's words arrive: the answer started, and once it is over the nudge goes.
    t.events().transcript("voice", "Fine.");
    t.events().speaking(true);
    t.advance(1000);
    expect(t.socket.sent).toEqual([]);
    t.events().speaking(false);
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("holds a nudge after the owner's turn for at most the answer wait", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("owner", "anyone there");
    t.nudge(NONCE);
    t.advance(NUDGE_ANSWER_MS - 200);
    expect(t.socket.sent).toEqual([]);
    t.advance(400);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("sends a continuation's nudge as soon as the piece before it ends", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("voice", "The first piece.");
    t.events().speaking(true);
    t.nudge(NONCE, "s1", { continue: true });
    t.advance(2000);
    expect(t.socket.sent).toEqual([]);
    t.events().speaking(false);
    t.advance(100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("makes a held nudge a continuation when its nonce comes again marked", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("voice", "The first piece.");
    t.events().speaking(true);
    t.nudge(NONCE);
    t.nudge(NONCE, "s1", { continue: true });
    t.advance(1000);
    t.events().speaking(false);
    t.advance(100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("holds a continuation's nudge while the owner speaks", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.socket.input = 0.4;
    t.nudge(NONCE, "s1", { continue: true });
    t.advance(1000);
    expect(t.socket.sent).toEqual([]);
    t.socket.input = 0;
    t.advance(SPEECH_HOLD_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("stops waiting for an answer the provider says will not come", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("owner", "go ahead");
    t.nudge(NONCE, "s1", { continue: true });
    t.advance(1000);
    expect(t.socket.sent).toEqual([]);
    t.call.provider({ session: "s1", event: { kind: "unanswered" } });
    t.advance(100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("does not wait on a nudge's own transcript", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().transcript("owner", nudgeText(OTHER));
    t.nudge(NONCE);
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("sends the next nudge only after the last one's answer played", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.nudge(NONCE);
    t.nudge(OTHER);
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
    t.advance(1000);
    expect(t.socket.sent).toHaveLength(1);
    t.events().speaking(true);
    t.advance(1000);
    t.events().speaking(false);
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE), nudgeText(OTHER)]);
  });

  it("sends the next nudge after a while when an answer never plays", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.nudge(NONCE);
    t.nudge(OTHER);
    t.advance(NUDGE_QUIET_MS + 100);
    t.advance(NUDGE_ANSWER_MS - 200);
    expect(t.socket.sent).toHaveLength(1);
    t.advance(300);
    expect(t.socket.sent).toHaveLength(2);
  });

  it("drops a nudge older than 30 s", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.events().speaking(true);
    t.nudge(NONCE);
    t.advance(NUDGE_MAX_AGE_MS + 100);
    t.events().speaking(false);
    t.advance(2000);
    expect(t.socket.sent).toEqual([]);
    expect(t.frames).toEqual([]);
  });

  it("takes nudges and events that arrive before the start's reply", async () => {
    const t = setup();
    const start = t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.nudge(NONCE);
    await start;
    expect(t.call.server).toBe("live");
    t.advance(NUDGE_QUIET_MS + 100);
    expect(t.socket.sent).toEqual([nudgeText(NONCE)]);
  });

  it("never shows a nudge as what the owner said", async () => {
    const t = setup();
    await t.call.start();
    t.events().transcript("owner", "run the tests");
    t.events().transcript("owner", nudgeText(NONCE));
    t.events().transcript("voice", "On it.");
    expect(t.call.said).toBe("run the tests");
    expect(t.call.spoken).toBe("On it.");
  });

  it("moves to another agent with voice_focus", async () => {
    const t = setup();
    await t.call.start();
    t.call.focus("t2");
    t.call.focus(undefined);
    expect(t.frames).toEqual([
      { type: "voice_focus", session: "s1", topic: "t2" },
      { type: "voice_focus", session: "s1" },
    ]);
  });

  it("mutes the microphone and hears nothing while muted", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "live" });
    t.call.setMuted(true);
    expect(t.socket.muted).toBe(true);
    t.socket.input = 0.5;
    t.advance(200);
    expect(t.call.phase).toBe("muted");
    t.events().speaking(true);
    expect(t.call.phase).toBe("speaking");
  });

  it("stops with voice_stop and closes the socket", async () => {
    const t = setup();
    await t.call.start();
    t.call.stop();
    expect(t.frames).toEqual([{ type: "voice_stop", session: "s1" }]);
    expect(t.socket.ended).toBe(true);
    expect(t.call.phase).toBe("ended");
    expect(t.toasts).toEqual([]);
    t.call.stop();
    expect(t.frames).toHaveLength(1);
  });

  it("ends when the server ends it, saying why", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "ended", reason: "limit" });
    expect(t.call.phase).toBe("ended");
    expect(t.socket.ended).toBe(true);
    expect(t.toasts).toEqual(["The conversation reached its time limit."]);
    expect(t.frames).toEqual([]);
  });

  it("ends quietly when the voice hung up", async () => {
    const t = setup();
    await t.call.start();
    t.call.voice({ session: "s1", phase: "ended", reason: "hangup" });
    expect(t.call.ending).toBe("hangup");
    expect(t.toasts).toEqual([]);
  });

  it("ends both sides when ElevenLabs' socket closes", async () => {
    const t = setup();
    await t.call.start();
    t.events().closed();
    expect(t.call.ending).toBeUndefined();
    vi.advanceTimersByTime(CLOSE_GRACE_MS);
    expect(t.frames).toEqual([{ type: "voice_stop", session: "s1" }]);
    expect(t.call.ending).toBe("connection");
  });

  it("takes the server's reason when it follows ElevenLabs' socket closing", async () => {
    const t = setup();
    await t.call.start();
    t.events().closed();
    t.call.voice({ session: "s1", phase: "ended", reason: "brain" });
    vi.advanceTimersByTime(CLOSE_GRACE_MS);
    expect(t.call.ending).toBe("brain");
    expect(t.toasts).toEqual(["The conversation's model stopped."]);
    expect(t.frames).toEqual([]);
  });

  it("ends when the app's connection drops", async () => {
    const t = setup();
    await t.call.start();
    t.call.dropped();
    expect(t.call.ending).toBe("connection");
    expect(t.socket.ended).toBe(true);
  });

  it("closes a socket that connects after the owner ended", async () => {
    let resolve!: (socket: Socket) => void;
    const socket = new FakeSocket();
    const call = new VoiceCall(
      undefined,
      { request: async () => started(), send: () => true, toast: () => {}, ended: () => {} },
      [elevenLabs(() => new Promise((r) => (resolve = r)))],
    );
    const start = call.start();
    await vi.waitFor(() => expect(resolve).toBeDefined());
    call.stop();
    resolve(socket);
    await start;
    expect(socket.ended).toBe(true);
  });
});
