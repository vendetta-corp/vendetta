// Command mode on this device, beside the voice loop: what needs the owner
// (priority cards) is announced as it arrives, words that always work are
// handled here, an approval answered by voice is read back with time to
// cancel, and a soft tick plays while the Master thinks. What the line does
// is the kit's (crates/kit/src/command_line.rs); this runs its timers and
// does what it says.
import * as chat from "../kit/chatState";
import { KIT } from "../kit/constants";
import type { Choice, Message } from "../kit/models";
import * as kit from "../kit/rust";
import { type PriorityCard, priorityCards, priorityCardsJson } from "./priority";
import type { VoiceMode, VoicePhase } from "./speech";
import { Transcriber, testMs } from "./words";

export interface CommandHost {
  state(): chat.ChatState;
  /** The hosts out of reach (`awayHosts`). */
  away(): string;
  voice(): VoiceMode | undefined;
  /** The chat open beside the Master. */
  lookingAt(): string | undefined;
  press(button: Choice, message: Message): boolean;
  /** Ends the Master's turn, as Stop does. */
  stopMaster(): void;
  masterRunning(): boolean;
  leave(): void;
  changed(): void;
}

/** An answer by voice on its way: read back, then sent once `left` ms pass while nothing holds it. */
export interface PendingAnswer {
  card: PriorityCard;
  allow: boolean;
  /** Milliseconds left before it goes, of `total`. */
  left: number;
  total: number;
  /** The read-back is being read: the countdown starts after it. */
  reading: boolean;
  readId: string;
}

/** What the kit's line says to do. */
type Action =
  | { kind: "announce" | "say"; id: string; text: string }
  | { kind: "mute"; on: boolean }
  | { kind: "repeat" | "stopReading" | "stopMaster" | "leave" }
  | { kind: "show"; topic: string; message: string }
  | { kind: "press"; topic: string; message: string; button: Choice }
  | { kind: "tick"; on: boolean };

/** A quiet tick every few seconds while the Master thinks, from WebAudio. */
export class Ticker {
  static readonly frequency = 1320;
  private timer?: ReturnType<typeof setInterval>;
  private context?: AudioContext;

  get running(): boolean {
    return this.timer !== undefined;
  }

  start() {
    if (this.timer !== undefined || typeof AudioContext === "undefined") return;
    this.timer = setInterval(() => this.tick(), testMs("COMMAND_TICK", 2500));
  }

  private tick() {
    try {
      this.context ??= new AudioContext();
      const context = this.context;
      if (context.state === "suspended") void context.resume().catch(() => {});
      const at = context.currentTime;
      const gain = context.createGain();
      gain.connect(context.destination);
      gain.gain.setValueAtTime(0.0001, at);
      gain.gain.exponentialRampToValueAtTime(0.035, at + 0.005);
      gain.gain.exponentialRampToValueAtTime(0.0001, at + 0.05);
      const tone = context.createOscillator();
      tone.frequency.value = Ticker.frequency;
      tone.connect(gain);
      tone.start(at);
      tone.stop(at + 0.06);
    } catch {
      // No sound: thinking still shows on the line.
    }
  }

  stop() {
    clearInterval(this.timer);
    this.timer = undefined;
  }

  close() {
    this.stop();
    void this.context?.close().catch(() => {});
    this.context = undefined;
  }
}

export class CommandLine {
  static readonly cancelMs = 3000;
  /** How long before the page notices speech its first word may have begun. */
  static readonly speechLagMs = 500;
  readonly words = new Transcriber();
  readonly ticker = new Ticker();
  pending?: PendingAnswer;
  /** The newest card not set aside, by message; none while every card waits aside, back on the call. */
  shownCard?: string;
  /** The card called to the screen and not yet brought there, by message: new each time. */
  called?: { message: string };
  /** The requests a word or a key may answer, by message: what the screen shows of them. */
  inSight: () => string[] = () => [];
  private readonly line = new kit.CommandLine(testMs("APPROVAL_CANCEL", CommandLine.cancelMs), testMs("SPEECH_LAG", CommandLine.speechLagMs));
  private countdown?: ReturnType<typeof setInterval>;
  private noting?: ReturnType<typeof setInterval>;
  private closed = false;

  constructor(private host: CommandHost) {
    this.words.onFinal = (text) => this.heardWhileMuted(text);
    this.words.onChange = () => host.changed();
  }

  /** Every card the feed covers, newest first. */
  cards(): PriorityCard[] {
    return priorityCards(this.host.state(), this.host.away());
  }

  /** What waits when the line opens is shown, never announced. */
  start() {
    let since = 0;
    for (const list of Object.values(this.host.state().messages)) for (const m of list) if (m.ts > since) since = m.ts;
    this.line.start(since, priorityCardsJson(this.host.state(), this.host.away()));
    this.note();
    this.noting = setInterval(() => this.note(), KIT.commandNoteMs);
    this.refresh();
  }

  /** Speech is noticed only after its first word: what waited then is kept for it. */
  private note() {
    this.line.note(performance.now(), this.host.lookingAt(), this.inSight());
  }

  /** Back to the call: the cards now waiting step aside until a new one comes. */
  setAside() {
    this.line.setAside();
    this.refresh();
  }

  /** The card called to the screen stands there: the call is spent. */
  brought(called: { message: string }) {
    if (this.called === called) this.called = undefined;
  }

  /** After every frame: new cards are announced; an answer whose card went (answered elsewhere) is dropped. */
  update() {
    if (this.closed) return;
    this.run(this.line.update(priorityCardsJson(this.host.state(), this.host.away())));
  }

  /** The voice loop's phase: the tick plays while the Master thinks, until the first word is read or Stop. */
  onPhase(phase: VoicePhase) {
    this.run(this.line.phase(phase));
  }

  /** Stop ended the Master's turn: the tick stops with it. */
  hush() {
    this.run(this.line.hush());
  }

  /** A reading ended: a read-back's countdown starts, or its answer goes with one nobody heard. */
  onRead(id: string, heard: boolean) {
    this.line.read(id, heard);
    this.refresh();
  }

  /** Speech was noticed in `turn`: its words are for what waited as they began. */
  speechBegan(turn: number) {
    this.line.speechBegan(turn, performance.now(), this.host.lookingAt(), this.inSight());
  }

  /** A short utterance, said in `turn`: true when it was a word that always works, handled here. */
  intercept(text: string, turn: number): boolean {
    const voice = this.host.voice();
    const busy = this.host.masterRunning() || voice?.phase === "sending" || voice?.phase === "waiting";
    const actions = this.line.heard(text, turn, this.host.lookingAt(), busy, this.inSight());
    if (actions === undefined) return false;
    this.run(actions);
    return true;
  }

  /** The card's own button, pressed from this device. */
  answer(card: PriorityCard, allow: boolean): boolean {
    const actions = JSON.parse(this.line.answer(JSON.stringify(card), allow)) as Action[];
    if (!actions.length) return false;
    this.do(actions);
    return true;
  }

  /** The approval "allow" or "deny" would answer, pressed at once where it can be seen, else called to the screen; what to
   * tell the owner when nothing was answered. */
  answerLookedAt(allow: boolean): string | undefined {
    const out = JSON.parse(this.line.answerSubject(allow, this.host.lookingAt(), this.inSight())) as { actions: Action[]; text?: string };
    this.do(out.actions);
    return out.text ?? undefined;
  }

  /** Stops the answer on its way; by voice, it says so. */
  cancel(spoken = false) {
    this.run(this.line.cancel(spoken));
  }

  /** Does what the kit's line says, then shows its state. */
  private run(json: string) {
    this.do(JSON.parse(json) as Action[]);
  }

  private do(actions: Action[]) {
    const voice = this.host.voice();
    for (const action of actions) {
      switch (action.kind) {
        case "announce":
          voice?.announce(action.id, action.text);
          break;
        case "say":
          voice?.say(action.id, action.text);
          break;
        case "mute":
          voice?.setMuted(action.on);
          break;
        case "repeat":
          voice?.repeat();
          break;
        case "stopReading":
          voice?.stopReading();
          break;
        case "stopMaster":
          this.host.stopMaster();
          break;
        case "leave":
          this.host.leave();
          break;
        case "show":
          this.called = { message: action.message };
          this.host.changed();
          break;
        case "press": {
          const message = chat.find(this.host.state(), action.topic, action.message);
          if (message) this.host.press(action.button, message);
          break;
        }
        case "tick":
          if (action.on) this.ticker.start();
          else this.ticker.stop();
          break;
      }
    }
    this.refresh();
  }

  /** The kit's answer on its way, where views read it; its countdown runs while there is one. */
  private refresh() {
    if (this.closed) return;
    const json = this.line.pending();
    const was = this.pending;
    const shown = this.line.shownCard() ?? undefined;
    const moved = shown !== this.shownCard;
    this.shownCard = shown;
    if (json === undefined) {
      this.pending = undefined;
      clearInterval(this.countdown);
      this.countdown = undefined;
    } else {
      const p = JSON.parse(json) as { card: PriorityCard; allow: boolean; leftMs: number; totalMs: number; reading: boolean; readId: string };
      this.pending = { card: p.card, allow: p.allow, left: p.leftMs, total: p.totalMs, reading: p.reading, readId: p.readId };
      if (this.countdown === undefined) this.runCountdown();
    }
    if (was !== this.pending || moved) this.host.changed();
  }

  private runCountdown() {
    let last = performance.now();
    this.countdown = setInterval(() => {
      const now = performance.now();
      const step = now - last;
      last = now;
      const voice = this.host.voice();
      this.run(this.line.step(step, voice?.phase ?? "listening", !!voice?.heard, !!voice?.onWay));
    }, 100);
  }

  /** Muted, nothing is sent, but "unmute" said on its own still lifts it. */
  private heardWhileMuted(text: string) {
    const voice = this.host.voice();
    if (voice?.phase === "muted" && kit.commandUnmutes(text)) voice.setMuted(false);
  }

  close() {
    this.closed = true;
    clearInterval(this.countdown);
    clearInterval(this.noting);
    this.pending = undefined;
    this.line.close();
    this.line.free();
    this.ticker.close();
    this.words.close();
  }
}
