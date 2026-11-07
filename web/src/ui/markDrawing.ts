// How marks look wherever they are drawn: on the editor, on a sent reply, and
// on the pictures sent to the agent. Highlights and numbers, never notes.
import { type DraftMark, type MarkRegion, PICTURE_PIXELS } from "../kit/marks";

/** The marks' ink: yellow, as on iOS, on every picture the agent sees too. */
export const MARK_INK = "#ffd60a";
export const SELECTED_INK = "#ffffff";
const EDGE = "rgba(0, 0, 0, 0.45)";

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

type Drawn = Pick<DraftMark, "id" | "number" | "region">;

/** Draws `marks` over `box`, the picture's place in the context. */
export function drawMarks(ctx: CanvasRenderingContext2D, marks: Drawn[], box: Box, selected?: string, scale = 1) {
  // A surface not laid out has no room: nothing to draw.
  if (!marks.length || !(box.w > 1 && box.h > 1) || ![box.x, box.y, box.w, box.h].every(Number.isFinite)) return;
  const unit = (Math.max(box.w, box.h) / 400) * scale;
  // A frame or segment mark with no place on the picture shows its number in the corner.
  let cornerX = box.x + Math.max(14, 12 * unit);
  const cornerY = box.y + Math.max(14, 12 * unit);
  for (const mark of marks) {
    if (mark.region) continue;
    badge(ctx, mark.number, cornerX, cornerY, unit, mark.id === selected ? SELECTED_INK : MARK_INK);
    cornerX += Math.max(22, 18 * unit);
  }
  for (const mark of marks) {
    if (mark.region) drawRegion(ctx, mark.region, mark.number, box, unit, mark.id === selected ? SELECTED_INK : MARK_INK);
  }
}

function drawRegion(ctx: CanvasRenderingContext2D, region: MarkRegion, number: number, box: Box, unit: number, color: string) {
  ctx.save();
  if ("rect" in region) {
    const r = region.rect;
    const [x, y, w, h] = [box.x + r.x * box.w, box.y + r.y * box.h, r.w * box.w, r.h * box.h];
    const width = Math.max(2, 2.5 * unit);
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, 3 * unit);
    // A dark edge under the ink keeps it legible on any picture.
    ctx.strokeStyle = EDGE;
    ctx.lineWidth = width + Math.max(2, 2 * unit);
    ctx.stroke();
    ctx.strokeStyle = color;
    ctx.lineWidth = width;
    ctx.stroke();
    ctx.restore();
    badge(ctx, number, x, y, unit, color);
    return;
  }
  const points = region.stroke.points;
  if (!points.length) return ctx.restore();
  const at = ([px, py]: [number, number]) => [box.x + px * box.w, box.y + py * box.h] as const;
  ctx.beginPath();
  ctx.moveTo(...at(points[0]));
  for (const p of points.slice(1)) ctx.lineTo(...at(p));
  if (points.length === 1) ctx.lineTo(...at(points[0]));
  ctx.lineWidth = Math.max(3, region.stroke.width * box.w);
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.globalAlpha = 0.45;
  ctx.strokeStyle = color;
  ctx.stroke();
  ctx.restore();
  badge(ctx, number, ...at(points[0]), unit, color);
}

function badge(ctx: CanvasRenderingContext2D, number: number, x: number, y: number, unit: number, color: string) {
  const size = Math.max(18, 15 * unit);
  ctx.save();
  ctx.beginPath();
  ctx.arc(x, y, size / 2 + Math.max(1, unit), 0, Math.PI * 2);
  ctx.fillStyle = EDGE;
  ctx.fill();
  ctx.beginPath();
  ctx.arc(x, y, size / 2, 0, Math.PI * 2);
  ctx.fillStyle = color;
  ctx.fill();
  ctx.fillStyle = "#000";
  ctx.font = `700 ${size * 0.62}px "IBM Plex Sans", system-ui, sans-serif`;
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText(String(number), x, y + size * 0.03);
  ctx.restore();
}

/** A picture's natural size. */
export function sizeOf(image: CanvasImageSource): { width: number; height: number } {
  if (image instanceof HTMLVideoElement) return { width: image.videoWidth, height: image.videoHeight };
  if (image instanceof HTMLImageElement) return { width: image.naturalWidth, height: image.naturalHeight };
  if (typeof ImageBitmap !== "undefined" && image instanceof ImageBitmap) return { width: image.width, height: image.height };
  const sized = image as { width: number; height: number };
  return { width: Number(sized.width) || 0, height: Number(sized.height) || 0 };
}

/** The picture with its marks, at most `maxPixels` on its long side. */
export function renderMarked(image: CanvasImageSource, marks: Drawn[], maxPixels = PICTURE_PIXELS): HTMLCanvasElement {
  const { width, height } = sizeOf(image);
  const factor = Math.min(1, maxPixels / Math.max(width, height, 1));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width * factor));
  canvas.height = Math.max(1, Math.round(height * factor));
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
  drawMarks(ctx, marks, { x: 0, y: 0, w: canvas.width, h: canvas.height });
  return canvas;
}

function jpeg(canvas: HTMLCanvasElement, quality: number): Promise<Blob | null> {
  return new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
}

/** As sent: a JPEG of at most 2048 pixels, well within the photo bounds. */
export async function markedJpeg(image: CanvasImageSource, marks: Drawn[]): Promise<Blob> {
  const canvas = renderMarked(image, marks);
  for (const quality of [0.85, 0.7, 0.55]) {
    const data = await jpeg(canvas, quality);
    if (data && data.size <= 1_500_000) return data;
  }
  const data = await jpeg(renderMarked(image, marks, 1400), 0.7);
  if (!data) throw new Error("A marked picture couldn't be made.");
  return data;
}

/** Loads an image from a URL, decoded. */
export async function loadImage(url: string): Promise<HTMLImageElement> {
  const image = new Image();
  image.decoding = "async";
  image.src = url;
  await image.decode();
  return image;
}
