// Colour that means something in the lists: each project's board colour, and
// each manager's own, the same on every device (COLOR-DECISIONS.md).
import type { Canvas } from "./canvas";

/** FNV-1a 32-bit of the text's UTF-8 bytes. */
export function fnv1a32(text: string): number {
  let h = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) {
    h ^= byte;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/**
 * The board colours a manager may take: teal round to magenta. Amber, lime, rose and orange
 * would read as the states that need the owner, and green and emerald as running, so managers
 * never wear them.
 */
export const MANAGER_COLORS = [4, 5, 6, 7, 8, 9] as const;

/** The manager colour a hash picks, moved on to the next allowed one when it is the project's own colour. */
export function managerIndex(hash: number, project?: number): number {
  const slot = (hash >>> 0) % MANAGER_COLORS.length;
  const i = MANAGER_COLORS[slot];
  return project === i ? MANAGER_COLORS[(slot + 1) % MANAGER_COLORS.length] : i;
}

/**
 * A manager's colour index, from its chat id (the server assigns it once, every device gets the
 * same, and a resume keeps it), apart from its project's colour when that is known.
 */
export function managerColor(chat: string, project?: number): number {
  return managerIndex(fnv1a32(chat), project);
}

/** Each project's board colour, by the name the lists give it; only projects with a frame on the board. */
export function boardColors(canvas?: Canvas): Map<string, number> {
  return new Map((canvas?.frames ?? []).map((f) => [f.project, f.color]));
}
