// The owner's videos and large files, uploaded in pieces before the message
// that names them (docs/app-protocol.md "Uploads"): which files go as video,
// which upload, and the resumable upload itself.
import * as kit from "../kit/rust";
import type * as Wire from "../kit/wire";

const LIMITS = JSON.parse(kit.uploadLimits()) as { maxUpload: number; maxInline: number; maxMessageUploads: number; replyMs: number; reconnectMs: number; dropped: string };
/** An uploaded video's or file's most bytes. */
export const MAX_UPLOAD = LIMITS.maxUpload;
/** A file's most bytes sent inline, in the message itself; larger ones upload. */
export const MAX_INLINE = LIMITS.maxInline;
/** Most bytes a message carries inline in all: as base64, with its words, it still fits a frame. */
const MAX_INLINE_TOTAL = 32 * 1024 * 1024;
/** Most bytes a message's uploads carry together. */
export const MAX_MESSAGE_UPLOADS = LIMITS.maxMessageUploads;

/** The type a file goes as video with (`video/mp4` or `video/quicktime`), or undefined when it can't go as one. */
export function videoMime(file: { name: string; type: string }): string | undefined {
  return kit.uploadVideoMime(file.name, file.type);
}

/** Whether an attachment uploads before its message: a video, or a file too large to go inline. */
export function uploads(a: { kind: string; data: { size: number } }): boolean {
  return kit.uploadUploads(a.kind, a.data.size);
}

/** Whether these attachments carry more inline than one message can. */
export function overInline(attachments: { kind: string; data: { size: number } }[]): boolean {
  return attachments.reduce((sum, a) => sum + (uploads(a) ? 0 : a.data.size), 0) > MAX_INLINE_TOTAL;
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

export interface UploadTiming {
  /** How long a status may take before the connection is taken as gone. */
  reply: number;
  /** How long to wait for a connection before giving up. */
  reconnect: number;
}

type Step =
  | { kind: "send"; frame: string }
  | { kind: "read"; offset: number; length: number }
  | { kind: "reconnect" | "done" }
  | { kind: "failed"; message: string };

/**
 * Each upload under way: one piece at a time, each from what the server says
 * it holds, as the kit's `Upload` steps it. A dropped connection resumes with
 * `upload_start` once one is back.
 */
export class VideoUploads {
  private waiting = new Map<string, { resolve: (s: Wire.UploadStatus | undefined) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>();
  private connected = new Set<() => void>();
  private stopped = new Set<string>();

  constructor(
    private link: UploadLink,
    private timing: UploadTiming = { reply: LIMITS.replyMs, reconnect: LIMITS.reconnectMs },
  ) {}

  /** Uploads `data` as `id`, from what the server holds; resolves once it is complete and checked. */
  async upload(id: string, kind: "video" | "document", data: Blob, mime: string, fileName: string | undefined, progress: (received: number) => void): Promise<void> {
    this.stopped.delete(id);
    const course = new kit.Upload(id, kind, mime, data.size, fileName, Date.now());
    try {
      let step = JSON.parse(course.first()) as Step;
      for (;;) {
        this.check(id);
        switch (step.kind) {
          case "send": {
            const status = this.link.online() ? await this.reply(id, step.frame) : undefined;
            step = JSON.parse(course.status(status ? JSON.stringify(status) : undefined, Date.now())) as Step;
            if (step.kind !== "reconnect") progress(course.received());
            break;
          }
          case "read": {
            const piece = await sliceBase64(data, step.offset, step.offset + step.length);
            this.check(id);
            step = JSON.parse(course.piece(step.offset, step.length, piece)) as Step;
            break;
          }
          case "reconnect":
            await this.reconnect(id);
            step = JSON.parse(course.resume()) as Step;
            break;
          case "done":
            return;
          case "failed":
            throw new UploadFailed(step.message);
        }
      }
    } finally {
      course.free();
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
      waiter.resolve(undefined);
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
    this.link.send(JSON.parse(kit.uploadCancelFrame(id)) as Record<string, unknown>);
  }

  private check(id: string) {
    if (this.stopped.has(id)) throw new UploadStopped();
  }

  /** Sends `frame` and waits for its status; undefined when none came in time or the link went. */
  private reply(id: string, frame: string): Promise<Wire.UploadStatus | undefined> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiting.delete(id);
        resolve(undefined);
      }, this.timing.reply);
      this.waiting.set(id, { resolve, reject, timer });
      if (!this.link.send(JSON.parse(frame) as Record<string, unknown>)) {
        clearTimeout(timer);
        this.waiting.delete(id);
        resolve(undefined);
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
      const timer = setTimeout(() => done(new UploadFailed(LIMITS.dropped)), this.timing.reconnect);
      const watch = setInterval(() => this.stopped.has(id) && done(new UploadStopped()), 250);
      this.connected.add(back);
      if (this.link.online()) done();
    });
  }
}
