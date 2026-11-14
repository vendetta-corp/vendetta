// Streamed media: what `media` answers, and what a device keeps of a video or audio file.
import * as kit from "./rust";

/** A `media_result` frame, as `docs/app-protocol.md` describes it; typeshare does not generate it. */
export interface MediaResult {
  type: "media_result";
  request: string;
  ok: boolean;
  /** A path on the endpoint's origin, for this device and blob only. */
  url?: string;
  /** When the URL stops working, in Unix milliseconds: an hour away. */
  expires_ms?: number;
  /** Only with `ok: false`: the copy was kept once and removed since, and never comes back. */
  gone?: boolean;
  message?: string;
}

/** What `media` granted: a URL to stream from, or why not. */
export type MediaGrant =
  | { kind: "url"; url: string; expires: number }
  /** Removed from Muxscope's store: it never comes back. */
  | { kind: "gone"; message: string }
  | { kind: "refused"; message: string };

/** What a blob that is no longer kept reads, wherever it shows. */
export const NO_LONGER_KEPT = "No longer kept";

/** A grant is asked for again this long before it expires. */
export const MEDIA_MARGIN_MS = 5 * 60_000;

/**
 * A path on the endpoint's origin: `wss://` as `https://`, `ws://` as
 * `http://`. An absolute http(s) URL stays as it is.
 */
export function resolveMediaUrl(path: string, endpoint: string | undefined): string | undefined {
  if (/^https?:\/\//i.test(path)) return path;
  if (!endpoint) return undefined;
  let origin: URL;
  try {
    origin = new URL(endpoint);
  } catch {
    return undefined;
  }
  const scheme = { "wss:": "https:", "https:": "https:", "ws:": "http:", "http:": "http:" }[origin.protocol];
  if (!scheme) return undefined;
  try {
    return new URL(path, `${scheme}//${origin.host}/`).href;
  } catch {
    return undefined;
  }
}

/**
 * A `media_result`'s grant, its URL resolved against the endpoint. A frame
 * without `expires_ms` is taken as an hour long, as iOS does.
 */
export function parseMediaResult(frame: unknown, endpoint: string | undefined, now = Date.now()): MediaGrant | undefined {
  if (!frame || typeof frame !== "object") return undefined;
  const f = frame as Partial<Record<keyof MediaResult, unknown>>;
  if (f.type !== undefined && f.type !== "media_result") return undefined;
  if (f.ok === true && typeof f.url === "string") {
    const url = resolveMediaUrl(f.url, endpoint);
    if (url) return { kind: "url", url, expires: typeof f.expires_ms === "number" && Number.isFinite(f.expires_ms) ? f.expires_ms : now + 3_600_000 };
  }
  const message = typeof f.message === "string" && f.message ? f.message : "This video can't be played.";
  return f.gone === true ? { kind: "gone", message } : { kind: "refused", message };
}

/** Whether a grant can still be handed out: more than the margin left. */
export function grantFresh(grant: MediaGrant | undefined, now = Date.now()): boolean {
  return grant?.kind === "url" && grant.expires - now > MEDIA_MARGIN_MS;
}

/**
 * When to ask for the next URL: the margin before it expires, never sooner
 * than a minute, so a clock ahead of the server's never asks again at once, forever.
 */
export function refreshDelay(expires: number, now = Date.now()): number {
  return Math.max(60_000, expires - MEDIA_MARGIN_MS - now);
}

/** What the server's answer to a media URL says to do after a player failed on it. */
export type StreamFailure = "renew" | "gone" | "unplayable" | "retry";

/**
 * A player's failure, read with the URL's status: `404` is an expired or
 * unknown URL (ask again), `410` a removed copy; a URL that serves while the
 * player still refuses it is a format the browser can't play.
 */
export function streamFailure(status: number | undefined, decodeError: boolean): StreamFailure {
  if (status === 404 || status === 403 || status === 401) return "renew";
  if (status === 410) return "gone";
  if (status !== undefined && status >= 200 && status < 300 && decodeError) return "unplayable";
  return "retry";
}

// MARK: Kept copies

export interface KeptCopy {
  id: string;
  bytes: number;
  /** When a player last used it, in Unix milliseconds. */
  used: number;
}

/** At most this much is kept: 1 GiB. */
export const KEPT_CAP = 1 << 30;

/**
 * The copies to drop so the rest fit under `cap`: the least recently used
 * first, never one in `keep` (just kept, or being played).
 */
export function evictions(copies: KeptCopy[], cap = KEPT_CAP, keep: Set<string> = new Set()): string[] {
  let total = copies.reduce((sum, c) => sum + c.bytes, 0);
  const dropped: string[] = [];
  for (const copy of copies.slice().sort((a, b) => a.used - b.used || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))) {
    if (total <= cap) break;
    if (keep.has(copy.id)) continue;
    dropped.push(copy.id);
    total -= copy.bytes;
  }
  return dropped;
}

/** A download is kept only when it is as long as the blob says. */
export function wholeCopy(bytes: number, size: number): boolean {
  return size > 0 && bytes === size;
}

// MARK: Frames

/** Frames a second when the blob doesn't say. */
export const FALLBACK_FPS = 30;

/** A blob's frame rate when it gives a usable one, else 30. */
export function framesPerSecond(rate: number | undefined): number {
  return rate !== undefined && Number.isFinite(rate) && rate > 0 && rate <= 240 ? rate : FALLBACK_FPS;
}

/** The frame showing at `seconds`. */
export function frameIndex(seconds: number, fps: number): number {
  return Math.floor(Math.max(0, seconds) * Math.max(fps, 1) + 1e-6);
}

/**
 * Where the last frame is read: half a frame before the end, of the shorter
 * of the element's and the blob's lengths.
 */
export function lastFrame(duration: number | undefined, durationMs: number | undefined, fps: number): number {
  const known = [duration && Number.isFinite(duration) && duration > 0 ? duration : undefined, durationMs !== undefined ? durationMs / 1000 : undefined].filter((v): v is number => v !== undefined);
  if (!known.length) return Number.POSITIVE_INFINITY;
  return Math.max(0, Math.min(...known) - 0.5 / Math.max(fps, 1));
}

/**
 * The time of the frame `frames` away from the one showing at `seconds`:
 * halfway through it, so a seek lands on that frame and no neighbour, within
 * the first and last frames.
 */
export function frameStep(seconds: number, frames: number, fps: number, duration?: number, durationMs?: number): number {
  const index = Math.max(0, frameIndex(seconds, fps) + frames);
  return Math.min((index + 0.5) / Math.max(fps, 1), lastFrame(duration, durationMs, fps));
}

/** A place in a video as the viewer reads it: `m:ss.t`, tenths of a second. */
export function timeLabel(ms: number): string {
  const tenths = Math.floor(Math.max(0, ms) / 100);
  const seconds = Math.floor(tenths / 10);
  const h = Math.floor(seconds / 3600);
  const m = Math.floor(seconds / 60) % 60;
  const s = String(seconds % 60).padStart(2, "0");
  return `${h > 0 ? `${h}:${String(m).padStart(2, "0")}` : m}:${s}.${tenths % 10}`;
}

/** The viewer's speeds, slowest first. */
export const SPEEDS = [0.25, 0.5, 1, 1.5, 2];

export function speedLabel(rate: number): string {
  return `${rate}×`;
}

/** A video or audio file's length as its tiles show it: `m:ss`, or `h:mm:ss` past an hour. */
export function duration(ms: number): string {
  const seconds = Math.round(Math.max(0, ms) / 1000);
  const h = Math.floor(seconds / 3600);
  const m = Math.floor(seconds / 60) % 60;
  const s = String(seconds % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** What a chat shows as a picture: a photo or a video. */
export function isVideo(blob: { mime: string }): boolean {
  return blob.mime.startsWith("video/");
}

export function isVisual(blob: { mime: string }): boolean {
  return blob.mime.startsWith("image/") || isVideo(blob);
}

/** Listed with `size: 0`: the copy was removed, and clients show it unavailable. */
export function isGone(blob: { size: number }): boolean {
  return kit.blobIsGone(blob.size);
}
