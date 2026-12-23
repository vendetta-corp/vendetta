// The mock's kept media: copies by blob ID, the URLs `media` grants for them,
// and the byte ranges those URLs serve, as the messaging plugin does
// (docs/app-protocol.md "Photos, videos, and audio").
//
// Fixtures in mock/fixtures, made with ffmpeg:
//   clip.mp4       4 s, 320x180, H.264 baseline at 25 fps, a 440 Hz AAC tone
//   clip-hevc.mp4  2 s, 320x180, HEVC (hvc1) at 25 fps, no sound
//   tone.m4a       3 s, 523 Hz AAC
// Test controls (GET on the mock's port):
//   /media/T/NAME?download  served as an attachment under the copy's name
//   /media-ranges        the byte ranges players asked for so far
//   /media-asks          how many `media` requests each blob got
//   /media-expire?ms=N   later grants expire N ms after they are made (default an hour)
//   /media-revoke        every URL granted so far answers 404
//   /media-gone?blob=ID  the copy is removed: its URLs answer 410, `media` says gone
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

type J = Record<string, any>;

export interface Copy {
  mime: string;
  bytes: Buffer<ArrayBuffer>;
  file_name: string;
  /** An uploaded document: its URL always answers as a download. */
  attachment?: boolean;
}

/** Kept copies by blob ID. */
export const keptMedia: Record<string, Copy> = {};
const removed = new Set<string>();
/** Live URLs by token, with the blob each names and when it stops working. */
const grants = new Map<string, { blob: string; expires: number }>();
const asks: Record<string, number> = {};
export const mediaRanges: string[] = [];
let lifetime = 3_600_000;

/** Keeps bytes as a copy named by their hash, and returns its blob reference with `extra` (sizes, duration); an `attachment` always downloads. */
export function keep(bytes: Buffer<ArrayBuffer>, mime: string, file_name: string, extra: J = {}, attachment = false): J {
  const id = "m-" + createHash("sha256").update(bytes).digest("hex").slice(0, 32);
  keptMedia[id] = { mime, bytes, file_name, ...(attachment ? { attachment } : {}) };
  removed.delete(id);
  return { id, mime, size: bytes.length, file_name, ...extra };
}

const fixture = (name: string) => readFileSync(new URL(`./fixtures/${name}`, import.meta.url));

/** The fixture video and audio, kept, as their blobs would list them. */
export const mediaFixtures = {
  clip: keep(fixture("clip.mp4"), "video/mp4", "clip.mp4", { width: 320, height: 180, duration_ms: 4000, frame_rate: 25 }),
  hevc: keep(fixture("clip-hevc.mp4"), "video/mp4", "clip-hevc.mp4", { width: 320, height: 180, duration_ms: 2000, frame_rate: 25 }),
  tone: keep(fixture("tone.m4a"), "audio/mp4", "tone.m4a", { duration_ms: 3000 }),
  /** Bytes no browser decodes, under a video's name: it never plays anywhere. */
  broken: keep(Buffer.from("not a video at all, ".repeat(64)), "video/mp4", "broken.mp4", { width: 320, height: 180, duration_ms: 1000 }),
};

/** Copies the fixtures list as removed: gone on every reset too. */
const removedAlways = new Set<string>();

/** A copy listed as removed, as a history copy lists it: `media` says it is gone. */
export function goneBlob(blob: J): J {
  removedAlways.add(blob.id);
  removed.add(blob.id);
  return { ...blob, size: 0 };
}

/** Answers `media {request, blob}`. */
export function mediaResult(frame: J): J {
  asks[frame.blob] = (asks[frame.blob] ?? 0) + 1;
  if (removed.has(frame.blob)) return { type: "media_result", request: frame.request, ok: false, gone: true, message: "This media is no longer kept" };
  const copy = keptMedia[frame.blob];
  if (!copy) return { type: "media_result", request: frame.request, ok: false, message: "Unknown media" };
  const token = createHash("sha256").update(frame.blob + Math.random()).digest("base64url");
  const expires = Date.now() + lifetime;
  grants.set(token, { blob: frame.blob, expires });
  return { type: "media_result", request: frame.request, ok: true, url: `/media/${token}/${encodeURIComponent(copy.file_name)}`, expires_ms: expires };
}

/** The mock's media URLs and their test controls; undefined for any other path. */
export function serveMedia(request: Request, url: URL): Response | undefined {
  if (url.pathname.startsWith("/media/")) {
    const grant = grants.get(url.pathname.split("/")[2]);
    if (grant && removed.has(grant.blob)) return new Response("Gone", { status: 410 });
    const copy = grant && grant.expires > Date.now() ? keptMedia[grant.blob] : undefined;
    if (!copy) return new Response("Not found", { status: 404 });
    const size = copy.bytes.length;
    const etag = `"${createHash("sha256").update(copy.bytes).digest("hex").slice(0, 16)}"`;
    const headers: Record<string, string> = { "Content-Type": copy.attachment ? "application/octet-stream" : copy.mime, "Accept-Ranges": "bytes", ETag: etag };
    // `?download` (any value): the same bytes as an attachment under the blob's name; an uploaded document always.
    if (url.searchParams.has("download") || copy.attachment) headers["Content-Disposition"] = `attachment; filename="${copy.file_name.replace(/["\\]/g, "_")}"`;
    const head = request.method === "HEAD";
    const range = /^bytes=(\d*)-(\d*)$/.exec(request.headers.get("range") ?? "");
    if (!range) return new Response(head ? null : copy.bytes, { headers: { ...headers, "Content-Length": String(size) } });
    const start = range[1] ? Number(range[1]) : size - Number(range[2]);
    const end = range[1] && range[2] ? Math.min(Number(range[2]), size - 1) : size - 1;
    if (start >= size || start > end || start < 0) return new Response(null, { status: 416, headers: { ...headers, "Content-Range": `bytes */${size}` } });
    if (!head) mediaRanges.push(request.headers.get("range")!);
    return new Response(head ? null : copy.bytes.subarray(start, end + 1), {
      status: 206,
      headers: { ...headers, "Content-Range": `bytes ${start}-${end}/${size}`, "Content-Length": String(end - start + 1) },
    });
  }
  switch (url.pathname) {
    case "/media-ranges":
      return Response.json(mediaRanges);
    case "/media-asks":
      return Response.json(asks);
    case "/media-expire":
      lifetime = Number(url.searchParams.get("ms")) || 3_600_000;
      return new Response(String(lifetime));
    case "/media-revoke":
      grants.clear();
      return new Response("revoked");
    case "/media-gone": {
      const blob = url.searchParams.get("blob") ?? "";
      removed.add(blob);
      return new Response(keptMedia[blob] ? "gone" : "no such copy");
    }
  }
  return undefined;
}

/** Fresh fixtures: no grants, nothing removed, hour-long URLs. */
export function resetMedia() {
  mediaRanges.length = 0;
  grants.clear();
  removed.clear();
  for (const id of removedAlways) removed.add(id);
  lifetime = 3_600_000;
  for (const k of Object.keys(asks)) delete asks[k];
}
