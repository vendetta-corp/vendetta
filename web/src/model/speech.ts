// Reading responses aloud, and hands-free voice mode.
import * as chat from "../kit/chatState";
import { type Message, said } from "../kit/models";
import { Recorder, type VoiceNote } from "./recorder";
import { narrationCache, readLocal } from "./storage";

/** A narration's piece: its own recording, played after the one before. */
interface Piece {
  url: string;
  audio: HTMLAudioElement;
  duration?: number;
}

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

  private pieces: Piece[] = [];
  private piece = 0;
  /** The server is still sending pieces. */
  private more = false;
  /** The latest piece's estimate of the whole reading's seconds. */
  private estimate?: number;
  /** Played every piece received while more are coming. */
  private stalled = false;
  private generation = 0;
  private spoken = "";

  constructor() {
    const saved = Number(localStorage.getItem("vendetta.speechRate"));
    this.rate = Speaker.rates.includes(saved) ? saved : 1;
  }

  private changed() {
    this.onChange?.();
  }

  private get audio(): HTMLAudioElement | undefined {
    return this.pieces[this.piece]?.audio;
  }

  get seekable(): boolean {
    return !this.loading && !!this.audio;
  }

  isSpeaking(id: string): boolean {
    return this.current?.id === id;
  }

  /** Reads a message's response, without code, tables, or markup: `text`, what the chat state says it reads aloud. */
  speak(message: Message, text: string): boolean {
    if (!text) return false;
    // The server reads the reply whole, or only its prose; the browser's voice reads the prose. Thinking is never read.
    const whole = message.responses?.length ? said(message).join("\n\n") : message.text;
    this.speakText(message.id, message.topic, text, whole);
    return true;
  }

  speakText(id: string, topic: string | undefined, text: string, server = text) {
    this.stop(false);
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
        return;
      }
      // Pieces play as they arrive; only a complete reading is kept.
      this.more = true;
      const received: Blob[] = [];
      const parts = await this.narrate?.(server, (index, audio, length) => {
        if (index !== received.length) return;
        received.push(audio);
        if (!live()) return;
        this.estimate = length;
        this.add(audio, attempt);
      });
      if (parts && parts === received.length) narrationCache.put(server, received);
      if (!live()) return;
      this.more = false;
      if (!this.pieces.length) {
        // The voice service failed: the browser's voice still reads it.
        this.loading = false;
        this.speakOnDevice(text);
      } else if (this.stalled) this.finish();
      // Every piece has come: the length is theirs.
      else this.measure();
    })();
  }

  /** A received piece: the first starts the reading, and one waited for goes on from there. */
  private add(blob: Blob, attempt: number) {
    const url = URL.createObjectURL(blob);
    const audio = new Audio(url);
    audio.preload = "auto";
    audio.defaultPlaybackRate = audio.playbackRate = this.rate;
    audio.preservesPitch = true;
    const piece: Piece = { url, audio };
    audio.onloadedmetadata = () => {
      piece.duration = Number.isFinite(audio.duration) ? audio.duration : undefined;
      this.measure();
    };
    audio.ontimeupdate = () => {
      if (this.audio === audio) this.measure();
    };
    audio.onended = () => {
      if (this.audio === audio) this.next();
    };
    this.pieces.push(piece);
    if (this.pieces.length === 1) this.begin(attempt);
    else if (this.stalled) this.next();
    else this.measure();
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

  /** After a piece ends: the next one, a wait for it, or the end of the reading. */
  private next() {
    const following = this.pieces[this.piece + 1];
    if (following) {
      this.piece++;
      this.stalled = false;
      following.audio.currentTime = 0;
      if (!this.paused) following.audio.play().catch(() => {});
    } else if (this.more) {
      this.stalled = true;
    } else {
      this.finish();
      return;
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

  /** Seconds of the pieces before `index`. */
  private before(index: number): number {
    return this.pieces.slice(0, index).reduce((sum, p) => sum + (p.duration ?? 0), 0);
  }

  private measure() {
    this.elapsed = this.before(this.piece) + (this.audio?.currentTime ?? 0);
    const received = this.before(this.pieces.length);
    // Until every piece has come and been measured, the server's estimate stands for the rest.
    const exact = !this.more && this.pieces.every((p) => p.duration !== undefined);
    this.duration = (exact ? received : Math.max(received, this.estimate ?? 0)) || undefined;
    this.progress = this.duration ? Math.min(1, this.elapsed / this.duration) : 0;
    this.changed();
  }

  /** Goes to a time across the pieces received; past them while more are coming, it waits at their end for the next. */
  private seekTo(time: number) {
    const target = Math.min(Math.max(0, time), this.duration ?? Infinity);
    let index = 0;
    let start = 0;
    while (index < this.pieces.length - 1) {
      const length = this.pieces[index].duration;
      if (length === undefined || target < start + length) break;
      start += length;
      index++;
    }
    const { audio: to, duration } = this.pieces[index];
    if (this.audio !== to) this.audio?.pause();
    this.piece = index;
    if (this.more && duration !== undefined && target - start >= duration) {
      to.pause();
      to.currentTime = duration;
      this.stalled = true;
    } else {
      this.stalled = false;
      to.currentTime = target - start;
      if (!this.paused) to.play().catch(() => {});
    }
    this.measure();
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
      if (this.audio || !this.current || speechSynthesis.speaking) return;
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
      else if (!this.stalled) this.audio?.play().catch(() => {});
    } else if (this.paused) speechSynthesis.resume();
    else speechSynthesis.pause();
    this.paused = !this.paused;
    this.changed();
  }

  /** From the start again. */
  replay() {
    if (this.seekable) {
      this.seekTo(0);
      if (this.paused) this.togglePause();
    } else if (this.current) {
      this.speakText(this.current.id, this.current.topic, this.current.text);
    }
  }

  skip(seconds: number) {
    if (!this.seekable) return;
    this.seekTo(this.before(this.piece) + (this.audio?.currentTime ?? 0) + seconds);
  }

  seek(fraction: number) {
    if (!this.seekable || !this.duration) return;
    this.seekTo(this.duration * Math.min(Math.max(fraction, 0), 1));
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
    this.piece = 0;
    this.more = false;
    this.estimate = undefined;
    this.stalled = false;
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
export type VoiceSpeaker = Pick<Speaker, "speak" | "speakText" | "stop" | "onFinish">;

/** What voice mode listens with: it hears when the owner starts speaking and stops, and hands over what they said. */
export interface VoiceInput {
  /** 0 to 1, for the orb. */
  readonly level: number;
  /** Seconds recorded this turn. */
  readonly elapsed: number;
  /** Speech began in this turn. */
  onHeard?: () => void;
  /** The owner stopped speaking, or the turn reached its longest. */
  onEnded?: () => void;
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

/**
 * Which of the agent's messages answer the owner's last voice note, read
 * from the chat as it is after each frame: the order in which the note's
 * echo, the agent's state, its progress, and its reply arrive does not
 * matter, nor do edits of a reply or a history refresh bringing it again.
 */
export class VoiceTurn {
  /** The note's client ID; undefined before the first. */
  note?: string;
  /** The agent ran since the note was sent, so its going quiet means done. */
  sawRunning = false;
  private handled = new Set<string>();
  private refusalSaid = false;

  /** `keep` holds on to what was taken before, for a conversation that also reads replies nobody asked for. */
  sent(clientId: string, keep = false) {
    this.note = clientId;
    this.sawRunning = false;
    if (!keep) this.handled.clear();
    this.refusalSaid = false;
  }

  /** The note as the chat holds it: the local copy, then the server's. */
  noteMessage(state: chat.ChatState, topic: string | undefined): Message | undefined {
    if (!this.note) return undefined;
    const list = state.messages[chat.key(topic)] ?? [];
    for (let i = list.length - 1; i >= 0; i--) if (list[i].clientId === this.note && list[i].from === "owner") return list[i];
    return undefined;
  }

  /** True once, when Vendetta refused or failed the note. */
  refused(state: chat.ChatState, topic: string | undefined): boolean {
    const note = this.noteMessage(state, topic);
    if (this.refusalSaid || !note || (note.delivery !== "rejected" && note.delivery !== "failed")) return false;
    this.refusalSaid = true;
    return true;
  }

  /** The agent's replies to the note not yet taken, oldest first: final replies with something to read, and questions. Each is taken once. */
  replies(state: chat.ChatState, topic: string | undefined): Message[] {
    const note = this.noteMessage(state, topic);
    if (!note) return [];
    const list = state.messages[chat.key(topic)] ?? [];
    const index = list.findIndex((m) => m.id === note.id);
    return this.take(state, list.slice(index + 1), note.ts);
  }

  /** The agent's replies after `since` (a message time) not yet taken, prompted or not: what an open line reads as it arrives. Each is taken once. */
  arrived(state: chat.ChatState, topic: string | undefined, since: number): Message[] {
    const list = state.messages[chat.key(topic)] ?? [];
    return this.take(state, list.filter((m) => m.ts > since), since);
  }

  private take(state: chat.ChatState, list: Message[], since: number): Message[] {
    const due: Message[] = [];
    for (const message of list) {
      if (message.from !== "agent" || this.handled.has(message.id)) continue;
      // A transcript copy older than the note answers something else.
      if (message.history && message.ts < since) continue;
      if (message.format === "progress" || message.format === "progress_card" || message.format === "progress_update") continue;
      // A reply with nothing to read yet may be filled by an edit: looked at again then.
      if (message.format !== "question" && !chat.spokenText(state, message)) continue;
      this.handled.add(message.id);
      due.push(message);
    }
    return due;
  }
}

/** A notice is read as is: `priority` ones (an agent needs the owner) cut in and come after a tone. */
type Reading = { kind: "reply"; message: Message; unprompted?: boolean } | { kind: "notice"; id: string; text: string; priority?: boolean };

/** What hears the owner's words on this device, beside the recording: a turn takes what was said since it began. */
export interface WordHearing {
  readonly available: boolean;
  open(track?: MediaStreamTrack): Promise<boolean>;
  /** A turn begins; `keepCurrent` keeps a result still being heard, as speech that barged in. */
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
  /** What of a reply is read: the chat's speakable text, narrowed. */
  spoken?: (message: Message, text: string) => string;
  /** Barge-in when `vendetta.voiceBargeIn` is not set. */
  bargeIn?: boolean;
  /** Hears words on this device, for `intercept`. */
  words?: WordHearing;
  /** Where the device hears no words itself: the server transcribes a short note, so it can be matched; undefined when it could not. */
  transcribe?: (note: VoiceNote) => Promise<string | undefined>;
  /** A short utterance's words: true when they were handled here, so nothing is sent. */
  intercept?: (text: string) => boolean;
  /** While the agent works, the line still listens: words are matched, anything else is sent. */
  overhear?: boolean;
  /** The phase changed. */
  onPhase?: (phase: VoicePhase) => void;
  /** A reading ended, read through or stopped. */
  onRead?: (id: string) => void;
}

/**
 * Hands-free conversation with one agent: listen, send what was said as a voice
 * note, then read the agent's reply aloud and listen again.
 */
export class VoiceMode {
  static readonly longestTurn = 90;
  static readonly refusedNotice = "That voice note didn't go through.";
  static readonly micNotice = "The microphone didn't start.";

  phase: VoicePhase = "listening";
  heard = false;
  /** Speaking over a reply stops it and takes the turn: `vendetta.voiceBargeIn`; unset, off but where the conversation asks for it (command mode), as only headphones or a page's own echo cancellation keep the reader from interrupting itself. */
  bargeIn: boolean;
  /** An utterance this short (seconds recorded) may be a word that always works. */
  static readonly wordSeconds = 6;
  readonly turn = new VoiceTurn();
  /** Every message read aloud, in order, for tests. */
  readonly read: string[] = [];
  onChange?: () => void;

  /** Seconds since the epoch when the last note went, for how long the agent has been at it. */
  sentAt?: number;
  /** The last thing read, for Repeat. */
  last?: Reading;
  private reading?: Reading;
  private queue: Reading[] = [];
  /** An open line reads what arrives after the newest message there was when it opened. */
  private since = 0;
  private ended = false;
  /** Bumped by each new turn, so a start that finishes late is dropped. */
  private listening = 0;
  /** The agent works and the line listens all the same (`overhear`). */
  private overhearing = false;
  private wordsOpened = false;

  constructor(
    readonly topic: string | undefined,
    private host: VoiceHost,
    private speaker: VoiceSpeaker,
    readonly input: VoiceInput = new LevelListener(),
    readonly options: VoiceOptions = {},
  ) {
    this.input.onChange = () => this.onChange?.();
    this.input.onHeard = () => this.speechBegan();
    this.input.onEnded = () => this.send();
    this.input.onBargeIn = () => this.bargedIn();
    const set = readLocal<boolean | null>("voiceBargeIn", null);
    this.bargeIn = typeof set === "boolean" ? set : options.bargeIn === true;
  }

  get level(): number {
    return this.input.level;
  }

  private set(phase: VoicePhase) {
    if (this.phase === "speaking" && phase !== "speaking") this.input.monitor?.(false);
    if (this.overhearing && phase !== "waiting" && phase !== "sending") {
      // Leaving the agent's turn: what was being overheard goes.
      this.overhearing = false;
      this.listening++;
      this.input.cancel();
    }
    const changed = phase !== this.phase;
    this.phase = phase;
    if (changed) this.options.onPhase?.(phase);
    this.onChange?.();
  }

  /** The agent works on the turn; with `overhear` the line listens meanwhile. */
  private wait() {
    if (this.phase === "waiting" && this.overhearing) return;
    this.set("waiting");
    if (!this.options.overhear || this.ended) return;
    this.overhearing = true;
    this.heard = false;
    const attempt = ++this.listening;
    this.options.words?.begin();
    void this.startInput().then((ok) => {
      if (ok || attempt !== this.listening) return;
      this.overhearing = false;
      this.host.toast(this.problem ?? VoiceMode.micNotice, true);
    });
  }

  /** Why the microphone failed, or how it listens in a lesser way; undefined while all is well. */
  get problem(): string | undefined {
    return this.input.problem;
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

  start() {
    this.speaker.onFinish = () => this.spoke();
    if (this.options.continuous) {
      const list = this.host.state().messages[chat.key(this.topic)] ?? [];
      this.since = list.reduce((newest, m) => Math.max(newest, m.ts), 0) || Date.now();
    }
    this.listen();
  }

  /** What arrived and waits to be read: while muted, the count the line shows. */
  get waiting(): number {
    return this.queue.length;
  }

  /** Muted, nothing is heard or sent, and replies wait to be read on unmute; what was being read is read again then. */
  setMuted(on: boolean) {
    if (this.ended || on === (this.phase === "muted")) return;
    if (on) {
      this.listening++;
      this.input.cancel();
      if (this.phase === "speaking" && this.reading) this.queue.unshift(this.reading);
      this.reading = undefined;
      this.speaker.stop();
      this.set("muted");
      return;
    }
    if (this.queue.length) return this.readNext();
    this.afterReading();
  }

  /** Reads the last reply again, unless the owner is speaking. */
  repeat() {
    if (this.ended || !this.last || this.phase === "muted" || this.phase === "needsScreen" || (this.phase === "listening" && this.heard)) return;
    this.listening++;
    this.input.cancel();
    this.speaker.stop();
    this.queue.unshift({ ...this.last, ...(this.last.kind === "reply" ? { unprompted: false } : {}) });
    this.readNext();
  }

  end() {
    this.ended = true;
    this.overhearing = false;
    this.options.words?.close();
    this.listening++;
    this.input.onHeard = this.input.onEnded = undefined;
    this.input.close();
    this.speaker.onFinish = undefined;
    this.speaker.stop();
  }

  private listen() {
    // An open line reads what waited while the owner spoke.
    if (this.options.continuous && this.queue.length) return this.readNext();
    this.heard = false;
    this.set("listening");
    const attempt = ++this.listening;
    this.options.words?.begin();
    void this.startInput().then((ok) => {
      if (ok) this.openWords();
      if (ok || attempt !== this.listening || this.phase !== "listening") return;
      this.set("paused");
      this.host.toast(this.problem ?? VoiceMode.micNotice, true);
    });
  }

  /** Word recognition opens once, on the microphone's own track. */
  private openWords() {
    if (this.wordsOpened || !this.options.words) return;
    this.wordsOpened = true;
    void this.options.words.open(this.input.track).then(() => this.onChange?.());
  }

  private speechBegan() {
    if (this.phase !== "listening" && !(this.phase === "waiting" && this.overhearing)) return;
    this.heard = true;
    this.onChange?.();
  }

  /** Sends what was said so far without waiting for a pause. */
  sendNow() {
    if (this.phase !== "listening" || this.input.elapsed < Recorder.minDuration) return;
    this.send();
  }

  private send() {
    const overheard = this.phase === "waiting" && this.overhearing;
    if (this.phase !== "listening" && !overheard) return;
    // Recorded while the agent works: it goes on working, so the turn's clock stays.
    this.overhearing = false;
    const short = this.input.elapsed <= VoiceMode.wordSeconds;
    this.set("sending");
    const resume = () => (overheard ? this.wait() : this.afterReading());
    void this.input.finish().then(async (note) => {
      // A short utterance may be a word that always works: it is handled here and never sent.
      const { words, transcribe, intercept } = this.options;
      let said = "";
      let transcribed = false;
      if (intercept && !this.ended) {
        if (words?.available) said = await words.take(note && short ? undefined : 0);
        else if (transcribe && note && short) {
          said = ((await transcribe(note).catch(() => undefined)) ?? "").trim();
          transcribed = !!said;
        }
        if (note && short && said && !this.ended && intercept(said)) {
          if (this.phase === "sending") {
            resume();
            this.update();
          }
          return;
        }
      }
      // What was said is sent even if voice mode ended while the recording closed; once the server transcribed it, as that text.
      const clientId = !note ? undefined : transcribed && this.host.sendText ? this.host.sendText(this.topic, said) : this.host.sendVoice(this.topic, note);
      if (this.ended) return;
      if (!clientId) return overheard ? this.wait() : this.listen();
      this.turn.sent(clientId, this.options.continuous);
      this.sentAt = Date.now();
      if (!this.options.continuous) this.queue = [];
      this.wait();
      this.update();
    });
  }

  /**
   * An agent needs the owner: read at once, after a tone, but never over the
   * owner (it waits for the end of what they are saying); it cuts in on a
   * reply being read, which is read again after it.
   */
  announce(id: string, text: string) {
    if (this.ended) return;
    const notice: Reading = { kind: "notice", id, text, priority: true };
    const after = this.queue.findIndex((r) => !(r.kind === "notice" && r.priority));
    const place = (r: Reading) => this.queue.splice(after < 0 ? this.queue.length : after, 0, r);
    if (this.phase === "speaking") {
      if (this.reading?.kind === "notice") return void place(notice);
      if (this.reading) this.queue.unshift(this.reading);
      this.queue.unshift(notice);
      this.reading = undefined;
      this.listening++;
      this.speaker.stop();
      return this.readNext();
    }
    place(notice);
    if (this.phase === "muted") return this.onChange?.();
    if ((this.phase === "listening" && !this.heard) || (this.phase === "waiting" && !(this.overhearing && this.heard)) || this.phase === "paused") {
      this.listening++;
      if (this.phase === "listening") this.input.cancel();
      this.readNext();
    }
    // The owner is speaking, or what they said is on its way: read once it is.
  }

  /** Reads `text` now, in answer to what the owner just said: a read-back, or which approvals wait. */
  say(id: string, text: string) {
    if (this.ended || this.phase === "muted") return;
    this.queue.unshift({ kind: "notice", id, text });
    this.reading = undefined;
    this.listening++;
    if (this.phase === "listening") this.input.cancel();
    this.speaker.stop();
    this.readNext();
  }

  /** Skip: what is being read, or about to be after its tone, goes; the next reading follows, else the line listens. */
  skip() {
    if (this.phase !== "speaking") return;
    // Bumped first, so a reading still waiting on its tone never starts.
    this.listening++;
    this.speaker.stop();
    this.spoke();
  }

  /** Stops what is being read, or about to be after its tone, as "stop" does: the line listens, or waits on the agent. */
  stopReading() {
    if (this.phase !== "speaking") return;
    const reading = this.reading;
    this.reading = undefined;
    this.listening++;
    this.speaker.stop();
    if (reading) this.options.onRead?.(reading.kind === "reply" ? reading.message.id : reading.id);
    if (this.options.continuous) this.queue = this.queue.filter((r) => r.kind === "notice" && r.priority);
    if (this.queue.length) this.readNext();
    else this.afterReading();
  }

  /** Called after every frame: reads the agent's new replies to the last note, says when it was refused, and listens again once the agent is done. */
  update() {
    if (this.ended) return;
    const state = this.host.state();
    const agent = this.topic ? state.topics[this.topic]?.state : undefined;
    if (agent === "running") this.turn.sawRunning = true;
    const muted = this.phase === "muted";
    if (agent === "approval" && this.phase !== "needsScreen" && !muted) return this.takeScreen("voice-approval", "The agent needs your approval in its terminal.");
    // Answered on screen: the agent works on.
    if (this.phase === "needsScreen" && agent === "running") this.wait();
    if (this.turn.refused(state, this.topic)) this.queue = [{ kind: "notice", id: `voice-refused-${this.turn.note}`, text: VoiceMode.refusedNotice }];
    for (const message of this.turn.replies(state, this.topic)) {
      if (message.format === "question" && !muted) return this.takeScreen(message.id, "The agent has a question for you on screen.");
      this.queue.push({ kind: "reply", message });
    }
    if (this.options.continuous) for (const message of this.turn.arrived(state, this.topic, this.since)) this.queue.push({ kind: "reply", message, unprompted: true });
    if (muted) return this.onChange?.();
    if (this.queue.length) {
      // Overheard while the agent works: the owner finishes first.
      if (this.phase === "waiting" && this.overhearing && this.heard) return this.onChange?.();
      if (this.phase === "waiting" || this.phase === "sending") this.readNext();
      else if (this.phase === "listening" && !this.heard) {
        // A reply that came after the agent went quiet: read before the owner speaks.
        this.listening++;
        this.input.cancel();
        this.readNext();
      } else if (this.phase !== "speaking" && !this.options.continuous) this.queue = []; // The owner is talking, or the screen has them: the reply stays on screen.
      return;
    }
    if (this.phase === "waiting" && this.turn.sawRunning && agent && agent !== "running" && agent !== "starting") this.listen();
  }

  private takeScreen(id: string, text: string) {
    this.queue = [];
    this.listening++;
    this.input.cancel();
    this.set("needsScreen");
    this.speaker.speakText(id, this.topic, text);
    this.read.push(id);
  }

  private readNext() {
    while (this.queue.length) {
      const next = this.queue.shift()!;
      let text: string | undefined;
      if (next.kind === "reply") {
        text = chat.spokenText(this.host.state(), next.message);
        if (this.options.spoken) text = this.options.spoken(next.message, text);
        if (!text.trim()) continue;
      }
      this.reading = this.last = next;
      this.set("speaking");
      const attempt = ++this.listening;
      const say = () => {
        if (this.ended || attempt !== this.listening || this.phase !== "speaking") return;
        if (next.kind === "notice") this.speaker.speakText(next.id, this.topic, next.text);
        else if (this.options.spoken) this.speaker.speakText(next.message.id, this.topic, text!, text!);
        else this.speaker.speak(next.message, text!);
        this.read.push(next.kind === "reply" ? next.message.id : next.id);
        if (this.bargeIn) this.input.monitor?.(true);
      };
      // A reply nobody asked for, and an agent that needs the owner, come after a tone.
      const tone = next.kind === "reply" ? next.unprompted : next.priority;
      if (tone && this.options.earcon) {
        // The owner may speak over the tone, as over the reading: "skip" then cancels what was about to be read.
        if (this.bargeIn) this.input.monitor?.(true);
        void this.options.earcon().catch(() => {}).then(say);
      } else say();
      return;
    }
    this.reading = undefined;
    this.afterReading();
  }

  /** The owner spoke over the reader: it stops, and their turn goes on. */
  private bargedIn() {
    if (this.phase !== "speaking") return;
    if (!this.options.continuous) this.queue = [];
    const reading = this.reading;
    this.reading = undefined;
    this.listening++;
    this.speaker.stop();
    if (reading) this.options.onRead?.(reading.kind === "reply" ? reading.message.id : reading.id);
    this.heard = true;
    this.options.words?.begin(true);
    this.set("listening");
  }

  /** A reading ended: the next reply, or listen again unless the agent works on. */
  private spoke() {
    if (this.phase !== "speaking") return;
    const reading = this.reading;
    this.reading = undefined;
    if (reading) this.options.onRead?.(reading.kind === "reply" ? reading.message.id : reading.id);
    if (this.queue.length) this.readNext();
    else this.afterReading();
  }

  private afterReading() {
    const agent = this.topic ? this.host.state().topics[this.topic]?.state : undefined;
    if (agent === "running") this.wait();
    else this.listen();
  }
}

/**
 * The microphone level against the room's own, learned while nobody speaks:
 * speech starts when the level stays up, and ends after a quiet stretch.
 */
export class LevelGate {
  /** Levels are 0 at -50 dB and 1 at 0 dB, so 0.1 is 5 dB. */
  static readonly speechMargin = 0.2;
  static readonly silenceMargin = 0.1;
  static readonly endSilence = 1.4;
  heardAt?: number;
  private floor?: number;
  private loudSince?: number;
  private quietSince?: number;

  /** `time` in seconds. */
  feed(level: number, time: number): "heard" | "ended" | undefined {
    if (this.floor === undefined) {
      this.floor = level;
      return undefined;
    }
    const floor = this.floor;
    if (this.heardAt === undefined) {
      if (level > Math.max(floor + LevelGate.speechMargin, 0.3)) {
        this.loudSince ??= time;
        if (time - this.loudSince > 0.25) {
          this.heardAt = time;
          return "heard";
        }
      } else {
        this.loudSince = undefined;
        // Follow the room slowly; brief noises barely move it.
        this.floor = level < floor ? floor * 0.7 + level * 0.3 : floor * 0.97 + level * 0.03;
      }
      return undefined;
    }
    if (level < floor + LevelGate.silenceMargin) {
      this.quietSince ??= time;
      if (time - this.quietSince > LevelGate.endSilence) return "ended";
    } else {
      this.quietSince = undefined;
    }
    return undefined;
  }
}

/** Voice notes recorded as outside voice mode, with the level detector telling when the owner speaks and stops. */
export class LevelListener implements VoiceInput {
  static readonly idleRestart = 60;
  readonly recorder = new Recorder();
  onHeard?: () => void;
  onEnded?: () => void;
  onChange?: () => void;
  private timer?: ReturnType<typeof setInterval>;
  private gate = new LevelGate();
  private since = 0;

  constructor() {
    this.recorder.onChange = () => this.onChange?.();
  }

  get level() {
    return this.recorder.level;
  }

  get elapsed() {
    return this.recorder.elapsed;
  }

  get problem() {
    return this.recorder.problem;
  }

  async start(): Promise<boolean> {
    clearInterval(this.timer);
    if (this.recorder.active) await this.recorder.finish(true);
    this.gate = new LevelGate();
    this.since = performance.now();
    if (!(await this.recorder.start())) return false;
    this.timer = setInterval(() => this.watch(), 100);
    return true;
  }

  finish(): Promise<VoiceNote | undefined> {
    clearInterval(this.timer);
    return this.recorder.finish();
  }

  cancel() {
    clearInterval(this.timer);
    void this.recorder.finish(true);
  }

  close() {
    this.cancel();
  }

  private watch() {
    if (!this.recorder.active) return;
    const now = (performance.now() - this.since) / 1000;
    const event = this.gate.feed(this.recorder.level, now);
    if (event === "heard") this.onHeard?.();
    if (event === "ended") return this.end();
    if (this.gate.heardAt !== undefined) {
      if (now - this.gate.heardAt > VoiceMode.longestTurn) this.end();
    } else if (now > LevelListener.idleRestart) {
      // A long silence restarts the recording so it never grows large.
      void this.start();
    }
  }

  private end() {
    clearInterval(this.timer);
    this.onEnded?.();
  }
}
