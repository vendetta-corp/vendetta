// Generated chat pictures, as the pictures plugin hands them out: a square PNG seeded by the
// chat, its colours spread within its project, under a content-named `gen-` id.

import { createHash } from "node:crypto";
import { deflateSync } from "node:zlib";
import type { J } from "./base";

const SIDE = 96;

function hash(text: string): number {
  let h = 0x811c9dc5;
  for (const c of text) h = Math.imul(h ^ c.charCodeAt(0), 0x01000193) >>> 0;
  return h;
}

function rgb(hue: number, s: number, l: number): [number, number, number] {
  const a = s * Math.min(l, 1 - l);
  const f = (n: number) => {
    const k = (n + hue / 30) % 12;
    return Math.round(255 * (l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1))));
  };
  return [f(0), f(8), f(4)];
}

const CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function chunk(type: string, data: Buffer): Buffer {
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  let c = 0xffffffff;
  for (const b of body) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8);
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE((c ^ 0xffffffff) >>> 0, 8 + data.length);
  return out;
}

/** A square PNG for `key`: a diagonal wash and two discs in hues near its project's. */
export function drawPicture(key: string, project: string): Buffer {
  const seed = hash(key);
  const base = (hash(project) % 360) + ((seed % 7) - 3) * 14;
  const back = rgb((base + 360) % 360, 0.55, 0.62);
  const fore = rgb((base + 40 + (seed % 60)) % 360, 0.6, 0.42);
  const spot = rgb((base + 200) % 360, 0.5, 0.78);
  const discs: [number, number, number, [number, number, number]][] = [
    [SIDE * (0.3 + ((seed >>> 8) % 40) / 100), SIDE * (0.35 + ((seed >>> 12) % 30) / 100), SIDE * 0.28, fore],
    [SIDE * (0.55 + ((seed >>> 16) % 25) / 100), SIDE * (0.6 + ((seed >>> 20) % 20) / 100), SIDE * 0.14, spot],
  ];
  const rows = Buffer.alloc((SIDE * 3 + 1) * SIDE);
  for (let y = 0; y < SIDE; y++) {
    rows[y * (SIDE * 3 + 1)] = 0;
    for (let x = 0; x < SIDE; x++) {
      const t = (x + y) / (2 * SIDE);
      let px = back.map((c) => Math.round(c * (1.08 - t * 0.25))) as [number, number, number];
      for (const [cx, cy, r, colour] of discs) if ((x - cx) ** 2 + (y - cy) ** 2 < r * r) px = colour;
      const at = y * (SIDE * 3 + 1) + 1 + x * 3;
      rows[at] = Math.min(255, px[0]);
      rows[at + 1] = Math.min(255, px[1]);
      rows[at + 2] = Math.min(255, px[2]);
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(SIDE, 0);
  header.writeUInt32BE(SIDE, 4);
  header.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", header), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]);
}

/** A drawn picture for the conversation `key`, kept in `blobs`, as an `avatar`. */
export function drawn(key: string, project: string, blobs: Record<string, { mime: string; data: string }>): J {
  const png = drawPicture(key, project);
  const blob = "gen-" + createHash("sha256").update(png).digest("hex");
  blobs[blob] = { mime: "image/png", data: png.toString("base64") };
  return { image: blob, generated: true };
}

/** Gives each of `ids` a generated picture, kept in `blobs` under its `gen-` id, as the app plugin fills `avatar`. */
export function drawPictures(topics: Record<string, J>, blobs: Record<string, { mime: string; data: string }>, ids: string[]) {
  for (const id of ids) {
    const topic = topics[id];
    if (!topic) continue;
    topic.avatar = drawn(id + topic.title, topic.group ?? "", blobs);
  }
}
