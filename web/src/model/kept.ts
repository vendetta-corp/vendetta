// Videos and audio files kept on this device once played: the whole copy by
// blob ID, kept only when its size matches the blob's, 1 GiB at most, the least
// recently used dropped first. Every player, poster, and frame reads through it.
import { del, entries, get, set, clear } from "idb-keyval";
import { KEPT_CAP, type KeptCopy, evictions, wholeCopy } from "../kit/media";
import type { Blob as MediaBlob } from "../kit/models";
import { openStore } from "./servers";

/** Where copies live: IndexedDB in the browser, memory in tests. */
export interface KeptBackend {
  read(id: string): Promise<{ data: Blob; used: number } | undefined>;
  write(id: string, value: { data: Blob; used: number }): Promise<void>;
  /** Marks a copy as just used, without touching its bytes. */
  use(id: string, used: number): Promise<void>;
  remove(id: string): Promise<void>;
  /** Every copy's size and last use. */
  list(): Promise<KeptCopy[]>;
  clear(): Promise<void>;
}

/** Copies in their own IndexedDB store, apart from attachments and uploads. */
export function indexedBackend(): KeptBackend {
  const copies = openStore("vendetta-kept-media", "copies");
  // Sizes and uses apart, so trimming never reads the copies themselves.
  const index = openStore("vendetta-kept-media-index", "index");
  return {
    async read(id) {
      const data = await get<Blob>(id, copies);
      const meta = await get<{ bytes: number; used: number }>(id, index);
      return data && meta ? { data, used: meta.used } : undefined;
    },
    async write(id, value) {
      await set(id, value.data, copies);
      await set(id, { bytes: value.data.size, used: value.used }, index);
    },
    async use(id, used) {
      const meta = await get<{ bytes: number; used: number }>(id, index);
      if (meta) await set(id, { ...meta, used }, index);
    },
    async remove(id) {
      await del(id, index);
      await del(id, copies);
    },
    async list() {
      return (await entries<string, { bytes: number; used: number }>(index)).map(([id, meta]) => ({ id, bytes: meta.bytes, used: meta.used }));
    },
    async clear() {
      await clear(index);
      await clear(copies);
    },
  };
}

/** One try's answer to a request for the bytes from `from` on, as far as they came. */
export interface Piece {
  answer: RangeAnswer;
  data: Blob;
}

export interface KeptOptions {
  backend: KeptBackend;
  cap?: number;
  /** One try at a URL from byte `from`; tests stand in for it. */
  download?: (url: string, from: number, signal: AbortSignal) => Promise<Piece>;
  now?: () => number;
  /** The backoff's unit and the wait while held, in milliseconds: tests shorten them. */
  backoffMs?: number;
  pauseMs?: number;
}

/** What to do with an answer to a request for the bytes from `offset` on (iOS's `VideoKeeping.answer`). */
export type RangeAnswer = "append" | "restart" | "refused";

export function rangeAnswer(status: number, contentRange: string | null | undefined, offset: number): RangeAnswer {
  if (status === 200) return "restart";
  if (status !== 206) return "refused";
  const start = /^bytes (\d+)-/i.exec(contentRange?.trim() ?? "")?.[1];
  return start !== undefined && Number(start) === offset ? "append" : "refused";
}

/** Failed tries in a row, none adding a byte, after which a download stops. */
export const KEPT_TRIES = 4;

/** Units to wait before the next try after `failures` in a row. */
export function backoff(failures: number): number {
  return Math.min(8, 2 ** Math.max(0, failures - 1));
}

/** Reads what a URL serves from `from` on, keeping every byte that came if the link drops. */
async function fetchPiece(url: string, from: number, signal: AbortSignal): Promise<Piece> {
  const chunks: BlobPart[] = [];
  let answer: RangeAnswer = "refused";
  try {
    // Past the browser's cache, which may hold only the ranges a player read; the size check judges the rest.
    const response = await fetch(url, { cache: "no-store", headers: { Range: `bytes=${from}-` }, signal });
    answer = rangeAnswer(response.status, response.headers.get("Content-Range"), from);
    if (answer === "refused" || !response.body) return { answer: "refused", data: new Blob() };
    const reader = response.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      chunks.push(value as BlobPart);
    }
  } catch {
    // Cut or aborted: what came is kept.
  }
  return { answer, data: new Blob(chunks) };
}

export class KeptMedia {
  private backend: KeptBackend;
  private cap: number;
  private download: (url: string, from: number, signal: AbortSignal) => Promise<Piece>;
  private now: () => number;
  private backoffMs: number;
  private pauseMs: number;
  private downloads = new Map<string, Promise<boolean>>();
  /** Blobs whose stream is short of data: their downloads wait. */
  private held = new Set<string>();
  /** The try under way for each download, aborted when it is held. */
  private tries = new Map<string, AbortController>();
  /** One object URL per copy for the page's life, so every player of a blob shares it. */
  private urls = new Map<string, string>();
  /** Copies open in a player, by how many: never dropped. */
  private playing = new Map<string, number>();
  /** One more each clear: a download begun before it keeps nothing after. */
  private generation = 0;
  /** Downloads begun, by blob: tests read it. */
  fetches = new Map<string, number>();

  constructor(options: KeptOptions) {
    this.backend = options.backend;
    this.cap = options.cap ?? KEPT_CAP;
    this.download = options.download ?? fetchPiece;
    this.now = options.now ?? Date.now;
    this.backoffMs = options.backoffMs ?? 1000;
    this.pauseMs = options.pauseMs ?? 500;
  }

  /** The whole copy's URL, if this device has one; marked as just used. A copy of the wrong size goes. */
  async url(blob: MediaBlob): Promise<string | undefined> {
    const held = this.urls.get(blob.id);
    if (held) {
      void this.touch(blob.id);
      return held;
    }
    let copy: { data: Blob; used: number } | undefined;
    try {
      copy = await this.backend.read(blob.id);
    } catch {
      return undefined;
    }
    if (!copy) return undefined;
    if (!wholeCopy(copy.data.size, blob.size)) {
      await this.drop(blob.id);
      return undefined;
    }
    void this.touch(blob.id);
    const url = this.urls.get(blob.id) ?? URL.createObjectURL(copy.data.type ? copy.data : new Blob([copy.data], { type: blob.mime }));
    this.urls.set(blob.id, url);
    return url;
  }

  private async touch(id: string) {
    try {
      await this.backend.use(id, this.now());
    } catch {
      // Its use time is a hint for trimming, nothing more.
    }
  }

  /** Whether a download for this blob is under way. */
  downloading(id: string): Promise<boolean> | undefined {
    return this.downloads.get(id);
  }

  /** Holds a blob's download while its stream waits for data, so the player gets the link. */
  hold(id: string, on: boolean) {
    if (on) {
      if (this.held.has(id)) return;
      this.held.add(id);
      this.tries.get(id)?.abort();
    } else this.held.delete(id);
  }

  /**
   * Downloads the whole blob once, in the background, from the URL it
   * streams from; one download per blob. A cut try goes on by range from
   * what came, with a new URL from `refresh` after a failure, until tries in
   * a row add nothing. True once it is kept.
   */
  keep(blob: MediaBlob, url: string, refresh?: () => Promise<string | undefined>): Promise<boolean> {
    const running = this.downloads.get(blob.id);
    if (running) return running;
    if (blob.size <= 0 || blob.size > this.cap) return Promise.resolve(false);
    const generation = this.generation;
    const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
    const task = (async () => {
      if (await this.url(blob)) return true;
      this.fetches.set(blob.id, (this.fetches.get(blob.id) ?? 0) + 1);
      let parts: BlobPart[] = [];
      let had = 0;
      let failures = 0;
      while (!wholeCopy(had, blob.size)) {
        // Cleared while it downloaded (an unpair): nothing is kept.
        if (generation !== this.generation) return false;
        if (this.held.has(blob.id)) {
          await wait(this.pauseMs);
          continue;
        }
        const control = new AbortController();
        this.tries.set(blob.id, control);
        const piece = await this.download(url, had, control.signal);
        this.tries.delete(blob.id);
        const before = had;
        if (piece.answer === "restart") [parts, had] = [[], 0];
        if (piece.answer !== "refused" && piece.data.size > 0) {
          parts.push(piece.data);
          had += piece.data.size;
        }
        // Longer than the blob: not its bytes.
        if (had > blob.size) [parts, had] = [[], 0];
        const grew = had > before;
        if (wholeCopy(had, blob.size)) break;
        // Held for the player: no failure, it goes on once let go.
        if (this.held.has(blob.id)) continue;
        failures = grew ? 1 : failures + 1;
        if (failures >= KEPT_TRIES) return false;
        await wait(backoff(failures) * this.backoffMs);
        if (generation !== this.generation) return false;
        url = (await refresh?.()) ?? url;
      }
      if (generation !== this.generation) return false;
      const data = new Blob(parts, { type: blob.mime });
      try {
        await this.backend.write(blob.id, { data, used: this.now() });
      } catch {
        // Out of room or storage refused: it streams next time too.
        return false;
      }
      await this.trim(blob.id);
      return true;
    })().finally(() => {
      this.downloads.delete(blob.id);
      this.held.delete(blob.id);
    });
    this.downloads.set(blob.id, task);
    return task;
  }

  opened(id: string) {
    this.playing.set(id, (this.playing.get(id) ?? 0) + 1);
  }

  closed(id: string) {
    const n = (this.playing.get(id) ?? 1) - 1;
    if (n > 0) this.playing.set(id, n);
    else this.playing.delete(id);
  }

  /** A copy that won't play goes, so the next player streams. */
  async drop(id: string) {
    const url = this.urls.get(id);
    if (url) {
      this.urls.delete(id);
      URL.revokeObjectURL(url);
    }
    try {
      await this.backend.remove(id);
    } catch {
      // Gone already.
    }
  }

  /** Drops the least recently used copies over the cap, never one playing, downloading, or just kept. */
  async trim(keeping?: string) {
    let copies: KeptCopy[];
    try {
      copies = await this.backend.list();
    } catch {
      return;
    }
    const keep = new Set([...this.downloads.keys(), ...this.playing.keys(), ...(keeping ? [keeping] : [])]);
    for (const id of evictions(copies, this.cap, keep)) await this.drop(id);
  }

  /** Lets go of every copy; a download still running keeps nothing. */
  async clear() {
    this.generation += 1;
    for (const url of this.urls.values()) URL.revokeObjectURL(url);
    this.urls.clear();
    try {
      await this.backend.clear();
    } catch {
      // Nothing to clear.
    }
  }
}

/** This browser's kept copies. */
export const keptMedia = new KeptMedia({ backend: indexedBackend() });
