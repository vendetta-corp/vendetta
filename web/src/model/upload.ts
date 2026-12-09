// The owner's videos and large files, uploaded in pieces before the message
// that names them (docs/app-protocol.md "Uploads"): which files go as video,
// which upload, and the resumable upload itself.
import type * as Wire from "../kit/wire";

/** An uploaded video's or file's most bytes. */
export const MAX_UPLOAD = 256 * 1024 * 1024;
/** A file's most bytes sent inline, in the message itself; larger ones upload. */
export const MAX_INLINE = 20 * 1024 * 1024;
/** Most bytes a message's uploads carry together. */
export const MAX_MESSAGE_UPLOADS = 1024 * 1024 * 1024;
/** A piece's most bytes, whatever the server asks for. */
const MAX_CHUNK = 4 * 1024 * 1024;

const BY_EXTENSION: Record<string, string> = { mp4: "video/mp4", m4v: "video/mp4", mov: "video/quicktime" };

/** The type a file goes as video with (`video/mp4` or `video/quicktime`), or undefined when it can't go as one. */
export function videoMime(file: { name: string; type: string }): string | undefined {
  const type = file.type.toLowerCase();
  if (type === "video/mp4" || type === "video/quicktime") return type;
  if (type === "video/x-m4v") return "video/mp4";
  // Some systems name no type, or a generic one: the name says.
  if (!type || type === "application/octet-stream") return BY_EXTENSION[file.name.split(".").pop()?.toLowerCase() ?? ""];
  return undefined;
}

/** Whether an attachment uploads before its message: a video, or a file too large to go inline. */
export function uploads(a: { kind: string; data: { size: number } }): boolean {
  return a.kind === "video" || (a.kind === "document" && a.data.size > MAX_INLINE);
}

/** One piece of a file as base64, read on its own. */
export async function sliceBase64(data: Blob, start: number, end: number): Promise<string> {
  const bytes = new Uint8Array(await data.slice(start, end).arrayBuffer());
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

/** What the uploads send through and ask of the connection. */
export interface UploadLink {
  /** Writes a frame on the live connection; false when there is none. */
  send(frame: Record<string, unknown>): boolean;
  online(): boolean;
}

/** An upload that ended without the video: `message` says why. */
export class UploadFailed extends Error {}

/** The owner stopped it. */
export class UploadStopped extends UploadFailed {
  constructor() {
    super("Upload stopped");
  }
}

/** The connection went before the server answered: the upload resumes from what the server holds. */
class Dropped extends Error {}

export interface UploadTiming {
  /** How long a status may take before the connection is taken as gone. */
  reply: number;
  /** How long to wait for a connection before giving up. */
  reconnect: number;
}

/**
 * Each upload under way: one piece at a time, each from what the server says it
 * holds. A dropped connection resumes with `upload_start` once one is back; a
 * `message` (the server no longer holds it) starts it again from 0 once.
 */
export class VideoUploads {
  private waiting = new Map<string, { resolve: (s: Wire.UploadStatus) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>();
  private connected = new Set<() => void>();
  private stopped = new Set<string>();

  constructor(
    private link: UploadLink,
    private timing: UploadTiming = { reply: 60_000, reconnect: 120_000 },
  ) {}

  /** Uploads `data` as `id`, from what the server holds; resolves once it is complete and checked. */
  async upload(id: string, kind: "video" | "document", data: Blob, mime: string, fileName: string | undefined, progress: (received: number) => void): Promise<void> {
    this.stopped.delete(id);
    const start: Record<string, unknown> = { type: "upload_start", upload: id, kind, mime, size: data.size, ...(fileName ? { file_name: fileName } : {}) };
    let restarted = false;
    let status = await this.ask(id, start, start);
    for (;;) {
      if (status.message) {
        // The server no longer holds it: once more from the start, then it fails with why.
        if (restarted) throw new UploadFailed(status.message);
        restarted = true;
        progress(0);
        status = await this.ask(id, start, start);
        continue;
      }
      progress(Math.min(status.received, data.size));
      if (status.complete) return;
      if (status.received >= data.size) throw new UploadFailed("Vendetta did not take it.");
      const size = Math.max(1, Math.min(status.chunk || MAX_CHUNK, MAX_CHUNK));
      const piece = await sliceBase64(data, status.received, Math.min(data.size, status.received + size));
      this.check(id);
      status = await this.ask(id, { type: "upload_chunk", upload: id, offset: status.received, data: piece }, start);
    }
  }

  /** The server's `upload_status`. */
  status(frame: Wire.UploadStatus) {
    const waiter = this.waiting.get(frame.upload);
    if (!waiter) return;
    clearTimeout(waiter.timer);
    this.waiting.delete(frame.upload);
    waiter.resolve(frame);
  }

  /** The connection went: what waits on it resumes once one is back. */
  dropped() {
    for (const [id, waiter] of [...this.waiting]) {
      clearTimeout(waiter.timer);
      this.waiting.delete(id);
      waiter.reject(new Dropped());
    }
  }

  /** A connection is back. */
  online() {
    for (const resume of [...this.connected]) resume();
  }

  /** Stops an upload under way; the server keeps what it has, so sending again resumes. */
  stop(id: string) {
    this.stopped.add(id);
    const waiter = this.waiting.get(id);
    if (!waiter) return;
    clearTimeout(waiter.timer);
    this.waiting.delete(id);
    waiter.reject(new UploadStopped());
  }

  /** Removes an upload from the server: its message was accepted, or the owner removed it. */
  cancel(id: string) {
    this.stop(id);
    this.link.send({ type: "upload_cancel", upload: id });
  }

  private check(id: string) {
    if (this.stopped.has(id)) throw new UploadStopped();
  }

  /** Sends `frame` and waits for the status; after a drop, asks where it stands with `start` instead. */
  private async ask(id: string, frame: Record<string, unknown>, start: Record<string, unknown>): Promise<Wire.UploadStatus> {
    for (;;) {
      this.check(id);
      if (!this.link.online()) {
        await this.reconnect(id);
        // A new connection: what the server holds may differ, so ask first.
        frame = start;
      }
      try {
        return await this.reply(id, frame);
      } catch (error) {
        if (!(error instanceof Dropped)) throw error;
        frame = start;
      }
    }
  }

  private reply(id: string, frame: Record<string, unknown>): Promise<Wire.UploadStatus> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiting.delete(id);
        reject(new Dropped());
      }, this.timing.reply);
      this.waiting.set(id, { resolve, reject, timer });
      if (!this.link.send(frame)) {
        clearTimeout(timer);
        this.waiting.delete(id);
        reject(new Dropped());
      }
    });
  }

  /** Waits for a connection, failing once it is long in coming or the owner stopped the upload. */
  private reconnect(id: string): Promise<void> {
    return new Promise((resolve, reject) => {
      const done = (error?: Error) => {
        clearTimeout(timer);
        clearInterval(watch);
        this.connected.delete(back);
        if (error) reject(error);
        else resolve();
      };
      const back = () => done();
      const timer = setTimeout(() => done(new UploadFailed("Offline. Not sent.")), this.timing.reconnect);
      const watch = setInterval(() => this.stopped.has(id) && done(new UploadStopped()), 250);
      this.connected.add(back);
      if (this.link.online()) done();
    });
  }
}
