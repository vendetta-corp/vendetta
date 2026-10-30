// Plays agents' alert sounds with Web Audio, synthesized here, so they sound
// even with notifications muted. Browsers let a page start audio only after a
// gesture, so the first tap or key press anywhere unlocks it.
import { type AlertSound, type Note, alertNotes } from "../kit/alerts";

type Context = AudioContext;

export class AlertPlayer {
  private context?: Context;
  private unlocked = false;

  /** Unlocks audio on the first gesture; later ones do nothing. */
  listen() {
    if (typeof window === "undefined") return;
    const unlock = () => {
      this.unlock();
      if (this.unlocked) for (const type of ["pointerdown", "keydown", "touchend"]) window.removeEventListener(type, unlock, true);
    };
    for (const type of ["pointerdown", "keydown", "touchend"]) window.addEventListener(type, unlock, true);
  }

  private audio(): Context | undefined {
    if (this.context) return this.context;
    const Audio = typeof window === "undefined" ? undefined : (window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext);
    if (!Audio) return undefined;
    try {
      this.context = new Audio();
    } catch {
      return undefined;
    }
    return this.context;
  }

  /** Starts the audio context inside a gesture; Safari also wants a sound played then. */
  unlock() {
    const context = this.audio();
    if (!context) return;
    if (context.state === "suspended") void context.resume().catch(() => {});
    if (!this.unlocked) {
      try {
        const silence = context.createBufferSource();
        silence.buffer = context.createBuffer(1, 1, 22050);
        silence.connect(context.destination);
        silence.start();
      } catch {
        // Nothing to unlock with; a later gesture tries again.
      }
    }
    this.unlocked = context.state === "running" || this.unlocked;
  }

  /** Plays a sound now; silently nothing when the browser has no audio for the page yet. */
  play(sound: AlertSound) {
    const context = this.audio();
    if (!context) return;
    if (context.state === "suspended") void context.resume().catch(() => {});
    const start = context.currentTime + 0.03;
    const out = context.createGain();
    out.gain.value = 0.9;
    // A compressor keeps overlapping notes from clipping.
    const limiter = context.createDynamicsCompressor();
    out.connect(limiter);
    limiter.connect(context.destination);
    for (const note of alertNotes(sound)) this.note(context, out, start, note);
  }

  private note(context: Context, out: AudioNode, start: number, note: Note) {
    const begin = start + note.at;
    const end = begin + note.length;
    for (const [ratio, level] of [[1, 1] as [number, number], ...(note.partials ?? [])]) {
      const oscillator = context.createOscillator();
      oscillator.type = note.wave;
      oscillator.frequency.value = note.freq * ratio;
      const gain = context.createGain();
      const peak = note.gain * level;
      gain.gain.setValueAtTime(0.0001, begin);
      if (note.shape === "beep") {
        gain.gain.linearRampToValueAtTime(peak, begin + 0.008);
        gain.gain.setValueAtTime(peak, end - 0.02);
        gain.gain.linearRampToValueAtTime(0.0001, end);
      } else {
        // Struck: a quick attack, then it rings out; higher partials fade sooner.
        gain.gain.linearRampToValueAtTime(peak, begin + 0.006);
        gain.gain.exponentialRampToValueAtTime(0.0001, begin + note.length / Math.sqrt(ratio));
      }
      oscillator.connect(gain);
      gain.connect(out);
      oscillator.start(begin);
      oscillator.stop(end + 0.05);
    }
  }
}
