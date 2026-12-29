import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as chat from "../kit/chatState";
import type { Message } from "../kit/models";
import type * as Wire from "../kit/wire";
import { engineMessage, engineRows, engineState } from "../test/messages";
import { Speaker } from "./speech";
import { narrationCache } from "./storage";

vi.mock("./storage", () => ({ narrationCache: { get: vi.fn(async () => undefined), put: vi.fn() } }));

/** Each piece's real seconds, by its blob and by the URL the Speaker made for it. */
const seconds = new WeakMap<Blob, number>();
const urls = new Map<string, Blob>();

/** An audio element whose length is known once `load` is called, and which plays only when told to. */
class FakeAudio {
  static made: FakeAudio[] = [];
  preload = "";
  defaultPlaybackRate = 1;
  playbackRate = 1;
  preservesPitch = true;
  duration = Number.NaN;
  paused = true;
  onloadedmetadata: (() => void) | null = null;
  ontimeupdate: (() => void) | null = null;
  onended: (() => void) | null = null;
  private time = 0;

  constructor(readonly src: string) {
    FakeAudio.made.push(this);
  }

  get currentTime() {
    return this.time;
  }
  set currentTime(time: number) {
    this.time = Number.isFinite(this.duration) ? Math.min(time, this.duration) : time;
  }
  play() {
    this.paused = false;
    return Promise.resolve();
  }
  pause() {
    this.paused = true;
  }
  /** The browser has read its length. */
  load() {
    this.duration = seconds.get(urls.get(this.src)!)!;
    this.onloadedmetadata?.();
  }
  /** Plays on to `time`, or to its end. */
  playTo(time = this.duration) {
    this.time = time;
    this.ontimeupdate?.();
    if (time >= this.duration) {
      this.paused = true;
      this.onended?.();
    }
  }
}

function piece(length: number): Blob {
  const blob = new Blob([String(length)]);
  seconds.set(blob, length);
  return blob;
}

// sleep-ok: no delay, one turn of the event loop for pending promise chains.
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A Speaker reading through a scripted server: `send` hands on a piece and loads its audio, `end` sends the result. */
async function reading() {
  const speaker = new Speaker();
  speaker.onFinish = vi.fn();
  let part: ((index: number, audio: Blob, length?: number) => void) | undefined;
  let done: ((parts: number | undefined) => void) | undefined;
  speaker.narrate = (_text, p) => {
    part = p;
    return new Promise((resolve) => (done = resolve));
  };
  let index = 0;
  speaker.speakText("m1", "t1", "A long reply.");
  await flush();
  return {
    speaker,
    /** Sends the next piece of `length` seconds with the server's estimate, then lets its audio load unless `load` is false. */
    async send(length: number, estimate?: number, load = true) {
      part!(index++, piece(length), estimate);
      if (load) FakeAudio.made.at(-1)!.load();
      await flush();
    },
    async end(parts: number | undefined = index) {
      done!(parts);
      await flush();
    },
  };
}

beforeEach(() => {
  FakeAudio.made = [];
  urls.clear();
  let made = 0;
  vi.stubGlobal("Audio", FakeAudio);
  vi.stubGlobal("window", {});
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => {} });
  vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => {
    const url = `blob:piece-${made++}`;
    urls.set(url, blob as Blob);
    return url;
  });
  vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Speaker", () => {
  it("shows the server's estimate as the length from the first piece, and the pieces' own once all came", async () => {
    const { speaker, send, end } = await reading();
    await send(6, 30);
    expect(speaker.loading).toBe(false);
    expect(speaker.duration).toBe(30);
    FakeAudio.made[0].playTo(3);
    expect(speaker.elapsed).toBe(3);
    expect(speaker.progress).toBeCloseTo(0.1);
    // Each piece refines the estimate; audio received beyond it counts as it is.
    await send(20, 24);
    expect(speaker.duration).toBe(26);
    // The last piece's estimate stands until the result says the reading is complete and the piece is measured.
    await send(10, 40, false);
    expect(speaker.duration).toBe(40);
    await end();
    expect(speaker.duration).toBe(40);
    FakeAudio.made[2].load();
    expect(speaker.duration).toBe(36);
    expect(speaker.progress).toBeCloseTo(3 / 36);
  });

  it("counts the audio received when a piece has no estimate", async () => {
    const { speaker, send, end } = await reading();
    await send(6);
    expect(speaker.duration).toBe(6);
    await send(4, 30);
    expect(speaker.duration).toBe(30);
    // The last estimate stands until every piece came.
    await send(5);
    expect(speaker.duration).toBe(30);
    await end();
    expect(speaker.duration).toBe(15);
  });

  it("settles on the pieces that came when the voice service fails partway", async () => {
    const { speaker, send, end } = await reading();
    await send(6, 300);
    expect(speaker.duration).toBe(300);
    await end(undefined);
    expect(speaker.duration).toBe(6);
    expect(speaker.current).toBeDefined();
  });

  it("skips no further than the audio received, waits there, and reads on when the next piece comes", async () => {
    const { speaker, send, end } = await reading();
    await send(6, 30);
    speaker.skip(15);
    const [first] = FakeAudio.made;
    expect(speaker.current).toBeDefined();
    expect(first.paused).toBe(true);
    expect(first.currentTime).toBe(6);
    expect(speaker.elapsed).toBe(6);
    expect(speaker.duration).toBe(30);
    expect(speaker.progress).toBeCloseTo(0.2);
    // The browser may still report the end of the piece; the reading keeps waiting.
    first.onended?.();
    expect(speaker.current).toBeDefined();

    await send(8, 30);
    const second = FakeAudio.made[1];
    expect(second.paused).toBe(false);
    expect(second.currentTime).toBe(0);
    expect(speaker.elapsed).toBe(6);

    // Scrubbing to the estimate's end waits at the end of what came, even while paused.
    speaker.togglePause();
    speaker.seek(1);
    expect(second.currentTime).toBe(8);
    expect(speaker.elapsed).toBe(14);
    speaker.togglePause();
    expect(second.paused).toBe(true);
    await send(10, 24);
    const third = FakeAudio.made[2];
    expect(third.paused).toBe(false);
    expect(speaker.elapsed).toBe(14);

    // Back within the audio received, it plays from there.
    speaker.seek(0.25);
    expect(speaker.elapsed).toBe(6);
    expect(second.paused).toBe(false);
    expect(third.paused).toBe(true);
    await end();
    expect(speaker.duration).toBe(24);
    speaker.seek(1);
    third.playTo();
    expect(speaker.current).toBeUndefined();
    expect(speaker.onFinish).toHaveBeenCalledOnce();
  });

  it("knows a cached reading's exact length without asking the server", async () => {
    vi.mocked(narrationCache.get).mockResolvedValueOnce([piece(6), piece(9)]);
    const speaker = new Speaker();
    speaker.narrate = vi.fn();
    speaker.speakText("m1", "t1", "A long reply.");
    await flush();
    for (const audio of FakeAudio.made) audio.load();
    expect(speaker.narrate).not.toHaveBeenCalled();
    expect(speaker.duration).toBe(15);
    speaker.skip(20);
    expect(speaker.elapsed).toBe(15);
  });
});

describe("Speaker and thinking", () => {
  it("never reads thinking: the server gets only what the turn said, and a thought is not readable", async () => {
    const speaker = new Speaker();
    const asked: string[] = [];
    speaker.narrate = (text) => {
      asked.push(text);
      return new Promise(() => {});
    };
    const sent: Wire.Message = {
      id: "7",
      topic: "t",
      from: "agent",
      ts: 0,
      kind: "text",
      format: "progress",
      text: "",
      responses: ["Weighing the cache first", "Reading the logs", "Maybe the key is stale", "Found it"],
      thinking: [0, 2],
    };
    const state = engineState([sent]);
    const turn: Message = engineMessage(sent);
    expect(speaker.speak(turn, chat.spokenText(state, turn), chat.narrationText(state, turn))).toBe(true);
    await flush();
    expect(asked).toEqual(["Reading the logs\n\nFound it"]);
    expect(speaker.current?.text).toBe("Reading the logs. Found it.");
    const [thought] = engineRows([sent]).shown;
    expect(thought.thought).toBe(true);
    expect(thought.mayBeSpoken).toBeFalsy();
    expect(speaker.speak(thought, chat.spokenText(state, thought), chat.narrationText(state, thought))).toBe(false);
    await flush();
    expect(asked).toHaveLength(1);
  });

  it("reports the away computer instead of falling back to browser voice", () => {
    const speaker = new Speaker();
    const notices: string[] = [];
    speaker.away = () => "Voice runs on studio, which is off";
    speaker.onAway = (message) => notices.push(message);
    const speakSpy = vi.fn();
    const synth = { speak: speakSpy, cancel: vi.fn(), pause: vi.fn(), resume: vi.fn(), getVoices: () => [], speaking: false, pending: false };
    vi.stubGlobal("speechSynthesis", synth);
    try {
      speaker.speakText("m1", "t", "Hello world.");
      expect(notices).toEqual(["Voice runs on studio, which is off"]);
      expect(speakSpy).not.toHaveBeenCalled();
      expect(speaker.current).toBeUndefined();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
