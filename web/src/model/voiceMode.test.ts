import { describe, expect, it, vi } from "vitest";
import * as chat from "../kit/chatState";
import type { Message } from "../kit/models";
import type * as Wire from "../kit/wire";
import { engineState } from "../test/messages";
import { markdownOf, withoutAgentLines } from "./command";
import type { VoiceNote } from "./recorder";
import { type VoiceInput, VoiceMode, type VoiceOptions, type VoiceSpeaker } from "./speech";

vi.mock("./storage", () => ({ narrationCache: { get: vi.fn(async () => undefined), put: vi.fn() }, readLocal: (_: string, fallback: unknown) => fallback }));

/** The microphone, as a test plays the owner: `say()` is speech, then a pause. */
class FakeInput implements VoiceInput {
  level = 0;
  elapsed = 0;
  listening = false;
  onHeard?: () => void;
  onEnded?: () => void;
  onChange?: () => void;
  async start() {
    this.listening = true;
    return true;
  }
  async finish(): Promise<VoiceNote | undefined> {
    if (!this.listening) return undefined;
    this.listening = false;
    return { kind: "voice", mime: "audio/webm;codecs=opus", data: new Blob(["x"]), fileName: "voice.webm", duration: 3 };
  }
  cancel() {
    this.listening = false;
  }
  close() {
    this.listening = false;
  }
  say() {
    this.onHeard?.();
    this.onEnded?.();
  }
  monitoring = false;
  onBargeIn?: () => void;
  monitor(on: boolean) {
    this.monitoring = on;
  }
  /** The owner speaks over the reader, as the listener hears it while monitoring. */
  speakOver() {
    if (!this.monitoring) return;
    this.monitoring = false;
    this.listening = true;
    this.onBargeIn?.();
    this.onHeard?.();
  }
}

/** Reads nothing aloud; says what it was asked to read, and ends when told. */
class FakeSpeaker implements VoiceSpeaker {
  current?: string;
  onFinish?: () => void;
  speak(message: Message, text: string) {
    if (!text) return false;
    this.current = message.id;
    return true;
  }
  /** What `speakText` was last asked to read. */
  text?: string;
  speakText(id: string, _topic?: string, text?: string) {
    this.current = id;
    this.text = text;
  }
  stop() {
    this.current = undefined;
  }
  /** The last word was heard. */
  done() {
    this.current = undefined;
    this.onFinish?.();
  }
}

const topic = "t-master";
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

/**
 * The Master's chat and voice mode in it, with frames as the router sends
 * them: each `frame` applies to the chat, then voice mode reads it, as the
 * store does after every frame.
 */
function conversation(options: VoiceOptions = {}) {
  const start = Date.now() - 60_000;
  let state = engineState([{ id: "100", topic, from: "agent", ts: start, kind: "text", text: "Good morning.", format: "markdown" } as Wire.Message]);
  let seq = 1;
  let id = 1000;
  let ts = start;
  const input = new FakeInput();
  const speaker = new FakeSpeaker();
  let sentClient: string | undefined;
  const voice = new VoiceMode(
    topic,
    {
      sendVoice: (t, note) => {
        sentClient = crypto.randomUUID();
        state = chat.addOutgoing(state, { clientId: sentClient, topic: t, text: "", kind: "voice", blobs: [{ id: `local-${sentClient}-0`, mime: note.mime, size: 1, duration: 3 }] });
        return sentClient;
      },
      state: () => state,
      toast: () => {},
    },
    speaker,
    input,
    options,
  );
  const frame = (event: Record<string, unknown>) => {
    state = chat.apply(state, { ...event, seq: ++seq })[0];
    voice.update();
  };
  const next = () => {
    ts += 1000;
    return { id: String(++id), ts };
  };
  const agent = (running: boolean | "team_working") =>
    frame({ type: "topic", topic: { id: topic, title: "Master", state: running === true ? "running" : running || "idle", master: true, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false } });
  const reply = (text: string, extra: Record<string, unknown> = {}) => {
    const message = { ...next(), topic, from: "agent", kind: "text", text, format: "markdown", ...extra };
    frame({ type: "message", message });
    return message;
  };
  /** The owner speaks; the router echoes the note and accepts it. */
  const speak = async () => {
    input.say();
    await tick();
    expect(voice.phase).toBe("waiting");
    const note = { ...next(), topic, from: "owner", kind: "voice", text: "", format: "plain", client_id: sentClient, blobs: [{ id: "b1", mime: "audio/webm", size: 1, duration: 3 }] };
    frame({ type: "message", message: note });
    frame({ type: "outcome", topic, id: note.id, outcome: "accepted" });
    frame({ type: "edit", message: { ...note, transcript: "What needs me?", outcome: "accepted" } });
    return note;
  };
  return { voice, input, speaker, frame, agent, reply, speak, next };
}

describe("voice mode", () => {
  it("reads a reply that comes after the agent went idle, as the router sends a turn's end", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    await c.speak();
    c.agent(true);
    c.frame({ type: "message", message: { ...c.next(), topic, from: "agent", kind: "text", text: "", format: "progress", responses: ["Looking."], same: ["p-0"], rev: 1 } });
    // The router renames the chat idle before it drains the final reply.
    c.agent(false);
    await tick();
    expect(c.voice.phase).toBe("listening");
    expect(c.input.listening).toBe(true);
    const answer = c.reply("Two agents need you: **Deploy** and **Docs**.");
    expect(c.voice.read).toEqual([answer.id]);
    expect(c.voice.phase).toBe("speaking");
    expect(c.input.listening).toBe(false);
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
    expect(c.input.listening).toBe(true);
  });

  it("takes a manager idle while its team works for a turn's end", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    await c.speak();
    c.agent(true);
    c.agent("team_working");
    await tick();
    expect(c.voice.phase).toBe("listening");
    const answer = c.reply("The team is on it.");
    expect(c.voice.read).toEqual([answer.id]);
  });

  it("reads a reply that comes before the agent runs once", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    await c.speak();
    const answer = c.reply("Done.");
    c.agent(true);
    c.agent(false);
    expect(c.voice.read).toEqual([answer.id]);
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
    expect(c.voice.read).toEqual([answer.id]);
  });

  it("reads an edited reply once, and not again when history brings it", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    const note = await c.speak();
    c.agent(true);
    const answer = c.reply("Deploy waits on **approval**.");
    c.frame({ type: "edit", message: { ...answer, text: "Deploy waits on **approval** in its terminal." } });
    const older = { id: "500", topic, from: "agent", ts: note.ts - 30_000, kind: "text", text: "An older reply.", format: "markdown", history: true };
    c.frame({ type: "messages", messages: [older, { ...answer, history: true }] });
    c.agent(false);
    c.speaker.done();
    await tick();
    expect(c.voice.read).toEqual([answer.id]);
    expect(c.voice.phase).toBe("listening");
  });

  it("says a refused note and listens again", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    const note = await c.speak();
    c.frame({ type: "outcome", topic, id: note.id, outcome: "rejected", reason: "Transcribing your voice note failed." });
    expect(c.voice.read).toEqual([`voice-refused-${c.voice.turn.note}`]);
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
    expect(c.input.listening).toBe(true);
  });

  it("stops reading when the owner speaks over it, where barge-in is on, and sends what they said", async () => {
    const c = conversation();
    c.voice.bargeIn = true;
    c.voice.start();
    await tick();
    await c.speak();
    const answer = c.reply("A long answer about every agent.");
    expect(c.voice.read).toEqual([answer.id]);
    expect(c.input.monitoring).toBe(true);
    c.input.speakOver();
    expect(c.speaker.current).toBeUndefined();
    expect(c.voice.phase).toBe("listening");
    expect(c.voice.heard).toBe(true);
    c.input.onEnded?.();
    await tick();
    expect(c.voice.phase).toBe("waiting");
  });

  it("does not listen over the reader where barge-in is off", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    await c.speak();
    c.reply("Done.");
    expect(c.input.monitoring).toBe(false);
  });

  it("hands a question to the screen, and goes on once the agent runs again", async () => {
    const c = conversation();
    c.voice.start();
    await tick();
    await c.speak();
    c.agent(true);
    const question = c.reply("Which one?", { format: "question", buttons: [[{ text: "Deploy", data: "1" }]] });
    expect(c.voice.phase).toBe("needsScreen");
    expect(c.voice.read).toEqual([question.id]);
    expect(c.input.listening).toBe(false);
    c.agent(false);
    c.agent(true);
    expect(c.voice.phase).toBe("waiting");
    const answer = c.reply("Deploying.");
    expect(c.voice.read).toEqual([question.id, answer.id]);
    c.agent(false);
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
  });
});

describe("an open line", () => {
  const open = () => {
    const tones: string[] = [];
    const c = conversation({
      continuous: true,
      earcon: async () => void tones.push("tone"),
      spoken: (message, text) => withoutAgentLines(markdownOf(message), text),
    });
    return { ...c, tones };
  };

  it("reads a reply nobody asked for after a tone, and listens again", async () => {
    const c = open();
    c.voice.start();
    await tick();
    const feed = c.reply("Login refactor asks about the token format.\n\nvendetta://conversation/0123456789abcdef0123456789abcdef");
    expect(c.voice.phase).toBe("speaking");
    await tick();
    expect(c.tones).toEqual(["tone"]);
    expect(c.voice.read).toEqual([feed.id]);
    // The link line is shown, not read.
    expect(c.speaker.text).toBe("Login refactor asks about the token format.");
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
  });

  it("never reads over the owner: a reply that comes while they speak waits for their turn to go", async () => {
    const c = open();
    c.voice.start();
    await tick();
    c.input.onHeard?.();
    const feed = c.reply("Deploy finished.");
    expect(c.voice.read).toEqual([]);
    c.input.onEnded?.();
    await tick();
    await tick();
    expect(c.voice.read).toEqual([feed.id]);
  });

  it("keeps what arrives while muted, counts it, and reads it on unmute", async () => {
    const c = open();
    c.voice.start();
    await tick();
    c.voice.setMuted(true);
    expect(c.voice.phase).toBe("muted");
    expect(c.input.listening).toBe(false);
    const first = c.reply("One finished.");
    const second = c.reply("Another finished.");
    expect(c.voice.read).toEqual([]);
    expect(c.voice.waiting).toBe(2);
    c.voice.setMuted(false);
    await tick();
    expect(c.voice.read).toEqual([first.id]);
    c.speaker.done();
    await tick();
    expect(c.voice.read).toEqual([first.id, second.id]);
  });

  it("muting while it reads stops the reading and reads it again on unmute", async () => {
    const c = open();
    c.voice.start();
    await tick();
    const feed = c.reply("A long batch.");
    await tick();
    c.voice.setMuted(true);
    expect(c.speaker.current).toBeUndefined();
    c.voice.setMuted(false);
    await tick();
    expect(c.voice.read).toEqual([feed.id, feed.id]);
  });

  it("repeats the last reply without a tone", async () => {
    const c = open();
    c.voice.start();
    await tick();
    await c.speak();
    const answer = c.reply("Two agents work.");
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
    c.voice.repeat();
    await tick();
    expect(c.voice.read).toEqual([answer.id, answer.id]);
    expect(c.tones).toEqual([]);
  });

  it("does not read a reply the chat held before the line opened", async () => {
    const c = open();
    c.voice.start();
    await tick();
    c.frame({ type: "messages", messages: [{ id: "90", topic, from: "agent", ts: Date.now() - 120_000, kind: "text", text: "Old news.", format: "markdown", history: true }] });
    expect(c.voice.read).toEqual([]);
  });
});
