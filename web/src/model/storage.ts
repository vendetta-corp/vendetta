// What this browser keeps: credentials and small preferences in localStorage,
// chat history, attachments, and narrated audio in IndexedDB.
import { createStore, del, entries, get, set, clear, keys } from "idb-keyval";
import { type ChatState, restoreState, saveState } from "../kit/chatState";
import type { KeptVoice } from "../kit/voice";

const state = createStore("muxscope-state", "kv");
/** Attachments downloaded from Muxscope: a cache, bounded, any of it fetched again on demand. */
const blobStore = createStore("muxscope-blobs", "blobs");
/** Each download's size and when it was last used, by ID, for the bound. */
const blobIndex = createStore("muxscope-blob-index", "index");
/** What only this browser has: uploads not yet sent and voice notes kept until Muxscope accepts them. Never bounded. */
const outboxStore = createStore("muxscope-outbox", "blobs");
const narrationStore = createStore("muxscope-narration", "audio");
/** Each chat's unsent attachments, by chat, as its draft keeps them: only on this device. */
const draftStore = createStore("muxscope-drafts", "attachments");

export interface StoredCredentials {
  server: string;
  token: string;
  device?: string;
}

const PREFIX = "muxscope.";

export function readLocal<T>(name: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(PREFIX + name);
    return raw === null ? fallback : (JSON.parse(raw) as T);
  } catch {
    return fallback;
  }
}

export function writeLocal(name: string, value: unknown) {
  try {
    if (value === undefined || value === null) localStorage.removeItem(PREFIX + name);
    else localStorage.setItem(PREFIX + name, JSON.stringify(value));
  } catch {
    // Private windows and full storage still work for this session.
  }
}

export const credentials = {
  load: () => readLocal<StoredCredentials | null>("credentials", null),
  save: (value: StoredCredentials) => writeLocal("credentials", value),
  clear: () => writeLocal("credentials", null),
};

export const persistence = {
  async load(): Promise<ChatState | undefined> {
    try {
      const saved = await get("chat", state);
      return saved ? restoreState(saved) : undefined;
    } catch {
      return undefined;
    }
  },
  async save(value: ChatState) {
    try {
      await set("chat", saveState(value), state);
    } catch {
      // History is a cache of the server's; losing a save is harmless.
    }
  },
  async clear() {
    try {
      await del("chat", state);
    } catch {
      /* nothing to clear */
    }
  },
};

/** The owner's voice notes this browser keeps until Muxscope accepts them: which, not their audio, which is in the blob store. */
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
    try {
      await set("keptVoice", value, state);
    } catch {
      // The audio is still in the blob store; only its bound is lost.
    }
  },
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

/** What a draft's attachments are, for the chat list: "Photo", "3 photos", "Video", "2 files". */
export function draftAttachmentsLabel(kinds: DraftAttachment["kind"][]): string | undefined {
  if (!kinds.length) return undefined;
  const one = kinds.every((k) => k === kinds[0]) ? kinds[0] : undefined;
  const [single, plural] = one === "photo" ? ["Photo", "photos"] : one === "video" ? ["Video", "videos"] : one === "voice" ? ["Voice note", "voice notes"] : one === "document" ? ["File", "files"] : ["Attachment", "attachments"];
  return kinds.length === 1 ? single : `${kinds.length} ${plural}`;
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
  async save(chat: string, list: DraftAttachment[]) {
    try {
      if (list.length) await set(chat, list.map(({ kind, mime, data, fileName, duration }) => ({ kind, mime, data, fileName, duration })), draftStore);
      else await del(chat, draftStore);
    } catch {
      // Storage refused: the draft keeps its attachments for this visit only.
    }
  },
  clear: () => clear(draftStore).catch(() => {}),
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
    const url = URL.createObjectURL(data);
    const old = this.urls.get(id);
    if (old) URL.revokeObjectURL(old);
    this.urls.set(id, url);
    if (kept) set(id, data, outboxStore).catch(() => {});
    else void this.download(id, data);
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

  /** No longer kept, as a voice note Muxscope accepted: it stays as a download, under the bound. */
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
    del(id, outboxStore).catch(() => {});
    del(id, blobStore).catch(() => {});
    del(id, blobIndex).catch(() => {});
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
