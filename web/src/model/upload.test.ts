import { describe, expect, it, vi } from "vitest";
import { MAX_INLINE, UploadFailed, UploadStopped, VideoUploads, uploads, videoMime } from "./upload";

describe("videoMime", () => {
  it("takes MP4 and QuickTime, by type or by name when the type says nothing", () => {
    expect(videoMime({ name: "a.mp4", type: "video/mp4" })).toBe("video/mp4");
    expect(videoMime({ name: "a.MOV", type: "video/quicktime" })).toBe("video/quicktime");
    expect(videoMime({ name: "a.m4v", type: "video/x-m4v" })).toBe("video/mp4");
    expect(videoMime({ name: "clip.mov", type: "" })).toBe("video/quicktime");
    expect(videoMime({ name: "clip.mp4", type: "application/octet-stream" })).toBe("video/mp4");
    expect(videoMime({ name: "clip.webm", type: "video/webm" })).toBeUndefined();
    expect(videoMime({ name: "notes.txt", type: "" })).toBeUndefined();
  });
});

describe("uploads", () => {
  it("uploads videos, and files only past the inline limit", () => {
    expect(uploads({ kind: "video", data: { size: 10 } })).toBe(true);
    expect(uploads({ kind: "document", data: { size: MAX_INLINE } })).toBe(false);
    expect(uploads({ kind: "document", data: { size: MAX_INLINE + 1 } })).toBe(true);
    expect(uploads({ kind: "photo", data: { size: MAX_INLINE + 1 } })).toBe(false);
  });
});

/** A server holding uploads as the plugin does, answering on a link the test can drop. */
function harness(options: { chunk?: number; refuse?: string[] } = {}) {
  const chunk = options.chunk ?? 4;
  const held = new Map<string, Uint8Array[]>();
  const sizes = new Map<string, number>();
  const sent: Record<string, any>[] = [];
  const refusals = [...(options.refuse ?? [])];
  let online = true;
  /** Frames that reach the server answer after this many frames are written; while set, the link swallows them. */
  let deaf = false;
  const received = (id: string) => (held.get(id) ?? []).reduce((n, p) => n + p.length, 0);
  const uploads: VideoUploads = new VideoUploads(
    {
      send(frame) {
        if (!online) return false;
        sent.push(frame);
        if (deaf) return true;
        queueMicrotask(() => answer(frame));
        return true;
      },
      online: () => online,
    },
    { reply: 50, reconnect: 200 },
  );
  const status = (id: string, extra: Record<string, unknown> = {}) => uploads.status({ upload: id, received: received(id), size: sizes.get(id) ?? 0, chunk, ...extra });
  function answer(frame: Record<string, any>) {
    const id = frame.upload;
    if (frame.type === "upload_start") {
      if (!held.has(id)) held.set(id, []);
      sizes.set(id, frame.size);
      return status(id);
    }
    if (frame.type === "upload_chunk") {
      if (!held.has(id)) return uploads.status({ upload: id, received: 0, size: 0, chunk, message: "unknown" });
      if (frame.offset === received(id)) held.get(id)!.push(Uint8Array.from(atob(frame.data), (c) => c.charCodeAt(0)));
      if (received(id) === sizes.get(id)) {
        const refusal = refusals.shift();
        if (refusal) {
          held.delete(id);
          return uploads.status({ upload: id, received: 0, size: sizes.get(id)!, chunk, message: refusal });
        }
        return status(id, { complete: true });
      }
      return status(id);
    }
  }
  return {
    uploads,
    sent,
    held,
    bytes: (id: string) => (held.get(id) ?? []).map((p) => new TextDecoder().decode(p)).join(""),
    setOnline(value: boolean) {
      online = value;
      if (value) uploads.online();
      else uploads.dropped();
    },
    setDeaf(value: boolean) {
      deaf = value;
    },
  };
}

const file = (text: string) => new Blob([text], { type: "video/mp4" });

describe("VideoUploads", () => {
  it("sends the file in the server's pieces from what it holds and reports each", async () => {
    const h = harness({ chunk: 4 });
    const seen: number[] = [];
    await h.uploads.upload("u1", "video", file("abcdefghij"), "video/mp4", "a.mp4", (n) => seen.push(n));
    expect(h.bytes("u1")).toBe("abcdefghij");
    expect(seen).toEqual([0, 4, 8, 10]);
    expect(h.sent[0]).toEqual({ type: "upload_start", upload: "u1", kind: "video", mime: "video/mp4", size: 10, file_name: "a.mp4" });
    expect(h.sent.slice(1).map((f) => f.offset)).toEqual([0, 4, 8]);
  });

  it("resumes with upload_start once a dropped connection is back", async () => {
    const h = harness({ chunk: 4 });
    let drops = 0;
    const done = h.uploads.upload("u2", "document", file("abcdefghijkl"), "application/zip", undefined, (n) => {
      // The link goes once the first piece is held.
      if (n === 4 && !drops++) {
        h.setOnline(false);
        setTimeout(() => h.setOnline(true), 20);
      }
    });
    await done;
    expect(h.bytes("u2")).toBe("abcdefghijkl");
    const starts = h.sent.filter((f) => f.type === "upload_start");
    expect(starts).toHaveLength(2);
    expect(starts[1].kind).toBe("document");
  });

  it("asks again where it stands when a status never comes", async () => {
    const h = harness({ chunk: 4 });
    h.setDeaf(true);
    setTimeout(() => h.setDeaf(false), 70);
    await h.uploads.upload("u3", "video", file("abcdef"), "video/mp4", undefined, () => {});
    expect(h.bytes("u3")).toBe("abcdef");
  });

  it("starts again from 0 once when the server dropped it, then fails with why", async () => {
    const once = harness({ chunk: 8, refuse: ["evicted"] });
    await once.uploads.upload("u4", "video", file("abc"), "video/mp4", undefined, () => {});
    expect(once.bytes("u4")).toBe("abc");
    const twice = harness({ chunk: 8, refuse: ["Not H.264", "Not H.264"] });
    await expect(twice.uploads.upload("u5", "video", file("abc"), "video/mp4", undefined, () => {})).rejects.toThrow(new UploadFailed("Not H.264"));
  });

  it("fails as offline when no connection comes back", async () => {
    const h = harness();
    h.setOnline(false);
    await expect(h.uploads.upload("u6", "video", file("abc"), "video/mp4", undefined, () => {})).rejects.toThrow("Offline. Not sent.");
  });

  it("stops when the owner stops it, and cancel removes it from the server", async () => {
    const h = harness({ chunk: 2 });
    h.setDeaf(true);
    const done = h.uploads.upload("u7", "video", file("abcdef"), "video/mp4", undefined, () => {});
    await vi.waitFor(() => expect(h.sent.some((f) => f.type === "upload_start")).toBe(true));
    h.uploads.stop("u7");
    await expect(done).rejects.toBeInstanceOf(UploadStopped);
    h.setDeaf(false);
    h.uploads.cancel("u7");
    expect(h.sent.at(-1)).toEqual({ type: "upload_cancel", upload: "u7" });
  });
});
