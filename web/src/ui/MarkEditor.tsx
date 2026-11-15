// The owner's marks on one reply's photos, videos, and audio files: boxes and
// highlights, each with a note, on photos and paused frames, and frames and
// segments of videos and sounds. Closing keeps a draft; Send replies.
import { KIT } from "../kit/constants";
import { ArrowUp, ChevronLeft, Highlighter, ChevronRight, Image as ImageIcon, Mic, MicOff, Pause, Play, Trash2, Video, Volume2, VolumeX, Waves, X } from "lucide-react";
import { type ComponentType, createContext, type RefObject, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import * as chat from "../kit/chatState";
import {
  type DraftMark,
  type MarkDraft,
  type MarkPicture,
  type MarkRegion,
  type MediaItem,
  type VoiceClip,
  MAX_MARKS,
  VideoFrames,
  addMark,
  canMark,
  draftProblem,
  findMark,
  fitted,
  frameMs,
  isAudioFile,
  isImage,
  isVideo,
  markDuration,
  markPictures,
  markSummary,
  markTime,
  marksOn,
  mediaItems,
  newDraft,
  removeMark,
  updateMark,
  voiceProblem,
  voiceSecondsLeft,
} from "../kit/marks";
import { framesPerSecond } from "../kit/media";
import type { Blob } from "../kit/models";
import type * as Wire from "../kit/wire";
import type { EditorStart } from "../model/marks";
import { Recorder } from "../model/recorder";
import { store, useApp } from "../model/store";
import { Spinner, cx } from "./common";
import { MarkCanvas, type MarkTool, TOOLS } from "./MarkCanvas";
import { loadImage, markedJpeg } from "./markDrawing";
import { grabFrames, seekExact, spoiledSource, still, videoSource } from "./markFrames";
import { AudioStage, Scrubber, markers, peaksOf } from "./MarkTimeline";
import { AudioBubble, claimSound } from "./Media";

export const NO_VOICE = "Voice notes need transcription in Muxscope. Type the note instead.";

/** What the editor shares with parts others add to it, such as a video's cues. */
export interface MarkEditorState {
  item: MediaItem;
  draft: MarkDraft;
  /** Saves the draft, renumbered. */
  update(draft: MarkDraft): void;
  selected?: string;
  select(id: string | undefined): void;
  /** The editor's own player for the video or sound shown, once it has loaded. */
  media: RefObject<HTMLVideoElement | null>;
  /** Where the owner stands, in seconds, and as the milliseconds a mark takes. */
  time: number;
  timeMs: number;
  playing: boolean;
  /** Goes to a time and shows its exact frame. */
  seek(seconds: number): void;
  /** Runs `action` once the editor stands on the exact frame shown, pausing first if it plays. */
  onFrame(action: () => void): void;
  /** Pauses where it stands, for what moves the time itself. */
  stop(): void;
}

export const MarkEditorContext = createContext<MarkEditorState | undefined>(undefined);
export const useMarkEditor = () => useContext(MarkEditorContext);

/** Parts others add: over the stage (captions), and the panel beside the marks list (a video's cues). */
export const editorParts: { stage?: ComponentType; panel?: ComponentType; tools?: ComponentType } = {};

/** Opens the editor on the reply a chat's photo, video, or audio file came in. */
export function openMarks(topic: string | undefined, blob: string, time?: number) {
  store.marks.open({ topic, blob, time });
}

/** The reply an item came in, in the chat as it is now: what one marks session holds. */
export function markableItems(topic: string | undefined, blob: string): MediaItem[] | undefined {
  const items = mediaItems(store.state.messages[chat.key(topic)] ?? []);
  const item = items.find((i) => i.blob.id === blob);
  if (!item || !canMark(item)) return undefined;
  return items.filter((i) => i.group === item.group && canMark(i));
}

/** The editor, while one is open. */
export function MarkEditorHost() {
  const start = useApp((s) => s.marks.editing);
  const ready = useApp((s) => s.marks.ready);
  if (!start || !ready) return null;
  return <EditorFor key={`${start.topic}:${start.blob}`} start={start} />;
}

function EditorFor({ start }: { start: EditorStart }) {
  // The reply's media as it was when the editor opened.
  const [items] = useState(() => markableItems(start.topic, start.blob));
  useEffect(() => {
    if (!items?.length) store.marks.close();
  }, [items]);
  if (!items?.length) return null;
  return <MarkEditor items={items} start={start.blob} time={start.time ?? 0} onClose={() => store.marks.close()} />;
}

/** A saved draft brought up to the media shown now: their order, and which are sounds. */
function restored(saved: MarkDraft | undefined, items: MediaItem[]): MarkDraft {
  const group = items[0].group;
  const blobs = items.map((i) => i.blob.id);
  const audio = items.filter((i) => isAudioFile(i.blob)).map((i) => i.blob.id);
  return saved ? { ...saved, blobs, audio } : newDraft(group, items[0].topic, blobs, audio);
}

function frameRate(blob: Blob): number {
  return framesPerSecond(blob.frameRate);
}

/** As the server lists a blob. */
function wireBlob(blob: Blob): Wire.BlobRef {
  return {
    id: blob.id,
    mime: blob.mime,
    size: blob.size,
    ...(blob.width !== undefined ? { width: blob.width } : {}),
    ...(blob.height !== undefined ? { height: blob.height } : {}),
    ...(blob.fileName !== undefined ? { file_name: blob.fileName } : {}),
    ...(blob.durationMs !== undefined ? { duration_ms: blob.durationMs } : {}),
    ...(blob.frameRate !== undefined ? { frame_rate: blob.frameRate } : {}),
  };
}

/** Keys the media viewer acts on, which never reach it while the editor is over it. */
const VIEWER_KEYS = new Set(["Escape", "ArrowLeft", "ArrowRight", " ", ",", ".", "+", "=", "-", "0"]);

const isTyping = (target: EventTarget | null) => target instanceof HTMLElement && !!target.closest("input, textarea, [contenteditable]");

export function MarkEditor({ items, start, time: startTime = 0, onClose }: { items: MediaItem[]; start: string; time?: number; onClose: () => void }) {
  const group = items[0].group;
  const transcription = useApp((s) => s.state.transcription);
  const voiceLimit = useApp((s) => s.state.voiceMaxSeconds) ?? KIT.voiceSeconds;
  const [current, setCurrent] = useState(items.some((i) => i.blob.id === start) ? start : items[0].blob.id);
  const [draft, setDraftState] = useState(() => restored(store.marks.draft(group), items));
  const [tool, setTool] = useState<MarkTool>("box");
  const [selected, setSelected] = useState<string>();
  /** A mark just made: its note takes the keyboard. */
  const [justAdded, setJustAdded] = useState<string>();
  const [composing, setComposing] = useState(false);
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string>();
  const [pictures, setPictures] = useState(() => new Map<string, CanvasImageSource>());
  const [times, setTimes] = useState<Record<string, number>>(() => Object.fromEntries(items.filter((i) => !isImage(i.blob)).map((i) => [i.blob.id, i.blob.id === start ? startTime : 0])));
  const [pendingIn, setPendingIn] = useState<number>();
  const [frameProblem, setFrameProblem] = useState<string>();
  const [strips, setStrips] = useState<Record<string, HTMLCanvasElement[]>>({});
  const [waves, setWaves] = useState<Record<string, number[]>>({});
  const [player, setPlayer] = useState<{ blob?: string; url?: string; duration: number; live: boolean; playing: boolean; soundOff: boolean; failed?: string }>({ duration: 0, live: false, playing: false, soundOff: false });
  const [scrubbing, setScrubbing] = useState(false);
  const [liveTime, setLiveTime] = useState(0);
  const media = useRef<HTMLVideoElement>(null);
  const note = useRef<HTMLTextAreaElement>(null);
  const reading = useRef(0);

  const item = items.find((i) => i.blob.id === current)!;
  const video = isVideo(item.blob);
  const audio = isAudioFile(item.blob);
  const timed = video || audio;
  const fps = audio ? 10 : frameRate(item.blob);
  const time = player.live || scrubbing ? liveTime : (times[current] ?? 0);
  const timeMs = Math.round(time * 1000);
  const frameSlop = Math.floor(1000 / fps / 2) + 1;
  const key = video ? `${current}@${timeMs}` : current;
  const picture = pictures.get(key);
  const duration = player.blob === current ? player.duration : (item.blob.durationMs ?? 0) / 1000;

  const save = useCallback(
    (next: MarkDraft) => {
      setDraftState(next);
      store.marks.setDraft(group, next);
    },
    [group],
  );

  // What the marks reply to: the message of the first mark's media, so the message replied to carries a mark.
  const replyTo = (draft.marks[0] && items.find((i) => i.blob.id === draft.marks[0].blob)?.message) ?? items[0].message;

  /** A time the editor can show an exact frame at. */
  const clamped = useCallback((seconds: number) => VideoFrames.clamp(seconds, player.blob === current ? player.duration : 0, item.blob.durationMs, fps), [player.blob, player.duration, current, item.blob.durationMs, fps]);

  // MARK: Pictures

  // A photo's bytes, once.
  useEffect(() => {
    if (!isImage(item.blob) || pictures.has(current)) return;
    let alive = true;
    void (async () => {
      const url = await store.blobUrl(current);
      const image = url ? await loadImage(url).catch(() => undefined) : undefined;
      if (alive && image) setPictures((p) => new Map(p).set(current, image));
    })();
    return () => {
      alive = false;
    };
  }, [current, item.blob, pictures]);

  /** Reads the exact frame where the editor stands, falling back a few frames before. */
  const showFrame = useCallback(
    async (at: number, blob = current) => {
      const el = media.current;
      if (!el || !isVideo(items.find((i) => i.blob.id === blob)!.blob)) return;
      const k = `${blob}@${Math.round(at * 1000)}`;
      if (pictures.has(k)) return setFrameProblem(undefined);
      const token = ++reading.current;
      const frame = 1 / Math.max(fps, 1);
      for (let attempt = 0; attempt <= 3; attempt++) {
        const t = Math.max(0, at - attempt * frame);
        const sought = await seekExact(el, t);
        // A later read took over: this one stops, rather than seek the shared element to earlier frames.
        if (token !== reading.current) return;
        if (!sought) continue;
        const image = still(el);
        if (!image) continue;
        setFrameProblem(undefined);
        const shown = Math.round(t * 1000);
        // A frame read just before the one asked is where the editor stands.
        if (attempt > 0) setTimes((all) => ({ ...all, [blob]: t }));
        setPictures((p) => {
          // Few frames stay: the one shown and those marked.
          const keep = new Set(draft.marks.flatMap((m) => (m.time ? [`${m.blob}@${frameMs(m.time)}`] : [])));
          const next = new Map([...p].filter(([name]) => !name.includes("@") || keep.has(name) || name === k));
          return next.set(`${blob}@${shown}`, image);
        });
        return;
      }
      if (token === reading.current) setFrameProblem("This frame can't be read. Step back a frame.");
    },
    [current, items, pictures, fps, draft.marks],
  );

  // MARK: The editor's own player

  // Only the video or sound shown has a player; silent until Play.
  useEffect(() => {
    if (!timed) return;
    let alive = true;
    setPlayer({ blob: current, duration: (item.blob.durationMs ?? 0) / 1000, live: false, playing: false, soundOff: false });
    void (async () => {
      const source = await videoSource(item.blob);
      if (!alive) return;
      if (typeof source !== "string") {
        setPlayer((p) => ({ ...p, failed: source ? "No longer available" : "Couldn't load. Check the connection." }));
        return;
      }
      setPlayer((p) => ({ ...p, url: source }));
    })();
    return () => {
      alive = false;
      reading.current++;
      media.current?.pause();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current]);

  // Once loaded: its length, its exact frame, and its strip or waveform.
  const onLoaded = () => {
    const el = media.current;
    if (!el || player.blob !== current) return;
    const length = Number.isFinite(el.duration) ? el.duration : 0;
    setPlayer((p) => ({ ...p, duration: length }));
    const at = VideoFrames.clamp(times[current] ?? 0, length, item.blob.durationMs, fps);
    setTimes((all) => ({ ...all, [current]: at }));
    if (video) void showFrame(at);
    const url = player.url!;
    const blob = current;
    if (video && !strips[blob] && length > 0) {
      void grabFrames(url, Array.from({ length: 12 }, (_, i) => Math.round(((length * (i + 0.5)) / 12) * 1000)), 160).then((frames) => {
        if (frames.every(Boolean)) setStrips((s) => ({ ...s, [blob]: frames as HTMLCanvasElement[] }));
      });
    }
    if (audio && !waves[blob]) {
      void (async () => {
        try {
          const bytes = await (await fetch(url)).arrayBuffer();
          const context = new OfflineAudioContext(1, 1, 44_100);
          const peaks = peaksOf(await context.decodeAudioData(bytes));
          setWaves((w) => ({ ...w, [blob]: peaks }));
        } catch {
          // A plain line until there is a waveform.
        }
      })();
    }
  };

  /** The player's source failed: a fresh URL once, then it says so. */
  const retried = useRef<string | undefined>(undefined);
  const onError = () => {
    const url = player.url;
    if (!url || player.blob !== current) return;
    if (retried.current === current) return setPlayer((p) => ({ ...p, failed: audio ? "This audio file can't be played." : "This video can't be played." }));
    retried.current = current;
    spoiledSource(item.blob, url);
    const blob = current;
    void videoSource(item.blob, true).then((source) => {
      if (blob !== current) return;
      if (typeof source === "string") setPlayer((p) => ({ ...p, url: source }));
      else setPlayer((p) => ({ ...p, failed: source ? "No longer available" : "Couldn't load. Check the connection." }));
    });
  };

  // While it plays, the play head follows it.
  useEffect(() => {
    if (!player.live) return;
    let frame = 0;
    const follow = () => {
      if (media.current) setLiveTime(media.current.currentTime);
      frame = requestAnimationFrame(follow);
    };
    frame = requestAnimationFrame(follow);
    return () => cancelAnimationFrame(frame);
  }, [player.live]);

  /** Plays from where the owner stands; from the start once on the last frame. */
  const play = () => {
    const el = media.current;
    if (!el || !player.url) return;
    note.current?.blur();
    reading.current++;
    const from = VideoFrames.playStart(times[current] ?? 0, player.duration, item.blob.durationMs, fps);
    el.currentTime = from;
    el.muted = player.soundOff;
    setLiveTime(from);
    // One sound at a time across the app.
    claimSound(el);
    void el.play().catch(() => setPlayer((p) => ({ ...p, live: false, playing: false })));
    setPlayer((p) => ({ ...p, live: true, playing: true }));
  };

  /** Pauses on the frame shown and reads it exactly: the picture marks go on. */
  const settle = useCallback(async () => {
    const el = media.current;
    if (!el) return;
    el.pause();
    el.muted = true;
    const at = VideoFrames.paused(el.currentTime, player.duration, item.blob.durationMs, fps);
    setTimes((all) => ({ ...all, [current]: at }));
    setPlayer((p) => ({ ...p, live: false, playing: false }));
    if (video) await showFrame(at);
  }, [player.duration, item.blob.durationMs, fps, current, video, showFrame]);

  /** Pauses at once where it stands, for what moves the time itself. */
  const stopLive = useCallback(() => {
    const el = media.current;
    if (!el || !player.live) return;
    el.pause();
    el.muted = true;
    setTimes((all) => ({ ...all, [current]: clamped(el.currentTime) }));
    setPlayer((p) => ({ ...p, live: false, playing: false }));
  }, [player.live, current, clamped]);

  /** What places or edits a mark at the time shown: while playing, it pauses first and waits for the exact frame. */
  const onFrame = useCallback(
    (action: () => void) => {
      if (!player.live) return action();
      const id = current;
      void settle().then(() => id === current && action());
    },
    [player.live, current, settle],
  );

  const seek = useCallback(
    (seconds: number) => {
      stopLive();
      const at = clamped(seconds);
      setTimes((all) => ({ ...all, [current]: at }));
      if (audio && media.current) media.current.currentTime = at;
      if (video) void showFrame(at);
    },
    [stopLive, clamped, current, audio, video, showFrame],
  );

  const step = (frames: number) => {
    const next = VideoFrames.middle(VideoFrames.index(time, fps) + frames, fps);
    seek(next);
  };

  // MARK: Marks

  const shown = marksOn(draft, current).filter((mark) => {
    // Cue suggestions are words, with no place on the picture.
    if (mark.cue) return false;
    if (!timed) return true;
    return !!mark.time && Math.abs(frameMs(mark.time) - timeMs) <= frameSlop;
  });

  const tooMany = () => {
    if (draft.marks.length < MAX_MARKS) return false;
    store.showToast(`At most ${MAX_MARKS} marks.`, true);
    return true;
  };

  const added = (next: MarkDraft, mark: DraftMark) => {
    save(next);
    setSelected(mark.id);
    setJustAdded(mark.id);
  };

  const create = (region: MarkRegion) => {
    if (video) {
      // A region on a frame its selected frame or segment mark has none for joins it.
      const existing = findMark(draft, selected);
      if (existing && existing.blob === current && !existing.region && existing.time && Math.abs(frameMs(existing.time) - timeMs) <= frameSlop) {
        save(updateMark(draft, { ...existing, region }));
        return;
      }
      if (tooMany()) return;
      added(...addMark(draft, { blob: current, note: "", time: { at: timeMs }, region }));
      return;
    }
    if (tooMany()) return;
    added(...addMark(draft, { blob: current, note: "", region }));
  };

  const addFrameMark = () => {
    if (tooMany()) return;
    added(...addMark(draft, { blob: current, note: "", time: { at: timeMs } }));
  };

  const addSegment = (from: number) => {
    const [a, b] = [Math.round(Math.min(from, time) * 1000), Math.round(Math.max(from, time) * 1000)];
    setPendingIn(undefined);
    if (b <= a) return store.showToast("Move to another time to end the segment.", true);
    if (tooMany()) return;
    added(...addMark(draft, { blob: current, note: "", time: { start: a, end: b } }));
  };

  const setSegment = (id: string, start: number, end: number) => {
    const mark = findMark(draft, id);
    if (!mark) return;
    if (end <= start) return store.showToast("A segment must end after it starts.", true);
    save(updateMark(draft, { ...mark, time: { start, end } }));
  };

  const remove = (id: string) => {
    const mark = findMark(draft, id);
    const next = removeMark(draft, id);
    save(next);
    if (mark?.voice) store.marks.releaseClips([mark.voice]);
    if (selected === id) setSelected(undefined);
  };

  const jump = (mark: DraftMark) => {
    setSelected(mark.id);
    if (mark.blob !== current) setCurrent(mark.blob);
    if (mark.time) {
      const at = frameMs(mark.time) / 1000;
      if (mark.blob === current) seek(at);
      else setTimes((all) => ({ ...all, [mark.blob]: at }));
    }
  };

  const setVoice = (id: string, clip: VoiceClip | undefined) => {
    const mark = findMark(draft, id);
    if (!mark) return;
    const old = mark.voice;
    save(updateMark(draft, { ...mark, voice: clip }));
    if (old) store.marks.releaseClips([old]);
  };

  const close = () => {
    stopLive();
    store.marks.setDraft(group, draft);
    onClose();
  };

  // Leaving the editor or switching item stops its player.
  const switchTo = (id: string) => {
    if (id === current) return;
    stopLive();
    setSelected(undefined);
    setPendingIn(undefined);
    setFrameProblem(undefined);
    setCurrent(id);
  };

  // MARK: Sending

  const baseImage = async (picture: MarkPicture): Promise<CanvasImageSource | undefined> => {
    const blob = items.find((i) => i.blob.id === picture.blob)?.blob;
    if (!blob) return undefined;
    if (isVideo(blob)) {
      const k = `${blob.id}@${picture.timeMs ?? 0}`;
      const kept = pictures.get(k);
      if (kept) return kept;
      // A video not shown is read just for its frame.
      const source = await videoSource(blob);
      if (typeof source !== "string") return undefined;
      return (await grabFrames(source, [picture.timeMs ?? 0]))[0];
    }
    const kept = pictures.get(blob.id);
    if (kept) return kept;
    const url = await store.blobUrl(blob.id);
    return url ? await loadImage(url).catch(() => undefined) : undefined;
  };

  const send = async () => {
    const found = draftProblem(draft, items.map((i) => i.blob)) ?? voiceProblem(draft, voiceLimit);
    if (found) return setProblem(found);
    setSending(true);
    setProblem(undefined);
    try {
      const prepared: { data: globalThis.Blob; numbers: number[] }[] = [];
      for (const picture of markPictures(draft)) {
        const base = await baseImage(picture);
        if (!base) return setProblem(`The picture for mark ${picture.numbers.join(", ")} can't be read. Try again, or move that mark to another frame.`);
        try {
          prepared.push({ data: await markedJpeg(base, draft.marks.filter((m) => picture.numbers.includes(m.number))), numbers: picture.numbers });
        } catch {
          return setProblem("A marked picture couldn't be made.");
        }
      }
      const marked: Wire.BlobRef[] = [];
      for (const mark of draft.marks) {
        const blob = items.find((i) => i.blob.id === mark.blob)?.blob;
        if (blob && !marked.some((b) => b.id === blob.id)) marked.push(wireBlob(blob));
      }
      // The draft and its recordings stay until the agent accepts the send.
      store.marks.setDraft(group, draft);
      const ok = await store.marks.post({ draft: group, topic: draft.topic, replyTo, text: draft.text, marks: draft.marks, marked, ...(draft.replyVoice ? { replyVoice: draft.replyVoice } : {}) }, prepared);
      if (!ok) return setProblem("A recording is no longer in this browser. Record it again.");
      onClose();
    } finally {
      setSending(false);
    }
  };

  // MARK: Keys

  // The editor takes the keys while it is open, before the viewer under it sees them.
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (isTyping(event.target)) {
        if (event.key === "Escape") {
          (event.target as HTMLElement).blur();
          event.preventDefault();
        }
        return;
      }
      // What the viewer would do with them is the editor's now, or nothing.
      if (VIEWER_KEYS.has(event.key)) event.preventDefault();
      if (event.key === "Escape") close();
      else if ((event.key === "Delete" || event.key === "Backspace") && selected) remove(selected);
      else if (!composing && !event.ctrlKey && !event.metaKey && !event.altKey) {
        const picked = TOOLS.find((t) => t.key === event.key.toLowerCase());
        if (picked && !audio) setTool(picked.tool);
        else if (timed && event.key === " ") {
          event.preventDefault();
          if (player.live) void settle();
          else play();
        } else if (timed && event.key === "ArrowLeft") onFrame(() => step(-1));
        else if (timed && event.key === "ArrowRight") onFrame(() => step(1));
        else return;
      } else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", keys, true);
    return () => window.removeEventListener("keydown", keys, true);
  });

  const selectedMark = findMark(draft, selected);
  const state: MarkEditorState = { item, draft, update: save, selected, select: setSelected, media, time, timeMs, playing: player.live, seek, onFrame, stop: stopLive };
  const Stage = editorParts.stage;
  const Panel = editorParts.panel;
  const Tools = editorParts.tools;
  const pictureCount = markPictures(draft).length;

  return createPortal(
    <MarkEditorContext.Provider value={state}>
      <div className="mark-editor" role="dialog" aria-modal="true" aria-label="Marks">
        <header className="mark-editor__bar">
          <button type="button" className="btn btn--ghost btn--md" onClick={close} data-testid="marks-close">
            Close
          </button>
          <h2 className="mark-editor__title">Marks</h2>
          <button
            type="button"
            className="btn btn--primary btn--md"
            disabled={!draft.marks.length}
            data-testid="marks-send"
            onClick={() => {
              stopLive();
              setSelected(undefined);
              setProblem(undefined);
              setComposing(!composing);
            }}
          >
            {composing ? "Edit" : "Send"}
          </button>
        </header>
        {items.length > 1 && (
          <div className="mark-editor__strip" role="tablist" aria-label="Media">
            {items.map((i, index) => (
              <StripThumb key={i.blob.id} item={i} index={index} count={marksOn(draft, i.blob.id).length} current={i.blob.id === current} picture={pictures.get(i.blob.id) ?? strips[i.blob.id]?.[0]} onClick={() => switchTo(i.blob.id)} />
            ))}
          </div>
        )}
        <div className="mark-editor__main">
          {audio ? (
            <AudioStage name={item.blob.fileName ?? "Audio"} peaks={waves[current]} time={time} duration={duration} playing={player.live} marks={marksOn(draft, current)} selected={selected} />
          ) : (
            <MarkCanvas
              picture={video && (scrubbing || player.live) ? undefined : picture}
              aspect={item.blob.width && item.blob.height ? item.blob.width / item.blob.height : 16 / 9}
              marks={shown}
              selected={selected}
              tool={tool}
              // Marks go only on the exact frame.
              disabled={!picture || player.live || scrubbing}
              onCreate={create}
              onSelect={setSelected}
              onChange={(id, region) => {
                const mark = findMark(draft, id);
                if (mark) save(updateMark(draft, { ...mark, region }));
              }}
            >
              {video && (
                <video
                  ref={media}
                  className={cx("mark-stage__live", (player.live || scrubbing || !picture) && "is-shown")}
                  src={player.blob === current ? player.url : undefined}
                  muted
                  playsInline
                  preload="auto"
                  crossOrigin="anonymous"
                  onLoadedMetadata={onLoaded}
                  onError={onError}
                  onEnded={() => void settle()}
                  onPointerDown={(event) => {
                    // A touch on the playing picture pauses it on the frame shown, to mark it.
                    if (!player.live) return;
                    event.stopPropagation();
                    void settle();
                  }}
                  aria-label={player.live ? "Playing video" : undefined}
                  data-testid={player.live ? "marks-playing" : undefined}
                />
              )}
              {Stage && <Stage />}
              {video && player.live && (
                <button type="button" className="mark-stage__mute" onPointerDown={(e) => e.stopPropagation()} onClick={() => setPlayer((p) => ((media.current!.muted = !p.soundOff), { ...p, soundOff: !p.soundOff }))} aria-label={player.soundOff ? "Unmute" : "Mute"} data-testid="marks-mute">
                  {player.soundOff ? <VolumeX size={16} /> : <Volume2 size={16} />}
                </button>
              )}
              {(frameProblem || player.failed) && video && <span className="mark-stage__problem">{player.failed ?? frameProblem}</span>}
              {!picture && !player.live && !scrubbing && !player.failed && !(video && media.current && media.current.readyState >= 2) && (
                <span className="mark-stage__loading">
                  <Spinner />
                </span>
              )}
            </MarkCanvas>
          )}
          {/* A sound plays through the same kind of player, unseen. */}
          {audio && <video ref={media} className="mark-editor__sound" src={player.blob === current ? player.url : undefined} preload="auto" playsInline onLoadedMetadata={onLoaded} onError={onError} onEnded={() => void settle()} />}
        </div>
        {composing ? (
          <SendPanel
            draft={draft}
            pictures={pictureCount}
            sending={sending}
            problem={problem}
            transcription={transcription}
            voiceLeft={voiceSecondsLeft(draft, voiceLimit)}
            onText={(text) => save({ ...draft, text })}
            onVoice={(clip) => {
              const old = draft.replyVoice;
              save({ ...draft, replyVoice: clip });
              if (old) store.marks.releaseClips([old]);
            }}
            onSend={() => void send()}
          />
        ) : (
          <div className="mark-editor__panel">
            {timed && (
              <div className="mark-editor__controls">
                <div className="mark-editor__timeline">
                  <button type="button" className="mark-play" onClick={() => (player.live ? void settle() : play())} disabled={!player.url} aria-label={player.live ? "Pause" : "Play"} data-testid="marks-play">
                    {player.live ? <Pause size={20} /> : <Play size={20} />}
                  </button>
                  <Scrubber
                    duration={duration}
                    time={time}
                    frames={strips[current]}
                    peaks={audio ? waves[current] : undefined}
                    markers={markers(marksOn(draft, current), selected)}
                    pendingStart={pendingIn}
                    onBegin={() => {
                      stopLive();
                      setScrubbing(true);
                      setLiveTime(times[current] ?? 0);
                    }}
                    onMove={(seconds) => {
                      const at = clamped(seconds);
                      setLiveTime(at);
                      if (media.current) media.current.currentTime = at;
                    }}
                    onEnd={(seconds) => {
                      setScrubbing(false);
                      seek(seconds);
                    }}
                    onMarker={(marker) => {
                      setSelected(marker.id);
                      seek(marker.start);
                    }}
                  />
                </div>
                <div className="mark-editor__row">
                  <RepeatButton label={audio ? "Back a tenth" : "Previous frame"} testid="marks-back" onStep={() => onFrame(() => step(-1))}>
                    <ChevronLeft size={16} />
                  </RepeatButton>
                  <span className="mark-editor__time num" data-testid="marks-time">
                    {markTime(timeMs)}
                  </span>
                  <RepeatButton label={audio ? "Forward a tenth" : "Next frame"} testid="marks-forward" onStep={() => onFrame(() => step(1))}>
                    <ChevronRight size={16} />
                  </RepeatButton>
                  <span className="mark-editor__spacer" />
                  <button type="button" className="btn btn--secondary btn--sm" onClick={() => onFrame(addFrameMark)} data-testid="marks-frame">
                    {audio ? "Time" : "Frame"}
                  </button>
                  {pendingIn !== undefined ? (
                    <>
                      <button type="button" className="btn btn--secondary btn--sm" onClick={() => onFrame(() => addSegment(pendingIn))} data-testid="marks-out">
                        Out
                      </button>
                      <button type="button" className="icon-button" onClick={() => setPendingIn(undefined)} aria-label="Cancel segment">
                        <X size={15} />
                      </button>
                    </>
                  ) : (
                    <button type="button" className="btn btn--secondary btn--sm" onClick={() => onFrame(() => setPendingIn(time))} data-testid="marks-in">
                      In
                    </button>
                  )}
                </div>
                {/* A cue mark keeps its cue's own times. */}
                {selectedMark?.time && "start" in selectedMark.time && !selectedMark.cue && (
                  <div className="mark-editor__row mark-editor__segment">
                    <span>
                      Segment {selectedMark.number}: {markTime(selectedMark.time.start)}–{markTime(selectedMark.time.end)}
                    </span>
                    <span className="mark-editor__spacer" />
                    <button type="button" className="btn btn--secondary btn--sm" onClick={() => onFrame(() => "start" in selectedMark.time! && setSegment(selectedMark.id, timeMs, selectedMark.time.end))}>
                      In Here
                    </button>
                    <button type="button" className="btn btn--secondary btn--sm" onClick={() => onFrame(() => "start" in selectedMark.time! && setSegment(selectedMark.id, selectedMark.time.start, timeMs))}>
                      Out Here
                    </button>
                  </div>
                )}
              </div>
            )}
            <div className="mark-editor__tools">
              {/* A sound has no picture to draw on. */}
              {!audio && (
                <div className="segmented" role="radiogroup" aria-label="Tool" data-testid="marks-tool">
                  {TOOLS.map((t) => (
                    <button key={t.tool} type="button" role="radio" aria-checked={tool === t.tool} className={cx("segmented__option", tool === t.tool && "is-on")} onClick={() => setTool(t.tool)} title={`${t.label} (${t.key.toUpperCase()})`}>
                      {t.label}
                    </button>
                  ))}
                </div>
              )}
              {Tools && <Tools />}
              <span className="mark-editor__spacer" />
              {selectedMark && (
                <button type="button" className="icon-button icon-button--danger" onClick={() => remove(selectedMark.id)} aria-label="Delete mark" title="Delete mark" data-testid="marks-delete">
                  <Trash2 size={16} />
                </button>
              )}
            </div>
            {selectedMark ? (
              <NoteField
                key={selectedMark.id}
                mark={selectedMark}
                field={note}
                autoFocus={justAdded === selectedMark.id}
                transcription={transcription}
                voiceLeft={voiceSecondsLeft(draft, voiceLimit, selectedMark.voice)}
                onNote={(text) => save(updateMark(draft, { ...selectedMark, note: fitted(text) }))}
                onVoice={(clip) => setVoice(selectedMark.id, clip)}
              />
            ) : (
              <p className="mark-editor__hint">{draft.marks.length ? "Select a mark to write its note." : " "}</p>
            )}
            {Panel && <Panel />}
            <ol className="mark-list" aria-label="Marks">
              {!draft.marks.length && (
                <li className="mark-list__empty">{audio ? "Add a time, or an In and Out segment, then its note." : video ? "Draw on the frame, or add a frame or an In and Out segment." : "Draw a box or a highlight on the photo."}</li>
              )}
              {draft.marks.map((mark) => (
                <MarkRow key={mark.id} mark={mark} selected={mark.id === selected} media={items.length > 1 ? items.findIndex((i) => i.blob.id === mark.blob) + 1 : undefined} onClick={() => onFrame(() => jump(mark))} onDelete={() => remove(mark.id)} />
              ))}
            </ol>
          </div>
        )}
      </div>
    </MarkEditorContext.Provider>,
    document.body,
  );
}

/** One of the reply's items in the strip, with its marks' count. */
function StripThumb({ item, index, count, current, picture, onClick }: { item: MediaItem; index: number; count: number; current: boolean; picture?: CanvasImageSource; onClick: () => void }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [thumb, setThumb] = useState<CanvasImageSource | undefined>(picture);
  useEffect(() => {
    if (picture) return setThumb(picture);
    if (!isImage(item.blob)) return;
    let alive = true;
    void store.blobUrl(item.blob.id).then((url) => {
      if (url) loadImage(url).then((image) => alive && setThumb(image), () => {});
    });
    return () => {
      alive = false;
    };
  }, [picture, item.blob]);
  useEffect(() => {
    const el = canvas.current;
    if (!el || !thumb) return;
    const scale = window.devicePixelRatio || 1;
    el.width = 48 * scale;
    el.height = 48 * scale;
    const ctx = el.getContext("2d")!;
    const source = thumb as HTMLImageElement & HTMLCanvasElement;
    const [w, h] = [source.naturalWidth || source.width, source.naturalHeight || source.height];
    const cover = Math.max(el.width / w, el.height / h);
    ctx.drawImage(thumb, (el.width - w * cover) / 2, (el.height - h * cover) / 2, w * cover, h * cover);
  }, [thumb]);
  const label = isAudioFile(item.blob) ? `Audio ${item.blob.fileName ?? ""}`.trim() : isVideo(item.blob) ? "Video" : "Photo";
  return (
    <button type="button" role="tab" aria-selected={current} className={cx("strip-thumb", current && "is-current")} onClick={onClick} aria-label={`${label} ${index + 1}`} data-testid={`marks-item-${item.blob.id}`}>
      {isAudioFile(item.blob) ? (
        <span className="strip-thumb__audio">
          <Waves size={16} aria-hidden />
          <span>{item.blob.fileName ?? "Audio"}</span>
        </span>
      ) : thumb ? (
        <canvas ref={canvas} aria-hidden />
      ) : isVideo(item.blob) ? (
        <Video size={16} aria-hidden />
      ) : (
        <ImageIcon size={16} aria-hidden />
      )}
      {count > 0 && <span className="strip-thumb__count">{count}</span>}
    </button>
  );
}

/** One mark in the list: its number, item, time and kind, and note. */
function MarkRow({ mark, selected, media, onClick, onDelete }: { mark: DraftMark; selected: boolean; media?: number; onClick: () => void; onDelete: () => void }) {
  const details = [media ? `Item ${media}` : undefined, markSummary(mark), mark.voice ? `Spoken ${markDuration((mark.voice.duration ?? 0) * 1000)}` : undefined].filter(Boolean).join(" · ");
  return (
    <li className={cx("mark-row", selected && "is-selected")} data-testid={`mark-row-${mark.number}`}>
      <button type="button" className="mark-row__main" onClick={onClick}>
        <span className={cx("mark-badge", selected && "is-selected")}>{mark.number}</span>
        <span className="mark-row__text">
          {details && <span className="mark-row__details">{details}</span>}
          <span className={cx("mark-row__note", !mark.note && "is-empty")}>{mark.note || (mark.voice ? "Spoken note" : "No note")}</span>
        </span>
      </button>
      <button type="button" className="icon-button mark-row__delete" onClick={onDelete} aria-label={`Delete mark ${mark.number}`} title="Delete">
        <Trash2 size={14} />
      </button>
    </li>
  );
}

/** Once on press, then again and again after 0.4 s held. */
function RepeatButton({ label, testid, onStep, children }: { label: string; testid: string; onStep: () => void; children: React.ReactNode }) {
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const stop = () => clearTimeout(timer.current);
  useEffect(() => stop, []);
  return (
    <button
      type="button"
      className="icon-button"
      aria-label={label}
      title={label}
      data-testid={testid}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        onStep();
        const again = () => {
          onStep();
          timer.current = setTimeout(again, 90);
        };
        timer.current = setTimeout(again, 400);
      }}
      onPointerUp={stop}
      onPointerLeave={stop}
      onPointerCancel={stop}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onStep();
        }
      }}
    >
      {children}
    </button>
  );
}

/** A recording kept in this browser, which plays here. */
function ClipPlayer({ clip }: { clip: VoiceClip }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    void store.marks.url(clip.id).then((u) => setUrl(u ?? null));
  }, [clip.id]);
  return <AudioBubble blob={{ id: clip.id, mime: clip.mime, size: clip.size, duration: clip.duration }} owner={false} url={url} />;
}

/**
 * Hold to speak, as in the message box, or tap to keep recording until
 * tapped again; dimmed where Muxscope can't transcribe. `limit` is the
 * seconds the send's other recordings leave.
 */
function MicButton({ transcription, limit, onRecorded, onActive, label }: { transcription: boolean; limit: number; onRecorded: (clip: VoiceClip) => void; onActive?: (active: boolean) => void; label: string }) {
  const recorder = useMemo(() => new Recorder(), []);
  const [, setTick] = useState(0);
  const press = useRef<{ at: number; locked: boolean } | undefined>(undefined);
  useEffect(() => {
    recorder.onChange = () => setTick((t) => t + 1);
    return () => void recorder.finish(true);
  }, [recorder]);
  useEffect(() => onActive?.(recorder.active), [recorder.active, onActive]);
  const finish = useCallback(async () => {
    const note = await recorder.finish();
    if (!note) return store.showToast("Too short to keep.", true);
    onRecorded(await store.marks.keepClip(note.data, note.duration));
  }, [recorder, onRecorded]);
  // At the send's limit, recording stops and is kept.
  useEffect(() => {
    if (recorder.active && (recorder.limitReached || recorder.elapsed >= limit)) void finish();
  });
  if (!transcription) {
    return (
      <button type="button" className="icon-button mic-button is-off" onClick={() => store.showToast(NO_VOICE)} aria-label="Voice notes unavailable" title={NO_VOICE}>
        <MicOff size={18} />
      </button>
    );
  }
  if (limit <= 0 && !recorder.active) {
    return (
      <button type="button" className="icon-button mic-button is-off" onClick={() => store.showToast("The send's recordings already take all the time one send has.", true)} aria-label="No recording time left">
        <MicOff size={18} />
      </button>
    );
  }
  return (
    <span className="mic">
      {recorder.active && (
        <span className="mic__bar" role="status">
          <span className="mic__dot" aria-hidden />
          <span className="num">{markDuration(recorder.elapsed * 1000)}</span>
          <button type="button" className="btn btn--ghost btn--sm" onClick={() => void recorder.finish(true)}>
            Cancel
          </button>
        </span>
      )}
      <button
        type="button"
        className={cx("icon-button mic-button", recorder.active && "is-recording")}
        aria-label={recorder.active ? "Stop recording" : label}
        title={recorder.active ? "Stop recording" : `${label}: hold to speak, or tap to start and stop`}
        data-testid="mark-mic"
        onPointerDown={async (event) => {
          if (event.button !== 0) return;
          if (recorder.active) {
            // A tapped recording ends with the next tap.
            press.current = undefined;
            return void finish();
          }
          press.current = { at: performance.now(), locked: false };
          if (!(await recorder.start())) {
            press.current = undefined;
            return store.showToast("The microphone is not available.", true);
          }
          recorder.maxDuration = limit;
        }}
        onPointerUp={() => {
          const p = press.current;
          press.current = undefined;
          if (!p || !recorder.active) return;
          // A quick tap keeps recording until tapped again; a hold ends on release.
          if (performance.now() - p.at < 350) return;
          void finish();
        }}
      >
        <Mic size={18} />
      </button>
    </span>
  );
}

/** The selected mark's note, under the picture so its place stays in view: typed, spoken, or both. */
function NoteField({ mark, field, autoFocus, transcription, voiceLeft, onNote, onVoice }: { mark: DraftMark; field: RefObject<HTMLTextAreaElement | null>; autoFocus?: boolean; transcription: boolean; voiceLeft: number; onNote: (text: string) => void; onVoice: (clip: VoiceClip | undefined) => void }) {
  return (
    <div className="note-field">
      <span className="mark-badge is-selected">{mark.number}</span>
      <div className="note-field__body">
        {mark.voice && (
          <div className="note-field__voice">
            <ClipPlayer clip={mark.voice} />
            <button type="button" className="icon-button icon-button--danger" onClick={() => onVoice(undefined)} aria-label="Delete recording" data-testid="note-voice-delete">
              <Trash2 size={14} />
            </button>
          </div>
        )}
        <textarea
          ref={field}
          autoFocus={autoFocus}
          className="input note-field__text"
          rows={1}
          value={mark.note}
          placeholder={`Note for mark ${mark.number}: what should change here?`}
          onChange={(event) => onNote(event.target.value)}
          data-testid="note-field"
          aria-label={`Note for mark ${mark.number}`}
        />
      </div>
      <MicButton transcription={transcription} limit={voiceLeft} onRecorded={(clip) => onVoice(clip)} label={`Speak the note for mark ${mark.number}`} />
    </div>
  );
}

/** Under the picture, ready to send: what goes, optional words or a spoken reply, and Send. */
function SendPanel({
  draft,
  pictures,
  sending,
  problem,
  transcription,
  voiceLeft,
  onText,
  onVoice,
  onSend,
}: {
  draft: MarkDraft;
  pictures: number;
  sending: boolean;
  problem?: string;
  transcription: boolean;
  voiceLeft: number;
  onText: (text: string) => void;
  onVoice: (clip: VoiceClip | undefined) => void;
  onSend: () => void;
}) {
  const [recording, setRecording] = useState(false);
  const spoken = draft.marks.filter((m) => m.voice).length;
  const count = draft.marks.length;
  const summary = [`${count === 1 ? "1 mark" : `${count} marks`}${pictures > 0 ? ` on ${pictures === 1 ? "1 picture" : `${pictures} pictures`}` : ""}`, spoken > 0 ? `${spoken} spoken` : undefined].filter(Boolean).join(" · ");
  return (
    <div className="send-panel" data-testid="marks-send-panel">
      <p className="send-panel__summary">{summary}</p>
      <div className="send-panel__row">
        {draft.replyVoice ? (
          <div className="send-panel__voice">
            <ClipPlayer clip={draft.replyVoice} />
            <button type="button" className="icon-button icon-button--danger" onClick={() => onVoice(undefined)} aria-label="Delete spoken reply">
              <Trash2 size={14} />
            </button>
          </div>
        ) : (
          !recording && (
            <textarea
              className="input send-panel__text"
              rows={1}
              value={draft.text}
              placeholder="Add a message (optional)"
              onChange={(event) => onText(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                  event.preventDefault();
                  onSend();
                }
              }}
              data-testid="marks-text"
              aria-label="Message"
            />
          )
        )}
        {!draft.replyVoice && (!draft.text || recording) && <MicButton transcription={transcription} limit={voiceLeft} onRecorded={onVoice} onActive={setRecording} label="Speak the reply" />}
        {sending ? (
          <Spinner />
        ) : (
          !recording && (
            <button type="button" className="send-panel__send" onClick={onSend} aria-label="Send marks" title="Send marks" data-testid="marks-send-confirm">
              <ArrowUp size={18} />
            </button>
          )
        )}
      </div>
      {problem && (
        <p className="send-panel__problem" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}

/** The open chat, which a gallery's media belongs to. */
function openTopic(): string | undefined {
  const route = store.route;
  return route.kind === "topic" ? route.topic : undefined;
}

/** "Mark", or "Marks (n)" with a draft, for a viewer's photo, video, or sound; nothing where it can't be marked. */
export function MarkButton({ blob, topic, time, onOpen, className, compact }: { blob: string; topic?: string; time?: number | (() => number | undefined); onOpen?: () => void; className?: string; compact?: boolean }) {
  // The time is read once `onOpen` has run, as after pausing a player.
  const go = () => {
    onOpen?.();
    openMarks(where, blob, typeof time === "function" ? time() : time);
  };
  const where = topic ?? openTopic();
  // A primitive per render, as the store's snapshot must be: the reply's key, or none.
  const group = useApp(() => markableItems(where, blob)?.[0].group);
  const count = useApp((s) => (group ? (s.marks.draft(group)?.marks.length ?? 0) : 0));
  if (!group) return null;
  if (compact) {
    return (
      <button type="button" className={cx("icon-button", className)} aria-label={count > 0 ? `Marks (${count})` : "Mark"} title={count > 0 ? `Marks (${count})` : "Mark"} data-testid={`audio-mark-${blob}`} onClick={go}>
        <Highlighter size={15} />
      </button>
    );
  }
  return (
    <button
      type="button"
      className={cx("btn btn--ghost btn--md", className)}
      data-testid="viewer-mark"
      onClick={go}
    >
      {count > 0 ? `Marks (${count})` : "Mark"}
    </button>
  );
}
