// Streamed videos and audio files: the URLs `media` grants, one per blob and
// reused until near expiry, the players that stream from them, and posters.
import { type MediaGrant, NO_LONGER_KEPT, frameStep, grantFresh, parseMediaResult, refreshDelay, streamFailure } from "../kit/media";
import type { Blob } from "../kit/models";

/** What a request to Vendetta came to, as the store's `request` says. */
export type AskOutcome = { kind: "done"; value: unknown } | { kind: "failed"; message: string } | { kind: "uncertain"; message: string };

export interface GrantSource {
  /** Sends `media {blob}` and waits for its `media_result`. */
  ask(blob: string): Promise<AskOutcome>;
  /** The endpoint the app is paired with, `ws(s)://…`. */
  endpoint(): string | undefined;
  /** The server's lifetime: a new one forgets every URL. */
  epoch(): string;
  online(): boolean;
  now?(): number;
}

/**
 * The URLs this device holds, one per blob: the one held while it has more
 * than five minutes left, else a new one. A blob Vendetta says is gone stays gone.
 */
export class MediaGrants {
  private grants = new Map<string, MediaGrant>();
  private waiting = new Map<string, Promise<MediaGrant>>();
  private scope = "";
  /** How many `media` requests went out: tests read it. */
  asked = 0;

  constructor(private source: GrantSource) {}

  private now() {
    return this.source.now?.() ?? Date.now();
  }

  /** Another server or another lifetime of it: no URL it granted is good now. */
  private checkScope() {
    const scope = `${this.source.endpoint() ?? ""}\n${this.source.epoch()}`;
    if (scope !== this.scope) {
      this.scope = scope;
      this.grants.clear();
    }
  }

  /** The grant held for a blob, without asking. */
  held(blob: string): MediaGrant | undefined {
    this.checkScope();
    const grant = this.grants.get(blob);
    if (grant?.kind === "url" && !grantFresh(grant, this.now())) return undefined;
    return grant;
  }

  /** A URL to stream a blob from; `fresh` asks again regardless, as after a refused URL. */
  grant(blob: string, fresh = false): Promise<MediaGrant> {
    this.checkScope();
    const held = this.grants.get(blob);
    if (held?.kind === "gone") return Promise.resolve(held);
    if (!fresh && held && grantFresh(held, this.now())) return Promise.resolve(held);
    // Asked already, for this player or another: join it, never ask twice.
    const pending = this.waiting.get(blob);
    if (pending) return pending;
    if (!this.source.online()) return Promise.resolve({ kind: "refused", message: "Offline" });
    const scope = this.scope;
    const asking = (async (): Promise<MediaGrant> => {
      this.asked += 1;
      const outcome = await this.source.ask(blob);
      if (outcome.kind !== "done") return { kind: "refused", message: outcome.kind === "uncertain" ? "Vendetta didn't answer." : outcome.message };
      const grant = parseMediaResult(outcome.value, this.source.endpoint(), this.now()) ?? { kind: "refused", message: "This video can't be played." };
      // Granted by a server since replaced: handed to whoever asked, never kept.
      if (scope === this.scope) {
        if (grant.kind === "refused") this.grants.delete(blob);
        else this.grants.set(blob, grant);
      }
      return grant;
    })().finally(() => this.waiting.delete(blob));
    this.waiting.set(blob, asking);
    return asking;
  }

  /** Forgets a URL the server no longer honours (a 404), so the next ask is fresh. */
  drop(blob: string) {
    if (this.grants.get(blob)?.kind === "url") this.grants.delete(blob);
  }

  /** Unpaired: nothing granted before is kept. */
  clear() {
    this.grants.clear();
    this.waiting.clear();
    this.scope = "";
  }
}

// MARK: Players

export type StreamPhase = "idle" | "loading" | "ready" | "gone" | "unplayable" | "failed";

export interface StreamState {
  phase: StreamPhase;
  /** The sentence shown in place of the player once it can't play. */
  message?: string;
}

/** Where a player's bytes come from: a kept copy on this device first, else a grant. */
export interface StreamSources {
  grants: MediaGrants;
  /** A kept copy's URL, with no request; V10's cache. */
  kept?(blob: Blob): Promise<string | undefined>;
  /** Played from a stream: the cache keeps it whole for next time. */
  played?(blob: Blob, url: string): void;
  /** A kept copy that won't play: dropped, so the stream takes over. */
  spoiled?(blob: Blob): void;
  /** The stream is short of data, or plays again: the copy's download waits meanwhile. */
  starving?(blob: Blob, waiting: boolean): void;
  /** A player opened or let go of a kept copy: one open is never dropped to make room. */
  opened?(blob: Blob): void;
  closed?(blob: Blob): void;
}

const UNPLAYABLE_VIDEO = "This browser can't play this video's format. Save it to watch it in another app.";
const UNPLAYABLE_AUDIO = "This browser can't play this audio file's format. Save it to listen in another app.";

/**
 * One blob's player: a media element made here and kept here, so the same
 * element can move between the chat and the viewer and go on playing. It asks
 * for a URL on the first load, again before it expires and after a 404,
 * carrying on at the same time.
 */
export class Stream {
  readonly element: HTMLVideoElement | HTMLAudioElement;
  state: StreamState = { phase: "idle" };
  /** The URL it streams from, while it isn't playing a kept copy. */
  streaming?: string;
  /** Asked for its media this many times: tests read it. */
  loads = 0;
  private listeners = new Set<() => void>();
  private retries = 0;
  private refresh?: ReturnType<typeof setTimeout>;
  private generation = 0;
  private resume?: { at: number; play: boolean };
  private fromCopy = false;
  private loading?: Promise<void>;
  private holders = 0;

  constructor(
    readonly blob: Blob,
    private sources: StreamSources,
    kind: "video" | "audio" = blob.mime.startsWith("audio/") ? "audio" : "video",
  ) {
    const element = document.createElement(kind);
    element.preload = "metadata";
    if (element instanceof HTMLVideoElement) element.playsInline = true;
    element.addEventListener("loadedmetadata", this.loaded);
    element.addEventListener("error", this.failed);
    element.addEventListener("playing", this.playing);
    element.addEventListener("waiting", this.waiting);
    element.addEventListener("pause", this.unheld);
    this.element = element;
    if (blob.size === 0) this.state = { phase: "gone", message: NO_LONGER_KEPT };
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  };

  private set(state: StreamState) {
    this.state = state;
    this.listeners.forEach((l) => l());
  }

  get gone() {
    return this.state.phase === "gone";
  }

  /**
   * Held by whatever shows it: the chat's tile, then the viewer it is handed
   * to. It stops once the last lets go, so a tile scrolled away while its
   * player is full screen leaves it playing there.
   */
  hold() {
    this.holders += 1;
  }

  release() {
    this.holders = Math.max(0, this.holders - 1);
    if (this.holders === 0) this.stop();
  }

  /** Loads the media and, with `play`, starts it at `at` seconds; a load under way is joined. */
  start(play = false, at?: number): Promise<void> {
    if (this.gone || this.state.phase === "unplayable") return Promise.resolve();
    if (this.element.src && this.state.phase === "ready") {
      if (at !== undefined) this.element.currentTime = at;
      if (play) this.element.play().catch(() => {});
      return Promise.resolve();
    }
    if (this.loading) {
      if (play) this.resume = { at: at ?? this.resume?.at ?? 0, play: true };
      return this.loading;
    }
    this.resume = { at: at ?? this.element.currentTime ?? 0, play };
    this.loading = this.load(false).finally(() => (this.loading = undefined));
    return this.loading;
  }

  /** The owner's Try Again: a fresh start, whatever failed before. */
  retry(play = true) {
    this.retries = 0;
    this.resume = { at: this.element.currentTime || 0, play };
    void this.load(true);
  }

  private async load(fresh: boolean) {
    this.loads += 1;
    const generation = ++this.generation;
    if (this.state.phase !== "ready") this.set({ phase: "loading" });
    if (!fresh) {
      const kept = await this.sources.kept?.(this.blob);
      if (generation !== this.generation) return;
      if (kept) {
        if (!this.fromCopy) this.sources.opened?.(this.blob);
        this.fromCopy = true;
        this.streaming = undefined;
        this.attach(kept);
        return;
      }
    }
    if (this.fromCopy) this.sources.closed?.(this.blob);
    this.fromCopy = false;
    const grant = await this.sources.grants.grant(this.blob.id, fresh);
    if (generation !== this.generation) return;
    if (grant.kind === "gone") {
      this.stopRefresh();
      this.element.removeAttribute("src");
      this.element.load();
      this.set({ phase: "gone", message: NO_LONGER_KEPT });
      return;
    }
    if (grant.kind === "refused") {
      this.set({ phase: "failed", message: grant.message === "Offline" ? "Offline" : grant.message });
      return;
    }
    this.streaming = grant.url;
    this.attach(grant.url);
    this.stopRefresh();
    this.refresh = setTimeout(() => {
      // Before it expires: a new URL, carrying on where it is.
      this.resume = { at: this.element.currentTime || 0, play: !this.element.paused };
      void this.load(true);
    }, refreshDelay(grant.expires));
  }

  private attach(url: string) {
    if (this.element.src === url) {
      this.land();
      return;
    }
    this.element.src = url;
  }

  private loaded = () => {
    this.set({ phase: "ready" });
    this.land();
  };

  /** Goes to where it was, and plays if it was playing, once the new source has its metadata. */
  private land() {
    const carry = this.resume;
    this.resume = undefined;
    if (!carry) return;
    if (carry.at && Math.abs(this.element.currentTime - carry.at) > 0.01) this.element.currentTime = carry.at;
    if (carry.play) this.element.play().catch(() => {});
  }

  /** Whether this stream holds its copy's download, short of data. */
  private starved = false;

  private waiting = () => {
    if (this.fromCopy || !this.streaming || this.starved) return;
    this.starved = true;
    this.sources.starving?.(this.blob, true);
  };

  private unheld = () => {
    if (!this.starved) return;
    this.starved = false;
    this.sources.starving?.(this.blob, false);
  };

  private playing = () => {
    this.unheld();
    this.retries = 0;
    if (!this.fromCopy && this.streaming) this.sources.played?.(this.blob, this.streaming);
  };

  /** A refused or expired URL: ask what the server says, then again quietly, going on where it was. */
  private failed = async () => {
    const error = this.element.error;
    if (!error || !this.element.src) return;
    const generation = this.generation;
    const at = this.element.currentTime || this.resume?.at || 0;
    const play = this.resume?.play ?? !this.element.paused;
    const decode = error.code === MediaError.MEDIA_ERR_DECODE || error.code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED;
    if (this.fromCopy) {
      // A kept copy that won't play goes; the stream takes over.
      this.sources.spoiled?.(this.blob);
      this.resume = { at, play };
      void this.load(true);
      return;
    }
    let status: number | undefined;
    try {
      status = (await fetch(this.element.src, { method: "HEAD", cache: "no-store" })).status;
    } catch {
      status = undefined;
    }
    if (generation !== this.generation) return;
    const what = streamFailure(status, decode);
    if (what === "gone") {
      this.sources.grants.drop(this.blob.id);
      this.set({ phase: "gone", message: NO_LONGER_KEPT });
      return;
    }
    if (what === "unplayable") {
      this.stopRefresh();
      this.set({ phase: "unplayable", message: this.element instanceof HTMLVideoElement ? UNPLAYABLE_VIDEO : UNPLAYABLE_AUDIO });
      return;
    }
    if (this.retries >= 3) {
      this.set({ phase: "failed", message: this.element instanceof HTMLVideoElement ? "This video can't be played right now." : "This audio can't be played right now." });
      return;
    }
    this.retries += 1;
    this.sources.grants.drop(this.blob.id);
    this.resume = { at, play };
    void this.load(true);
  };

  private stopRefresh() {
    clearTimeout(this.refresh);
    this.refresh = undefined;
  }

  /** Lets go of the source and its refresh; `start` loads it again. */
  stop() {
    this.unheld();
    this.generation += 1;
    this.stopRefresh();
    this.loading = undefined;
    this.resume = undefined;
    this.element.pause();
    if (this.fromCopy) this.sources.closed?.(this.blob);
    this.fromCopy = false;
    if (!this.gone && this.state.phase !== "unplayable") {
      this.element.removeAttribute("src");
      this.element.load();
      this.streaming = undefined;
      this.set({ phase: "idle" });
    }
  }
}

// MARK: Frames

/** Calls back once the frame for the current time is on screen, or after a moment where the browser can't say. */
function presented(video: HTMLVideoElement): Promise<number> {
  return new Promise((resolve) => {
    const fallback = setTimeout(() => resolve(video.currentTime), 250);
    if (typeof video.requestVideoFrameCallback !== "function") return;
    video.requestVideoFrameCallback((_, meta) => {
      clearTimeout(fallback);
      resolve(meta.mediaTime);
    });
  });
}

/**
 * Seeks to exactly `seconds` and resolves with the time of the frame shown
 * there, once it is drawn. A seek before the metadata waits for it.
 */
export function seekExact(video: HTMLVideoElement, seconds: number): Promise<number> {
  return new Promise((resolve) => {
    const go = () => {
      const done = () => {
        video.removeEventListener("seeked", done);
        void presented(video).then(resolve);
      };
      video.addEventListener("seeked", done);
      video.currentTime = Math.max(0, seconds);
    };
    if (video.readyState >= HTMLMediaElement.HAVE_METADATA) go();
    else video.addEventListener("loadedmetadata", go, { once: true });
  });
}

/** One frame forward or back, paused, at `fps`: the blob's frame rate, else 30. */
export function stepFrames(stream: Stream, frames: number, fps: number): Promise<number> {
  const video = stream.element as HTMLVideoElement;
  video.pause();
  return seekExact(video, frameStep(video.currentTime, frames, fps, video.duration, stream.blob.durationMs));
}

const strips = new Map<string, Promise<string[]>>();

/**
 * Pictures along a video for its scrubber, `count` of them, 160 pixels on
 * their long side, read from its own element so the player is untouched.
 */
export function filmstrip(blob: Blob, sources: StreamSources, count = 12): Promise<string[]> {
  const held = strips.get(blob.id);
  if (held) return held;
  const task = (async () => {
    const url = (await sources.kept?.(blob)) ?? (await grantUrl(blob, sources));
    if (!url) return [];
    const video = document.createElement("video");
    video.muted = true;
    video.preload = "auto";
    video.src = url;
    const ready = await new Promise<boolean>((resolve) => {
      video.onloadedmetadata = () => resolve(true);
      video.onerror = () => resolve(false);
      setTimeout(() => resolve(false), 15_000);
    });
    const length = Number.isFinite(video.duration) ? video.duration : (blob.durationMs ?? 0) / 1000;
    const pictures: string[] = [];
    if (ready && length > 0 && video.videoWidth) {
      const scale = 160 / Math.max(video.videoWidth, video.videoHeight);
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(video.videoWidth * scale));
      canvas.height = Math.max(1, Math.round(video.videoHeight * scale));
      const context = canvas.getContext("2d")!;
      for (let i = 0; i < count; i++) {
        const moved = await new Promise<boolean>((resolve) => {
          const timer = setTimeout(() => resolve(false), 5_000);
          video.onseeked = () => {
            clearTimeout(timer);
            resolve(true);
          };
          video.currentTime = ((i + 0.5) * length) / count;
        });
        if (!moved) break;
        try {
          context.drawImage(video, 0, 0, canvas.width, canvas.height);
          pictures.push(canvas.toDataURL("image/jpeg", 0.7));
        } catch {
          break;
        }
      }
    }
    video.removeAttribute("src");
    video.load();
    // Nothing read: asked again next time.
    if (!pictures.length) strips.delete(blob.id);
    return pictures;
  })();
  strips.set(blob.id, task);
  return task;
}

// MARK: Posters

const posters = new Map<string, string>();
const posterWaits = new Map<string, Promise<string | undefined>>();
let postersRunning = 0;
const posterQueue: (() => void)[] = [];
/** Posters made at once: each reads its video's start through one of the server's few media connections. */
const POSTERS_AT_ONCE = 2;
const POSTERS_KEPT = 200;

/** A poster already made, without asking. */
export function posterHeld(blob: string): string | undefined {
  return posters.get(blob);
}

/**
 * A video's first frame as a picture: read with `preload=metadata` from the
 * URL a kept copy or `media` gives, drawn on a canvas, and kept for this page's life.
 */
export function poster(blob: Blob, sources: StreamSources, maxPixels = 640): Promise<string | undefined> {
  const made = posters.get(blob.id);
  if (made) return Promise.resolve(made);
  if (blob.size === 0) return Promise.resolve(undefined);
  const waiting = posterWaits.get(blob.id);
  if (waiting) return waiting;
  const task = new Promise<void>((go) => {
    if (postersRunning < POSTERS_AT_ONCE) go();
    else posterQueue.push(go);
  })
    .then(async () => {
      postersRunning += 1;
      try {
        const url = (await sources.kept?.(blob)) ?? (await grantUrl(blob, sources));
        if (!url) return undefined;
        const picture = await firstFrame(url, maxPixels);
        if (picture) {
          posters.set(blob.id, picture);
          while (posters.size > POSTERS_KEPT) {
            const oldest = posters.keys().next().value!;
            URL.revokeObjectURL(posters.get(oldest)!);
            posters.delete(oldest);
          }
        }
        return picture;
      } finally {
        postersRunning -= 1;
        posterQueue.shift()?.();
      }
    })
    .finally(() => posterWaits.delete(blob.id));
  posterWaits.set(blob.id, task);
  return task;
}

async function grantUrl(blob: Blob, sources: StreamSources): Promise<string | undefined> {
  const grant = await sources.grants.grant(blob.id);
  return grant.kind === "url" ? grant.url : undefined;
}

/** The frame a little way in (the very first is often black), at most `maxPixels` on its long side. */
function firstFrame(url: string, maxPixels: number): Promise<string | undefined> {
  return new Promise((resolve) => {
    const video = document.createElement("video");
    video.muted = true;
    video.preload = "metadata";
    video.playsInline = true;
    let settled = false;
    const done = (value: string | undefined) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      video.removeAttribute("src");
      video.load();
      resolve(value);
    };
    const timer = setTimeout(() => done(undefined), 15_000);
    video.onloadedmetadata = () => {
      const duration = Number.isFinite(video.duration) ? video.duration : 0;
      video.currentTime = Math.min(0.1, duration / 2);
    };
    video.onseeked = () => {
      const w = video.videoWidth;
      const h = video.videoHeight;
      if (!w || !h) return done(undefined);
      const scale = Math.min(1, maxPixels / Math.max(w, h));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(w * scale));
      canvas.height = Math.max(1, Math.round(h * scale));
      try {
        canvas.getContext("2d")!.drawImage(video, 0, 0, canvas.width, canvas.height);
        canvas.toBlob((picture) => done(picture ? URL.createObjectURL(picture) : undefined), "image/jpeg", 0.85);
      } catch {
        // A tainted canvas (another origin): no poster, the player still plays.
        done(undefined);
      }
    };
    video.onerror = () => done(undefined);
    video.src = url;
  });
}

// MARK: Save

/** A media URL that answers as an attachment under the blob's name. */
export function downloadUrl(url: string): string {
  const parsed = new URL(url, location.href);
  parsed.searchParams.set("download", "1");
  return parsed.href;
}

/**
 * Saves a blob to this device under its file name: its kept copy as it is,
 * else its granted URL with `?download`, which the server serves as an
 * attachment. False when there is nothing to save from.
 */
export async function saveMedia(blob: Blob, sources: StreamSources): Promise<boolean> {
  const kept = await sources.kept?.(blob);
  const url = kept ?? (await grantUrl(blob, sources));
  if (!url) return false;
  const link = document.createElement("a");
  link.href = kept ? kept : downloadUrl(url);
  link.download = blob.fileName ?? `${blob.mime.startsWith("audio/") ? "audio" : "video"}-${blob.id}`;
  link.rel = "noopener";
  document.body.append(link);
  link.click();
  link.remove();
  return true;
}

/** Whether the browser shows this file itself: PDFs, in its viewer. */
export function opensInBrowser(blob: Blob): boolean {
  return blob.mime === "application/pdf";
}

/**
 * Opens a kept document in a new tab from its bytes, typed as it is: the media URL
 * always downloads. The tab opens at once, inside the press, so no popup blocker stops it.
 */
export async function openDocument(blob: Blob, sources: StreamSources): Promise<boolean> {
  const tab = window.open("", "_blank");
  try {
    const kept = await sources.kept?.(blob);
    const url = kept ?? (await grantUrl(blob, sources));
    if (!url) throw new Error("unavailable");
    const response = await fetch(url);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const bytes = await response.arrayBuffer();
    const local = URL.createObjectURL(new globalThis.Blob([bytes], { type: blob.mime }));
    if (tab) tab.location.href = local;
    else window.open(local, "_blank");
    // The tab has loaded it by then; the bytes go with the last reference.
    setTimeout(() => URL.revokeObjectURL(local), 60_000);
    return true;
  } catch {
    tab?.close();
    return false;
  }
}
