// An attached photo before it goes: draw on it with a pen, rectangles, ellipses,
// arrows, and text in a few colours, crop it, turn it, and undo any of it. Done
// hands back the photo with all of it drawn in, as the iOS editor does.
import { Circle, Crop as CropIcon, MoveUpRight, PenLine, Redo2, RotateCw, Square, Type, Undo2 } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  type Crop,
  type History,
  PHOTO_COLORS,
  PHOTO_WIDTHS,
  type Point,
  type Shape,
  type ShapeKind,
  TEXT_SCALE,
  changed,
  colorName,
  cropClamped,
  cropped,
  fitted,
  history,
  normalized,
  redone,
  rotated,
  span,
  tiny,
  undone,
  widthName,
} from "../kit/photoEdit";
import type { Outgoing } from "../model/store";
import { cx, mod } from "./common";
import { type Picture, baked, croppedPicture, drawShapes, pictureOf, turned } from "./photoDrawing";

type Tool = ShapeKind | "crop";

const TOOLS: { tool: Tool; label: string; icon: React.ReactNode }[] = [
  { tool: "pen", label: "Pen", icon: <PenLine size={17} /> },
  { tool: "rect", label: "Rectangle", icon: <Square size={17} /> },
  { tool: "ellipse", label: "Ellipse", icon: <Circle size={17} /> },
  { tool: "arrow", label: "Arrow", icon: <MoveUpRight size={17} /> },
  { tool: "text", label: "Text", icon: <Type size={17} /> },
  { tool: "crop", label: "Crop", icon: <CropIcon size={17} /> },
];

/** A photo as edited: the picture after any turns and crops, and what is drawn on it. */
interface Edit {
  picture: Picture;
  shapes: Shape[];
}

/** Where the editor goes: the topmost open modal dialog, whose outside is inert, or else the page. */
function host(): HTMLElement {
  const open = [...document.querySelectorAll<HTMLDialogElement>("dialog[open]")].filter((d) => d.matches(":modal"));
  return open[open.length - 1] ?? document.body;
}

export function PhotoEditor({ photo, onDone, onCancel }: { photo: Outgoing; onDone: (edited: Outgoing) => void; onCancel: () => void }) {
  const [edits, setEdits] = useState<History<Edit>>();
  const [failed, setFailed] = useState(false);
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState(PHOTO_COLORS[0]);
  const [width, setWidth] = useState(PHOTO_WIDTHS[1]);
  /** The shape being drawn, until the pointer lifts. */
  const [drawing, setDrawing] = useState<Shape>();
  /** The part a crop keeps, while cropping. */
  const [crop, setCrop] = useState<Crop>();
  /** Where text goes, while it is typed. */
  const [typing, setTyping] = useState<Point>();
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLCanvasElement>(null);
  /** The press drawing a shape or choosing a crop, with what it has drawn so far. */
  const press = useRef<{ id: number; start: Point; shape?: Shape; crop?: Crop } | undefined>(undefined);
  const [room, setRoom] = useState({ w: 0, h: 0 });

  useEffect(() => {
    let live = true;
    pictureOf(photo.data).then(
      (picture) => live && setEdits(history({ picture, shapes: [] })),
      () => live && setFailed(true),
    );
    return () => {
      live = false;
    };
  }, [photo]);

  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    const measure = () => setRoom({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => root.current?.focus(), []);

  const now = edits?.now;
  const fit = now ? fitted({ w: now.picture.width, h: now.picture.height }, room) : { w: 0, h: 0 };

  // The picture and its shapes, at the screen's pixels; a crop being chosen shades the rest.
  useLayoutEffect(() => {
    const c = surface.current;
    if (!c || !now || !fit.w) return;
    const ratio = window.devicePixelRatio || 1;
    const [w, h] = [Math.round(fit.w * ratio), Math.round(fit.h * ratio)];
    if (c.width !== w) c.width = w;
    if (c.height !== h) c.height = h;
    const ctx = c.getContext("2d")!;
    ctx.clearRect(0, 0, w, h);
    ctx.drawImage(now.picture, 0, 0, w, h);
    drawShapes(ctx, drawing ? [...now.shapes, drawing] : now.shapes, w, h);
    if (tool === "crop" && crop) {
      const [x, y, cw, ch] = [crop.x * w, crop.y * h, crop.w * w, crop.h * h];
      ctx.save();
      ctx.fillStyle = "rgba(0, 0, 0, 0.55)";
      ctx.beginPath();
      ctx.rect(0, 0, w, h);
      ctx.rect(x, y, cw, ch);
      ctx.fill("evenodd");
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1.5 * ratio;
      ctx.strokeRect(x, y, cw, ch);
      ctx.restore();
    }
  }, [now, fit.w, fit.h, drawing, crop, tool]);

  const change = useCallback((next: (edit: Edit) => Edit) => setEdits((h) => (h ? changed(h, next(h.now)) : h)), []);
  const undo = useCallback(() => setEdits((h) => h && undone(h)), []);
  const redo = useCallback(() => setEdits((h) => h && redone(h)), []);
  const turn = () => {
    setCrop(undefined);
    change((e) => ({ picture: turned(e.picture), shapes: rotated(e.shapes) }));
  };
  const applyCrop = () => {
    if (!crop) return;
    const keep = cropClamped(crop);
    setCrop(undefined);
    change((e) => ({ picture: croppedPicture(e.picture, keep), shapes: cropped(e.shapes, keep, e.picture.width / e.picture.height) }));
    setTool("pen");
  };
  const addText = () => {
    const at = typing;
    const text = typed.trim();
    setTyping(undefined);
    setTyped("");
    if (at && text) change((e) => ({ ...e, shapes: [...e.shapes, { kind: "text", color, width: width * TEXT_SCALE, points: [at], text }] }));
    root.current?.focus();
  };
  const done = async () => {
    if (!edits || busy) return;
    // Nothing changed: the photo stays as it was.
    if (!edits.past.length) return onCancel();
    setBusy(true);
    try {
      const data = await baked(edits.now.picture, edits.now.shapes);
      onDone({ kind: "photo", mime: "image/jpeg", data, fileName: (photo.fileName ?? "photo").replace(/\.\w+$/, "") + ".jpg" });
    } catch {
      setBusy(false);
      setFailed(true);
    }
  };

  // Escape cancels and Ctrl or Cmd+Z undoes, before anything under the editor sees the key.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (typing) return;
      const command = (event.ctrlKey || event.metaKey) && !event.altKey;
      const key = event.key.toLowerCase();
      if (event.key === "Escape") onCancel();
      else if (command && key === "z" && !event.shiftKey) undo();
      else if (command && ((key === "z" && event.shiftKey) || key === "y")) redo();
      else return;
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [typing, onCancel, undo, redo]);

  const pointAt = (event: React.PointerEvent): Point => {
    const box = event.currentTarget.getBoundingClientRect();
    return normalized(event.clientX - box.left, event.clientY - box.top, { w: box.width, h: box.height });
  };

  const onPointerDown = (event: React.PointerEvent<HTMLCanvasElement>) => {
    if (event.button !== 0 || press.current || typing) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const start = pointAt(event);
    press.current = { id: event.pointerId, start };
    if (tool === "crop") setCrop(undefined);
    else if (tool !== "text") setDrawing((press.current.shape = { kind: tool, color, width, points: [start, start] }));
  };
  const onPointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const current = press.current;
    if (!current || current.id !== event.pointerId) return;
    const point = pointAt(event);
    if (tool === "crop") setCrop((current.crop = span(current.start, point)));
    else if (current.shape) {
      const points: Point[] = tool === "pen" ? [...current.shape.points, point] : [current.start, point];
      setDrawing((current.shape = { ...current.shape, points }));
    }
  };
  const onPointerUp = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const current = press.current;
    if (!current || current.id !== event.pointerId) return;
    press.current = undefined;
    if (tool === "text") {
      setTyped("");
      setTyping(pointAt(event));
      return;
    }
    if (tool === "crop") {
      const c = current.crop;
      setCrop(c && c.w * fit.w >= 6 && c.h * fit.h >= 6 ? c : undefined);
      return;
    }
    const shape = current.shape;
    setDrawing(undefined);
    // A tap leaves no rectangle, ellipse, or arrow: only a pen dot.
    if (!shape || (shape.kind !== "pen" && tiny(shape, fit))) return;
    change((e) => ({ ...e, shapes: [...e.shapes, shape] }));
  };
  const onPointerCancel = () => {
    press.current = undefined;
    setDrawing(undefined);
  };

  const hint = tool === "crop" ? "Drag across the part to keep" : tool === "text" ? "Tap where the text goes" : `Drag to draw ${tool === "pen" ? "with the pen" : tool === "rect" ? "a rectangle" : tool === "ellipse" ? "an ellipse" : "an arrow"}`;

  return createPortal(
    <div ref={root} className="photo-editor" role="dialog" aria-modal="true" aria-label="Edit photo" tabIndex={-1}>
      <header className="photo-editor__bar">
        <button type="button" className="btn btn--ghost btn--md" onClick={onCancel}>
          Cancel
        </button>
        <div className="photo-editor__history">
          <button type="button" className="icon-button" onClick={undo} disabled={!edits?.past.length} aria-label="Undo" title={`Undo (${mod}+Z)`}>
            <Undo2 size={18} />
          </button>
          <button type="button" className="icon-button" onClick={redo} disabled={!edits?.future.length} aria-label="Redo" title={`Redo (${mod}+Shift+Z)`}>
            <Redo2 size={18} />
          </button>
          <button type="button" className="icon-button" onClick={turn} disabled={!edits} aria-label="Turn" title="Turn a quarter clockwise">
            <RotateCw size={18} />
          </button>
        </div>
        <button type="button" className="btn btn--primary btn--md" onClick={() => void done()} disabled={!edits || busy}>
          Done
        </button>
      </header>
      <div className="photo-editor__stage" ref={stage}>
        {failed ? (
          <p className="photo-editor__problem">This photo could not be edited.</p>
        ) : (
          <canvas
            ref={surface}
            className={cx("photo-editor__canvas", tool === "crop" && "is-cropping")}
            style={{ width: fit.w, height: fit.h }}
            role="img"
            aria-label={`Photo. ${hint}`}
            data-shapes={now?.shapes.length ?? 0}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={onPointerCancel}
          />
        )}
      </div>
      {typing ? (
        <form
          className="photo-editor__row"
          onSubmit={(event) => {
            event.preventDefault();
            addText();
          }}
        >
          <input
            className="photo-editor__text"
            autoFocus
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            placeholder="Text on the photo"
            aria-label="Text on the photo"
            onKeyDown={(e) => {
              if (e.key !== "Escape") return;
              e.preventDefault();
              setTyping(undefined);
              root.current?.focus();
            }}
          />
          <button type="button" className="btn btn--ghost btn--md" onClick={() => setTyping(undefined)}>
            Cancel
          </button>
          <button type="submit" className="btn btn--primary btn--md" disabled={!typed.trim()}>
            Add
          </button>
        </form>
      ) : tool === "crop" ? (
        <div className="photo-editor__row">
          <span className="photo-editor__hint">{crop ? "Keep this part?" : "Drag across the part to keep"}</span>
          <button type="button" className="btn btn--ghost btn--md" onClick={() => setCrop(undefined)} disabled={!crop}>
            Reset
          </button>
          <button type="button" className="btn btn--primary btn--md" onClick={applyCrop} disabled={!crop}>
            Crop
          </button>
        </div>
      ) : (
        <div className="photo-editor__row">
          <div className="photo-editor__swatches" role="radiogroup" aria-label="Colour">
            {PHOTO_COLORS.map((hex) => (
              <button key={hex} type="button" role="radio" aria-checked={hex === color} aria-label={colorName(hex)} title={colorName(hex)} className={cx("photo-editor__swatch", hex === color && "is-on")} onClick={() => setColor(hex)}>
                <span style={{ background: hex }} />
              </button>
            ))}
          </div>
          <span className="photo-editor__spacer" />
          <div className="photo-editor__widths" role="radiogroup" aria-label={tool === "text" ? "Text size" : "Line width"}>
            {PHOTO_WIDTHS.map((w) => (
              <button key={w} type="button" role="radio" aria-checked={w === width} aria-label={widthName(w)} title={widthName(w)} className={cx("photo-editor__width", w === width && "is-on")} onClick={() => setWidth(w)}>
                <span style={{ width: 4 + w * 400, height: 4 + w * 400 }} />
              </button>
            ))}
          </div>
        </div>
      )}
      <div className="photo-editor__tools" role="radiogroup" aria-label="Tool">
        {TOOLS.map((t) => (
          <button
            key={t.tool}
            type="button"
            role="radio"
            aria-checked={t.tool === tool}
            className={cx("photo-editor__tool", t.tool === tool && "is-on")}
            onClick={() => {
              setTool(t.tool);
              if (t.tool !== "crop") setCrop(undefined);
              setTyping(undefined);
            }}
          >
            {t.icon}
            <span>{t.label}</span>
          </button>
        ))}
      </div>
    </div>,
    // Inside an open modal dialog, as the new chat's, so the dialog leaves it usable.
    host(),
  );
}
