// The media viewer's state outside React: what it shows, opened from anywhere,
// and what other features add to it (marks, captions).
import type { ComponentType } from "react";
import { useSyncExternalStore } from "react";
import type { Blob, Message } from "../kit/models";
import { isVisual } from "../kit/media";
import type { Stream } from "./media";

/** A photo or video the viewer pages through, with the message it came in. */
export interface ViewerItem {
  /** The blob's ID. */
  id: string;
  blob: Blob;
  /** The message it came in, when known. */
  message?: string;
  topic?: string;
}

/** What opens the viewer. */
export interface ViewerRequest {
  items: ViewerItem[];
  /** The item shown first, by blob ID. */
  start: string;
  /** Where a video starts, in seconds: it stays paused there unless `autoplay`. */
  time?: number;
  autoplay?: boolean;
  /** The chat tile's player for `start`, handed over as it is: same element, time, and sound. */
  stream?: Stream;
  /** Whatever the opener passes to extensions, such as a sent reply's marks. */
  context?: unknown;
}

/** A tick (`end` absent) or a range on a video's filmstrip, in seconds. */
export interface ScrubberMarker {
  id: string;
  number: number;
  start: number;
  end?: number;
  selected?: boolean;
}

/** What extensions see of the viewer, and what they may do to it. */
export interface ViewerApi {
  /** The item shown. */
  item: ViewerItem;
  /** The video's place in seconds; 0 for a photo. */
  time: number;
  /** The video's length in seconds, once known; 0 for a photo. */
  duration: number;
  playing: boolean;
  /** Frames a second: the blob's, else 30. */
  fps: number;
  /** The shown video's player; undefined for a photo or until it loads. */
  stream?: Stream;
  /** The opener's `context`. */
  context?: unknown;
  /** To `seconds`; `exact` lands on that frame, else wherever is quickest while dragging. */
  seek(seconds: number, exact?: boolean): void;
  play(): void;
  pause(): void;
  /** One frame forward (1) or back (-1), paused. */
  step(frames: number): void;
  /** Pages to another item, by blob ID, optionally at a time, paused. */
  show(id: string, time?: number): void;
  close(): void;
}

/**
 * Something drawn in or beside the viewer by another feature. Components get
 * the API and re-render whenever the viewer's item, time, or play state changes.
 */
export interface ViewerExtension {
  key: string;
  /** Over the picture, in a box exactly the picture's size and place (zoomed with a photo): 0..1 coordinates map onto it. */
  Overlay?: ComponentType<{ api: ViewerApi }>;
  /** Above the video's controls, clear of their shade: captions. */
  Caption?: ComponentType<{ api: ViewerApi }>;
  /** Buttons at the start of the top bar's actions, such as Mark. */
  Toolbar?: ComponentType<{ api: ViewerApi }>;
  /** Ticks and ranges on the filmstrip; call `refreshViewer()` when they change. */
  markers?(api: ViewerApi): ScrubberMarker[];
  /** A tap on one of its markers; without it the viewer pauses and lands on the marker's start. */
  onMarker?(marker: ScrubberMarker, api: ViewerApi): void;
}

type Listener = () => void;
const listeners = new Set<Listener>();
let request: ViewerRequest | undefined;
let extensions: ViewerExtension[] = [];
let version = 0;

function changed() {
  version += 1;
  listeners.forEach((l) => l());
}

function subscribe(listener: Listener) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** Opens the viewer over everything; one at a time. */
export function openMedia(next: ViewerRequest) {
  request = next;
  changed();
}

/** Whether the viewer is open. */
export function mediaOpen(): boolean {
  return !!request;
}

export function closeMedia() {
  request = undefined;
  changed();
}

/** The viewer's request while it is open. */
export function useViewerRequest(): ViewerRequest | undefined {
  return useSyncExternalStore(subscribe, () => request);
}

/** Adds an extension; the returned function removes it. A key added again replaces the one before. */
export function registerViewerExtension(extension: ViewerExtension): () => void {
  extensions = [...extensions.filter((e) => e.key !== extension.key), extension];
  changed();
  return () => {
    extensions = extensions.filter((e) => e !== extension);
    changed();
  };
}

/** Draws extensions again, as after their markers changed. */
export function refreshViewer() {
  changed();
}

export function useViewerExtensions(): { extensions: ViewerExtension[]; version: number } {
  const v = useSyncExternalStore(subscribe, () => version);
  return { extensions, version: v };
}

/** Which stream the viewer holds for a blob, so the chat's tile shows its poster meanwhile. */
const lent = new Map<string, Stream>();
export function lendStream(stream: Stream) {
  lent.set(stream.blob.id, stream);
  changed();
}
export function returnStream(stream: Stream) {
  if (lent.get(stream.blob.id) === stream) lent.delete(stream.blob.id);
  changed();
}
export function useLent(stream: Stream | undefined): boolean {
  useSyncExternalStore(subscribe, () => version);
  return !!stream && lent.get(stream.blob.id) === stream;
}

/**
 * Every photo and video in a chat's messages, in order, each once (a history
 * copy shares its live messages' blobs), with the message it came in.
 */
export function chatMedia(messages: Message[], topic?: string): ViewerItem[] {
  const seen = new Set<string>();
  const items: ViewerItem[] = [];
  for (const message of messages) {
    for (const blob of message.blobs) {
      if (!isVisual(blob) || seen.has(blob.id)) continue;
      seen.add(blob.id);
      items.push({ id: blob.id, blob, message: message.id, topic: topic ?? message.topic });
    }
  }
  return items;
}
