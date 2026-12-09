// The owner's uploads, as the messaging plugin holds them (docs/app-protocol.md "Uploads"):
// started or resumed by `upload_start`, added to piece by piece at what is held, checked
// once whole, and named by a `send` or `agents create` attachment.
// Test controls (GET on the mock's port):
//   /uploads                 what happened: starts, chunks, cancels, and what is held
//   /uploads?chunk=N         the piece size the mock asks for (default 2 MiB)
//   /uploads?refuse=MESSAGE  every upload is refused with MESSAGE once whole
//   /uploads?forget          the mock forgets every upload, as a plugin restart does
//   /uploads?clear           refusing ends
import { type J } from "./base";
import { out } from "./engine";
import { keep, mediaFixtures } from "./media";

const MAX = 256 * 1024 * 1024;
const MAX_CHUNK = 4 * 1024 * 1024;
const CHUNK = 2 * 1024 * 1024;

interface Held {
  kind: string;
  mime: string;
  size: number;
  file_name?: string;
  parts: Buffer[];
  received: number;
  complete: boolean;
}

const held = new Map<string, Held>();
const log = { starts: [] as J[], chunks: [] as { upload: string; offset: number; bytes: number }[], cancels: [] as string[] };
let chunk = CHUNK;
let refusing: string | undefined;

function status(ws: any, upload: string, fields: J) {
  out(ws, JSON.stringify({ type: "upload_status", upload, chunk, ...fields }));
}

function reply(ws: any, upload: string) {
  const h = held.get(upload)!;
  status(ws, upload, { received: h.received, size: h.size, ...(h.complete ? { complete: true } : {}) });
}

/** Checks a whole upload: a video must be MP4 or QuickTime. */
function check(ws: any, upload: string, h: Held) {
  const refusal = refusing ?? (h.kind === "video" && h.mime !== "video/mp4" && h.mime !== "video/quicktime" ? "A video must be MP4 or QuickTime" : undefined);
  if (refusal) {
    held.delete(upload);
    return status(ws, upload, { received: 0, size: h.size, message: refusal });
  }
  h.complete = true;
  reply(ws, upload);
}

export function handleUploadStart(ws: any, frame: J) {
  const upload = String(frame.upload ?? "");
  log.starts.push({ upload, kind: frame.kind, mime: frame.mime, size: frame.size, file_name: frame.file_name });
  const size = Number(frame.size);
  if (!upload || upload.length > 64 || !["video", "document"].includes(frame.kind) || !Number.isInteger(size) || size < 1 || size > MAX)
    return status(ws, upload, { received: 0, size: Number(frame.size) || 0, message: "That upload can't be taken" });
  const h = held.get(upload);
  // The same ID with another kind, type, or size starts over.
  if (!h || h.kind !== frame.kind || h.mime !== frame.mime || h.size !== size) held.set(upload, { kind: frame.kind, mime: frame.mime, size, file_name: frame.file_name, parts: [], received: 0, complete: false });
  // Twenty at most on a device, two messages' worth: another removes the least recently used.
  else {
    held.delete(upload);
    held.set(upload, h);
  }
  while (held.size > 20) held.delete(held.keys().next().value!);
  reply(ws, upload);
}

export function handleUploadChunk(ws: any, frame: J) {
  const upload = String(frame.upload ?? "");
  const h = held.get(upload);
  if (!h) return status(ws, upload, { received: 0, size: 0, message: "That upload is no longer held" });
  const bytes = Buffer.from(String(frame.data ?? ""), "base64");
  log.chunks.push({ upload, offset: frame.offset, bytes: bytes.length });
  // A piece at any other offset, or too large, adds nothing.
  if (!h.complete && frame.offset === h.received && bytes.length <= MAX_CHUNK && h.received + bytes.length <= h.size) {
    h.parts.push(bytes);
    h.received += bytes.length;
    if (h.received === h.size) return check(ws, upload, h);
  }
  reply(ws, upload);
}

export function handleUploadCancel(frame: J) {
  log.cancels.push(String(frame.upload));
  held.delete(String(frame.upload));
}

/** Why an attachment naming an upload can't go, if it can't. */
export function uploadRefusal(a: J): string | undefined {
  const h = held.get(String(a.upload));
  if (!h || !h.complete) return "That upload is not complete";
  if (h.kind !== a.kind) return "That upload is of another kind";
  return undefined;
}

/** A complete upload kept as media, its blob as the message lists it. */
export function keptUpload(a: J): J {
  const h = held.get(String(a.upload))!;
  const bytes = Buffer.concat(h.parts);
  const name = a.file_name ?? h.file_name ?? (h.kind === "video" ? "video.mp4" : "file");
  if (h.kind === "document") return keep(bytes, h.mime, name, {}, true);
  // A fixture's measurements, as the server's probe would find them.
  const made = keep(bytes, h.mime, name);
  const known = Object.values(mediaFixtures).find((f) => f.id === made.id);
  return known ? { ...known, file_name: name } : made;
}

export function uploadsRoute(url: URL): Response | undefined {
  if (url.pathname !== "/uploads") return undefined;
  const size = Number(url.searchParams.get("chunk"));
  if (size > 0) chunk = size;
  if (url.searchParams.has("refuse")) refusing = url.searchParams.get("refuse") || "Refused";
  if (url.searchParams.has("clear")) refusing = undefined;
  if (url.searchParams.has("forget")) held.clear();
  return Response.json({ ...log, held: Object.fromEntries([...held].map(([id, h]) => [id, { kind: h.kind, received: h.received, size: h.size, complete: h.complete }])) });
}

export function resetUploads() {
  held.clear();
  log.starts.length = 0;
  log.chunks.length = 0;
  log.cancels.length = 0;
  chunk = CHUNK;
  refusing = undefined;
}
