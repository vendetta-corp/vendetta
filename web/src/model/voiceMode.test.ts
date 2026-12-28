import { describe, expect, it, vi } from "vitest";
import * as chat from "../kit/chatState";
import type { Message } from "../kit/models";
import type * as Wire from "../kit/wire";
import { engineState } from "../test/messages";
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
  onLost?: () => void;
  onChange?: () => void;
  async start() {
    this.listening = true;
    return true;
  }
  finished = 0;
  async finish(): Promise<VoiceNote | undefined> {
    if (!this.listening) return undefined;
    this.listening = false;
    this.finished++;
    return { kind: "voice", mime: "audio/webm;codecs=opus", data: new Blob(["x"]), fileName: `voice-${this.finished}.webm`, duration: 3 };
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
// sleep-ok: no delay, one turn of the event loop for pending promise chains.
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

/**
 * The Master's chat and voice mode in it, with frames as the router sends
 * them: each `frame` applies to the chat, then voice mode reads it, as the
 * store does after every frame.
 */
function conversation(given: VoiceOptions | ((state: () => chat.ChatState) => VoiceOptions) = {}) {
  const start = Date.now() - 60_000;
  let state = engineState([{ id: "100", topic, from: "agent", ts: start, kind: "text", text: "Good morning.", format: "markdown" } as Wire.Message]);
  let seq = 1;
  let id = 1000;
  let ts = start;
  const input = new FakeInput();
  const speaker = new FakeSpeaker();
  let sentClient: string | undefined;
  /** The notes sent, by the order they were recorded in. */
  const sent: string[] = [];
  const voice = new VoiceMode(
    topic,
    {
      sendVoice: (t, note) => {
        sentClient = crypto.randomUUID();
        sent.push(note.fileName);
        state = chat.addOutgoing(state, { clientId: sentClient, topic: t, text: "", kind: "voice", blobs: [{ id: `local-${sentClient}-0`, mime: note.mime, size: 1, duration: 3 }] });
        return sentClient;
      },
      state: () => state,
      toast: () => {},
    },
    speaker,
    input,
    typeof given === "function" ? given(() => state) : given,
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
  return { voice, input, speaker, frame, agent, reply, speak, next, sent };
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
    for (const message of [older, { ...answer, history: true }]) c.frame({ type: "message", message });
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
    expect(c.voice.read).toEqual([`voice-refused-${c.voice.noteId}`]);
    c.speaker.done();
    await tick();
    expect(c.voice.phase).toBe("listening");
    expect(c.input.listening).toBe(true);
  });

  it("stops reading when the owner speaks over it, where barge-in is on, and sends what they said", async () => {
    const c = conversation({ bargeIn: true });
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
    const c = conversation(() => ({
      continuous: true,
      earcon: async () => void tones.push("tone"),
      narrows: true,
    }));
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

  /** An open line whose tone plays until `ring()`. */
  const ringing = () => {
    let ring = () => {};
    const c = conversation(() => ({
      continuous: true,
      bargeIn: true,
      earcon: () => new Promise<void>((resolve) => (ring = resolve)),
      narrows: true,
    }));
    return { ...c, ring: () => ring() };
  };

  it("Skip during the tone cancels the reading about to start, and reads the next", async () => {
    const c = ringing();
    c.voice.start();
    await tick();
    c.reply("First thing.");
    const second = c.reply("Second thing.");
    expect(c.voice.phase).toBe("speaking");
    c.voice.skip();
    c.ring();
    await tick();
    c.ring();
    await tick();
    expect(c.voice.read).toEqual([second.id]);
    expect(c.speaker.text).toBe("Second thing.");
  });

  it("stop during the tone cancels the reading about to start, and the line listens", async () => {
    const c = ringing();
    c.voice.start();
    await tick();
    c.reply("First thing.");
    c.voice.stopReading();
    c.ring();
    await tick();
    expect(c.voice.read).toEqual([]);
    expect(c.speaker.current).toBeUndefined();
    expect(c.voice.phase).toBe("listening");
  });

  it("speech over the tone takes the turn: the reading never starts", async () => {
    const c = ringing();
    c.voice.start();
    await tick();
    c.reply("First thing.");
    expect(c.input.monitoring).toBe(true);
    c.input.speakOver();
    c.ring();
    await tick();
    expect(c.voice.read).toEqual([]);
    expect(c.voice.phase).toBe("listening");
    expect(c.voice.heard).toBe(true);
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
    c.frame({ type: "message", message: { id: "90", topic, from: "agent", ts: Date.now() - 120_000, kind: "text", text: "Old news.", format: "markdown", history: true } });
    expect(c.voice.read).toEqual([]);
  });
});

/** Words heard on the device: each turn takes what the test says was said. */
class FakeWords {
  available = true;
  said = "";
  begun = 0;
  async open() {
    return true;
  }
  begin() {
    this.begun++;
  }
  async take() {
    const said = this.said;
    this.said = "";
    return said;
  }
  close() {}
}

describe("command mode's line", () => {
  function line(extra: VoiceOptions = {}) {
    const words = new FakeWords();
    const intercepted: string[] = [];
    const phases: string[] = [];
    const c = conversation({
      continuous: true,
      overhear: true,
      bargeIn: true,
      words,
      intercept: (text) => {
        if (!/^(stop|allow)$/.test(text)) return false;
        intercepted.push(text);
        return true;
      },
      onPhase: (phase) => phases.push(phase),
      ...extra,
    });
    return { ...c, words, intercepted, phases };
  }

  it("handles a word here and sends nothing", async () => {
    const c = line();
    c.voice.start();
    await tick();
    c.words.said = "allow";
    c.input.say();
    await tick();
    await tick();
    expect(c.intercepted).toEqual(["allow"]);
    expect(c.voice.noteId).toBeUndefined();
    expect(c.voice.phase).toBe("listening");
    expect(c.input.listening).toBe(true);
  });

  it("listens while the Master works: a word is handled, anything else is sent", async () => {
    const c = line();
    c.voice.start();
    await tick();
    await c.speak();
    c.agent(true);
    expect(c.voice.phase).toBe("waiting");
    expect(c.input.listening).toBe(true);
    c.words.said = "stop";
    c.input.say();
    await tick();
    await tick();
    expect(c.intercepted).toEqual(["stop"]);
    expect(c.voice.phase).toBe("waiting");
    expect(c.input.listening).toBe(true);
    const first = c.voice.noteId;
    c.words.said = "and also check the deploy";
    c.input.say();
    await tick();
    await tick();
    expect(c.voice.noteId).not.toBe(first);
    expect(c.voice.phase).toBe("waiting");
  });

  it("announces at once while listening, never over the owner, and cuts in on a reading", async () => {
    const c = line();
    c.voice.start();
    await tick();
    c.voice.announce("p1", "Deploy wants to run Bash.");
    expect(c.voice.phase).toBe("speaking");
    expect(c.speaker.text).toBe("Deploy wants to run Bash.");
    c.speaker.done();
    await tick();
    // The owner speaks: the next one waits for the end of what they say.
    c.input.onHeard?.();
    c.voice.announce("p2", "Docs asks: which port?");
    expect(c.voice.phase).toBe("listening");
    expect(c.voice.read).toEqual(["p1"]);
  });

  it("cuts in on the Master's reading, which is read again after", async () => {
    const c = line();
    c.voice.start();
    await tick();
    const reply = c.reply("All quiet.");
    expect(c.speaker.current).toBe(reply.id);
    c.voice.announce("p3", "Photos wants to run Edit.");
    expect(c.speaker.current).toBe("p3");
    c.speaker.done();
    await tick();
    expect(c.speaker.current).toBe(reply.id);
    expect(c.voice.read).toEqual([reply.id, "p3", reply.id]);
  });

  it("ticks only while thinking: the phases say so", async () => {
    const c = line();
    c.voice.start();
    await tick();
    await c.speak();
    c.agent(true);
    c.reply("Done.");
    expect(c.phases).toEqual(["sending", "waiting", "speaking"]);
  });

  it("barges in by default here, and not when the setting says off", () => {
    expect(line().voice.bargeIn).toBe(true);
    expect(conversation().voice.bargeIn).toBe(false);
  });
});

describe("command mode's line without on-device words", () => {
  it("judges words by the turn they were said in, made out after the owner spoke again", async () => {
    const spoken: number[] = [];
    const judged: { text: string; turn: number }[] = [];
    const made: ((text: string) => void)[] = [];
    const c = conversation({
      continuous: true,
      bargeIn: true,
      onSpeech: (turn) => {
        if (spoken.at(-1) !== turn) spoken.push(turn);
      },
      transcribe: () => new Promise((resolve) => made.push(resolve)),
      intercept: (text, turn) => !!judged.push({ text, turn }),
    });
    c.voice.start();
    await tick();
    c.input.say();
    await tick();
    c.voice.say("note", "Deploy needs you.");
    c.input.speakOver();
    expect(spoken).toHaveLength(2);
    made[0]("allow");
    await tick();
    c.input.onEnded?.();
    await tick();
    made[1]("deny");
    await tick();
    expect(judged).toEqual([
      { text: "allow", turn: spoken[0] },
      { text: "deny", turn: spoken[1] },
    ]);
  });

  it("sends a turn that ended while the one before was still being made out right after it, once", async () => {
    const made: ((text: string) => void)[] = [];
    const c = conversation({ continuous: true, bargeIn: true, transcribe: () => new Promise((resolve) => made.push(resolve)), intercept: () => false });
    c.voice.start();
    await tick();
    c.input.say();
    await tick();
    c.voice.say("note", "Deploy needs you.");
    c.input.speakOver();
    c.input.onEnded?.();
    await tick();
    expect(c.sent).toEqual([]);
    expect(made).toHaveLength(1);
    made[0]("What needs me?");
    await tick();
    await tick();
    expect(c.sent).toEqual(["voice-1.webm"]);
    expect(made).toHaveLength(2);
    made[1]("And the deploy?");
    await tick();
    await tick();
    expect(c.sent).toEqual(["voice-1.webm", "voice-2.webm"]);
    expect(c.voice.phase).toBe("waiting");
  });

  it("has the server transcribe a short note and handles a word without sending it", async () => {
    const intercepted: string[] = [];
    const transcribed: string[] = [];
    const c = conversation({
      continuous: true,
      transcribe: async () => {
        transcribed.push("note");
        return "Mute.";
      },
      intercept: (text) => {
        intercepted.push(text);
        return true;
      },
    });
    c.voice.start();
    await tick();
    c.input.say();
    await tick();
    await tick();
    expect(transcribed).toEqual(["note"]);
    expect(intercepted).toEqual(["Mute."]);
    expect(c.voice.noteId).toBeUndefined();
  });
});

describe("a microphone that fails", () => {
  it("starts over on the next when it goes, and pauses when there is none", async () => {
    const input = new FakeInput();
    const { voice, toasts } = voiceWith(input);
    voice.start();
    await tick();
    input.onHeard?.();
    expect(voice.heard).toBe(true);
    input.listening = false;
    voice.input.onLost?.();
    await tick();
    expect([voice.phase, voice.heard, input.listening]).toEqual(["listening", false, true]);
    input.start = async () => false;
    voice.input.onLost?.();
    await tick();
    expect(voice.phase).toBe("paused");
    expect(toasts).toEqual([VoiceMode.micNotice]);
  });

  it("listens again when the recording cannot be finished", async () => {
    const input = new FakeInput();
    const { voice } = voiceWith(input);
    voice.start();
    await tick();
    input.finish = async () => {
      throw new Error("recorder");
    };
    input.say();
    await tick();
    await tick();
    expect(voice.phase).toBe("listening");
  });

  const voiceWith = (input: VoiceInput) => {
    const toasts: string[] = [];
    const voice = new VoiceMode(topic, { sendVoice: () => undefined, state: () => engineState([]), toast: (text) => toasts.push(text) }, new FakeSpeaker(), input, {});
    return { voice, toasts };
  };

  it("pauses and says why, as the input tells it", async () => {
    const input = new FakeInput();
    Object.assign(input, { problem: "Microphone blocked: allow it in the site settings.", start: async () => false });
    const { voice, toasts } = voiceWith(input);
    voice.start();
    await tick();
    expect(voice.phase).toBe("paused");
    expect(voice.problem).toBe("Microphone blocked: allow it in the site settings.");
    expect(toasts).toEqual(["Microphone blocked: allow it in the site settings."]);
  });

  it("takes a start that throws for a failed one, said", async () => {
    const input = new FakeInput();
    input.start = async () => {
      throw new Error("worklet");
    };
    const { voice, toasts } = voiceWith(input);
    voice.start();
    await tick();
    await tick();
    expect(voice.phase).toBe("paused");
    expect(toasts).toEqual([VoiceMode.micNotice]);
  });
});
