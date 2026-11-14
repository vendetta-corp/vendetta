// Editing a photo before it is sent: what is drawn on it, kept normalized 0 to 1
// from its top left, and how a quarter turn or a crop moves it, through the kit.
import * as kit from "./rust";

export type ShapeKind = "pen" | "rect" | "ellipse" | "arrow" | "text";
export type Point = [number, number];

export interface Shape {
  kind: ShapeKind;
  /** `#RRGGBB`. */
  color: string;
  /** The line width, or the text's size, as a share of the picture's shorter side. */
  width: number;
  points: Point[];
  text?: string;
}

/** A part of the picture, normalized. */
export interface Crop {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The colours offered, first the default. */
export const PHOTO_COLORS: readonly string[] = kit.photoEditColors();
/** The line widths offered, thinnest first. */
export const PHOTO_WIDTHS: readonly number[] = [...kit.photoEditWidths()];
/** Text is this many times the line width, as iOS sizes it. */
export const TEXT_SCALE = 4;

const COLOR_NAMES: Record<string, string> = { "#FF3B30": "Red", "#FFCC00": "Yellow", "#34C759": "Green", "#0A84FF": "Blue", "#FFFFFF": "White", "#000000": "Black" };

export const colorName = (hex: string) => COLOR_NAMES[hex] ?? hex;
export const widthName = (width: number) => (width === PHOTO_WIDTHS[0] ? "Thin" : width === PHOTO_WIDTHS[PHOTO_WIDTHS.length - 1] ? "Thick" : "Medium");

/** The shapes after the picture turns a quarter clockwise. */
export function rotated(shapes: Shape[]): Shape[] {
  return JSON.parse(kit.photoEditRotated(JSON.stringify(shapes))) as Shape[];
}

/** The shapes on the part `crop` keeps of a picture `aspect` wide over high. */
export function cropped(shapes: Shape[], crop: Crop, aspect: number): Shape[] {
  return JSON.parse(kit.photoEditCropped(JSON.stringify(shapes), Float64Array.of(crop.x, crop.y, crop.w, crop.h), aspect)) as Shape[];
}

/** A crop inside the picture, never too small. */
export function cropClamped(crop: Crop): Crop {
  const [x, y, w, h] = kit.photoEditCropClamped(Float64Array.of(crop.x, crop.y, crop.w, crop.h));
  return { x, y, w, h };
}

/** An arrow's head in pixels, for a line `width` pixels wide: the tip, its two barbs, and where the line meets it. */
export function arrowHead(from: Point, to: Point, width: number): [Point, Point, Point, Point] {
  const v = kit.photoEditArrowHead(from[0], from[1], to[0], to[1], width);
  return [
    [v[0], v[1]],
    [v[2], v[3]],
    [v[4], v[5]],
    [v[6], v[7]],
  ];
}

// MARK: Geometry

/** The largest size of `image`'s shape that fits in `space`. */
export function fitted(image: { w: number; h: number }, space: { w: number; h: number }): { w: number; h: number } {
  if (!(image.w > 0 && image.h > 0 && space.w > 0 && space.h > 0)) return { w: 0, h: 0 };
  const scale = Math.min(space.w / image.w, space.h / image.h);
  return { w: image.w * scale, h: image.h * scale };
}

/** A point on a picture `size` large, normalized and kept on it. */
export function normalized(x: number, y: number, size: { w: number; h: number }): Point {
  if (!(size.w > 0 && size.h > 0)) return [0, 0];
  return [Math.min(Math.max(x / size.w, 0), 1), Math.min(Math.max(y / size.h, 0), 1)];
}

/** The rectangle two corners span. */
export function span(a: Point, b: Point): Crop {
  return { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), w: Math.abs(b[0] - a[0]), h: Math.abs(b[1] - a[1]) };
}

/** Drawn across less than a few pixels on a picture `size` large: a tap, not a rectangle, ellipse, or arrow. */
export function tiny(shape: Shape, size: { w: number; h: number }): boolean {
  if (shape.points.length < 2) return true;
  const [[x0, y0], [x1, y1]] = shape.points;
  return Math.hypot((x1 - x0) * size.w, (y1 - y0) * size.h) < 6;
}

/** A crop's place in whole pixels on a picture `w` by `h`, at least one a side. */
export function cropPixels(crop: Crop, w: number, h: number): { x: number; y: number; w: number; h: number } {
  const c = cropClamped(crop);
  const x = Math.min(Math.max(0, Math.round(c.x * w)), w - 1);
  const y = Math.min(Math.max(0, Math.round(c.y * h)), h - 1);
  return { x, y, w: Math.max(1, Math.min(w - x, Math.round(c.w * w))), h: Math.max(1, Math.min(h - y, Math.round(c.h * h))) };
}

/** The size a photo goes at: at most `longest` pixels on its long side, as the composer sends photos. */
export function sentSize(w: number, h: number, longest = 2560): { w: number; h: number } {
  const scale = Math.min(1, longest / Math.max(w, h));
  return { w: Math.max(1, Math.round(w * scale)), h: Math.max(1, Math.round(h * scale)) };
}

// MARK: Undo

/** Edits with what Undo and Redo go back and forth through. */
export interface History<T> {
  now: T;
  past: T[];
  future: T[];
}

/** How many edits Undo goes back through. */
export const UNDO_LIMIT = 30;

export const history = <T>(now: T): History<T> => ({ now, past: [], future: [] });

export function changed<T>(h: History<T>, next: T): History<T> {
  return { now: next, past: [...h.past, h.now].slice(-UNDO_LIMIT), future: [] };
}

export function undone<T>(h: History<T>): History<T> {
  if (!h.past.length) return h;
  return { now: h.past[h.past.length - 1], past: h.past.slice(0, -1), future: [...h.future, h.now] };
}

export function redone<T>(h: History<T>): History<T> {
  if (!h.future.length) return h;
  return { now: h.future[h.future.length - 1], past: [...h.past, h.now], future: h.future.slice(0, -1) };
}
