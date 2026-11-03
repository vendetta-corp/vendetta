// Microphone recording to 16 kHz mono WAV, which the server accepts for voice
// notes, with live input levels for waveforms and voice activity.

export interface VoiceNote {
  kind: "voice";
  mime: string;
  data: Blob;
  fileName: string;
  duration: number;
}

const WORKLET = `
class Tap extends AudioWorkletProcessor {
  process(inputs) {
    const input = inputs[0];
    if (input && input[0]) this.port.postMessage(input[0].slice(0));
    return true;
  }
}
registerProcessor("muxscope-tap", Tap);
`;

/** Recordings under way on this page: closing it would lose them, so the browser asks first. */
let recording = 0;
if (typeof window !== "undefined") {
  window.addEventListener("beforeunload", (event) => {
    if (recording > 0) event.preventDefault();
  });
}

export class Recorder {
  static readonly maxDuration = 300;
  static readonly minDuration = 0.6;
  static readonly levelCount = 48;

  active = false;
  locked = false;
  elapsed = 0;
  /** 0 at -50 dB, 1 at 0 dB. */
  level = 0;
  levels: number[] = [];
  limitReached = false;
  onChange?: () => void;

  private context?: AudioContext;
  private stream?: MediaStream;
  private node?: AudioWorkletNode;
  private chunks: Float32Array[] = [];
  private rate = 48000;
  private started = 0;
  private timer?: ReturnType<typeof setInterval>;
  private peak = 0;
  private starting?: Promise<boolean>;
  /** A finish arrived while starting; the start stops instead of recording. */
  private abandoned = false;

  /** False when the microphone is unavailable or permission is denied. */
  start(): Promise<boolean> {
    if (this.active) return Promise.resolve(true);
    this.abandoned = false;
    this.starting ??= this.open().finally(() => (this.starting = undefined));
    return this.starting;
  }

  private async open(): Promise<boolean> {
    try {
      this.stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    } catch {
      return false;
    }
    this.context = new AudioContext();
    this.rate = this.context.sampleRate;
    const url = URL.createObjectURL(new Blob([WORKLET], { type: "application/javascript" }));
    await this.context.audioWorklet.addModule(url);
    URL.revokeObjectURL(url);
    if (this.abandoned) {
      this.stream.getTracks().forEach((t) => t.stop());
      this.context.close().catch(() => {});
      return true;
    }
    const source = this.context.createMediaStreamSource(this.stream);
    this.node = new AudioWorkletNode(this.context, "muxscope-tap");
    this.chunks = [];
    this.node.port.onmessage = (event: MessageEvent<Float32Array>) => {
      const chunk = event.data;
      this.chunks.push(chunk);
      let sum = 0;
      for (let i = 0; i < chunk.length; i++) sum += chunk[i] * chunk[i];
      const rms = Math.sqrt(sum / chunk.length);
      this.peak = Math.max(this.peak, rms);
    };
    source.connect(this.node);
    this.active = true;
    recording++;
    this.limitReached = false;
    this.elapsed = 0;
    this.levels = Array(Recorder.levelCount).fill(0);
    this.started = performance.now();
    this.timer = setInterval(() => this.tick(), 50);
    this.onChange?.();
    return true;
  }

  private tick() {
    this.elapsed = (performance.now() - this.started) / 1000;
    const db = this.peak > 0 ? 20 * Math.log10(this.peak) : -100;
    this.level = Math.min(1, Math.max(0, (db + 50) / 50));
    this.peak = 0;
    this.levels = [...this.levels.slice(1), this.level];
    if (this.elapsed >= Recorder.maxDuration) this.limitReached = true;
    this.onChange?.();
  }

  /** Stops recording; returns the note unless cancelled or too short. */
  finish(cancel = false): VoiceNote | undefined {
    if (!this.active) {
      if (this.starting) this.abandoned = true;
      this.locked = false;
      return undefined;
    }
    const elapsed = (performance.now() - this.started) / 1000;
    clearInterval(this.timer);
    this.node?.disconnect();
    this.stream?.getTracks().forEach((t) => t.stop());
    this.context?.close().catch(() => {});
    const chunks = this.chunks;
    const rate = this.rate;
    this.chunks = [];
    this.active = false;
    recording--;
    this.locked = false;
    this.level = 0;
    this.elapsed = 0;
    this.onChange?.();
    if (cancel || elapsed < Recorder.minDuration) return undefined;
    const data = encodeWav(chunks, rate, 16000);
    return { kind: "voice", mime: "audio/wav", data, fileName: "voice.wav", duration: Math.round(elapsed) };
  }
}

function encodeWav(chunks: Float32Array[], from: number, to: number): Blob {
  const length = chunks.reduce((sum, c) => sum + c.length, 0);
  const merged = new Float32Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.length;
  }
  const ratio = from / to;
  const samples = Math.floor(length / ratio);
  const buffer = new ArrayBuffer(44 + samples * 2);
  const view = new DataView(buffer);
  const text = (at: number, value: string) => [...value].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  view.setUint32(4, 36 + samples * 2, true);
  text(8, "WAVEfmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, to, true);
  view.setUint32(28, to * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  text(36, "data");
  view.setUint32(40, samples * 2, true);
  for (let i = 0; i < samples; i++) {
    // Average the source samples that fall into this one: a simple low-pass.
    const start = Math.floor(i * ratio);
    const end = Math.min(length, Math.floor((i + 1) * ratio));
    let sum = 0;
    for (let j = start; j < end; j++) sum += merged[j];
    const value = Math.max(-1, Math.min(1, sum / Math.max(1, end - start)));
    view.setInt16(44 + i * 2, value < 0 ? value * 0x8000 : value * 0x7fff, true);
  }
  return new Blob([buffer], { type: "audio/wav" });
}
