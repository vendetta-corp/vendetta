import { beforeEach, describe, expect, it, vi } from "vitest";

/** IndexedDB as idb-keyval sees it, one map per store. */
const { stores } = vi.hoisted(() => ({ stores: new Map<string, Map<string, unknown>>() }));
vi.mock("idb-keyval", () => {
  const of = (store: { name: string }) => {
    if (!stores.has(store.name)) stores.set(store.name, new Map());
    return stores.get(store.name)!;
  };
  return {
    createStore: (db: string) => ({ name: db }),
    get: async (key: string, store: { name: string }) => of(store).get(key),
    set: async (key: string, value: unknown, store: { name: string }) => void of(store).set(key, value),
    del: async (key: string, store: { name: string }) => void of(store).delete(key),
    clear: async (store: { name: string }) => of(store).clear(),
    keys: async (store: { name: string }) => [...of(store).keys()],
    entries: async (store: { name: string }) => [...of(store).entries()],
  };
});

import { draftAttachments, draftAttachmentsLabel } from "./storage";

const drafts = () => stores.get("muxscope-drafts") ?? new Map();
const photo = (bytes: number) => ({ kind: "photo" as const, mime: "image/jpeg", data: new Blob([new Uint8Array(bytes)]), fileName: "a.jpg" });

beforeEach(() => {
  for (const store of stores.values()) store.clear();
});

describe("a chat's draft attachments", () => {
  it("are kept by chat with their bytes, without an upload under way", async () => {
    const video = { kind: "video" as const, mime: "video/mp4", data: new Blob([new Uint8Array(9)]), fileName: "clip.mp4", duration: 3, upload: "u-1" };
    await draftAttachments.save("t1", [photo(4), video]);
    const back = await draftAttachments.load("t1");
    expect(back.map((a) => [a.kind, a.mime, a.data.size, a.fileName])).toEqual([
      ["photo", "image/jpeg", 4, "a.jpg"],
      ["video", "video/mp4", 9, "clip.mp4"],
    ]);
    expect(back[1]).not.toHaveProperty("upload", "u-1");
    expect(await draftAttachments.load("t2")).toEqual([]);
  });

  it("are forgotten once none are left, and all of them at once", async () => {
    await draftAttachments.save("t1", [photo(1)]);
    await draftAttachments.save("t2", [photo(2)]);
    await draftAttachments.save("t1", []);
    expect([...drafts().keys()]).toEqual(["t2"]);
    await draftAttachments.clear();
    expect(drafts().size).toBe(0);
  });

  it("read nothing that is not an attachment", async () => {
    drafts().set("t1", [{ kind: "photo" }, photo(3), "junk"]);
    drafts().set("t2", "junk");
    expect((await draftAttachments.load("t1")).map((a) => a.data.size)).toEqual([3]);
    expect(await draftAttachments.load("t2")).toEqual([]);
  });

  it("are named in the chat list by what they are", () => {
    expect(draftAttachmentsLabel([])).toBeUndefined();
    expect(draftAttachmentsLabel(["photo"])).toBe("Photo");
    expect(draftAttachmentsLabel(["photo", "photo", "photo"])).toBe("3 photos");
    expect(draftAttachmentsLabel(["video"])).toBe("Video");
    expect(draftAttachmentsLabel(["document", "document"])).toBe("2 files");
    expect(draftAttachmentsLabel(["photo", "document"])).toBe("2 attachments");
  });
});
