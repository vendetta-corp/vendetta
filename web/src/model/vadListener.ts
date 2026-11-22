// Voice mode's ears in the browser: Silero VAD on this device tells speech
// from noise, and the note is recorded compressed, from just before the first
// word to just after the last.
import { addTap, openMicrophone, problemText } from "./mic";
import { compressedFormat, Recorder, type VoiceNote, voiceMaxSeconds } from "./recorder";
import { LevelListener, type VoiceInput, VoiceMode } from "./speech";
import { Frames, type Silero, SpeechGate, VAD_FRAME, VAD_RATE, frameLevel, loadSilero } from "./vad";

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

  private ownLevel = 0;
  private ownElapsed = 0;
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

  /** Why listening failed, or how it listens in a lesser way, as the owner can act on it. */
  problem?: string;

  async start(): Promise<boolean> {
    if (this.fallback) {
      const ok = await this.fallback.start();
      this.problem = ok ? this.notice : this.fallback.problem;
      return ok;
    }
    if (!this.context) {
      const opened = await this.open();
      if (opened === "failed") return false;
      if (opened === "unavailable") {
        const level = new LevelListener();
        level.onHeard = () => this.onHeard?.();
        level.onEnded = () => this.onEnded?.();
        level.onChange = () => this.onChange?.();
        this.fallback = level;
        return this.start();
      }
    }
    if (this.context?.state !== "suspended") this.problem = undefined;
    this.maxDuration = voiceMaxSeconds();
    this.begin();
    return true;
  }

  /** Said while the level detector listens in Silero's place. */
  private notice?: string;

  /** 0 to 1, for the orb: the level detector's where it listens instead. */
  get level(): number {
    return this.fallback ? this.fallback.level : this.ownLevel;
  }

  /** Seconds recorded this turn. */
  get elapsed(): number {
    return this.fallback ? this.fallback.elapsed : this.ownElapsed;
  }

  get track(): MediaStreamTrack | undefined {
    return this.stream?.getAudioTracks()[0];
  }

  get usesLevel(): boolean {
    return !!this.fallback;
  }

  private async open(): Promise<"open" | "failed" | "unavailable"> {
    if (!this.format || typeof AudioWorkletNode === "undefined") return "unavailable";
    try {
      this.stream = await openMicrophone();
    } catch (error) {
      this.problem = problemText(error, "The microphone didn't start.");
      return "failed";
    }
    try {
      this.silero = await this.load();
    } catch (error) {
      console.warn("Voice detection didn't load", error);
      this.notice = "Voice detection didn't load: listening for loudness instead.";
      this.closeAudio();
      return "unavailable";
    }
    try {
      const context = new AudioContext();
      this.context = context;
      await addTap(context);
      const source = context.createMediaStreamSource(this.stream);
      const node = new AudioWorkletNode(context, "vendetta-tap");
      this.frames = new Frames(context.sampleRate / VAD_RATE);
      node.port.onmessage = (event: MessageEvent<Float32Array>) =>
        this.frames?.push(event.data, (frame) => {
          const generation = this.generation;
          this.judging = this.judging.then(() => this.judge(frame, generation)).catch((error) => this.judgeFailed(error));
        });
      source.connect(node);
      const delay = context.createDelay(2);
      delay.delayTime.value = VadListener.lead;
      this.delayed = context.createMediaStreamDestination();
      source.connect(delay).connect(this.delayed);
      this.node = node;
      await this.wake(context);
      return "open";
    } catch (error) {
      this.problem = problemText(error, "The microphone's audio didn't start: reload the page.");
      this.closeAudio();
      return "failed";
    }
  }

  /** Runs the audio: a page that has had no click or key yet starts it on the first. */
  private async wake(context: AudioContext) {
    if (context.state !== "suspended") return;
    await Promise.race([context.resume().catch(() => {}), new Promise((resolve) => setTimeout(resolve, 1000))]);
    if ((context.state as AudioContextState) !== "suspended") return;
    this.problem = "Click anywhere on the page to start listening.";
    this.onChange?.();
    const resume = () => {
      window.removeEventListener("pointerdown", resume, true);
      window.removeEventListener("keydown", resume, true);
      void context.resume().then(() => {
        if (this.problem?.startsWith("Click anywhere")) this.problem = undefined;
        this.onChange?.();
      });
    };
    window.addEventListener("pointerdown", resume, true);
    window.addEventListener("keydown", resume, true);
  }

  private begin(heard = false) {
    this.generation++;
    this.gate = new SpeechGate();
    this.silero?.reset();
    this.time = 0;
    this.ownElapsed = 0;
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
    this.ownLevel = frameLevel(frame);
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
    this.ownElapsed = (performance.now() - this.recordingSince) / 1000;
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

  /** Silero failed on a frame: said once, so a line that stopped hearing never looks as if it listens. */
  private judgeFailed(error: unknown) {
    if (this.problem) return;
    console.warn("Voice detection failed", error);
    this.problem = "Voice detection stopped: reload the page.";
    this.onChange?.();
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
    this.ownLevel = 0;
    this.ownElapsed = 0;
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
    this.ownLevel = 0;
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
