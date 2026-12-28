// What this browser keeps in IndexedDB, for the server the page is on: chat history, attachments,
// and unsent things; and narrated audio, for all of them.
import { type UseStore, clear, createStore, del, delMany, entries, get, keys, set, setMany, update } from "idb-keyval";
import { type ChatState, STATE_VERSION, sameMeta, saveChat, saveMeta, tryRestoreState } from "../kit/chatState";
import type { MentionRef } from "../kit/mentions";
import type { Message } from "../kit/models";
import type { KeptVoice } from "../kit/voice";
import { keeping, refuse, unneeded } from "./local";
import { openStore } from "./servers";

export { readLocal, writeLocal } from "./local";
export { credentials, readHere, writeEntryHere, writeHere } from "./servers";

const state = openStore("vendetta-state", "kv");
/** Attachments downloaded from Vendetta: a cache, bounded, any of it fetched again on demand. */
const blobStore = openStore("vendetta-blobs", "blobs");
/** Each download's size and when it was last used, by ID, for the bound. */
const blobIndex = openStore("vendetta-blob-index", "index");
/** What only this browser has: uploads not yet sent and voice notes kept until Vendetta accepts them. Never bounded. */
const outboxStore = openStore("vendetta-outbox", "blobs");
const narrationStore = createStore("vendetta-narration", "audio");
/** Each chat's unsent attachments, by chat, as its draft keeps them: only on this device. */
const draftStore = openStore("vendetta-drafts", "attachments");

const CHAT_PREFIX = "chat:";
const OLD_STATE_KEY = "chat";
const META_KEY = "meta";
/** The chats' name among what this browser may refuse to keep. */
const CHATS = "chats";

const isChatStateKey = (key: string): boolean =>
  key === OLD_STATE_KEY || key === META_KEY || key.startsWith(CHAT_PREFIX);

export interface ChatPersistence {
  load(): Promise<ChatState | undefined>;
  save(value: ChatState): Promise<void>;
  clear(): Promise<void>;
}

/**
 * Keeps chat state split across `meta`, `people`, `shares`, `jobs`, and one
 * `chat:<id>` key per chat so each flush writes only the keys that changed.
 */
export function createPersistence(store: UseStore): ChatPersistence {
  let generation = 0;
  let hasBaseline = false;
  let lastState: ChatState | undefined;
  let lastMeta: string | undefined;
  let lastChats = new Map<string, string>();
  let flushing: Promise<void> | undefined;
  let pending: ChatState | undefined;
  let hasPending = false;

  const resetBaseline = (baseline: boolean) => {
    lastState = undefined;
    lastMeta = undefined;
    lastChats = new Map();
    hasBaseline = baseline;
  };

  const writeDiff = async (current: ChatState) => {
    const gen = generation;
    if (hasBaseline && current === lastState) return;
    try {
      const writes: [string, unknown][] = [];
      const deletes: string[] = [];
      const existingKeys = hasBaseline ? [] : (await keys(store)).filter((k): k is string => typeof k === "string" && isChatStateKey(k));
      if (gen !== generation) return;

      let nextMeta = lastMeta;
      if (!hasBaseline || !lastState || !sameMeta(lastState, current) || current.messages !== lastState.messages) {
        nextMeta = saveMeta(current);
        if (!hasBaseline || nextMeta !== lastMeta) writes.push([META_KEY, { version: STATE_VERSION, meta: nextMeta }]);
      }

      const nextChats = new Map(lastChats);
      if (!hasBaseline || !lastState || current.messages !== lastState.messages) {
        for (const [id, list] of Object.entries(current.messages)) {
          if (!list.length) {
            if (lastChats.has(id)) {
              deletes.push(CHAT_PREFIX + id);
              nextChats.delete(id);
            }
            continue;
          }
          if (hasBaseline && lastState && lastState.messages[id] === list) continue;
          const serialized = saveChat(current, id, list);
          if (!hasBaseline || serialized !== lastChats.get(id)) {
            writes.push([CHAT_PREFIX + id, serialized]);
            nextChats.set(id, serialized);
          }
        }
        for (const id of lastChats.keys()) {
          if (!Object.hasOwn(current.messages, id)) {
            deletes.push(CHAT_PREFIX + id);
            nextChats.delete(id);
          }
        }
      }

      if (!hasBaseline) {
        const written = new Set(writes.map(([k]) => k));
        for (const key of existingKeys) if (!written.has(key)) deletes.push(key);
      }

      if (writes.length) await setMany(writes, store);
      if (gen !== generation) return;
      if (deletes.length) await delMany(deletes, store);
      if (gen !== generation) return;

      lastState = current;
      lastMeta = nextMeta;
      lastChats = nextChats;
      hasBaseline = true;
      unneeded(CHATS);
    } catch {
      // History is a cache of the server's; losing a save costs only what was not sent (`allKept`).
      refuse(CHATS);
    }
  };

  return {
    async load(): Promise<ChatState | undefined> {
      const gen = generation;
      try {
        const all = (await entries(store)) as [unknown, unknown][];
        if (gen !== generation) return undefined;
        let metaValue: unknown;
        const chats: Record<string, string> = {};
        const stateKeys: string[] = [];
        for (const [rawKey, value] of all) {
          if (typeof rawKey !== "string" || !isChatStateKey(rawKey)) continue;
          stateKeys.push(rawKey);
          if (rawKey === META_KEY) metaValue = value;
          else if (rawKey.startsWith(CHAT_PREFIX) && typeof value === "string") chats[rawKey.slice(CHAT_PREFIX.length)] = value;
        }

        const metaRecord = metaValue && typeof metaValue === "object" ? (metaValue as { version?: unknown; meta?: unknown }) : undefined;
        const restored = tryRestoreState({ version: metaRecord?.version, meta: metaRecord?.meta, chats });
        if (gen !== generation) return undefined;
        if (!restored) {
          if (stateKeys.length) delMany(stateKeys, store).catch(() => {});
          resetBaseline(true);
          return undefined;
        }

        const keptChats = new Map<string, string>();
        const stale: string[] = [];
        for (const key of stateKeys) {
          if (key === OLD_STATE_KEY) stale.push(key);
          else if (key.startsWith(CHAT_PREFIX)) {
            const id = key.slice(CHAT_PREFIX.length);
            if (Object.hasOwn(restored.messages, id)) keptChats.set(id, chats[id]);
            else stale.push(key);
          }
        }
        if (stale.length) delMany(stale, store).catch(() => {});

        lastState = restored;
        lastMeta = metaRecord!.meta as string;
        lastChats = keptChats;
        hasBaseline = true;
        return restored;
      } catch {
        return undefined;
      }
    },
    async save(value: ChatState) {
      pending = value;
      hasPending = true;
      if (flushing) return flushing;
      flushing = (async () => {
        try {
          while (hasPending) {
            const current = pending!;
            hasPending = false;
            pending = undefined;
            await writeDiff(current);
          }
        } finally {
          flushing = undefined;
        }
      })();
      return flushing;
    },
    async clear() {
      generation += 1;
      pending = undefined;
      hasPending = false;
      resetBaseline(false);
      await flushing?.catch(() => {});
      const gen = generation;
      try {
        const drop = (await keys(store)).filter((k): k is string => typeof k === "string" && isChatStateKey(k));
        if (drop.length) await delMany(drop, store);
        if (gen === generation) hasBaseline = true;
      } catch {
        /* nothing to clear */
      }
    },
  };
}

export const persistence = createPersistence(state);

/** The owner's voice notes this browser keeps until Vendetta accepts them: which, not their audio, which is in the blob store. */
export const keptVoice = {
  async load(): Promise<KeptVoice[]> {
    try {
      const saved: unknown = await get("keptVoice", state);
      return Array.isArray(saved) ? saved.filter((k): k is KeptVoice => typeof k?.clientId === "string" && Array.isArray(k.blobs) && typeof k.at === "number") : [];
    } catch {
      return [];
    }
  },
  async save(value: KeptVoice[]) {
    // The audio is still in the blob store: without this only its bound is lost.
    await keeping("keptVoice", set("keptVoice", value, state));
  },
};

/** The chats read from the message log, as the kit's book saves them. */
export const keptLog = {
  async load(): Promise<string> {
    try {
      const saved: unknown = await get("log", state);
      return typeof saved === "string" ? saved : "";
    } catch {
      return "";
    }
  },
  /** Whether it was kept. Without room the older one goes too: it may hold a chat deleted since. */
  async save(book: string): Promise<boolean> {
    try {
      await set("log", book, state);
      return true;
    } catch {
      await keptLog.clear();
      return false;
    }
  },
  clear: () => del("log", state).catch(() => {}),
};

/** When a send first went, and as which device: a server knows one again by both, for a day. */
export interface FirstSent {
  at?: number;
  device?: string;
  /** It was written to the server, which may have run it. */
  went?: boolean;
  /** The agents and tasks it names, which its words alone don't tell the server. */
  mentions?: MentionRef[];
}

/** A send Vendetta has not confirmed: the message as it is now, `left` when its server was left with it on its way. */
export interface HeldSend extends FirstSent {
  message: Message;
  left?: boolean;
}

/**
 * The owner's sends not confirmed, by client ID, each until Vendetta answers or the owner discards it.
 * They are kept beside the chats: another tab on this server saves its own copy of those, without them.
 */
export const heldSends = {
  load: async (): Promise<Record<string, HeldSend>> => (await get<Record<string, HeldSend>>("held", state).catch(() => undefined)) ?? {},
  keep: (sends: Record<string, HeldSend>) => keeping("held", update<Record<string, HeldSend>>("held", (kept) => ({ ...kept, ...sends }), state)),
  drop: (ids: string[]) =>
    keeping(
      "held",
      update<Record<string, HeldSend>>("held", (kept) => Object.fromEntries(Object.entries(kept ?? {}).filter(([id]) => !ids.includes(id))), state),
    ),
  clear: () => del("held", state).catch(() => {}),
};

/** An attachment of a chat's draft, as this device keeps it: its bytes and what they are. */
export interface DraftAttachment {
  kind: "photo" | "voice" | "document" | "video";
  mime: string;
  data: Blob;
  fileName?: string;
  duration?: number;
}

const isDraftAttachment = (a: unknown): a is DraftAttachment => {
  const d = a as DraftAttachment | null;
  return !!d && typeof d.kind === "string" && typeof d.mime === "string" && d.data instanceof Blob;
};

/** What a draft's attachments are, for the chat list, as iOS words it: "1 attachment", "3 attachments". */
export function draftAttachmentsLabel(count: number): string | undefined {
  if (!count) return undefined;
  return count === 1 ? "1 attachment" : `${count} attachments`;
}

/** Each chat's draft attachments, never sent anywhere until the message is. */
export const draftAttachments = {
  async load(chat: string): Promise<DraftAttachment[]> {
    try {
      const saved: unknown = await get(chat, draftStore);
      return Array.isArray(saved) ? saved.filter(isDraftAttachment) : [];
    } catch {
      return [];
    }
  },
  /** Should storage refuse, the draft keeps its attachments for this visit only. */
  async save(chat: string, list: DraftAttachment[]) {
    await keeping(`draft ${chat}`, list.length ? set(chat, list.map(({ kind, mime, data, fileName, duration }) => ({ kind, mime, data, fileName, duration })), draftStore) : del(chat, draftStore));
  },
  clear: () => clear(draftStore).catch(() => {}),
};

/** Among the drafts, no chat's own. */
const REFUSED = "new agents refused";

/** New agents whose start was refused with their form closed, files and all, for the next form. */
export const refusedKept = {
  load: async <T>(): Promise<T[]> => (await get<T[]>(REFUSED, draftStore).catch(() => undefined)) ?? [],
  save: (forms: unknown[]) => void keeping(REFUSED, forms.length ? set(REFUSED, forms, draftStore) : del(REFUSED, draftStore)),
};

/** How much downloaded attachment data this browser keeps, least recently used going first. */
export const DOWNLOADS_LIMIT = 256 * 1024 * 1024;

/** A download's size and last use, as the index keeps them. */
export interface DownloadUse {
  size: number;
  used: number;
}

/** The downloads to forget, least recently used first, so the rest fit within `limit` bytes. */
export function overLimit(index: [string, DownloadUse][], limit: number = DOWNLOADS_LIMIT): string[] {
  let total = index.reduce((sum, [, use]) => sum + use.size, 0);
  const drop: string[] = [];
  for (const [id, use] of [...index].sort((a, b) => a[1].used - b[1].used)) {
    if (total <= limit) break;
    drop.push(id);
    total -= use.size;
  }
  return drop;
}

/**
 * Attachments by ID, held as Blobs with object URLs made on demand. Uploads
 * not yet sent (`local-…`) and kept voice notes live apart from downloads,
 * which are bounded to `DOWNLOADS_LIMIT`.
 */
export class BlobCache {
  private urls = new Map<string, string>();
  private pruneTimer?: ReturnType<typeof setTimeout>;

  constructor(private limit: number = DOWNLOADS_LIMIT) {}

  url(id: string): string | undefined {
    return this.urls.get(id);
  }

  async load(id: string): Promise<string | undefined> {
    const cached = this.urls.get(id);
    if (cached) return cached;
    const value = await this.blob(id);
    if (!value) return undefined;
    const url = URL.createObjectURL(value);
    this.urls.set(id, url);
    return url;
  }

  /** Keeps one attachment: in the outbox when `kept` (an upload not yet sent, by default), else as a download. */
  store(id: string, data: Blob, kept: boolean = id.startsWith("local-")): string {
    const url = this.hold(id, data);
    if (kept) void keeping(id, set(id, data, outboxStore));
    else void this.download(id, data);
    return url;
  }

  /** Has one attachment while the page is open, and stores nothing. */
  hold(id: string, data: Blob): string {
    const url = URL.createObjectURL(data);
    const old = this.urls.get(id);
    if (old) URL.revokeObjectURL(old);
    this.urls.set(id, url);
    return url;
  }

  private async download(id: string, data: Blob) {
    try {
      await set(id, data, blobStore);
      await set(id, { size: data.size, used: Date.now() } satisfies DownloadUse, blobIndex);
    } catch {
      return;
    }
    this.schedulePrune();
  }

  async blob(id: string): Promise<Blob | undefined> {
    try {
      const kept = (await get(id, outboxStore)) as Blob | undefined;
      if (kept) return kept;
      const downloaded = (await get(id, blobStore)) as Blob | undefined;
      // Used again: last to go.
      if (downloaded) set(id, { size: downloaded.size, used: Date.now() } satisfies DownloadUse, blobIndex).catch(() => {});
      return downloaded;
    } catch {
      return undefined;
    }
  }

  /** No longer kept, as a voice note Vendetta accepted: it stays as a download, under the bound. */
  async unkeep(id: string) {
    if (id.startsWith("local-")) return;
    try {
      const data = (await get(id, outboxStore)) as Blob | undefined;
      if (!data) return;
      await this.download(id, data);
      await del(id, outboxStore);
    } catch {
      /* it stays kept */
    }
  }

  /** Forgets one attachment, as a discarded message's. */
  remove(id: string) {
    const url = this.urls.get(id);
    if (url) URL.revokeObjectURL(url);
    this.urls.delete(id);
    unneeded(id);
    del(id, outboxStore).catch(() => {});
    del(id, blobStore).catch(() => {});
    del(id, blobIndex).catch(() => {});
  }

  /** Forgets the downloads whose IDs start with one of `starts`. */
  async removeAll(starts: string[]) {
    const kept = (await keys(blobStore).catch(() => [])) as string[];
    for (const id of new Set([...this.urls.keys(), ...kept])) if (starts.some((start) => id.startsWith(start))) this.remove(id);
  }

  private schedulePrune() {
    clearTimeout(this.pruneTimer);
    this.pruneTimer = setTimeout(() => void this.prune(), 2000);
  }

  /** Forgets the least recently used downloads beyond the bound. Downloads the index has not seen are counted first. */
  async prune() {
    try {
      const index = new Map((await entries(blobIndex)) as [string, DownloadUse][]);
      for (const id of (await keys(blobStore)) as string[]) {
        if (index.has(id)) continue;
        const data = (await get(id, blobStore)) as Blob | undefined;
        if (data) index.set(id, { size: data.size, used: 0 });
      }
      for (const id of overLimit([...index], this.limit)) {
        await del(id, blobStore);
        await del(id, blobIndex);
      }
    } catch {
      /* tried again after the next download */
    }
  }

  async clear() {
    for (const url of this.urls.values()) URL.revokeObjectURL(url);
    this.urls.clear();
    await Promise.all([clear(blobStore), clear(blobIndex), clear(outboxStore)].map((p) => p.catch(() => {})));
  }
}

/** Asks the browser to keep this site's storage under pressure, so unsent attachments survive. */
export async function persistStorage(): Promise<boolean> {
  try {
    return (await navigator.storage?.persist?.()) ?? false;
  } catch {
    return false;
  }
}

export function base64ToBlob(data: string, mime: string): Blob {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return new Blob([bytes], { type: mime });
}

export async function blobToBase64(blob: Blob): Promise<string> {
  const buffer = new Uint8Array(await blob.arrayBuffer());
  let binary = "";
  for (let i = 0; i < buffer.length; i += 0x8000) binary += String.fromCharCode(...buffer.subarray(i, i + 0x8000));
  return btoa(binary);
}

async function sha256(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Narrated audio by text, its pieces in order, so a replay never asks the server again. */
export const narrationCache = {
  async get(text: string): Promise<Blob[] | undefined> {
    try {
      const parts: unknown = await get(await sha256(text), narrationStore);
      return Array.isArray(parts) && parts.length && parts.every((p) => p instanceof Blob) ? parts : undefined;
    } catch {
      return undefined;
    }
  },
  async put(text: string, parts: Blob[]) {
    try {
      const name = await sha256(text);
      await set(name, parts, narrationStore);
      // Keep it bounded: a few hundred replies is plenty.
      const all = await keys(narrationStore);
      if (all.length > 300) await Promise.all(all.slice(0, all.length - 300).map((k) => del(k, narrationStore)));
    } catch {
      /* cache only */
    }
  },
  clear: () => clear(narrationStore).catch(() => {}),
};
