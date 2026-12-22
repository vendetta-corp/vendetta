// The browser's voice listener with a microphone, recorder and voice detection a test plays: what it
// records across a pause, a cancel, and a microphone that goes.
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { LevelListener } from "./speech";
import { type Silero, VAD_FRAME, VAD_RATE } from "./vad";
import { VadListener } from "./vadListener";

class FakeTrack extends EventTarget {
  live = true;
  stop() {
    this.live = false;
  }
  get readyState() {
    return this.live ? "live" : "ended";
  }
}
class FakeStream {
  track = new FakeTrack();
  getTracks = () => [this.track];
  getAudioTracks = () => [this.track];
}
class FakeRecorder extends EventTarget {
  static made: FakeRecorder[] = [];
  static isTypeSupported = () => true;
  state = "inactive";
  ondataavailable: ((event: { data: Blob }) => void) | null = null;
  constructor() {
    super();
    FakeRecorder.made.push(this);
  }
  start() {
    this.state = "recording";
  }
  stop() {
    this.state = "inactive";
    this.ondataavailable?.({ data: new Blob([`note ${FakeRecorder.made.indexOf(this)}`]) });
    queueMicrotask(() => this.dispatchEvent(new Event("stop")));
  }
}
class FakeNode {
  static last: FakeNode;
  port: { onmessage?: (event: { data: Float32Array }) => void } = {};
  constructor() {
    FakeNode.last = this;
  }
  connect = (to: unknown) => to;
  disconnect() {}
}
class FakeContext {
  sampleRate = VAD_RATE;
  state = "running";
  audioWorklet = { addModule: async () => {} };
  createMediaStreamSource = () => ({ connect: (to: unknown) => to });
  createDelay = () => ({ delayTime: { value: 0 }, connect: (to: unknown) => to });
  createMediaStreamDestination = () => ({ stream: new FakeStream() });
  close = async () => {};
}

let streams: FakeStream[];
/** The microphone opens. */
let works: boolean;
/** Holds the microphone back until it settles, as a permission prompt does. */
let opens: Promise<void> | undefined;
/** What the detector makes of each frame. */
let speech: number;

beforeEach(() => {
  vi.useFakeTimers();
  streams = [];
  works = true;
  opens = undefined;
  speech = 0;
  FakeRecorder.made = [];
  vi.stubGlobal("MediaRecorder", FakeRecorder);
  vi.stubGlobal("AudioWorkletNode", FakeNode);
  vi.stubGlobal("AudioContext", FakeContext);
  vi.stubGlobal("navigator", {
    mediaDevices: {
      getUserMedia: async () => {
        if (!works) throw new DOMException("none", "NotFoundError");
        const stream = new FakeStream();
        streams.push(stream);
        await opens;
        return stream;
      },
    },
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function listener() {
  const input = new VadListener(async () => ({ reset() {}, speech: async () => speech }) as unknown as Silero);
  const events: string[] = [];
  input.onHeard = () => events.push("heard");
  input.onEnded = () => events.push("ended");
  input.onLost = () => events.push("lost");
  input.onBargeIn = () => events.push("barged");
  return { input, events };
}

/** `seconds` of sound the detector takes for `probability`. */
async function sound(probability: number, seconds: number) {
  speech = probability;
  for (let i = 0; i < Math.ceil((seconds * VAD_RATE) / VAD_FRAME); i++) {
    FakeNode.last.port.onmessage?.({ data: new Float32Array(VAD_FRAME) });
    await vi.advanceTimersByTimeAsync(32);
  }
}

test("speech that goes on after its pause goes on in the same recording, and ends again", async () => {
  const { input, events } = listener();
  expect(await input.start()).toBe(true);
  await sound(0.9, 1);
  await sound(0, 2);
  expect(events).toEqual(["heard", "ended"]);
  const recorded = FakeRecorder.made.length;
  await sound(0.9, 1);
  expect(events).toEqual(["heard", "ended", "heard"]);
  await sound(0, 2);
  expect(events).toEqual(["heard", "ended", "heard", "ended"]);
  expect(FakeRecorder.made).toHaveLength(recorded);
  expect(await (await input.finish())?.data.text()).toBe(`note ${recorded - 1}`);
});

test("a cancel or a new turn while a note catches up leaves the note whole", async () => {
  const { input } = listener();
  await input.start();
  await sound(0.9, 1);
  const recorded = FakeRecorder.made.length - 1;
  // Send now, mid-speech: the note waits for the last half second.
  const note = input.finish();
  input.cancel();
  await input.start();
  await vi.advanceTimersByTimeAsync(600);
  expect(await (await note)?.data.text()).toBe(`note ${recorded}`);
  expect(FakeRecorder.made.at(-1)?.state).toBe("recording");
});

test("a microphone that goes says so, and the next start opens another", async () => {
  const { input, events } = listener();
  await input.start();
  await sound(0.9, 1);
  streams[0].track.dispatchEvent(new Event("ended"));
  expect(events).toEqual(["heard", "lost"]);
  expect(await input.start()).toBe(true);
  expect(streams).toHaveLength(2);
  works = false;
  streams[1].track.dispatchEvent(new Event("ended"));
  expect(events.at(-1)).toBe("lost");
  expect(await input.start()).toBe(false);
  expect(input.problem).toBeTruthy();
});

test("a microphone that goes while a reply is read is opened again to hear the owner over it", async () => {
  const { input, events } = listener();
  await input.start();
  input.monitor(true);
  streams[0].track.dispatchEvent(new Event("ended"));
  await vi.advanceTimersByTimeAsync(10);
  expect(streams).toHaveLength(2);
  await sound(0.9, 1);
  expect(events).toEqual(["barged", "heard"]);
});

test("a reading that begins without a microphone opens one to hear the owner over it", async () => {
  const { input, events } = listener();
  await input.start();
  // It went between turns, when nothing listened.
  input.cancel();
  streams[0].track.dispatchEvent(new Event("ended"));
  expect(live()).toBe(0);
  input.monitor(true);
  await vi.advanceTimersByTimeAsync(10);
  expect(live()).toBe(1);
  await sound(0.9, 1);
  expect(events).toEqual(["barged", "heard"]);
});

test("a reading asked to be listened over after the close opens no microphone", async () => {
  const { input } = listener();
  await input.start();
  input.close();
  input.monitor(true);
  await vi.advanceTimersByTimeAsync(10);
  expect(live()).toBe(0);
});

test("a finished turn whose microphone went is kept through a reading, which is listened over once it has gone", async () => {
  const { input, events } = listener();
  await input.start();
  await sound(0.9, 1);
  await sound(0, 2);
  streams[0].track.dispatchEvent(new Event("ended"));
  input.monitor(true);
  await vi.advanceTimersByTimeAsync(10);
  expect(live()).toBe(0);
  expect(await input.finish()).toBeTruthy();
  input.monitor(true);
  await vi.advanceTimersByTimeAsync(10);
  expect(live()).toBe(1);
  await sound(0.9, 1);
  expect(events.slice(-2)).toEqual(["barged", "heard"]);
});

test("two overlapping starts of the level detector watch once", async () => {
  const input = new LevelListener();
  const first = input.start();
  const second = input.start();
  await vi.advanceTimersByTimeAsync(10);
  expect(await Promise.all([first, second])).toEqual([true, true]);
  input.cancel();
  await vi.advanceTimersByTimeAsync(10);
  expect(vi.getTimerCount()).toBe(0);
});

/** Holds the next opening back; the call lets it go. */
function prompt(): () => Promise<unknown> {
  let answer = () => {};
  opens = new Promise((resolve) => (answer = resolve));
  return () => {
    answer();
    return vi.advanceTimersByTimeAsync(10);
  };
}
const live = () => streams.filter((s) => s.track.live).length;

test("a turn that had ended as its microphone went is still handed over whole", async () => {
  const { input, events } = listener();
  await input.start();
  await sound(0.9, 1);
  await sound(0, 2);
  const recorded = FakeRecorder.made.length - 1;
  streams[0].track.dispatchEvent(new Event("ended"));
  expect(events).toEqual(["heard", "ended", "lost"]);
  expect(live()).toBe(0);
  // However long the turn before takes, the note is as long as what was recorded.
  await vi.advanceTimersByTimeAsync(30_000);
  const note = await input.finish();
  expect(await note?.data.text()).toBe(`note ${recorded}`);
  expect(note?.duration).toBeLessThan(5);
  expect(await input.start()).toBe(true);
  expect(live()).toBe(1);
});

test("a microphone still opening again as voice mode ends is let go", async () => {
  const { input } = listener();
  await input.start();
  input.monitor(true);
  const answer = prompt();
  streams[0].track.dispatchEvent(new Event("ended"));
  input.close();
  await answer();
  expect(streams).toHaveLength(2);
  streams[0].track.live = false;
  expect(live()).toBe(0);
});

test("whoever wants the microphone while it opens gets the same one", async () => {
  const { input } = listener();
  const answer = prompt();
  const first = input.start();
  input.cancel();
  const second = input.start();
  await answer();
  expect(await Promise.all([first, second])).toEqual([true, true]);
  // And as a turn begins while a reading's is opened again.
  input.monitor(true);
  const again = prompt();
  streams[0].track.dispatchEvent(new Event("ended"));
  const turn = input.start();
  await again();
  expect(await turn).toBe(true);
  expect(streams).toHaveLength(2);
});

test("a microphone that goes while the rest still loads is a start that failed", async () => {
  const { input } = listener();
  const answer = prompt();
  const start = input.start();
  streams[0].track.live = false;
  await answer();
  expect(await start).toBe(false);
  expect(input.problem).toBeTruthy();
});

test("voice mode that ends right after Send now lets the note catch up first", async () => {
  const { input } = listener();
  await input.start();
  await sound(0.9, 1);
  const note = input.finish();
  input.close();
  expect(live()).toBe(1);
  await vi.advanceTimersByTimeAsync(600);
  expect(await note).toBeTruthy();
  expect(live()).toBe(0);
});

test("the level detector says when it could not start again after a long silence", async () => {
  const input = new LevelListener();
  let lost = 0;
  input.onLost = () => lost++;
  expect(await input.start()).toBe(true);
  works = false;
  await vi.advanceTimersByTimeAsync(61_000);
  expect(lost).toBe(1);
  input.cancel();
});
