// How an edited photo is drawn: its shapes over the picture, its turns and crops,
// and the JPEG Done makes of it, as the iOS editor draws them.
import { type Crop, type Shape, arrowHead, cropPixels, sentSize } from "../kit/photoEdit";

/** A picture as the editor keeps it: a canvas its own pixels large. */
export type Picture = HTMLCanvasElement;

const MAX_PHOTO = 8 * 1024 * 1024;

function canvas(w: number, h: number): HTMLCanvasElement {
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  return c;
}

/** A photo's bytes as a picture, upright. */
export async function pictureOf(data: Blob): Promise<Picture> {
  const bitmap = await createImageBitmap(data);
  const c = canvas(bitmap.width, bitmap.height);
  c.getContext("2d")!.drawImage(bitmap, 0, 0);
  bitmap.close();
  return c;
}

/** A quarter turn clockwise. */
export function turned(picture: Picture): Picture {
  const c = canvas(picture.height, picture.width);
  const ctx = c.getContext("2d")!;
  ctx.translate(c.width, 0);
  ctx.rotate(Math.PI / 2);
  ctx.drawImage(picture, 0, 0);
  return c;
}

/** The part `crop` keeps. */
export function croppedPicture(picture: Picture, crop: Crop): Picture {
  const r = cropPixels(crop, picture.width, picture.height);
  const c = canvas(r.w, r.h);
  c.getContext("2d")!.drawImage(picture, r.x, r.y, r.w, r.h, 0, 0, r.w, r.h);
  return c;
}

/** Draws `shapes` over a picture `w` by `h` pixels at the context's origin. */
export function drawShapes(ctx: CanvasRenderingContext2D, shapes: Shape[], w: number, h: number) {
  const shorter = Math.min(w, h);
  const at = ([x, y]: [number, number]): [number, number] => [x * w, y * h];
  for (const shape of shapes) {
    const line = Math.max(1, shape.width * shorter);
    const points = shape.points.map(at);
    ctx.save();
    ctx.strokeStyle = shape.color;
    ctx.fillStyle = shape.color;
    ctx.lineWidth = line;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.beginPath();
    switch (shape.kind) {
      case "pen": {
        if (!points.length) break;
        ctx.moveTo(...points[0]);
        for (const p of points.slice(1)) ctx.lineTo(...p);
        if (points.length === 1) ctx.lineTo(...points[0]);
        ctx.stroke();
        break;
      }
      case "rect":
      case "ellipse": {
        if (points.length < 2) break;
        const [[x0, y0], [x1, y1]] = points;
        const [x, y, rw, rh] = [Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0)];
        if (shape.kind === "rect") ctx.rect(x, y, rw, rh);
        else ctx.ellipse(x + rw / 2, y + rh / 2, rw / 2, rh / 2, 0, 0, Math.PI * 2);
        ctx.stroke();
        break;
      }
      case "arrow": {
        if (points.length < 2) break;
        const [tip, left, right, base] = arrowHead(points[0], points[1], line);
        ctx.moveTo(...points[0]);
        ctx.lineTo(...base);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(...tip);
        ctx.lineTo(...left);
        ctx.lineTo(...right);
        ctx.closePath();
        ctx.fill();
        break;
      }
      case "text": {
        if (!points.length || !shape.text) break;
        const size = Math.max(8, shape.width * shorter);
        ctx.font = `700 ${size}px "IBM Plex Sans", system-ui, sans-serif`;
        ctx.textBaseline = "top";
        ctx.shadowColor = "rgba(0, 0, 0, 0.6)";
        ctx.shadowBlur = size * 0.12;
        shape.text.split("\n").forEach((text, i) => ctx.fillText(text, points[0][0], points[0][1] + i * size * 1.2));
        break;
      }
    }
    ctx.restore();
  }
}

/** The photo with everything drawn in, as a JPEG at most 2560 px on its long side and 8 MiB. */
export async function baked(picture: Picture, shapes: Shape[]): Promise<Blob> {
  const size = sentSize(picture.width, picture.height);
  const c = canvas(size.w, size.h);
  const ctx = c.getContext("2d")!;
  ctx.drawImage(picture, 0, 0, size.w, size.h);
  drawShapes(ctx, shapes, size.w, size.h);
  for (const quality of [0.9, 0.8, 0.7, 0.55]) {
    const blob = await new Promise<Blob | null>((resolve) => c.toBlob(resolve, "image/jpeg", quality));
    if (blob && blob.size <= MAX_PHOTO) return blob;
  }
  throw new Error("This photo is too large to send.");
}
