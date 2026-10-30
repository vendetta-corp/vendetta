// Agents' alerts: when one sounds, and the notes each of its sounds plays.
import type { Message } from "./models";
import type { AlertSound } from "./wire";

export type { AlertSound };

export const ALERT_SOUNDS: AlertSound[] = ["ping", "chime", "bell", "alarm"];

/** An alert sounds only when it arrives live at most this long after it was raised. */
export const ALERT_WINDOW = 60_000;

export function alertSound(value: unknown): AlertSound | undefined {
  return ALERT_SOUNDS.includes(value as AlertSound) ? (value as AlertSound) : undefined;
}

/**
 * The sound an alert a live event first brings makes: no more than a minute
 * after it was due, a timer's end or else the message's time. Snapshots and
 * history never come here.
 */
export function soundFor(message: Message, now: number): AlertSound | undefined {
  if (message.from !== "agent" || !message.alert || message.history) return undefined;
  const due = message.timer?.endsMs ?? message.ts;
  return now - due <= ALERT_WINDOW ? message.alert : undefined;
}

export const alertLabel: Record<AlertSound, string> = { ping: "Ping", chime: "Chime", bell: "Bell", alarm: "Alarm" };

/** One note: a struck tone that rings out, or a held beep. */
export interface Note {
  /** Seconds from the start. */
  at: number;
  freq: number;
  /** Seconds it sounds, its ring-out included. */
  length: number;
  gain: number;
  wave: "sine" | "triangle";
  shape: "struck" | "beep";
  /** Overtones as [ratio, relative gain], for a bell's or a glass's color. */
  partials?: [number, number][];
}

const C6 = 1046.5;
const E6 = 1318.5;
const G6 = 1568;
const A5 = 880;
const F5 = 698.5;
const B5 = 987.8;

/** A bell's overtones are not harmonic; these give a soft church-bell color. */
const BELL: [number, number][] = [
  [2, 0.45],
  [2.76, 0.28],
  [5.4, 0.1],
];

/**
 * Four sounds, each recognizable at a glance of the ear: a glassy ping, a
 * rising three-note chime, a ding-dong bell, and an insistent alarm that
 * repeats until it has been heard.
 */
export function alertNotes(sound: AlertSound): Note[] {
  switch (sound) {
    case "ping":
      return [{ at: 0, freq: E6, length: 0.6, gain: 0.32, wave: "sine", shape: "struck", partials: [[2, 0.18]] }];
    case "chime":
      return [C6, E6, G6].map((freq, index) => ({ at: index * 0.15, freq, length: 1.3, gain: 0.24, wave: "sine", shape: "struck", partials: [[2, 0.12]] }));
    case "bell":
      return [
        { at: 0, freq: A5, length: 2.2, gain: 0.3, wave: "sine", shape: "struck", partials: BELL },
        { at: 0.6, freq: F5, length: 2.6, gain: 0.3, wave: "sine", shape: "struck", partials: BELL },
      ];
    case "alarm":
      // Three bursts of four quick two-tone beeps.
      return [0, 0.75, 1.5].flatMap((burst) =>
        [0, 1, 2, 3].map((beep): Note => ({ at: burst + beep * 0.13, freq: beep % 2 ? E6 : B5, length: 0.1, gain: 0.34, wave: "triangle", shape: "beep" })),
      );
  }
}

/** How long a sound lasts, in seconds. */
export function alertLength(sound: AlertSound): number {
  return Math.max(...alertNotes(sound).map((note) => note.at + note.length));
}
