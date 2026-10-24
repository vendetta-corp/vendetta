// Reading responses aloud, and hands-free voice mode.
import { speakable } from "../kit/markdown";
import type { AgentState, Message } from "../kit/models";
import { Recorder, type VoiceNote } from "./recorder";
import { narrationCache } from "./storage";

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
  duration?: number;
  rate: number;
  onChange?: () => void;
  onFinish?: () => void;
  narrate?: (text: string) => Promise<Blob | undefined>;
  serverRewrites: () => boolean = () => false;

  private audio?: HTMLAudioElement;
  private url?: string;
  private generation = 0;
  private spoken = "";

  constructor() {
    const saved = Number(localStorage.getItem("muxscope.speechRate"));
    this.rate = Speaker.rates.includes(saved) ? saved : 1;
  }

  private changed() {
    this.onChange?.();
  }

  get seekable(): boolean {
    return !!this.audio;
  }

  isSpeaking(id: string): boolean {
    return this.current?.id === id;
  }

  /** Reads a message's response, without code, tables, or markup. */
  speak(message: Message): boolean {
    const text = speakable(message.text);
    if (!text) return false;
    // A rewriting server reads the reply whole; the browser's voice gets the cleaned-up text.
    const whole = message.text.replaceAll(" ", "\n\n");
    this.speakText(message.id, message.topic, text, this.serverRewrites() ? whole : text);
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
    (async () => {
      let audio = await narrationCache.get(server);
      if (!audio) {
        audio = await this.narrate?.(server);
        if (audio) narrationCache.put(server, audio);
      }
      if (attempt !== this.generation || this.current?.id !== id) return;
      this.loading = false;
      if (audio && (await this.play(audio))) return;
      // The voice service failed: the browser's voice still reads it.
      this.speakOnDevice(text);
    })();
  }

  private async play(blob: Blob): Promise<boolean> {
    const url = URL.createObjectURL(blob);
    const audio = new Audio(url);
    audio.playbackRate = this.rate;
    audio.preservesPitch = true;
    try {
      await audio.play();
    } catch {
      URL.revokeObjectURL(url);
      return false;
    }
    this.audio = audio;
    this.url = url;
    this.paused = false;
    audio.ontimeupdate = () => {
      this.elapsed = audio.currentTime;
      this.duration = Number.isFinite(audio.duration) ? audio.duration : undefined;
      this.progress = this.duration ? audio.currentTime / this.duration : 0;
      this.changed();
    };
    audio.onloadedmetadata = () => {
      this.duration = Number.isFinite(audio.duration) ? audio.duration : undefined;
      this.changed();
    };
    audio.onended = () => {
      if (this.audio !== audio) return;
      this.cleanupAudio();
      this.current = undefined;
      this.progress = 0;
      this.changed();
      this.onFinish?.();
    };
    this.changed();
    return true;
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
    if (this.audio) {
      if (this.paused) this.audio.play().catch(() => {});
      else this.audio.pause();
    } else if (this.paused) speechSynthesis.resume();
    else speechSynthesis.pause();
    this.paused = !this.paused;
    this.changed();
  }

  /** From the start again. */
  replay() {
    if (this.audio) {
      this.audio.currentTime = 0;
      if (this.paused) this.togglePause();
    } else if (this.current) {
      this.speakText(this.current.id, this.current.topic, this.current.text);
    }
  }

  skip(seconds: number) {
    if (!this.audio) return;
    this.audio.currentTime = Math.min(Math.max(0, this.audio.currentTime + seconds), this.audio.duration || 0);
  }

  seek(fraction: number) {
    if (!this.audio || !this.audio.duration) return;
    this.audio.currentTime = this.audio.duration * Math.min(Math.max(fraction, 0), 1);
  }

  cycleRate() {
    const index = Speaker.rates.indexOf(this.rate);
    this.rate = Speaker.rates[(index + 1) % Speaker.rates.length];
    localStorage.setItem("muxscope.speechRate", String(this.rate));
    if (this.audio) this.audio.playbackRate = this.rate;
    else if (this.current && !this.paused) {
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
    if (this.audio) {
      this.audio.onended = null;
      this.audio.ontimeupdate = null;
      this.audio.pause();
    }
    if (this.url) URL.revokeObjectURL(this.url);
    this.audio = undefined;
    this.url = undefined;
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

export type VoicePhase = "listening" | "sending" | "waiting" | "speaking" | "paused" | "needsScreen";

export interface VoiceHost {
  sendVoice(topic: string | undefined, note: VoiceNote): void;
  agentState(topic: string | undefined): AgentState | undefined;
  toast(text: string, error?: boolean): void;
}

/**
 * Hands-free conversation with one agent: listen, send what was said as a voice
 * note, then read the agent's reply aloud and listen again.
 */
export class VoiceMode {
  /** Speech and pauses are judged against the room's own level, learned while nobody speaks. */
  static readonly speechMargin = 0.2;
  static readonly silenceMargin = 0.1;
  static readonly longestTurn = 90;
  static readonly endSilence = 1.4;
  static readonly idleRestart = 60;

  phase: VoicePhase = "listening";
  heard = false;
  readonly recorder = new Recorder();
  onChange?: () => void;

  private timer?: ReturnType<typeof setInterval>;
  private loudSince?: number;
  private quietSince?: number;
  private listeningSince = 0;
  private heardSince = 0;
  private floor?: number;
  private sawRunning = false;

  constructor(
    readonly topic: string | undefined,
    private host: VoiceHost,
    private speaker: Speaker,
  ) {
    this.recorder.onChange = () => this.onChange?.();
  }

  private set(phase: VoicePhase) {
    this.phase = phase;
    this.onChange?.();
  }

  start() {
    this.speaker.onFinish = () => this.spoke();
    this.listen();
  }

  end() {
    clearInterval(this.timer);
    this.recorder.finish(true);
    this.speaker.onFinish = undefined;
    this.speaker.stop();
  }

  private listen() {
    this.heard = false;
    this.loudSince = undefined;
    this.quietSince = undefined;
    this.floor = undefined;
    this.listeningSince = performance.now();
    this.set("listening");
    this.recorder.start().then((ok) => {
      if (!ok) {
        this.set("paused");
        this.host.toast("Allow the microphone to talk to agents.", true);
        return;
      }
      clearInterval(this.timer);
      this.timer = setInterval(() => this.watch(), 100);
    });
  }

  /** Speech starts when the level stays up; it ends after a quiet stretch. */
  private watch() {
    if (this.phase !== "listening" || !this.recorder.active) return;
    const now = performance.now();
    const level = this.recorder.level;
    if (this.floor === undefined) {
      this.floor = level;
      return;
    }
    const floor = this.floor;
    if (!this.heard) {
      if (level > Math.max(floor + VoiceMode.speechMargin, 0.3)) {
        this.loudSince ??= now;
        if (now - this.loudSince > 250) {
          this.heard = true;
          this.heardSince = now;
          this.onChange?.();
        }
      } else {
        this.loudSince = undefined;
        // Follow the room slowly; brief noises barely move it.
        this.floor = level < floor ? floor * 0.7 + level * 0.3 : floor * 0.97 + level * 0.03;
        // A long silence restarts the recording so it never grows large.
        if (now - this.listeningSince > VoiceMode.idleRestart * 1000) {
          this.recorder.finish(true);
          this.listen();
        }
      }
      return;
    }
    if (level < floor + VoiceMode.silenceMargin) {
      this.quietSince ??= now;
      if (now - this.quietSince > VoiceMode.endSilence * 1000) this.send();
    } else {
      this.quietSince = undefined;
    }
    if (now - this.heardSince > VoiceMode.longestTurn * 1000) this.send();
  }

  /** Sends what was said so far without waiting for a pause. */
  sendNow() {
    if (this.phase !== "listening" || this.recorder.elapsed < Recorder.minDuration) return;
    this.send();
  }

  private send() {
    clearInterval(this.timer);
    const note = this.recorder.finish();
    if (!note) {
      this.listen();
      return;
    }
    this.set("sending");
    this.sawRunning = false;
    this.host.sendVoice(this.topic, note);
    this.set("waiting");
  }

  /** Called for every new message; reads the agent's replies to this chat. */
  received(message: Message) {
    if (message.topic !== this.topic || message.from !== "agent" || message.history) return;
    if (message.format === "question") {
      this.speaker.speakText(message.id, this.topic, "The agent has a question for you on screen.");
      this.set("needsScreen");
    } else if (message.format !== "progress") {
      if ((this.phase === "waiting" || this.phase === "speaking") && this.speaker.speak(message)) this.set("speaking");
    }
  }

  /** After a reply, listen again unless the agent is still working. */
  private spoke() {
    if (this.phase !== "speaking") return;
    if (this.host.agentState(this.topic) === "running") this.set("waiting");
    else this.listen();
  }

  /** The agent's state changed; listen again once it stops working and nothing is read. */
  agentState(state: AgentState) {
    if (state === "running") this.sawRunning = true;
    if (state === "approval" && this.phase !== "needsScreen") {
      this.set("needsScreen");
      this.speaker.speakText("voice-approval", this.topic, "The agent needs your approval in its terminal.");
    } else if (this.phase === "waiting" && this.sawRunning && state !== "running") {
      this.listen();
    }
  }
}
