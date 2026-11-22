// Command mode on this device, beside the voice loop: what needs the owner
// (priority cards) is announced as it arrives, words that always work are
// handled here, an approval answered by voice is read back with time to
// cancel, and a soft tick plays while the Master thinks.
import * as chat from "../kit/chatState";
import type { Choice, Message } from "../kit/models";
import { type PriorityCard, announcement, priorityCards, readBack } from "./priority";
import type { VoiceMode, VoicePhase } from "./speech";
import { type Heard, Transcriber, ambiguousText, approvalSubject, matchWord, testMs } from "./words";

export interface CommandHost {
  state(): chat.ChatState;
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
  readonly words = new Transcriber();
  readonly ticker = new Ticker();
  pending?: PendingAnswer;
  /** Cards already shown when they were first seen: spoken only when new. */
  private announced = new Set<string>();
  /** Stop silenced the tick until the Master's next turn. */
  private hushed = false;
  private countdown?: ReturnType<typeof setInterval>;
  private closed = false;

  constructor(private host: CommandHost) {
    this.words.onFinal = (text) => this.heardWhileMuted(text);
    this.words.onChange = () => host.changed();
  }

  /** Every card the feed covers, newest first. */
  cards(): PriorityCard[] {
    return priorityCards(this.host.state());
  }

  /** Approval cards, newest first. */
  approvals(): PriorityCard[] {
    return this.cards().filter((c) => c.kind === "approval");
  }

  /** Cards older than the newest message there was when the line opened, as history brings them, are shown, never announced. */
  private since = 0;

  /** What waits when the line opens is shown, never announced. */
  start() {
    for (const list of Object.values(this.host.state().messages)) for (const m of list) if (m.ts > this.since) this.since = m.ts;
    for (const card of this.cards()) this.announced.add(card.message);
  }

  /** After every frame: new cards are announced; an answer whose card went (answered elsewhere) is dropped. */
  update() {
    if (this.closed) return;
    const cards = this.cards();
    const voice = this.host.voice();
    for (const card of [...cards].reverse()) {
      if (this.announced.has(card.message)) continue;
      this.announced.add(card.message);
      if (card.ts <= this.since) continue;
      voice?.announce(`priority-${card.message}`, announcement(card));
    }
    if (this.pending && !cards.some((c) => c.message === this.pending!.card.message)) this.clearPending();
  }

  /** The voice loop's phase: the tick plays while the Master thinks, until the first word is read or Stop. */
  onPhase(phase: VoicePhase) {
    if (phase === "sending" || phase === "waiting") {
      if (!this.hushed) this.ticker.start();
    } else {
      this.hushed = false;
      this.ticker.stop();
    }
  }

  /** Stop ended the Master's turn: the tick stops with it. */
  hush() {
    this.hushed = true;
    this.ticker.stop();
  }

  /** A reading ended: a read-back's countdown starts. */
  onRead(id: string) {
    if (this.pending?.readId === id && this.pending.reading) {
      this.pending = { ...this.pending, reading: false };
      this.host.changed();
    }
  }

  /** A short utterance: true when it was a word that always works, handled here. */
  intercept(text: string): boolean {
    const heard = matchWord(text);
    if (!heard) return false;
    this.handle(heard);
    return true;
  }

  private handle({ word, rest }: Heard) {
    const voice = this.host.voice();
    switch (word) {
      case "mute":
        return voice?.setMuted(true);
      case "unmute":
        return voice?.setMuted(false);
      case "repeat":
        return voice?.repeat();
      case "stop":
        voice?.stopReading();
        if (this.host.masterRunning()) {
          this.hush();
          this.host.stopMaster();
        }
        return;
      case "end":
        return this.host.leave();
      case "cancel":
        if (this.pending) return this.cancel(true);
        return voice?.say("nothing-to-cancel", "Nothing to cancel.");
      case "allow":
      case "deny":
        return this.byVoice(word === "allow", rest);
    }
  }

  /** "allow" or "deny": the subject's answer is read back and goes after the cancel window; never an ambiguous one. */
  private byVoice(allow: boolean, named: string) {
    const voice = this.host.voice();
    const subject = approvalSubject(this.approvals(), this.host.lookingAt(), named);
    if (subject.kind === "none") return voice?.say("no-approval", "No approval waits.");
    if (subject.kind === "ambiguous") return voice?.say(`ambiguous-${Date.now()}`, ambiguousText(subject.cards));
    const card = subject.card;
    if (!(allow ? card.allow : card.deny)) return voice?.say("no-answer", `${card.title}'s dialog has no ${allow ? "allow" : "deny"} button.`);
    const readId = `readback-${card.message}-${Date.now()}`;
    this.clearPending();
    const total = testMs("APPROVAL_CANCEL", CommandLine.cancelMs);
    this.pending = { card, allow, left: total, total, reading: !!voice, readId };
    voice?.say(readId, readBack(card, allow));
    this.runCountdown();
    this.host.changed();
  }

  private runCountdown() {
    clearInterval(this.countdown);
    let last = performance.now();
    this.countdown = setInterval(() => {
      const now = performance.now();
      const step = now - last;
      last = now;
      const pending = this.pending;
      if (!pending) return clearInterval(this.countdown);
      const voice = this.host.voice();
      // The owner is speaking, or what they said is being matched: the answer waits for it.
      const held = pending.reading || (voice && (voice.phase === "sending" || (voice.heard && (voice.phase === "listening" || voice.phase === "waiting"))));
      if (held) return;
      const left = Math.max(0, pending.left - step);
      if (left <= 0) return this.send(pending);
      this.pending = { ...pending, left };
      this.host.changed();
    }, 100);
  }

  /** The card's own button, pressed from this device. */
  answer(card: PriorityCard, allow: boolean): boolean {
    const button = allow ? card.allow : card.deny;
    const message = chat.find(this.host.state(), card.topic, card.message);
    if (!button || !message) return false;
    return this.host.press(button, message);
  }

  private send(pending: PendingAnswer) {
    this.clearPending();
    this.answer(pending.card, pending.allow);
  }

  /** Stops the answer on its way; by voice, it says so. */
  cancel(spoken = false) {
    const pending = this.pending;
    if (!pending) return;
    this.clearPending();
    const voice = this.host.voice();
    if (pending.reading) voice?.stopReading();
    if (spoken) voice?.say("cancelled", `Cancelled. ${pending.card.title} still waits.`);
  }

  private clearPending() {
    clearInterval(this.countdown);
    this.countdown = undefined;
    if (!this.pending) return;
    this.pending = undefined;
    this.host.changed();
  }

  /** Muted, nothing is sent, but "unmute" said on its own still lifts it. */
  private heardWhileMuted(text: string) {
    const voice = this.host.voice();
    if (voice?.phase === "muted" && matchWord(text)?.word === "unmute") voice.setMuted(false);
  }

  close() {
    this.closed = true;
    clearInterval(this.countdown);
    this.pending = undefined;
    this.ticker.close();
    this.words.close();
  }
}
