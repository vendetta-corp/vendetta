// The terminal screens the canvas shows, read about once a second for the
// windows in view. Each window listens to its own chat's screen, so a change
// redraws only that window.
import { useCallback, useSyncExternalStore } from "react";
import type { Screen } from "../kit/screen";
import { store } from "./store";

type Listener = () => void;

export class ScreenFeed {
  private screens = new Map<string, Screen>();
  private listeners = new Map<string, Set<Listener>>();

  get(topic: string): Screen | undefined {
    return this.screens.get(topic);
  }

  subscribe(topic: string, listener: Listener): () => void {
    let set = this.listeners.get(topic);
    if (!set) this.listeners.set(topic, (set = new Set()));
    set.add(listener);
    return () => {
      set.delete(listener);
      if (!set.size) this.listeners.delete(topic);
    };
  }

  /** Reads these chats' screens, sending each hash last read so unchanged ones come back without lines. */
  async read(topics: string[]): Promise<boolean> {
    const replies = await store.readScreens(topics.map((topic) => ({ topic, hash: this.screens.get(topic)?.hash })));
    if (!replies) return false;
    for (const reply of replies) {
      const known = this.screens.get(reply.topic);
      let next: Screen | undefined;
      if (reply.lines) next = reply;
      else if (reply.unavailable) next = known?.unavailable === reply.unavailable ? known : { topic: reply.topic, unavailable: reply.unavailable };
      if (!next || next === known) continue;
      this.screens.set(reply.topic, next);
      for (const listener of this.listeners.get(reply.topic) ?? []) listener();
    }
    return true;
  }
}

export const screens = new ScreenFeed();

/** A chat's latest screen, redrawing when it changes. */
export function useScreen(topic: string | undefined): Screen | undefined {
  const subscribe = useCallback((listener: Listener) => (topic ? screens.subscribe(topic, listener) : () => {}), [topic]);
  return useSyncExternalStore(subscribe, () => (topic ? screens.get(topic) : undefined));
}
