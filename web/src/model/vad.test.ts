/// <reference types="node" />
import { readFileSync } from "node:fs";
import * as ort from "onnxruntime-web";
import { beforeAll, describe, expect, it } from "vitest";
import { LevelGate } from "./speech";
import { Frames, Silero, SpeechGate, VAD_FRAME, VAD_RATE, frameLevel } from "./vad";

/** A 16-bit mono WAV's samples. */
function wav(name: string): { samples: Float32Array; rate: number } {
  const bytes = readFileSync(new URL(`../test/audio/${name}`, import.meta.url));
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let offset = 12;
  let rate = 0;
  while (offset + 8 <= bytes.length) {
    const id = bytes.toString("ascii", offset, offset + 4);
    const size = view.getUint32(offset + 4, true);
    if (id === "fmt ") rate = view.getUint32(offset + 12, true);
    if (id === "data") {
      const samples = new Float32Array(size / 2);
      for (let i = 0; i < samples.length; i++) samples[i] = view.getInt16(offset + 8 + i * 2, true) / 0x8000;
      return { samples, rate };
    }
    offset += 8 + size + (size % 2);
  }
  throw new Error(`${name} holds no samples`);
}

let silero: Silero;

beforeAll(async () => {
  ort.env.wasm.numThreads = 1;
  const model = readFileSync(new URL("./vad/silero_vad_v5.onnx", import.meta.url));
  silero = new Silero(ort, await ort.InferenceSession.create(model));
});

/** Plays a recording through Silero and the gate, as the listener does, in browser-sized pieces at 48 kHz. */
async function listen(name: string) {
  const { samples } = wav(name);
  // As a 48 kHz microphone hands it over, 128 samples at a time.
  const up = new Float32Array(samples.length * 3);
  for (let i = 0; i < up.length; i++) up[i] = samples[Math.floor(i / 3)];
  const frames: Float32Array[] = [];
  const split = new Frames(3);
  for (let i = 0; i < up.length; i += 128) split.push(up.subarray(i, i + 128), (f) => frames.push(f));
  silero.reset();
  const gate = new SpeechGate();
  const events: { event: string; time: number }[] = [];
  const started = performance.now();
  for (const [index, frame] of frames.entries()) {
    const time = ((index + 1) * VAD_FRAME) / VAD_RATE;
    const event = gate.feed(await silero.speech(frame), time);
    if (event) events.push({ event, time });
    if (event === "ended") break;
  }
  const perFrame = (performance.now() - started) / frames.length;
  return { events, gate, frames, perFrame };
}

describe("voice activity", () => {
  // Speech runs 2.05 s to 5.46 s in the recording, over pink noise, a hum, and bursts of clatter.
  it("hears speech over noise and ends the turn under a second after the last word", async () => {
    const { events, gate, perFrame } = await listen("speech-in-noise.wav");
    expect(events.map((e) => e.event)).toEqual(["heard", "ended"]);
    expect(events[0].time).toBeGreaterThan(2.05);
    expect(events[0].time).toBeLessThan(2.6);
    // Trimmed from just before the first word.
    expect(gate.onset).toBeGreaterThan(1.8);
    expect(gate.onset).toBeLessThan(2.3);
    const after = events[1].time - 5.46;
    console.log(`turn ends ${after.toFixed(2)} s after the last word; ${perFrame.toFixed(2)} ms per 32 ms frame`);
    expect(after).toBeGreaterThan(0.5);
    expect(after).toBeLessThan(1.2);
  });

  it("never starts a turn on noise alone, which the level detector takes for speech", async () => {
    const { events } = await listen("noise.wav");
    expect(events).toEqual([]);
    // The detector it replaces, on the same room, at its 0.1 s readings.
    const { samples, rate } = wav("noise.wav");
    const level = new LevelGate();
    const heard: number[] = [];
    const step = rate / 10;
    for (let at = 0; at + step <= samples.length; at += step) {
      if (level.feed(frameLevel(samples.subarray(at, at + step)), at / rate) === "heard") heard.push(at / rate);
    }
    expect(heard.length).toBeGreaterThan(0);
  });

  it("starts no turn on a short burst", () => {
    const gate = new SpeechGate();
    const length = VAD_FRAME / VAD_RATE;
    const events = [0.9, 0.9, 0.9, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1].map((p, i) => gate.feed(p, (i + 1) * length));
    expect(events.filter(Boolean)).toEqual([]);
    expect(gate.heard).toBe(false);
  });
});
