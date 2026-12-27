// Videos' subtitle tracks: each loaded once through `media`, kept in this
// browser by its ID (which names its content), and parsed; and which track
// the owner turned on for each video. Off unless chosen: these videos burn
// their captions in.
import { useSyncExternalStore } from "react";
import { clear, get, set } from "idb-keyval";
import { type CaptionSpan, type Cue, captionSpans, parseVtt, tracks } from "../kit/vtt";
import type * as Wire from "../kit/wire";
import { openStore, readHere, writeHere } from "./servers";

/** A track's WebVTT, fetched through the `media` grant; `fresh` asks for a new URL. Undefined when it fails or is gone. */
export type TrackFetcher = (id: string, fresh: boolean) => Promise<string | undefined>;

const CHOICES = "captionChoices";

export class Subtitles {
  /** Loaded tracks' cues, by track. */
  cues: Record<string, Cue[]> = {};
  /** What each loaded track shows over its video, by track. */
  captions: Record<string, CaptionSpan[]> = {};
  /** The track turned on over each video, by video. */
  choices: Record<string, string> = readHere<Record<string, string>>(CHOICES, {});
  version = 0;
  private loading = new Map<string, Promise<Cue[] | undefined>>();
  private listeners = new Set<() => void>();
  private kept = (() => {
    try {
      return openStore("vendetta-subtitles", "tracks");
    } catch {
      return undefined;
    }
  })();

  constructor(private fetcher: TrackFetcher) {}

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private changed() {
    this.version++;
    for (const listener of this.listeners) listener();
  }

  /** The track shown over `video`, if the owner turned one on and it is still kept. */
  chosen(video: { id: string; subtitles?: Wire.Subtitle[] }): Wire.Subtitle | undefined {
    const id = this.choices[video.id];
    return id ? tracks(video).find((track) => track.id === id) : undefined;
  }

  /** Turns a track on for a video, or off with undefined; kept in this browser. */
  choose(video: { id: string }, track: Wire.Subtitle | undefined) {
    const choices = { ...this.choices };
    if (track) choices[video.id] = track.id;
    else delete choices[video.id];
    this.choices = choices;
    writeHere(CHOICES, choices);
    this.changed();
  }

  /** The track's cues, loaded once: from this browser's copy, else through `media`, asking for a new URL once. */
  load(track: { id: string }): Promise<Cue[] | undefined> {
    const hit = this.cues[track.id];
    if (hit) return Promise.resolve(hit);
    const running = this.loading.get(track.id);
    if (running) return running;
    const task = (async () => {
      try {
        const saved = this.kept ? await get<string>(track.id, this.kept) : undefined;
        const parsed = saved !== undefined ? parseVtt(saved) : undefined;
        if (parsed) return parsed;
      } catch {
        // A browser that keeps nothing fetches it again.
      }
      for (const fresh of [false, true]) {
        const text = await this.fetcher(track.id, fresh).catch(() => undefined);
        const parsed = text !== undefined ? parseVtt(text) : undefined;
        if (!parsed) continue;
        if (this.kept) void set(track.id, text, this.kept).catch(() => {});
        return parsed;
      }
      return undefined;
    })();
    this.loading.set(track.id, task);
    void task.then((result) => {
      this.loading.delete(track.id);
      if (result) {
        this.cues = { ...this.cues, [track.id]: result };
        this.captions = { ...this.captions, [track.id]: captionSpans(result) };
        this.changed();
      }
    });
    return task;
  }

  /** Forgets every track and choice, as unpairing does. */
  async clear() {
    this.cues = {};
    this.captions = {};
    this.choices = {};
    this.loading.clear();
    writeHere(CHOICES, null);
    if (this.kept) await clear(this.kept).catch(() => {});
    this.changed();
  }
}

/** Re-renders when tracks load or a choice changes. */
export function useSubtitles(subtitles: Subtitles): Subtitles {
  useSyncExternalStore(subtitles.subscribe, () => subtitles.version);
  return subtitles;
}
