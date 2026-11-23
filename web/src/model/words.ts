// Command mode's words that always work, matched on this device from a whole
// short utterance, and which approval "allow" or "deny" answers.

export type Word = "mute" | "unmute" | "repeat" | "stop" | "end" | "cancel" | "allow" | "deny";

/** A word, and for allow and deny the rest of what was said: the agent it names, if any. */
export interface Heard {
  word: Word;
  rest: string;
}

/** Each word and what else may be said for it. */
const FORMS: [Word, string[]][] = [
  ["unmute", ["unmute", "un mute", "unmute yourself", "unmute please"]],
  ["mute", ["mute", "mute it", "mute please", "be quiet", "quiet"]],
  ["repeat", ["repeat", "repeat that", "say again", "say that again", "again", "come again"]],
  ["stop", ["stop", "stop it", "stop that", "stop talking", "stop please", "skip"]],
  ["end", ["end", "end it", "end command mode", "hang up", "goodbye", "bye"]],
  ["cancel", ["cancel", "cancel that", "cancel it", "don't", "do not", "wait", "no wait", "never mind", "nevermind"]],
  ["allow", ["allow", "allow it", "allow once", "approve", "approve it", "yes allow", "allowed"]],
  ["deny", ["deny", "deny it", "refuse", "reject", "denied"]],
];

/** What was said, lower case, without punctuation or fillers at its edges. */
export function normalize(text: string): string {
  return text
    .toLowerCase()
    .replace(/[’']/g, "'")
    .replace(/[^\p{L}\p{N}' ]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^(?:(?:ok|okay|um|uh|hey|please|so)\s+)+/, "")
    .replace(/(?:\s+(?:please|thanks|thank you|now))+$/, "");
}

/** The longest utterance a word may be, in words: longer ones are prompts for the Master. */
export const WORD_LIMIT = 6;

/**
 * A word that always works, when the whole utterance is one: "mute", "stop
 * please", "allow release notes". Anything else, "what's new" included, is for
 * the Master.
 */
export function matchWord(text: string): Heard | undefined {
  const said = normalize(text);
  if (!said || said.split(" ").length > WORD_LIMIT) return undefined;
  for (const [word, forms] of FORMS) if (forms.includes(said)) return { word, rest: "" };
  // "allow release notes", "deny for deploy staging": the agent named after the word.
  const named = /^(allow|approve|deny|refuse|reject)\s+(?:it\s+)?(?:for\s+|to\s+)?(.+)$/.exec(said);
  if (named) return { word: named[1] === "allow" || named[1] === "approve" ? "allow" : "deny", rest: named[2] };
  return undefined;
}

/** An approval the owner can answer: its chat, its message, and its agent's title. */
export interface Waiting {
  topic: string;
  message: string;
  title: string;
}

export type Subject<T extends Waiting> = { kind: "one"; card: T } | { kind: "none" } | { kind: "ambiguous"; cards: T[] };

/**
 * Which approval "allow" or "deny" answers: one the owner named by its agent's
 * title; else the open agent column's; else the only one. With several and none
 * of those, it is ambiguous: nothing is answered. `cards` newest first.
 */
export function approvalSubject<T extends Waiting>(cards: T[], lookingAt: string | undefined, named = ""): Subject<T> {
  if (!cards.length) return { kind: "none" };
  const name = normalize(named);
  if (name) {
    const matches = cards.filter((card) => {
      const title = normalize(card.title);
      return title === name || title.includes(name) || name.includes(title);
    });
    if (matches.length === 1) return { kind: "one", card: matches[0] };
    return { kind: "ambiguous", cards: matches.length ? matches : cards };
  }
  const looking = cards.filter((card) => card.topic === lookingAt);
  if (looking.length === 1) return { kind: "one", card: looking[0] };
  if (looking.length > 1) return { kind: "ambiguous", cards: looking };
  if (cards.length === 1) return { kind: "one", card: cards[0] };
  return { kind: "ambiguous", cards };
}

/** What is said when "allow" or "deny" has no single subject. */
export function ambiguousText(cards: Waiting[]): string {
  const titles = cards.map((c) => c.title);
  const list = titles.length <= 2 ? titles.join(" and ") : `${titles.slice(0, -1).join(", ")}, and ${titles.at(-1)}`;
  return `${cards.length} approvals wait: ${list}. Say allow or deny with the agent's name, or open its chat.`;
}

/** A timer's milliseconds: `VENDETTA_TEST.NAME_MS` on the page when a test set it, else `fallback`. */
export function testMs(name: string, fallback: number): number {
  const set = (globalThis as { VENDETTA_TEST?: Record<string, unknown> }).VENDETTA_TEST?.[`${name}_MS`];
  return typeof set === "number" && set >= 0 ? set : fallback;
}

// MARK: Transcriber

interface Alternative {
  transcript: string;
}
interface Result {
  isFinal: boolean;
  0: Alternative;
  length: number;
}
interface ResultEvent {
  resultIndex: number;
  results: ArrayLike<Result>;
}
interface Recognition {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  processLocally?: boolean;
  onresult: ((event: ResultEvent) => void) | null;
  onend: (() => void) | null;
  onerror: ((event: { error: string }) => void) | null;
  start(track?: MediaStreamTrack): void;
  stop(): void;
  abort(): void;
}
interface RecognitionClass {
  new (): Recognition;
  available?(options: { langs: string[]; processLocally: boolean }): Promise<string>;
  install?(options: { langs: string[]; processLocally: boolean }): Promise<boolean>;
}

/**
 * The words the owner says, recognised on this device by the browser's own
 * speech recognition, never a cloud service: it runs for the whole line, and a
 * turn takes what was said since it began. Where the browser cannot recognise
 * on the device, `available` is false and no words are matched.
 */
export class Transcriber {
  available = false;
  /** What is being heard now, for the line. */
  live = "";
  onChange?: () => void;
  /** Each result once the browser settles it, whatever the turn. */
  onFinal?: (text: string) => void;
  private recognition?: Recognition;
  private on = false;
  /** Every result this session, final or not, as the browser numbered them. */
  private results: { text: string; final: boolean }[] = [];
  /** Results before this one belong to an earlier turn. */
  private from = 0;
  private waiters: (() => void)[] = [];

  constructor(private readonly lang = typeof navigator === "undefined" ? "en-US" : navigator.language || "en-US") {}

  private static get engine(): RecognitionClass | undefined {
    const g = globalThis as { SpeechRecognition?: RecognitionClass; webkitSpeechRecognition?: RecognitionClass };
    return g.SpeechRecognition ?? g.webkitSpeechRecognition;
  }

  /** Starts recognising on the device, from the line's own echo-cancelled track where the browser takes one. */
  async open(track?: MediaStreamTrack): Promise<boolean> {
    const Engine = Transcriber.engine;
    if (!Engine) return false;
    const options = { langs: [this.lang], processLocally: true };
    try {
      // Only on-device recognition: the owner's voice never goes to a speech service.
      if (!Engine.available) return false;
      let status = await Engine.available(options);
      if (status === "downloadable" && Engine.install) status = (await Engine.install(options).catch(() => false)) ? "available" : status;
      if (status !== "available") return false;
    } catch {
      return false;
    }
    this.on = true;
    this.available = true;
    this.run(track);
    return true;
  }

  private run(track?: MediaStreamTrack) {
    const Engine = Transcriber.engine;
    if (!this.on || !Engine) return;
    const recognition = new Engine();
    recognition.continuous = true;
    recognition.interimResults = true;
    recognition.lang = this.lang;
    recognition.processLocally = true;
    const base = this.results.length;
    recognition.onresult = (event) => {
      for (let i = event.resultIndex; i < event.results.length; i++) {
        const result = event.results[i];
        const was = this.results[base + i];
        const text = result[0]?.transcript ?? "";
        this.results[base + i] = { text, final: result.isFinal };
        if (result.isFinal && !was?.final) this.onFinal?.(text);
      }
      this.live = this.turnText();
      this.onChange?.();
      if (this.settled()) this.wake();
    };
    recognition.onerror = () => {};
    // Recognition stops on its own after a while: it starts again while the line is open.
    recognition.onend = () => {
      for (const r of this.results) r.final = true;
      this.wake();
      if (this.recognition === recognition) setTimeout(() => this.run(track), 100);
    };
    this.recognition = recognition;
    try {
      if (track) recognition.start(track);
      else recognition.start();
    } catch {
      try {
        recognition.start();
      } catch {
        this.recognition = undefined;
      }
    }
  }

  /** A turn begins: what was heard before is not part of it, but a result still being heard is (speech that barged in). */
  begin(keepCurrent = false) {
    const pending = keepCurrent ? this.results.findIndex((r) => !r.final) : -1;
    this.from = pending >= 0 ? pending : this.results.length;
    this.live = "";
    this.onChange?.();
  }

  private turnText(): string {
    return this.results
      .slice(this.from)
      .map((r) => r?.text ?? "")
      .join(" ")
      .replace(/\s+/g, " ")
      .trim();
  }

  private settled(): boolean {
    return this.results.slice(this.from).every((r) => !r || r.final);
  }

  private wake() {
    const waiters = this.waiters;
    this.waiters = [];
    for (const w of waiters) w();
  }

  /** What was said this turn, once the browser settled it or after `wait` ms; the next turn starts after it. */
  async take(wait = testMs("VOICE_WORDS", 700)): Promise<string> {
    if (!this.available) return "";
    if (!this.settled() || this.results.length <= this.from) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, wait);
        this.waiters.push(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
    const text = this.turnText();
    this.from = this.results.length;
    this.live = "";
    return text;
  }

  close() {
    this.on = false;
    const recognition = this.recognition;
    this.recognition = undefined;
    recognition?.abort();
    this.wake();
  }
}
