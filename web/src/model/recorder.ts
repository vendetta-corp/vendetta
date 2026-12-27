// Microphone recording for voice notes: compressed through MediaRecorder where
// the browser can (WebM/Opus, else MP4, else Ogg/Opus), else 16 kHz mono WAV,
// with live input levels from an audio worklet tap for waveforms and voice activity.
import { timeLeft, voiceLimit } from "../kit/voice";
import { addTap, openMicrophone, problemText } from "./mic";
import { readHere, readLocal } from "./storage";
import { unfinished } from "./unfinished";

export interface VoiceNote {
  kind: "voice";
  mime: string;
  data: Blob;
  fileName: string;
  duration: number;
}

/** Compressed formats in the order a recording tries them, with the file name each is sent as. */
export const COMPRESSED_FORMATS = [
  { mime: "audio/webm;codecs=opus", fileName: "voice.webm" },
  { mime: "audio/mp4", fileName: "voice.m4a" },
  { mime: "audio/ogg;codecs=opus", fileName: "voice.ogg" },
] as const;

/** The first compressed format this browser records, if any. */
export function compressedFormat(supported: (mime: string) => boolean = (mime) => typeof MediaRecorder !== "undefined" && MediaRecorder.isTypeSupported(mime)): (typeof COMPRESSED_FORMATS)[number] | undefined {
  return COMPRESSED_FORMATS.find((format) => supported(format.mime));
}

/**
 * Whether voice notes go compressed where the browser can record it, else WAV.
 * A browser may ask otherwise with `vendetta.voiceFormat` ("compressed" or
 * "wav"), as the tests do.
 */
export const SEND_COMPRESSED = true;

/** This browser's choice of format: compressed, or WAV. */
export function compressesVoice(): boolean {
  const chosen = readLocal<string | null>("voiceFormat", null);
  return chosen === "compressed" ? true : chosen === "wav" ? false : SEND_COMPRESSED;
}

/** The longest voice note Vendetta last said it takes, or the default until it has. */
export function voiceMaxSeconds(): number {
  return voiceLimit(readHere<unknown>("voiceMaxSeconds", undefined));
}

/** The WAV a recording keeps: 16 kHz, 16-bit mono. */
const WAV_RATE = 16000;
/** Bytes of WAV a lone voice note holds at most: the server's 32 MiB, header included. */
export const MAX_WAV_BYTES = 32 * 1024 * 1024;

/** Recordings under way on this page: closing it would lose them, so the browser asks first. */
let recording = 0;
if (typeof window !== "undefined") {
  window.addEventListener("beforeunload", (event) => {
    if (recording > 0) event.preventDefault();
  });
}

/**
 * Downsamples by averaging the source samples that fall into each output
 * sample, a simple low-pass, as audio arrives, keeping 16-bit samples only.
 */
export class WavWriter {
  private sum = 0;
  private count = 0;
  private read = 0;
  private written = 0;
  private boundary: number;
  private chunks: Int16Array[] = [];

  constructor(private readonly ratio: number) {
    this.boundary = Math.floor(ratio);
  }

  /** Bytes the WAV would take now, its header included. */
  get bytes(): number {
    return 44 + this.written * 2;
  }

  push(input: Float32Array) {
    const out = new Int16Array(Math.ceil(input.length / this.ratio) + 1);
    let n = 0;
    for (let i = 0; i < input.length; i++) {
      this.sum += input[i];
      this.count++;
      this.read++;
      while (this.read >= this.boundary) {
        const value = Math.max(-1, Math.min(1, this.count ? this.sum / this.count : 0));
        out[n++] = value < 0 ? value * 0x8000 : value * 0x7fff;
        this.sum = 0;
        this.count = 0;
        this.written++;
        this.boundary = Math.floor((this.written + 1) * this.ratio);
      }
    }
    if (n) this.chunks.push(out.slice(0, n));
  }

  blob(rate = WAV_RATE): Blob {
    const header = new DataView(new ArrayBuffer(44));
    const text = (at: number, value: string) => [...value].forEach((c, i) => header.setUint8(at + i, c.charCodeAt(0)));
    const size = this.written * 2;
    text(0, "RIFF");
    header.setUint32(4, 36 + size, true);
    text(8, "WAVEfmt ");
    header.setUint32(16, 16, true);
    header.setUint16(20, 1, true);
    header.setUint16(22, 1, true);
    header.setUint32(24, rate, true);
    header.setUint32(28, rate * 2, true);
    header.setUint16(32, 2, true);
    header.setUint16(34, 16, true);
    text(36, "data");
    header.setUint32(40, size, true);
    return new Blob([header.buffer, ...this.chunks.map((c) => c.buffer as ArrayBuffer)], { type: "audio/wav" });
  }
}

export class Recorder {
  static readonly minDuration = 0.6;
  static readonly levelCount = 48;

  /** Seconds a note may last: recording stops there and the note is sent. Read again at each start. */
  maxDuration = voiceMaxSeconds();
  /** Records compressed audio where the browser can; else WAV. Read again at each start. */
  compressed = compressesVoice();

  active = false;
  locked = false;
  elapsed = 0;
  /** 0 at -50 dB, 1 at 0 dB. */
  level = 0;
  levels: number[] = [];
  limitReached = false;
  /** Why the last start failed, as the owner can act on it. */
  problem?: string;
  onChange?: () => void;
  /** The microphone went while it recorded, as when headphones come off. */
  onLost?: () => void;

  private context?: AudioContext;
  private stream?: MediaStream;
  private node?: AudioWorkletNode;
  private wav?: WavWriter;
  private media?: MediaRecorder;
  private format?: (typeof COMPRESSED_FORMATS)[number];
  private parts: Blob[] = [];
  private started = 0;
  /** When the microphone went while it recorded. */
  private lostAt?: number;
  private timer?: ReturnType<typeof setInterval>;
  private peak = 0;
  private starting?: Promise<boolean>;
  /** A finish arrived while starting; the start stops instead of recording. */
  private abandoned = false;
  private done?: () => void;

  /** Whole seconds left once a minute or less remains; otherwise none. */
  get timeLeft(): number | undefined {
    return this.active ? timeLeft(this.elapsed, this.maxDuration) : undefined;
  }

  /** False when the microphone is unavailable or permission is denied. */
  start(): Promise<boolean> {
    if (this.active) return Promise.resolve(true);
    this.abandoned = false;
    this.starting ??= this.open().finally(() => (this.starting = undefined));
    return this.starting;
  }

  private async open(): Promise<boolean> {
    this.problem = undefined;
    try {
      this.stream = await openMicrophone();
      this.context = new AudioContext();
      await addTap(this.context);
      // It may have gone while the rest loaded.
      if (this.stream.getAudioTracks()[0]?.readyState === "ended") throw new DOMException("The microphone went", "NotReadableError");
    } catch (error) {
      this.problem = problemText(error, "The microphone didn't start.");
      this.stream?.getTracks().forEach((t) => t.stop());
      this.stream = undefined;
      this.context?.close().catch(() => {});
      this.context = undefined;
      return false;
    }
    if (this.abandoned) {
      this.stream.getTracks().forEach((t) => t.stop());
      this.context.close().catch(() => {});
      return true;
    }
    this.maxDuration = voiceMaxSeconds();
    this.compressed = compressesVoice();
    this.parts = [];
    this.media = undefined;
    this.format = this.compressed ? compressedFormat() : undefined;
    if (this.format) {
      try {
        const media = new MediaRecorder(this.stream, { mimeType: this.format.mime });
        media.ondataavailable = (event) => {
          if (event.data.size) this.parts.push(event.data);
        };
        // Pieces each second, so a long note is not held in one buffer to the end.
        media.start(1000);
        this.media = media;
      } catch {
        this.format = undefined;
      }
    }
    // Without a compressed recording, the tap writes the WAV as it goes.
    this.wav = this.media ? undefined : new WavWriter(this.context.sampleRate / WAV_RATE);
    const source = this.context.createMediaStreamSource(this.stream);
    this.node = new AudioWorkletNode(this.context, "vendetta-tap");
    this.node.port.onmessage = (event: MessageEvent<Float32Array>) => {
      const chunk = event.data;
      this.wav?.push(chunk);
      let sum = 0;
      for (let i = 0; i < chunk.length; i++) sum += chunk[i] * chunk[i];
      const rms = Math.sqrt(sum / chunk.length);
      this.peak = Math.max(this.peak, rms);
    };
    source.connect(this.node);
    const stream = this.stream;
    stream.getAudioTracks()[0]?.addEventListener("ended", () => {
      if (!this.active || this.stream !== stream) return;
      this.lostAt = performance.now();
      this.onLost?.();
    });
    this.active = true;
    recording++;
    this.done = unfinished("Finish the recording first.");
    this.limitReached = false;
    this.elapsed = 0;
    this.levels = Array(Recorder.levelCount).fill(0);
    this.started = performance.now();
    this.lostAt = undefined;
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
    // WAV also stops before it outgrows what the server takes, a second's worth early.
    if (this.elapsed >= this.maxDuration || (this.wav && this.wav.bytes >= MAX_WAV_BYTES - WAV_RATE * 2)) this.limitReached = true;
    this.onChange?.();
  }

  /**
   * Stops recording at once; resolves with the note unless cancelled or too
   * short, once a compressed recording has handed over its last piece.
   */
  finish(cancel = false): Promise<VoiceNote | undefined> {
    if (!this.active) {
      if (this.starting) this.abandoned = true;
      this.locked = false;
      return Promise.resolve(undefined);
    }
    const elapsed = ((this.lostAt ?? performance.now()) - this.started) / 1000;
    clearInterval(this.timer);
    this.node?.disconnect();
    const media = this.media;
    const format = this.format;
    const wav = this.wav;
    const parts = this.parts;
    const stream = this.stream;
    const stopped = media && media.state !== "inactive" ? new Promise<void>((resolve) => media.addEventListener("stop", () => resolve(), { once: true })) : Promise.resolve();
    if (media && media.state !== "inactive") media.stop();
    this.context?.close().catch(() => {});
    this.media = undefined;
    this.wav = undefined;
    this.parts = [];
    this.active = false;
    recording--;
    this.done?.();
    this.locked = false;
    this.level = 0;
    this.elapsed = 0;
    this.onChange?.();
    const keep = !cancel && elapsed >= Recorder.minDuration;
    return stopped.then(() => {
      stream?.getTracks().forEach((t) => t.stop());
      if (!keep) return undefined;
      const duration = Math.round(elapsed);
      if (media && format) {
        const mime = format.mime.split(";")[0];
        return { kind: "voice", mime, data: new Blob(parts, { type: mime }), fileName: format.fileName, duration };
      }
      return wav ? { kind: "voice", mime: "audio/wav", data: wav.blob(), fileName: "voice.wav", duration } : undefined;
    });
  }
}
