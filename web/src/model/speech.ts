// Reading responses aloud, and hands-free voice mode: the kit decides
// (crates/kit/src/voice), this plays, records, and listens.
import * as chat from "../kit/chatState";
import type { Message } from "../kit/models";
import * as kit from "../kit/rust";
import { Recorder, type VoiceNote } from "./recorder";
import { narrationCache, readLocal } from "./storage";

/** A narration's piece: its own recording, played after the one before. */
interface Piece {
  url: string;
  audio: HTMLAudioElement;
}

/** What the kit's timeline says to do next with the pieces (crates/kit/src/voice/read.rs). */
type ReadStep = { kind: "stay" | "wait" | "finish" | "fall_back" } | { kind: "play"; piece: number; offset: number };

/**
 * Reads responses aloud with the server's voice service when it has one,
 * otherwise with the browser's own voice.
 */
export class Speaker {
  static readonly rates = [1, 1.25, 1.5, 2];

  current?: { id: string; topic?: string; text: string };
  loading = false;
  paused = false;
  progress = 0;
  elapsed = 0;
  /** The reading's length: while pieces are still coming, the server's estimate when it is longer than those received. */
  duration?: number;
  rate: number;
  onChange?: () => void;
  onFinish?: () => void;
  /** Reads text with the server's voice, handing each piece to `part` as it arrives with the server's estimate of the whole reading's seconds; resolves with their number once all came. */
  narrate?: (text: string, part: (index: number, audio: Blob, length?: number) => void) => Promise<number | undefined>;
  /** When the computer running the voice service is off, its message: never falls back to browser speech. */
  away?: () => string | undefined;
  /** Called with the away message when a reading cannot run because its computer is off. */
  onAway?: (message: string) => void;

  private pieces: Piece[] = [];
  /** Where the server's reading is, as the kit follows it. */
  private timeline = new kit.ReadTimeline();
  private generation = 0;
  private spoken = "";

  constructor() {
    const saved = Number(localStorage.getItem("vendetta.speechRate"));
    this.rate = Speaker.rates.includes(saved) ? saved : 1;
  }

  private changed() {
    this.onChange?.();
  }

  /** The piece playing; none while waiting for the next. */
  private get audio(): HTMLAudioElement | undefined {
    const piece = this.timeline.piece();
    return piece === undefined ? undefined : this.pieces[piece]?.audio;
  }

  get seekable(): boolean {
    return !this.loading && this.pieces.length > 0;
  }

  isSpeaking(id: string): boolean {
    return this.current?.id === id;
  }

  /** Reads a message's response, without code, tables, or markup: `text`, what the chat state says it reads aloud; `server`, what the server's voice reads (`chat.narrationText`). */
  speak(message: Message, text: string, server: string): boolean {
    if (!text) return false;
    this.speakText(message.id, message.topic, text, server || text);
    return true;
  }

  speakText(id: string, topic: string | undefined, text: string, server = text) {
    this.stop(false);
    const away = this.away?.();
    if (away) {
      this.onAway?.(away);
      this.changed();
      return;
    }
    const attempt = ++this.generation;
    this.current = { id, topic, text };
    if (!this.narrate) {
      this.speakOnDevice(text);
      return;
    }
    this.loading = true;
    this.changed();
    const live = () => attempt === this.generation && this.current?.id === id;
    (async () => {
      const cached = await narrationCache.get(server);
      if (!live()) return;
      if (cached) {
        for (const audio of cached) this.add(audio, attempt);
        return this.step(this.timeline.done(), text);
      }
      // Pieces play as they arrive; only a complete reading is kept.
      const received: Blob[] = [];
      const parts = await this.narrate?.(server, (index, audio, length) => {
        if (index !== received.length) return;
        received.push(audio);
        if (live()) this.add(audio, attempt, length);
      });
      if (parts && parts === received.length) narrationCache.put(server, received);
      if (live()) this.step(this.timeline.done(), text);
    })();
  }

  /** A received piece: the first starts the reading, and one waited for goes on from there. */
  private add(blob: Blob, attempt: number, estimate?: number) {
    const url = URL.createObjectURL(blob);
    const audio = new Audio(url);
    audio.preload = "auto";
    audio.defaultPlaybackRate = audio.playbackRate = this.rate;
    audio.preservesPitch = true;
    const index = this.pieces.length;
    audio.onloadedmetadata = () => {
      if (Number.isFinite(audio.duration)) this.timeline.measured(index, audio.duration);
      this.measure();
    };
    audio.ontimeupdate = () => {
      if (this.audio === audio) this.measure();
    };
    audio.onended = () => this.step(JSON.parse(this.timeline.ended(index)) as ReadStep);
    this.pieces.push({ url, audio });
    const step = JSON.parse(this.timeline.received(undefined, estimate)) as ReadStep;
    if (index === 0) void this.begin(attempt);
    else this.step(step);
  }

  private async begin(attempt: number) {
    const text = this.current?.text ?? "";
    try {
      await this.pieces[0].audio.play();
    } catch {
      if (attempt !== this.generation) return;
      // The browser would not play it: its own voice reads it, and later pieces are dropped.
      this.generation++;
      this.cleanupAudio();
      this.loading = false;
      this.speakOnDevice(text);
      return;
    }
    if (attempt !== this.generation) return;
    this.loading = false;
    this.paused = false;
    this.measure();
  }

  /** Does what the timeline says: plays a piece, waits for the next, ends, or has the browser's voice read `text`. */
  private step(step: ReadStep | string, text = "") {
    const next = typeof step === "string" ? (JSON.parse(step) as ReadStep) : step;
    switch (next.kind) {
      case "play": {
        for (const [index, { audio }] of this.pieces.entries()) if (index !== next.piece) audio.pause();
        const to = this.pieces[next.piece].audio;
        to.currentTime = next.offset;
        if (!this.paused) to.play().catch(() => {});
        break;
      }
      case "wait": {
        // At the end of what came, for the next piece.
        for (const { audio } of this.pieces) audio.pause();
        const last = this.pieces.at(-1)?.audio;
        if (last && Number.isFinite(last.duration)) last.currentTime = last.duration;
        break;
      }
      case "finish":
        return this.finish();
      case "fall_back":
        // The voice service failed: the browser's voice still reads it.
        this.loading = false;
        return this.speakOnDevice(text);
      case "stay":
        break;
    }
    this.measure();
  }

  private finish() {
    this.cleanupAudio();
    this.current = undefined;
    this.progress = 0;
    this.changed();
    this.onFinish?.();
  }

  private measure() {
    const at = JSON.parse(this.timeline.position(this.audio?.currentTime ?? 0)) as { elapsed: number; duration?: number; progress: number };
    this.elapsed = at.elapsed;
    this.duration = at.duration;
    this.progress = at.progress;
    this.changed();
  }

  private speakOnDevice(text: string) {
    if (!("speechSynthesis" in window)) {
      this.current = undefined;
      this.changed();
      return;
    }
    const utterance = new SpeechSynthesisUtterance(text);
    utterance.rate = this.rate;
    const voice = Speaker.voice(text);
    utterance.lang = voice?.lang ?? navigator.language;
    if (voice) utterance.voice = voice;
    const total = text.length;
    this.spoken = text;
    utterance.onboundary = (event) => {
      this.progress = Math.min(1, (event.charIndex + (event.charLength ?? 0)) / Math.max(total, 1));
      this.changed();
    };
    utterance.onend = () => {
      if (this.pieces.length || !this.current || speechSynthesis.speaking) return;
      this.current = undefined;
      this.progress = 0;
      this.changed();
      this.onFinish?.();
    };
    this.paused = false;
    this.progress = 0;
    this.duration = undefined;
    speechSynthesis.cancel();
    speechSynthesis.speak(utterance);
    this.changed();
  }

  /** The browser's best voice for the text's script: Cyrillic gets a Cyrillic voice, the rest the browser's language. */
  static voice(text: string): SpeechSynthesisVoice | undefined {
    const voices = speechSynthesis.getVoices();
    const cyrillic = (text.match(/\p{Script=Cyrillic}/gu)?.length ?? 0) > text.length / 4;
    const wanted = cyrillic ? ["bg", "ru", "uk", "sr", "mk"] : [navigator.language.split("-")[0]];
    for (const language of wanted) {
      const matches = voices.filter((v) => v.lang.toLowerCase().startsWith(language));
      const local = matches.find((v) => v.lang === navigator.language) ?? matches.find((v) => !v.localService) ?? matches[0];
      if (local) return local;
    }
    return undefined;
  }

  togglePause() {
    if (this.seekable) {
      // While waiting for the next piece there is nothing to resume yet.
      if (!this.paused) this.audio?.pause();
      else this.audio?.play().catch(() => {});
    } else if (this.paused) speechSynthesis.resume();
    else speechSynthesis.pause();
    this.paused = !this.paused;
    this.changed();
  }

  /** From the start again. */
  replay() {
    if (this.seekable) {
      if (this.paused) this.paused = false;
      this.step(this.timeline.seek(0));
    } else if (this.current) {
      this.speakText(this.current.id, this.current.topic, this.current.text);
    }
  }

  skip(seconds: number) {
    if (this.seekable) this.step(this.timeline.skip(seconds, this.audio?.currentTime ?? 0));
  }

  seek(fraction: number) {
    if (this.seekable) this.step(this.timeline.seekFraction(fraction, this.audio?.currentTime ?? 0));
  }

  cycleRate() {
    const index = Speaker.rates.indexOf(this.rate);
    this.rate = Speaker.rates[(index + 1) % Speaker.rates.length];
    localStorage.setItem("vendetta.speechRate", String(this.rate));
    if (this.pieces.length) for (const { audio } of this.pieces) audio.defaultPlaybackRate = audio.playbackRate = this.rate;
    else if (this.current && !this.paused && !this.loading) {
      // The browser's voice applies a new rate from where it is.
      const start = Math.floor(this.spoken.length * this.progress);
      const current = this.current;
      const progress = this.progress;
      this.speakOnDevice(this.spoken.slice(start));
      this.current = current;
      this.spoken = current.text;
      this.progress = progress;
    }
    this.changed();
  }

  private cleanupAudio() {
    for (const { audio, url } of this.pieces) {
      audio.onended = null;
      audio.ontimeupdate = null;
      audio.onloadedmetadata = null;
      audio.pause();
      URL.revokeObjectURL(url);
    }
    this.pieces = [];
    this.timeline.free();
    this.timeline = new kit.ReadTimeline();
  }

  stop(notify = false) {
    const was = !!this.current;
    this.generation++;
    this.current = undefined;
    this.loading = false;
    this.paused = false;
    this.progress = 0;
    this.elapsed = 0;
    this.duration = undefined;
    this.cleanupAudio();
    if ("speechSynthesis" in window && (speechSynthesis.speaking || speechSynthesis.pending)) speechSynthesis.cancel();
    this.changed();
    if (was && notify) this.onFinish?.();
  }
}

/** A voice mode turn this long, in seconds, sends even without a pause. */
export const LONGEST_TURN = (JSON.parse(kit.voiceConstants()) as { longestTurn: number }).longestTurn;

export type VoicePhase = "listening" | "sending" | "waiting" | "speaking" | "paused" | "needsScreen" | "muted";

export interface VoiceHost {
  /** Sends the note; its client ID, or undefined when it could not go. */
  sendVoice(topic: string | undefined, note: VoiceNote): string | undefined;
  /** Sends what a note said, already transcribed, as text in its place. */
  sendText?(topic: string | undefined, text: string): string | undefined;
  /** The chat as the latest frame left it. */
  state(): chat.ChatState;
  toast(text: string, error?: boolean): void;
}

/** What voice mode reads aloud through: the page's Speaker. */
export type VoiceSpeaker = Pick<Speaker, "speakText" | "stop" | "onFinish">;

/** What voice mode listens with: it hears when the owner starts speaking and stops, and hands over what they said. */
export interface VoiceInput {
  /** 0 to 1, for the orb. */
  readonly level: number;
  /** Seconds of speech this turn. */
  readonly elapsed: number;
  /** Speech began in this turn, or went on after `onEnded` while the turn still records. */
  onHeard?: () => void;
  /** The owner stopped speaking, or the turn reached its longest. */
  onEnded?: () => void;
  /**
   * The microphone went, as when headphones come off, and what the turn recorded with it, unless the turn had
   * ended (`finish` still has it): another start opens the next one.
   */
  onLost?: () => void;
  onChange?: () => void;
  /** Starts a turn; false when the microphone is unavailable, with `problem` saying why. Never rejects. */
  start(): Promise<boolean>;
  /** Why the microphone failed, or a lesser way it listens, as the owner can act on it. */
  readonly problem?: string;
  /** The turn so far as a note, or undefined when nothing was said. */
  finish(): Promise<VoiceNote | undefined>;
  /** Drops the turn. */
  cancel(): void;
  /** Voice mode ended: the microphone goes. */
  close(): void;
  /** While a reply is read, listens for the owner speaking over it. */
  monitor?(on: boolean): void;
  /** The microphone's echo-cancelled track, once open, for the device's own word recognition. */
  readonly track?: MediaStreamTrack;
  /** The owner spoke over the reader: their turn has begun. */
  onBargeIn?: () => void;
}

/** What hears the owner's words on this device, beside the recording: a turn takes what was said since it began. */
export interface WordHearing {
  readonly available: boolean;
  open(track?: MediaStreamTrack): Promise<boolean>;
  /** A turn begins; `keepCurrent` keeps a result still being heard, as speech is noticed. */
  begin(keepCurrent?: boolean): void;
  /** What was said this turn, once settled; `wait` ms at most. */
  take(wait?: number): Promise<string>;
  close(): void;
}

/** How a conversation differs from a turn-by-turn one. */
export interface VoiceOptions {
  /**
   * An open line: replies nobody asked for (to the worker's prompts) are read as
   * they arrive, after a tone, never over the owner; what arrives while they speak
   * or while muted waits its turn instead of staying only on screen.
   */
  continuous?: boolean;
  /** Played before a reply the owner did not prompt; resolves when done. */
  earcon?: () => Promise<void>;
  /** Command mode: a reply is read without the agent lines that show as its rows. */
  narrows?: boolean;
  /** Barge-in when `vendetta.voiceBargeIn` is not set. */
  bargeIn?: boolean;
  /** Hears words on this device, for `intercept`. */
  words?: WordHearing;
  /** Where the device hears no words itself: the server transcribes a short note, so it can be matched; undefined when it could not. */
  transcribe?: (note: VoiceNote) => Promise<string | undefined>;
  /** A short utterance's words, said in `turn`: true when they were handled here, so nothing is sent. */
  intercept?: (text: string, turn: number) => boolean;
  /** While the agent works, the line still listens: words are matched, anything else is sent. */
  overhear?: boolean;
  /** Speech began, in a turn or over a reading: `turn` tells its words from others'. */
  onSpeech?: (turn: number) => void;
  /** The phase changed. */
  onPhase?: (phase: VoicePhase) => void;
  /** A reading ended: read through or stopped, or gone while it still waited (`heard` false). */
  onRead?: (id: string, heard: boolean) => void;
}

/** What voice mode shows, as the kit's engine (crates/kit/src/voice/mode.rs) says it. */
interface VoiceView {
  phase: VoicePhase;
  heard: boolean;
  onWay: boolean;
  sentAt?: number;
  waiting: number;
  readingText?: string;
  canRepeat: boolean;
  read: string[];
}

/** What the engine asks for, in order, after each call. */
type VoiceAction =
  | { kind: "phase"; phase: VoicePhase }
  | { kind: "startMic"; attempt: number }
  | { kind: "cancelMic" | "closeMic" | "wordsOpen" | "wordsClose" | "heard" | "micFailed" | "stopSpeaker" | "transcribe" | "sendVoice" | "listenMuted" }
  | { kind: "finishMic"; short: boolean }
  | { kind: "monitor"; on: boolean }
  | { kind: "wordsBegin"; keep: boolean }
  | { kind: "speak"; id: string; topic?: string; text: string; server: string }
  | { kind: "tone"; attempt: number }
  | { kind: "speechBegan"; turn: number }
  | { kind: "intercept"; text: string; turn: number }
  | { kind: "sendText"; text: string }
  | { kind: "read"; id: string; heard: boolean }
  | { kind: "heardWhileMuted"; text: string };

/**
 * Hands-free conversation with one agent: listen, send what was said as a voice
 * note, then read the agent's reply aloud and listen again. The kit decides;
 * this does what it asks with the page's microphone, words, and voice.
 */
export class VoiceMode {
  static readonly micNotice = "The microphone didn't start.";

  /** Speaking over a reply stops it and takes the turn: `vendetta.voiceBargeIn`; unset, off but where the conversation asks for it (command mode), as only headphones or a page's own echo cancellation keep the reader from interrupting itself. */
  readonly bargeIn: boolean;
  onChange?: () => void;

  private engine: kit.VoiceModeEngine;
  private shown: VoiceView;
  /** The note the microphone closed on, until it goes or is handled here. */
  private note?: VoiceNote;
  private ended = false;

  constructor(
    readonly topic: string | undefined,
    private host: VoiceHost,
    private speaker: VoiceSpeaker,
    readonly input: VoiceInput = new LevelListener(),
    readonly options: VoiceOptions = {},
  ) {
    this.input.onChange = () => this.onChange?.();
    this.input.onHeard = () => this.run(this.engine.heard());
    this.input.onEnded = () => this.run(this.engine.inputEnded(this.input.elapsed));
    this.input.onBargeIn = () => this.run(this.engine.bargedIn());
    this.input.onLost = () => this.reading((engine) => this.engine.micLost(engine));
    const set = readLocal<boolean | null>("voiceBargeIn", null);
    this.bargeIn = typeof set === "boolean" ? set : options.bargeIn === true;
    const flags = {
      continuous: !!options.continuous,
      overhear: !!options.overhear,
      bargeIn: this.bargeIn,
      earcon: !!options.earcon,
      narrows: !!options.narrows,
      transcribe: !!options.transcribe,
      intercept: !!options.intercept,
      listenMuted: false,
    };
    this.engine = new kit.VoiceModeEngine(topic, JSON.stringify(flags));
    this.shown = JSON.parse(this.engine.view()) as VoiceView;
  }

  get phase(): VoicePhase {
    return this.shown.phase;
  }

  /** Speech began in this turn. */
  get heard(): boolean {
    return this.shown.heard;
  }

  /** Something the owner said is still being made out or sent. */
  get onWay(): boolean {
    return this.shown.onWay;
  }

  /** When the last note went, in milliseconds since the epoch, for how long the agent has been at it. */
  get sentAt(): number | undefined {
    return this.shown.sentAt;
  }

  /** What arrived and waits to be read: while muted, the count the line shows. */
  get waiting(): number {
    return this.shown.waiting;
  }

  /** Something was read, for Repeat. */
  get last(): boolean {
    return this.shown.canRepeat;
  }

  /** Every message read aloud, in order, for tests. */
  get read(): string[] {
    return this.shown.read;
  }

  /** The last note's client ID. */
  get noteId(): string | undefined {
    return this.engine.note();
  }

  get level(): number {
    return this.input.level;
  }

  /** Why the microphone failed, or how it listens in a lesser way; undefined while all is well. */
  get problem(): string | undefined {
    return this.input.problem;
  }

  private get chat(): kit.ChatEngine | undefined {
    return chat.engineReading(this.host.state());
  }

  /** Calls the engine with the chat, unless the chat has none yet. */
  private reading(call: (engine: kit.ChatEngine) => string) {
    const engine = this.chat;
    if (engine) this.run(call(engine));
  }

  private run(json: string) {
    const actions = JSON.parse(json) as VoiceAction[];
    this.shown = JSON.parse(this.engine.view()) as VoiceView;
    for (const action of actions) this.act(action);
    this.onChange?.();
  }

  private act(action: VoiceAction) {
    const { input, options, speaker } = this;
    switch (action.kind) {
      case "phase":
        return options.onPhase?.(action.phase);
      case "startMic":
        return void this.startInput().then((ok) => this.run(this.engine.micStarted(action.attempt, ok, false)));
      case "cancelMic":
        return input.cancel();
      case "closeMic":
        input.onHeard = input.onEnded = input.onLost = undefined;
        return input.close();
      case "finishMic":
        return void this.finish(action.short);
      case "monitor":
        return input.monitor?.(action.on);
      case "wordsBegin":
        return options.words?.begin(action.keep);
      case "wordsOpen":
        if (options.words) void options.words.open(input.track).then(() => this.onChange?.());
        return;
      case "wordsClose":
        return options.words?.close();
      case "heard":
      case "listenMuted":
      case "heardWhileMuted":
        return;
      case "micFailed":
        return this.host.toast(this.problem ?? VoiceMode.micNotice, true);
      case "stopSpeaker":
        return speaker.stop();
      case "speak":
        return speaker.speakText(action.id, action.topic, action.text, action.server);
      case "tone":
        return void (options.earcon?.() ?? Promise.resolve())
          .catch(() => {})
          .then(() => this.run(this.engine.toneDone(action.attempt)));
      case "transcribe": {
        const note = this.note;
        const transcribe = options.transcribe;
        if (!note || !transcribe) return this.run(this.engine.transcribed(undefined));
        return void transcribe(note)
          .catch(() => undefined)
          .then((text) => this.run(this.engine.transcribed(text)));
      }
      case "speechBegan":
        return options.onSpeech?.(action.turn);
      case "intercept": {
        const handled = !!options.intercept?.(action.text, action.turn);
        if (handled) this.note = undefined;
        return this.reading((engine) => this.engine.intercepted(engine, handled));
      }
      case "sendVoice":
      case "sendText": {
        const note = this.note;
        this.note = undefined;
        const clientId =
          action.kind === "sendText" && this.host.sendText ? this.host.sendText(this.topic, action.text) : note ? this.host.sendVoice(this.topic, note) : undefined;
        return this.reading((engine) => this.engine.posted(engine, clientId, Date.now()));
      }
      case "read":
        return options.onRead?.(action.id, action.heard);
    }
  }

  /** The input's start, a failure in it a failed start. */
  private async startInput(): Promise<boolean> {
    try {
      return await this.input.start();
    } catch (error) {
      console.warn("The microphone didn't start", error);
      return false;
    }
  }

  /** The microphone closes the turn; the device's words come with it where it hears them. */
  private async finish(short: boolean) {
    const note = await this.input.finish().catch((error) => {
      console.warn("The recording didn't finish", error);
      return undefined;
    });
    this.note = note;
    const words = this.options.words;
    const said = words?.available && this.options.intercept && !this.ended ? await words.take(note && short ? undefined : 0) : undefined;
    this.reading((engine) => this.engine.finished(engine, !!note, said));
  }

  start() {
    this.speaker.onFinish = () => this.reading((engine) => this.engine.spoke(engine));
    this.reading((engine) => this.engine.start(engine, Date.now()));
  }

  /** Muted, nothing is heard or sent, and replies wait to be read on unmute; what was being read is read again then. */
  setMuted(on: boolean) {
    this.reading((engine) => this.engine.setMuted(engine, on));
  }

  /** Reads the last reply again, unless the owner is speaking. */
  repeat() {
    this.reading((engine) => this.engine.repeat(engine));
  }

  end() {
    this.ended = true;
    this.speaker.onFinish = undefined;
    this.run(this.engine.end());
  }

  /** Sends what was said so far without waiting for a pause. */
  sendNow() {
    this.run(this.engine.sendNow(this.input.elapsed));
  }

  /** An agent needs the owner: read at once, after a tone, but never over the owner. */
  announce(id: string, text: string) {
    this.reading((engine) => this.engine.announce(engine, id, text));
  }

  /** Reads `text` now, in answer to what the owner just said: a read-back, or which approvals wait. */
  say(id: string, text: string) {
    this.reading((engine) => this.engine.say(engine, id, text));
  }

  /** Skip: what is being read, or about to be after its tone, goes; the next reading follows, else the line listens. */
  skip() {
    this.reading((engine) => this.engine.skip(engine));
  }

  /** Stops what is being read, as "stop" does: the line listens, or waits on the agent. */
  stopReading() {
    this.reading((engine) => this.engine.stopReading(engine));
  }

  /** Called after every frame: reads the agent's new replies to the last note, says when it was refused, and listens again once the agent is done. */
  update() {
    this.reading((engine) => this.engine.update(engine));
  }
}

/** Voice notes recorded as outside voice mode, with the kit's level detector telling when the owner speaks and stops. */
export class LevelListener implements VoiceInput {
  readonly recorder = new Recorder();
  onHeard?: () => void;
  onEnded?: () => void;
  onLost?: () => void;
  onChange?: () => void;
  private timer?: ReturnType<typeof setInterval>;
  private turn = new kit.LevelTurn(Number.POSITIVE_INFINITY);
  private since = 0;
  /** The newest start, finish or cancel: a start that opens after another came watches nothing. */
  private asked = 0;

  constructor() {
    this.recorder.onLost = () => {
      if (this.turn.ended()) clearInterval(this.timer);
      else this.cancel();
      this.onLost?.();
    };
    this.recorder.onChange = () => this.onChange?.();
  }

  get level() {
    return this.recorder.level;
  }

  get elapsed() {
    return this.turn.elapsed((performance.now() - this.since) / 1000);
  }

  get problem() {
    return this.recorder.problem;
  }

  async start(): Promise<boolean> {
    clearInterval(this.timer);
    const asked = ++this.asked;
    if (this.recorder.active) await this.recorder.finish(true);
    if (asked !== this.asked) return true;
    this.turn.free();
    this.turn = new kit.LevelTurn(Number.POSITIVE_INFINITY);
    this.since = performance.now();
    const opened = await this.recorder.start();
    if (asked !== this.asked) return true;
    if (!opened) return false;
    this.since = performance.now();
    this.timer = setInterval(() => this.watch(), 100);
    return true;
  }

  finish(): Promise<VoiceNote | undefined> {
    this.asked++;
    clearInterval(this.timer);
    return this.recorder.finish();
  }

  cancel() {
    this.asked++;
    clearInterval(this.timer);
    void this.recorder.finish(true);
  }

  close() {
    this.cancel();
  }

  private watch() {
    if (!this.recorder.active) return;
    switch (this.turn.feed(this.recorder.level, (performance.now() - this.since) / 1000)) {
      case "heard":
        return this.onHeard?.();
      case "end":
        return this.onEnded?.();
      case "restart":
        // A long silence restarts the recording so it never grows large.
        return void this.start().then((opened) => opened || this.onLost?.());
    }
  }
}
