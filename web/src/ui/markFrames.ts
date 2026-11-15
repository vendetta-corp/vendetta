// The photos and video frames marks are drawn on: a photo's bytes, or exact
// frames of a video, all of one message's frames read in one pass, kept in
// memory a while.
import type { Blob } from "../kit/models";
import { isVideo } from "../kit/marks";
import { store } from "../model/store";
import { loadImage } from "./markDrawing";
import { mediaSources } from "./Video";

export type FrameOutcome = { image: CanvasImageSource } | { gone: true } | { failed: true };

/** At most this many pictures stay in memory. */
const LIMIT = 40;
const cache = new Map<string, CanvasImageSource>();
/** The read under way for each video, with the frames (ms) it reads. */
const reading = new Map<string, { read: Promise<void>; times: Set<number> }>();
/** Copies Muxscope said are gone. */
const goneBlobs = new Set<string>();
/** Videos opened for marked frames, by blob: tests read it. */
export const opened = new Map<string, number>();

const key = (blob: Blob, timeMs?: number) => `${blob.id}@${isVideo(blob) ? (timeMs ?? 0) : -1}`;

export function cachedPicture(blob: Blob, timeMs?: number): CanvasImageSource | undefined {
  return cache.get(key(blob, timeMs));
}

/** Keeps a read's pictures, making room by letting go of others, never of those just read. */
function keep(read: [string, CanvasImageSource][]) {
  const keeping = new Set(read.map(([k]) => k));
  let over = cache.size + read.length - LIMIT;
  for (const k of [...cache.keys()]) {
    if (over <= 0) break;
    if (keeping.has(k)) continue;
    cache.delete(k);
    over--;
  }
  for (const [k, image] of read) cache.set(k, image);
}

/**
 * Where a video or sound is read from, as every player reads it: the copy
 * kept on this device, else the URL `media` grants, held per blob.
 */
export async function videoSource(blob: Blob, fresh = false): Promise<string | { gone: true } | undefined> {
  if (!fresh) {
    const kept = await mediaSources.kept?.(blob);
    if (kept) return kept;
  }
  const grant = await mediaSources.grants.grant(blob.id, fresh);
  if (grant.kind === "gone") return { gone: true };
  return grant.kind === "url" ? grant.url : undefined;
}

/** A source that read nothing: a URL Muxscope forgot, or a bad kept copy; the next ask is fresh. */
export function spoiledSource(blob: Blob, url: string) {
  if (url.startsWith("blob:")) mediaSources.spoiled?.(blob);
  else mediaSources.grants.drop(blob.id);
}

/** One photo, or one frame of a video, with `times` the message's other frames of it, read in the same pass. */
export async function markedPicture(blob: Blob, timeMs: number | undefined, times: number[] = []): Promise<FrameOutcome> {
  const k = key(blob, timeMs);
  const hit = cache.get(k);
  if (hit) return { image: hit };
  if (blob.size === 0 || goneBlobs.has(blob.id)) return { gone: true };
  if (isVideo(blob)) {
    // A read under way for this video may bring this frame too.
    const pending = reading.get(blob.id);
    if (pending) {
      await pending.read;
      const now = cache.get(k);
      if (now) return { image: now };
      // That read was for this frame too and brought nothing: the same outcome, not a second read.
      if (pending.times.has(timeMs ?? 0)) return goneBlobs.has(blob.id) ? { gone: true } : { failed: true };
    }
    const wanted = [...new Set([...times, timeMs ?? 0])].filter((t) => !cache.has(key(blob, t))).sort((a, b) => a - b);
    const read = readFrames(blob, wanted);
    const entry = { read, times: new Set(wanted) };
    reading.set(blob.id, entry);
    await read;
    if (reading.get(blob.id) === entry) reading.delete(blob.id);
    const image = cache.get(k);
    if (image) return { image };
    return goneBlobs.has(blob.id) ? { gone: true } : { failed: true };
  }
  try {
    const url = await store.blobUrl(blob.id);
    if (!url) return { failed: true };
    const image = await loadImage(url);
    if (!image.naturalWidth) return { failed: true };
    keep([[k, image]]);
    return { image };
  } catch {
    return { failed: true };
  }
}

/** Exact frames of a video at `times` (ms), through one player. */
async function readFrames(blob: Blob, times: number[]) {
  if (!times.length) return;
  const source = await videoSource(blob);
  if (!source) return;
  if (typeof source !== "string") {
    goneBlobs.add(blob.id);
    return;
  }
  opened.set(blob.id, (opened.get(blob.id) ?? 0) + 1);
  const frames = await grabFrames(source, times);
  if (!frames.some(Boolean)) spoiledSource(blob, source);
  keep(frames.flatMap((frame, i) => (frame ? [[key(blob, times[i]), frame] as [string, CanvasImageSource]] : [])));
}

function once(target: EventTarget, ok: string, timeout = 15_000): Promise<boolean> {
  return new Promise((resolve) => {
    const done = (value: boolean) => {
      clearTimeout(timer);
      target.removeEventListener(ok, yes);
      target.removeEventListener("error", no);
      resolve(value);
    };
    const yes = () => done(true);
    const no = () => done(false);
    const timer = setTimeout(() => done(false), timeout);
    target.addEventListener(ok, yes);
    target.addEventListener("error", no);
  });
}

/** Seeks a video to `seconds` and waits until that frame is the one shown. */
export async function seekExact(video: HTMLVideoElement, seconds: number): Promise<boolean> {
  if (Math.abs(video.currentTime - seconds) < 1e-4 && video.readyState >= 2) return true;
  const shown = once(video, "seeked");
  video.currentTime = seconds;
  if (!(await shown)) return false;
  // The seeked frame is decoded and on its way to the screen: wait for it to be presented.
  if ("requestVideoFrameCallback" in video) await new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, 250);
    video.requestVideoFrameCallback(() => (clearTimeout(timer), resolve()));
  });
  return video.readyState >= 2;
}

/** A frame as a still, at most `maxPixels` on its long side. */
export function still(video: HTMLVideoElement, maxPixels = 2048): HTMLCanvasElement | undefined {
  const [w, h] = [video.videoWidth, video.videoHeight];
  if (!w || !h) return undefined;
  const factor = Math.min(1, maxPixels / Math.max(w, h));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(w * factor);
  canvas.height = Math.round(h * factor);
  try {
    canvas.getContext("2d")!.drawImage(video, 0, 0, canvas.width, canvas.height);
    // A tainted canvas can't be read: the picture would be unusable.
    canvas.getContext("2d")!.getImageData(0, 0, 1, 1);
  } catch {
    return undefined;
  }
  return canvas;
}

/** Opens `url` muted, off screen, and reads each time in turn. */
export async function grabFrames(url: string, times: number[], maxPixels = 2048): Promise<(HTMLCanvasElement | undefined)[]> {
  const video = document.createElement("video");
  video.muted = true;
  video.preload = "auto";
  video.playsInline = true;
  video.crossOrigin = "anonymous";
  const loaded = once(video, "loadeddata");
  video.src = url;
  video.load();
  const out: (HTMLCanvasElement | undefined)[] = [];
  try {
    if (!(await loaded)) return times.map(() => undefined);
    for (const ms of times) out.push((await seekExact(video, ms / 1000)) ? still(video, maxPixels) : undefined);
  } finally {
    video.removeAttribute("src");
    video.load();
  }
  return out;
}

/** Forgets every picture, as unpairing does: another server's blobs may share their IDs. */
function clearPictures() {
  cache.clear();
  reading.clear();
  goneBlobs.clear();
  opened.clear();
}
store.onUnpair(clearPictures);
