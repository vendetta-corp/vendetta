// Voice mode's ears in the browser: Silero VAD on this device tells speech
// from noise, and the note is recorded compressed, from just before the first
// word to just after the last.
import { compressedFormat, Recorder, type VoiceNote, voiceMaxSeconds } from "./recorder";
import { LevelListener, type VoiceInput, VoiceMode } from "./speech";
import { Frames, type Silero, SpeechGate, VAD_FRAME, VAD_RATE, frameLevel, loadSilero } from "./vad";

const TAP = `
class Tap extends AudioWorkletProcessor {
  process(inputs) {
    const input = inputs[0];
    if (input && input[0]) this.port.postMessage(input[0].slice(0));
    return true;
  }
}
registerProcessor("vendetta-vad-tap", Tap);
`;

const FRAME_SECONDS = VAD_FRAME / VAD_RATE;

/**
 * The microphone stays open for the whole conversation, so a turn starts the
 * moment a reading ends. Each turn records the microphone through a delay of
 * `lead` seconds and starts that recording again when speech begins, so the
 * note holds the speech from just before its first word, never the noise
 * before it, still compressed; the turn ends `SpeechGate.endAfter` after the
 * last word, by which time the delayed recording is past it. Where the page
 * cannot run Silero or record compressed audio, the level detector listens.
 */
export class VadListener implements VoiceInput {
  static readonly lead = 0.5;
  /** Nobody spoke this long: the turn starts over, so it never grows large. */
  static readonly idleRestart = 50;

  level = 0;
  elapsed = 0;
  onHeard?: () => void;
  onEnded?: () => void;
  onChange?: () => void;
  /** Speech while a reply was read (`monitor`): the turn has begun with it. */
  onBargeIn?: () => void;

  private fallback?: LevelListener;
  private stream?: MediaStream;
  private context?: AudioContext;
  private node?: AudioWorkletNode;
  private delayed?: MediaStreamAudioDestinationNode;
  private silero?: Silero;
  private frames?: Frames;
  private gate = new SpeechGate();
  /** What the frames go to: a turn, a reading listened over, or nothing. */
  private mode: "off" | "turn" | "monitor" = "off";
  /** Seconds of audio the gate has seen this turn. */
  private time = 0;
  private media?: MediaRecorder;
  private parts: Blob[] = [];
  private recordingSince = 0;
  private format = compressedFormat();
  private maxDuration = voiceMaxSeconds();
  /** Frames are judged one after another. */
  private judging: Promise<void> = Promise.resolve();
  private generation = 0;
  private ended = false;

  constructor(private readonly load: () => Promise<Silero> = loadSilero) {}

  async start(): Promise<boolean> {
    if (this.fallback) return this.fallback.start();
    if (!this.context) {
      const opened = await this.open();
      if (opened === "denied") return false;
      if (opened === "unavailable") {
        const level = new LevelListener();
        level.onHeard = () => this.onHeard?.();
        level.onEnded = () => this.onEnded?.();
        level.onChange = () => this.onChange?.();
        this.fallback = level;
        return level.start();
      }
    }
    this.maxDuration = voiceMaxSeconds();
    this.begin();
    return true;
  }

  get track(): MediaStreamTrack | undefined {
    return this.stream?.getAudioTracks()[0];
  }

  get usesLevel(): boolean {
    return !!this.fallback;
  }

  private async open(): Promise<"open" | "denied" | "unavailable"> {
    if (!this.format || typeof AudioWorkletNode === "undefined") return "unavailable";
    try {
      this.stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    } catch {
      return "denied";
    }
    try {
      this.silero = await this.load();
      const context = new AudioContext();
      const url = URL.createObjectURL(new Blob([TAP], { type: "application/javascript" }));
      await context.audioWorklet.addModule(url);
      URL.revokeObjectURL(url);
      const source = context.createMediaStreamSource(this.stream);
      const node = new AudioWorkletNode(context, "vendetta-vad-tap");
      this.frames = new Frames(context.sampleRate / VAD_RATE);
      node.port.onmessage = (event: MessageEvent<Float32Array>) =>
        this.frames?.push(event.data, (frame) => {
          const generation = this.generation;
          this.judging = this.judging.then(() => this.judge(frame, generation)).catch(() => {});
        });
      source.connect(node);
      const delay = context.createDelay(2);
      delay.delayTime.value = VadListener.lead;
      this.delayed = context.createMediaStreamDestination();
      source.connect(delay).connect(this.delayed);
      this.context = context;
      this.node = node;
      if (context.state === "suspended") await context.resume().catch(() => {});
      return "open";
    } catch {
      this.closeAudio();
      return "unavailable";
    }
  }

  private begin(heard = false) {
    this.generation++;
    this.gate = new SpeechGate();
    this.silero?.reset();
    this.time = 0;
    this.elapsed = 0;
    this.ended = false;
    this.mode = "turn";
    this.record();
    if (heard) {
      // Speech already under way: the turn has its start, and ends after its own pause.
      this.gate.heard = true;
      this.gate.onset = 0;
      this.gate.lastSpeech = 0;
    }
  }

  /** Starts the turn's recording again from here, the delayed audio from `lead` seconds ago. */
  private record() {
    this.dropRecording();
    if (!this.delayed || !this.format) return;
    const media = new MediaRecorder(this.delayed.stream, { mimeType: this.format.mime });
    const parts: Blob[] = [];
    media.ondataavailable = (event) => {
      if (event.data.size) parts.push(event.data);
    };
    media.start(1000);
    this.media = media;
    this.parts = parts;
    this.recordingSince = performance.now();
  }

  private dropRecording() {
    if (this.media && this.media.state !== "inactive") {
      this.media.ondataavailable = null;
      this.media.stop();
    }
    this.media = undefined;
    this.parts = [];
  }

  private async judge(frame: Float32Array, generation: number) {
    if (this.mode === "off" || !this.silero) return;
    const probability = await this.silero.speech(frame);
    // A turn that ended, began again, or was cancelled meanwhile bumped the generation.
    if (generation !== this.generation) return;
    this.level = frameLevel(frame);
    this.time += FRAME_SECONDS;
    const event = this.gate.feed(probability, this.time);
    if (this.mode === "monitor") {
      this.onChange?.();
      if (event !== "heard") return;
      // The owner speaks over the reader: their turn, from the speech that interrupted.
      this.begin(true);
      this.onBargeIn?.();
      this.onHeard?.();
      return;
    }
    this.elapsed = (performance.now() - this.recordingSince) / 1000;
    this.onChange?.();
    if (this.ended) return;
    if (event === "heard") {
      this.record();
      this.onHeard?.();
    } else if (event === "ended") {
      this.end();
    } else if (this.gate.heard) {
      if (this.time - (this.gate.onset ?? 0) > VoiceMode.longestTurn || this.elapsed >= this.maxDuration) this.end();
    } else if (this.time > Math.min(VadListener.idleRestart, this.maxDuration)) {
      this.begin();
    }
  }

  private end() {
    this.ended = true;
    this.onEnded?.();
  }

  async finish(): Promise<VoiceNote | undefined> {
    if (this.fallback) return this.fallback.finish();
    if (this.mode !== "turn" || !this.media || !this.format) return undefined;
    // Sent before the pause (Send Now, the longest turn): the delayed recording catches up with what was just said.
    if (!this.ended) await new Promise((resolve) => setTimeout(resolve, VadListener.lead * 1000));
    this.mode = "off";
    this.generation++;
    const media = this.media;
    const parts = this.parts;
    const format = this.format;
    const elapsed = (performance.now() - this.recordingSince) / 1000;
    this.media = undefined;
    this.parts = [];
    this.level = 0;
    this.elapsed = 0;
    this.onChange?.();
    if (media.state !== "inactive") {
      await new Promise<void>((resolve) => {
        media.addEventListener("stop", () => resolve(), { once: true });
        media.stop();
      });
    }
    if (elapsed < Recorder.minDuration) return undefined;
    const mime = format.mime.split(";")[0];
    return { kind: "voice", mime, data: new Blob(parts, { type: mime }), fileName: format.fileName, duration: Math.max(1, Math.round(elapsed)) };
  }

  cancel() {
    if (this.fallback) return this.fallback.cancel();
    this.mode = "off";
    this.generation++;
    this.dropRecording();
    this.level = 0;
    this.onChange?.();
  }

  /** While a reply is read: speech over it begins the owner's turn (`onBargeIn`). */
  monitor(on: boolean) {
    if (this.fallback || !this.context) return;
    if (on) {
      this.cancel();
      this.gate = new SpeechGate();
      this.silero?.reset();
      this.time = 0;
      this.mode = "monitor";
    } else if (this.mode === "monitor") {
      this.cancel();
    }
  }

  close() {
    this.fallback?.close();
    this.cancel();
    this.closeAudio();
  }

  private closeAudio() {
    this.node?.disconnect();
    this.node = undefined;
    this.delayed = undefined;
    this.frames = undefined;
    this.context?.close().catch(() => {});
    this.context = undefined;
    this.stream?.getTracks().forEach((t) => t.stop());
    this.stream = undefined;
  }
}
