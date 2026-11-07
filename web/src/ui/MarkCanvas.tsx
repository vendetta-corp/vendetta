// A picture to mark: one pointer draws with the tool or, with Select, moves
// and resizes the selected mark; two pointers pan and pinch, and drop a
// stroke the first began; Ctrl+wheel zooms and the wheel pans. A tap on a
// mark selects it.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type DraftMark, type MarkRect, type MarkRegion, STROKE_WIDTH, clampRect, regionBounds, simplified } from "../kit/marks";
import { cx } from "./common";
import { drawMarks, sizeOf } from "./markDrawing";

export type MarkTool = "select" | "box" | "highlight";

export const TOOLS: { tool: MarkTool; label: string; key: string }[] = [
  { tool: "select", label: "Select", key: "v" },
  { tool: "box", label: "Box", key: "b" },
  { tool: "highlight", label: "Highlight", key: "h" },
];

const MAX_ZOOM = 6;
/** Moved less than this, a press is a tap. */
const TAP = 5;

type Point = { x: number; y: number };
type Editing =
  | { kind: "drawing"; points: [number, number][]; start: [number, number] }
  | { kind: "moving"; id: string; region: MarkRegion; start: [number, number] }
  | { kind: "resizing"; id: string; box: MarkRect; corner: number }
  | { kind: "panning"; from: Point; pan: Point };

export function corners(box: MarkRect): [number, number][] {
  return [
    [box.x, box.y],
    [box.x + box.w, box.y],
    [box.x, box.y + box.h],
    [box.x + box.w, box.y + box.h],
  ];
}

export function moved(region: MarkRegion, dx: number, dy: number): MarkRegion {
  if ("rect" in region) return { rect: clampRect({ ...region.rect, x: region.rect.x + dx, y: region.rect.y + dy }) };
  // Kept whole inside the picture.
  const xs = region.stroke.points.map((p) => p[0]);
  const ys = region.stroke.points.map((p) => p[1]);
  const mx = Math.min(Math.max(dx, -Math.min(...xs)), 1 - Math.max(...xs));
  const my = Math.min(Math.max(dy, -Math.min(...ys)), 1 - Math.max(...ys));
  return { stroke: { width: region.stroke.width, points: region.stroke.points.map(([x, y]) => [x + mx, y + my]) } };
}

export function resized(box: MarkRect, corner: number, [px, py]: [number, number]): MarkRect {
  let [x0, y0, x1, y1] = [box.x, box.y, box.x + box.w, box.y + box.h];
  if (corner === 0) [x0, y0] = [px, py];
  else if (corner === 1) [x1, y0] = [px, py];
  else if (corner === 2) [x0, y1] = [px, py];
  else [x1, y1] = [px, py];
  return clampRect({ x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.max(Math.abs(x1 - x0), 0.02), h: Math.max(Math.abs(y1 - y0), 0.02) }, 0.02);
}

export function MarkCanvas({
  picture,
  aspect: givenAspect,
  marks,
  selected,
  tool,
  disabled,
  onCreate,
  onSelect,
  onChange,
  children,
}: {
  /** The photo or exact frame; none while it loads. */
  picture?: CanvasImageSource;
  /** Width over height, before the picture arrives. */
  aspect: number;
  marks: DraftMark[];
  selected?: string;
  tool: MarkTool;
  /** Nothing can be drawn: the exact frame isn't there. */
  disabled?: boolean;
  onCreate: (region: MarkRegion) => void;
  onSelect: (id: string | undefined) => void;
  onChange: (id: string, region: MarkRegion) => void;
  /** Drawn over the stage: a playing video, captions, a problem. */
  children?: React.ReactNode;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const base = useRef<HTMLCanvasElement>(null);
  const overlay = useRef<HTMLCanvasElement>(null);
  const [room, setRoom] = useState({ w: 0, h: 0 });
  const [view, setView] = useState({ zoom: 1, x: 0, y: 0 });
  const pointers = useRef(new Map<number, Point>());
  const editing = useRef<Editing | undefined>(undefined);
  const pinch = useRef<{ distance: number; zoom: number; anchor: Point } | undefined>(undefined);
  const press = useRef<{ at: Point; far: boolean } | undefined>(undefined);
  /** The region being drawn or changed, in place of its mark's. */
  const draft = useRef<{ id?: string; region: MarkRegion } | undefined>(undefined);
  const size = picture ? sizeOf(picture) : undefined;
  const aspect = size && size.width && size.height ? size.width / size.height : givenAspect;

  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const measure = () => setRoom({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // The picture fitted to the stage, before zoom.
  const fit = Math.min(room.w / aspect, room.h);
  const w = Math.max(0, Math.floor(aspect * fit));
  const h = Math.max(0, Math.floor(fit));
  const offset = { x: (room.w - w) / 2, y: (room.h - h) / 2 };

  /** Keeps the zoomed picture covering the stage, or centred where it is smaller. */
  const clampView = useCallback(
    (zoom: number, x: number, y: number) => {
      const z = Math.min(Math.max(zoom, 1), MAX_ZOOM);
      const axis = (pan: number, length: number, full: number, off: number) => {
        const shown = length * z;
        if (shown <= full) return (full - shown) / 2 - off;
        return Math.min(Math.max(pan, full - shown - off), -off);
      };
      return { zoom: z, x: axis(x, w, room.w, offset.x), y: axis(y, h, room.h, offset.y) };
    },
    [w, h, room.w, room.h, offset.x, offset.y],
  );

  // A new picture starts fitted; a new size keeps the zoom within bounds.
  useEffect(() => setView({ zoom: 1, x: 0, y: 0 }), [picture]);
  useEffect(() => setView((v) => clampView(v.zoom, v.x, v.y)), [clampView]);

  /** Zooms to `zoom`, keeping the stage point `at` where it is. */
  const zoomAt = useCallback(
    (zoom: number, at: Point, from = view) => {
      const cx0 = (at.x - offset.x - from.x) / from.zoom;
      const cy0 = (at.y - offset.y - from.y) / from.zoom;
      const z = Math.min(Math.max(zoom, 1), MAX_ZOOM);
      setView(clampView(z, at.x - offset.x - cx0 * z, at.y - offset.y - cy0 * z));
    },
    [view, offset.x, offset.y, clampView],
  );

  useEffect(() => {
    const canvas = base.current;
    if (!canvas || !picture || !size) return;
    canvas.width = Math.max(1, Math.min(size.width, 4096));
    canvas.height = Math.max(1, Math.round((canvas.width * size.height) / Math.max(size.width, 1)));
    canvas.getContext("2d")!.drawImage(picture, 0, 0, canvas.width, canvas.height);
  }, [picture, size?.width, size?.height]);

  /** Sharp when zoomed, within bounds: three times the screen and 4,096 pixels at most. */
  const backing = Math.max(1, Math.min((window.devicePixelRatio || 1) * view.zoom, (window.devicePixelRatio || 1) * 3, 4096 / Math.max(w, h, 1)));

  const paint = useCallback(() => {
    const canvas = overlay.current;
    if (!canvas || !w || !h) return;
    const pixels = [Math.round(w * backing), Math.round(h * backing)];
    if (canvas.width !== pixels[0] || canvas.height !== pixels[1]) [canvas.width, canvas.height] = pixels;
    const ctx = canvas.getContext("2d")!;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.setTransform(backing, 0, 0, backing, 0, 0);
    const now = draft.current;
    const shown = marks.map((m) => (now?.id && m.id === now.id ? { ...m, region: now.region } : m));
    drawMarks(ctx, shown, { x: 0, y: 0, w, h }, selected);
    if (now && !now.id) {
      const number = Math.max(0, ...marks.map((m) => m.number)) + 1;
      drawMarks(ctx, [{ id: "draft", number, region: now.region }], { x: 0, y: 0, w, h }, "draft");
    }
    const mark = shown.find((m) => m.id === selected);
    if (mark?.region && "rect" in mark.region) {
      const radius = 7 / view.zoom;
      for (const [x, y] of corners(mark.region.rect)) {
        ctx.beginPath();
        ctx.arc(x * w, y * h, radius, 0, Math.PI * 2);
        ctx.fillStyle = "#fff";
        ctx.fill();
        ctx.lineWidth = 1 / view.zoom;
        ctx.strokeStyle = "rgba(0,0,0,0.6)";
        ctx.stroke();
      }
    }
  }, [marks, selected, w, h, backing, view.zoom]);

  useLayoutEffect(paint, [paint]);

  /** A stage point as 0..1 of the picture. */
  const normalized = (clientX: number, clientY: number): [number, number] => {
    const rect = content.current?.getBoundingClientRect();
    if (!rect || !rect.width || !rect.height) return [0, 0];
    return [Math.min(Math.max((clientX - rect.left) / rect.width, 0), 1), Math.min(Math.max((clientY - rect.top) / rect.height, 0), 1)];
  };

  const stagePoint = (clientX: number, clientY: number): Point => {
    const rect = stage.current!.getBoundingClientRect();
    return { x: clientX - rect.left, y: clientY - rect.top };
  };

  /** The topmost mark at a point: the last drawn wins. */
  const hit = (at: [number, number]): DraftMark | undefined => {
    const slop = 14 / Math.max(w * view.zoom, 1);
    return marks
      .slice()
      .reverse()
      .find((mark) => {
        if (!mark.region) return false;
        const box = regionBounds(mark.region, aspect);
        return at[0] >= box.x - slop && at[0] <= box.x + box.w + slop && at[1] >= box.y - slop * aspect && at[1] <= box.y + box.h + slop * aspect;
      });
  };

  const cancelDrawing = () => {
    if (editing.current?.kind === "drawing" || editing.current?.kind === "moving" || editing.current?.kind === "resizing") {
      editing.current = undefined;
      draft.current = undefined;
      paint();
    }
  };

  const onPointerDown = (event: React.PointerEvent) => {
    if (event.button !== 0 && event.pointerType === "mouse") return;
    stage.current?.setPointerCapture(event.pointerId);
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.current.size === 2) {
      // Two fingers pan and pinch, and drop the stroke the first began.
      cancelDrawing();
      press.current = undefined;
      const [a, b] = [...pointers.current.values()];
      const mid = stagePoint((a.x + b.x) / 2, (a.y + b.y) / 2);
      pinch.current = { distance: Math.hypot(a.x - b.x, a.y - b.y) || 1, zoom: view.zoom, anchor: { x: (mid.x - offset.x - view.x) / view.zoom, y: (mid.y - offset.y - view.y) / view.zoom } };
      return;
    }
    if (pointers.current.size > 2) return;
    press.current = { at: { x: event.clientX, y: event.clientY }, far: false };
    const at = normalized(event.clientX, event.clientY);
    if (disabled) {
      editing.current = view.zoom > 1 ? { kind: "panning", from: { x: event.clientX, y: event.clientY }, pan: { x: view.x, y: view.y } } : undefined;
      return;
    }
    if (tool === "select") {
      const current = marks.find((m) => m.id === selected);
      const box = current?.region && "rect" in current.region ? current.region.rect : undefined;
      const reach = 22 / Math.max(w * view.zoom, 1);
      const corner = box ? corners(box).findIndex(([x, y]) => Math.hypot(x - at[0], (y - at[1]) / aspect) < reach) : -1;
      if (current && box && corner >= 0) editing.current = { kind: "resizing", id: current.id, box, corner };
      else {
        const mark = hit(at);
        if (mark?.region) {
          if (mark.id !== selected) onSelect(mark.id);
          editing.current = { kind: "moving", id: mark.id, region: mark.region, start: at };
        } else editing.current = view.zoom > 1 ? { kind: "panning", from: { x: event.clientX, y: event.clientY }, pan: { x: view.x, y: view.y } } : undefined;
      }
    } else editing.current = { kind: "drawing", points: [at], start: at };
  };

  const onPointerMove = (event: React.PointerEvent) => {
    if (!pointers.current.has(event.pointerId)) return;
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.current.size === 2 && pinch.current) {
      const [a, b] = [...pointers.current.values()];
      const mid = stagePoint((a.x + b.x) / 2, (a.y + b.y) / 2);
      const zoom = Math.min(Math.max((pinch.current.zoom * Math.hypot(a.x - b.x, a.y - b.y)) / pinch.current.distance, 1), MAX_ZOOM);
      const anchor = pinch.current.anchor;
      setView(clampView(zoom, mid.x - offset.x - anchor.x * zoom, mid.y - offset.y - anchor.y * zoom));
      return;
    }
    const start = press.current;
    if (start && !start.far && Math.hypot(event.clientX - start.at.x, event.clientY - start.at.y) >= TAP) start.far = true;
    if (!start?.far) return;
    const now = normalized(event.clientX, event.clientY);
    const edit = editing.current;
    if (!edit) return;
    switch (edit.kind) {
      case "drawing":
        if (tool === "box") {
          const [x0, y0] = edit.start;
          draft.current = { region: { rect: { x: Math.min(x0, now[0]), y: Math.min(y0, now[1]), w: Math.abs(now[0] - x0), h: Math.abs(now[1] - y0) } } };
        } else {
          edit.points.push(now);
          draft.current = { region: { stroke: { width: STROKE_WIDTH, points: edit.points.slice() } } };
        }
        break;
      case "moving":
        draft.current = { id: edit.id, region: moved(edit.region, now[0] - edit.start[0], now[1] - edit.start[1]) };
        break;
      case "resizing":
        draft.current = { id: edit.id, region: { rect: resized(edit.box, edit.corner, now) } };
        break;
      case "panning":
        setView(clampView(view.zoom, edit.pan.x + event.clientX - edit.from.x, edit.pan.y + event.clientY - edit.from.y));
        return;
    }
    paint();
  };

  const onPointerUp = (event: React.PointerEvent) => {
    if (!pointers.current.delete(event.pointerId)) return;
    if (pointers.current.size) {
      // The pinch ended; the finger left does nothing more.
      if (pointers.current.size < 2) pinch.current = undefined;
      return;
    }
    pinch.current = undefined;
    const edit = editing.current;
    const now = draft.current;
    const tap = press.current && !press.current.far;
    editing.current = undefined;
    draft.current = undefined;
    press.current = undefined;
    if (event.type === "pointercancel") return paint();
    if (tap) {
      onSelect(hit(normalized(event.clientX, event.clientY))?.id);
      return paint();
    }
    if (edit && now) {
      if (edit.kind === "drawing") {
        if ("rect" in now.region) {
          const box = now.region.rect;
          if (box.w > 0.02 && box.h > 0.02) onCreate({ rect: clampRect(box) });
        } else if (now.region.stroke.points.length >= 2) onCreate({ stroke: simplified(now.region.stroke, aspect) });
      } else if (now.id) onChange(now.id, now.region);
    }
    paint();
  };

  const onWheel = (event: React.WheelEvent) => {
    const at = stagePoint(event.clientX, event.clientY);
    if (event.ctrlKey || event.metaKey) {
      zoomAt(view.zoom * Math.exp(-event.deltaY / 200), at);
    } else if (view.zoom > 1) {
      setView(clampView(view.zoom, view.x - event.deltaX, view.y - event.deltaY));
    }
  };

  // Ctrl+wheel and trackpad pinches zoom the picture, never the page.
  useEffect(() => {
    const el = stage.current;
    if (!el) return;
    const stop = (event: WheelEvent) => (event.ctrlKey || event.metaKey) && event.preventDefault();
    el.addEventListener("wheel", stop, { passive: false });
    return () => el.removeEventListener("wheel", stop);
  }, []);

  return (
    <div
      ref={stage}
      className={cx("mark-stage", `is-${tool}`, disabled && "is-disabled", view.zoom > 1 && "is-zoomed")}
      data-testid="mark-canvas"
      data-zoom={view.zoom.toFixed(2)}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onWheel={onWheel}
      onDoubleClick={(event) => {
        if (tool !== "select") return;
        const at = stagePoint(event.clientX, event.clientY);
        if (view.zoom > 1) setView(clampView(1, 0, 0));
        else zoomAt(3, at);
      }}
    >
      <div
        ref={content}
        className="mark-stage__content"
        style={{ left: offset.x, top: offset.y, width: w, height: h, transform: `translate(${view.x}px, ${view.y}px) scale(${view.zoom})` }}
      >
        <canvas ref={base} className="mark-stage__picture" aria-hidden />
        <canvas ref={overlay} className="mark-stage__marks" aria-hidden />
      </div>
      {children}
      {view.zoom > 1 && (
        <button type="button" className="mark-stage__fit" onPointerDown={(e) => e.stopPropagation()} onClick={() => setView(clampView(1, 0, 0))}>
          {Math.round(view.zoom * 100)}% · Fit
        </button>
      )}
    </div>
  );
}
