// What this browser keeps: credentials and small preferences in localStorage,
// chat history, attachments, and narrated audio in IndexedDB.
import { createStore, del, get, set, clear, keys } from "idb-keyval";
import { type ChatState, STATE_VERSION, restoreState } from "../kit/chatState";
import type { KeptVoice } from "../kit/voice";

const state = createStore("muxscope-state", "kv");
const blobStore = createStore("muxscope-blobs", "blobs");
const narrationStore = createStore("muxscope-narration", "audio");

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
      await set("chat", { ...value, version: STATE_VERSION }, state);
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

/** Attachments by server ID, held as Blobs with object URLs made on demand. */
export class BlobCache {
  private urls = new Map<string, string>();

  url(id: string): string | undefined {
    return this.urls.get(id);
  }

  async load(id: string): Promise<string | undefined> {
    const cached = this.urls.get(id);
    if (cached) return cached;
    try {
      const value = (await get(id, blobStore)) as Blob | undefined;
      if (!value) return undefined;
      const url = URL.createObjectURL(value);
      this.urls.set(id, url);
      return url;
    } catch {
      return undefined;
    }
  }

  store(id: string, data: Blob): string {
    const url = URL.createObjectURL(data);
    const old = this.urls.get(id);
    if (old) URL.revokeObjectURL(old);
    this.urls.set(id, url);
    set(id, data, blobStore).catch(() => {});
    return url;
  }

  async blob(id: string): Promise<Blob | undefined> {
    try {
      return (await get(id, blobStore)) as Blob | undefined;
    } catch {
      return undefined;
    }
  }

  /** Forgets one attachment, as a discarded message's. */
  remove(id: string) {
    const url = this.urls.get(id);
    if (url) URL.revokeObjectURL(url);
    this.urls.delete(id);
    del(id, blobStore).catch(() => {});
  }

  async clear() {
    for (const url of this.urls.values()) URL.revokeObjectURL(url);
    this.urls.clear();
    await clear(blobStore).catch(() => {});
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
