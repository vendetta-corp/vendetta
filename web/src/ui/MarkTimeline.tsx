// A video's or sound's timeline in the marks editor and viewer: frames or a
// waveform, the play head, and each mark as a tick or a segment's range.
import { useEffect, useLayoutEffect, useRef } from "react";
import { type DraftMark, frameMs } from "../kit/marks";
import { cx } from "./common";
import { MARK_INK } from "./markDrawing";

export interface Marker {
  id: string;
  number: number;
  /** Seconds. */
  start: number;
  end?: number;
  selected?: boolean;
}

/** A blob's marks as the timeline shows them. */
export function markers(marks: DraftMark[], selected?: string): Marker[] {
  return marks.flatMap((mark) => {
    if (!mark.time || mark.cue) return [];
    const base = { id: mark.id, number: mark.number, selected: mark.id === selected };
    return "at" in mark.time ? [{ ...base, start: mark.time.at / 1000 }] : [{ ...base, start: mark.time.start / 1000, end: mark.time.end / 1000 }];
  });
}

/** Draws a waveform's peaks, 0 to 1, across a canvas. */
function drawPeaks(canvas: HTMLCanvasElement, peaks: number[]) {
  const scale = window.devicePixelRatio || 1;
  const [w, h] = [canvas.clientWidth, canvas.clientHeight];
  canvas.width = Math.max(1, Math.round(w * scale));
  canvas.height = Math.max(1, Math.round(h * scale));
  const ctx = canvas.getContext("2d")!;
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = "rgba(255,255,255,0.75)";
  const step = w / Math.max(peaks.length, 1);
  peaks.forEach((peak, i) => {
    const height = Math.max(2, peak * h * 0.9);
    ctx.fillRect(i * step, (h - height) / 2, Math.max(1, step - 1), height);
  });
}

/**
 * The strip: drag to scrub, a tick or range to go to its mark. `onMove` is
 * approximate while dragging; `onEnd` asks for the exact frame.
 */
export function Scrubber({
  duration,
  time,
  frames,
  peaks,
  markers,
  pendingStart,
  onBegin,
  onMove,
  onEnd,
  onMarker,
  label = "Timeline",
}: {
  duration: number;
  time: number;
  frames?: HTMLCanvasElement[];
  peaks?: number[];
  markers: Marker[];
  pendingStart?: number;
  onBegin?: () => void;
  onMove?: (seconds: number) => void;
  onEnd?: (seconds: number) => void;
  onMarker?: (marker: Marker) => void;
  label?: string;
}) {
  const strip = useRef<HTMLDivElement>(null);
  const wave = useRef<HTMLCanvasElement>(null);
  const holder = useRef<HTMLDivElement>(null);
  const dragging = useRef(false);
  useLayoutEffect(() => {
    if (peaks && wave.current) drawPeaks(wave.current, peaks);
  }, [peaks]);
  useEffect(() => {
    const el = holder.current;
    if (!el || !frames?.length) return;
    el.replaceChildren(...frames.map((frame) => {
      const copy = document.createElement("canvas");
      copy.width = frame.width;
      copy.height = frame.height;
      copy.getContext("2d")!.drawImage(frame, 0, 0);
      return copy;
    }));
  }, [frames]);
  const at = (clientX: number) => {
    const rect = strip.current!.getBoundingClientRect();
    return Math.min(Math.max((clientX - rect.left) / Math.max(rect.width, 1), 0), 1) * duration;
  };
  const fraction = (seconds: number) => `${(duration > 0 ? Math.min(Math.max(seconds / duration, 0), 1) : 0) * 100}%`;
  return (
    <div
      ref={strip}
      className="mark-scrubber"
      role="slider"
      tabIndex={0}
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={Math.round(duration * 1000)}
      aria-valuenow={Math.round(time * 1000)}
      data-testid="marks-scrubber"
      onPointerDown={(event) => {
        if ((event.target as HTMLElement).closest(".mark-scrubber__marker")) return;
        if (!duration) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        dragging.current = true;
        onBegin?.();
        onMove?.(at(event.clientX));
      }}
      onPointerMove={(event) => dragging.current && onMove?.(at(event.clientX))}
      onPointerUp={(event) => {
        if (!dragging.current) return;
        dragging.current = false;
        onEnd?.(at(event.clientX));
      }}
      onPointerCancel={(event) => {
        if (!dragging.current) return;
        dragging.current = false;
        onEnd?.(at(event.clientX));
      }}
    >
      <div ref={holder} className="mark-scrubber__frames" aria-hidden />
      {peaks && <canvas ref={wave} className="mark-scrubber__wave" aria-hidden />}
      {pendingStart !== undefined && <span className="mark-scrubber__pending" style={{ left: fraction(Math.min(pendingStart, time)), width: `calc(${fraction(Math.abs(time - pendingStart))})` }} />}
      {markers.map((marker) =>
        marker.end !== undefined ? (
          <button
            key={marker.id}
            type="button"
            className={cx("mark-scrubber__marker mark-scrubber__marker--range", marker.selected && "is-selected")}
            style={{ left: fraction(marker.start), width: `calc(${fraction(marker.end - marker.start)})` }}
            aria-label={`Mark ${marker.number}`}
            onClick={() => onMarker?.(marker)}
          >
            <span>{marker.number}</span>
          </button>
        ) : (
          <button
            key={marker.id}
            type="button"
            className={cx("mark-scrubber__marker", marker.selected && "is-selected")}
            style={{ left: fraction(marker.start) }}
            aria-label={`Mark ${marker.number}`}
            onClick={() => onMarker?.(marker)}
          >
            <span>{marker.number}</span>
          </button>
        ),
      )}
      <span className="mark-scrubber__head" style={{ left: fraction(time) }} aria-hidden />
    </div>
  );
}

/** An audio file in the editor: its name, its waveform (a plain line until it is read), the play head, and its marks' times. */
export function AudioStage({ name, peaks, time, duration, playing, marks, selected }: { name: string; peaks?: number[]; time: number; duration: number; playing: boolean; marks: DraftMark[]; selected?: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const scale = window.devicePixelRatio || 1;
    const [w, h] = [el.clientWidth, el.clientHeight];
    el.width = Math.max(1, Math.round(w * scale));
    el.height = Math.max(1, Math.round(h * scale));
    const ctx = el.getContext("2d")!;
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const mid = h / 2;
    if (peaks?.length) {
      const step = w / peaks.length;
      ctx.fillStyle = "rgba(255,255,255,0.75)";
      peaks.forEach((peak, i) => {
        const height = Math.max(2, peak * h);
        ctx.fillRect(i * step, mid - height / 2, Math.max(1, step - 1), height);
      });
    } else {
      ctx.fillStyle = "rgba(255,255,255,0.4)";
      ctx.fillRect(0, mid - 1, w, 2);
    }
    if (duration > 0) {
      for (const mark of marks) {
        if (!mark.time) continue;
        ctx.globalAlpha = mark.id === selected ? 1 : 0.7;
        ctx.fillStyle = MARK_INK;
        if ("at" in mark.time) ctx.fillRect((w * mark.time.at) / 1000 / duration - 1.5, 0, 3, h);
        else {
          const a = (w * mark.time.start) / 1000 / duration;
          const b = (w * mark.time.end) / 1000 / duration;
          ctx.globalAlpha *= 0.35;
          ctx.fillRect(a, 0, Math.max(2, b - a), h);
        }
      }
      ctx.globalAlpha = 1;
      ctx.fillStyle = "#fff";
      ctx.fillRect(w * Math.min(Math.max(time / duration, 0), 1) - 1, 0, 2, h);
    }
  }, [peaks, time, duration, marks, selected]);
  return (
    <div className={cx("audio-stage", playing && "is-playing")} data-testid="marks-audio">
      <span className="audio-stage__name">{name}</span>
      <canvas ref={canvas} className="audio-stage__wave" aria-hidden />
    </div>
  );
}

/** A sound's peaks, 0 to 1, scaled to the loudest, in `buckets` buckets. */
export function peaksOf(buffer: AudioBuffer, buckets = 240): number[] {
  const data = buffer.getChannelData(0);
  const loudest = new Array<number>(buckets).fill(0);
  for (let i = 0; i < data.length; i++) {
    const bucket = Math.min(buckets - 1, Math.floor((i * buckets) / data.length));
    const value = Math.abs(data[i]);
    if (value > loudest[bucket]) loudest[bucket] = value;
  }
  const top = Math.max(...loudest);
  return loudest.map((v) => (top > 0 ? v / top : 0));
}

/** Where a mark goes on the timeline, in seconds. */
export function markSeconds(mark: DraftMark): number | undefined {
  return mark.time ? frameMs(mark.time) / 1000 : undefined;
}
