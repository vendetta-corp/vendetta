// Voice notes: how long one may be, what to say as it nears that, and the
// owner's notes this browser keeps until Muxscope accepts them.

/** How long a voice note may be until the server says otherwise. */
export const DEFAULT_VOICE_MAX_SECONDS = 300;

/** The time left shows once this much remains. */
export const TIME_LEFT_FROM = 60;

/** Kept notes: the newest this many, none older than this. */
export const KEPT_VOICE_COUNT = 20;
export const KEPT_VOICE_AGE_MS = 7 * 24 * 3600 * 1000;

/** A usable limit in seconds: a whole number of at least one, else the default. */
export function voiceLimit(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 1 ? Math.floor(value) : DEFAULT_VOICE_MAX_SECONDS;
}

/** Whole seconds left before the limit while a minute or less remains; otherwise none. */
export function timeLeft(elapsed: number, limit: number): number | undefined {
  const left = limit - elapsed;
  return left <= TIME_LEFT_FROM ? Math.max(0, Math.ceil(left)) : undefined;
}

/** An owner's voice note kept on this device until Muxscope accepts it or the owner discards it. */
export interface KeptVoice {
  /** The send's client ID. */
  clientId: string;
  /** Its message, once Muxscope has it. */
  message?: string;
  /** Its attachments' blob IDs: `local-…` until the server names them. */
  blobs: string[];
  /** Its chat; none for the root chat. */
  topic?: string;
  /** When it was recorded, in ms. */
  at: number;
}

/** The kept notes within the bounds, in the order given (oldest first), and those to forget. */
export function boundKept(kept: readonly KeptVoice[], now: number): { kept: KeptVoice[]; dropped: KeptVoice[] } {
  // Newest first; of two at the same moment, the one kept later.
  const newest = kept.map((note, index) => ({ note, index })).sort((a, b) => b.note.at - a.note.at || b.index - a.index);
  const keep = new Set(newest.filter(({ note }, rank) => rank < KEPT_VOICE_COUNT && now - note.at <= KEPT_VOICE_AGE_MS).map(({ note }) => note));
  return { kept: kept.filter((note) => keep.has(note)), dropped: kept.filter((note) => !keep.has(note)) };
}
