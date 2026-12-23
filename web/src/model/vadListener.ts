// Voice mode's ears in the browser: Silero VAD on this device tells speech
// from noise, and the note is recorded compressed, from just before the first
// word to just after the last.
import { addTap, openMicrophone, problemText } from "./mic";
import { compressedFormat, Recorder, type VoiceNote, voiceMaxSeconds } from "./recorder";
import { LONGEST_TURN, LevelListener, type VoiceInput } from "./speech";
import { Frames, type Silero, SpeechGate, VAD_FRAME, VAD_RATE, frameLevel, loadSilero } from "./vad";

type Opened = "open" | "failed" | "unavailable";

/** Stops a recording; done once it handed over its last piece. */
function stopped(media: MediaRecorder): Promise<void> {
  if (media.state === "inactive") return Promise.resolve();
  return new Promise((resolve) => {
    media.addEventListener("stop", () => resolve(), { once: true });
    media.stop();
  });
}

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
  onLost?: () => void;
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
  /** The turn reached its longest, and said so. */
  private full = false;
  /** The microphone as it opens: whoever wants it meanwhile waits for the same one. */
  private opening?: Promise<Opened>;
  /** A note catching up with what was just said, which the microphone stays open for. */
  private finishing?: Promise<unknown>;
  private closed = false;
  /** The recording of an ended turn, as its microphone goes. */
  private stopped?: Promise<void>;
  /** When it was. */
  private lostAt?: number;

  constructor(private readonly load: () => Promise<Silero> = loadSilero) {}

  /** Why listening failed, or how it listens in a lesser way, as the owner can act on it. */
  problem?: string;

  async start(): Promise<boolean> {
    if (this.fallback) {
      const ok = await this.fallback.start();
      this.problem = ok ? this.notice : this.fallback.problem;
      return ok;
    }
    this.closed = false;
    if (this.opening || !this.context) {
      const opened = await this.open();
      if (opened === "failed") return false;
      // Another start may have come to it first.
      if (this.fallback) return this.start();
      if (opened === "unavailable") {
        const level = new LevelListener();
        level.onHeard = () => this.onHeard?.();
        level.onEnded = () => this.onEnded?.();
        level.onLost = () => this.onLost?.();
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

  private open(): Promise<Opened> {
    this.opening ??= this.openOnce()
      .then((opened) => {
        if (!this.closed) return opened;
        this.closeAudio();
        return "failed" as const;
      })
      .finally(() => (this.opening = undefined));
    return this.opening;
  }

  private async openOnce(): Promise<Opened> {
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
      const track = this.stream.getAudioTracks()[0];
      // It may have gone while the rest loaded.
      if (track?.readyState === "ended") throw new DOMException("The microphone went", "NotReadableError");
      track?.addEventListener("ended", () => {
        if (this.context === context) this.lost();
      });
      await this.wake(context);
      return this.context === context ? "open" : "failed";
    } catch (error) {
      this.problem = problemText(error, "The microphone's audio didn't start: reload the page.");
      this.closeAudio();
      return "failed";
    }
  }

  /** The microphone went: the next start opens another, at once where a turn or a reading was listened to. */
  private lost() {
    const mode = this.mode;
    if (mode === "turn" && this.media && (this.gate.paused || this.full)) {
      // The owner had finished: what was recorded waits for `finish`.
      this.generation++;
      this.lostAt = performance.now();
      this.stopped = stopped(this.media);
      this.closeAudio();
      return this.onLost?.();
    }
    this.cancel();
    this.closeAudio();
    if (mode === "turn") this.onLost?.();
    if (mode === "monitor") this.reopen();
  }

  /** Opens the microphone to hear the owner over a reading, unless something else came first. */
  private reopen() {
    const generation = this.generation;
    void this.open().then((opened) => {
      if (opened === "open" && generation === this.generation) this.monitor(true);
    });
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
    this.full = false;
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
    this.lostAt = undefined;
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
    const goesOn = this.gate.heard;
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
    if (event === "heard") {
      if (!goesOn) this.record();
      this.onHeard?.();
    } else if (event === "ended") {
      this.onEnded?.();
    } else if (this.gate.heard) {
      if (this.full || this.gate.paused) return;
      if (this.time - (this.gate.onset ?? 0) <= LONGEST_TURN && this.elapsed < this.maxDuration) return;
      this.full = true;
      this.onEnded?.();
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

  async finish(): Promise<VoiceNote | undefined> {
    if (this.fallback) return this.fallback.finish();
    if (this.mode !== "turn" || !this.media || !this.format) return undefined;
    // From here the recording is the note's alone: a cancel or a new turn meanwhile leaves it.
    const { media, parts, format, recordingSince, lostAt } = this;
    const paused = this.gate.paused;
    this.mode = "off";
    this.generation++;
    this.media = undefined;
    this.parts = [];
    this.ownLevel = 0;
    this.ownElapsed = 0;
    this.onChange?.();
    // Sent before the pause (Send now, the longest turn): the delayed recording catches up with what was just said.
    if (!paused && media.state !== "inactive") {
      const caughtUp = new Promise((resolve) => setTimeout(resolve, VadListener.lead * 1000));
      this.finishing = caughtUp;
      await caughtUp;
      if (this.finishing === caughtUp) this.finishing = undefined;
    }
    const elapsed = ((lostAt ?? performance.now()) - recordingSince) / 1000;
    await (media.state === "inactive" ? this.stopped : stopped(media));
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
    if (this.fallback) return;
    if (on) {
      // Voice mode ended: only a new start opens a microphone.
      if (this.closed) return;
      // A finished turn waits here for `finish`.
      if (this.media && this.lostAt !== undefined) return;
      if (!this.context) return this.reopen();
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
    this.closed = true;
    this.fallback?.close();
    this.cancel();
    if (!this.finishing) return this.closeAudio();
    void this.finishing.then(() => this.closed && this.closeAudio());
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
